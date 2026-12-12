//! Validate table ingestion recipes against the same read limits as the API.

use chrono_tz::Tz;
use prokrust_api::*;
use std::collections::HashSet;
type Result<T> = std::result::Result<T, IngestionError>;
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IngestionError {
    pub code: &'static str,
    pub message: String,
    pub object_key: Option<String>,
    /// Zero-based logical data record ordinal, excluding any header.
    pub logical_record: Option<u64>,
    pub column: Option<String>,
}

impl IngestionError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            object_key: None,
            logical_record: None,
            column: None,
        }
    }
}
pub fn validate_read_options(
    format: &TableFormat,
    options: &ReadOptions,
    limits: &ReaderLimits,
) -> Result<()> {
    ascii_byte(&options.quote, "quote")?;
    let delimiter = options
        .delimiter
        .as_deref()
        .unwrap_or(if *format == TableFormat::Tsv {
            "\t"
        } else {
            ","
        });
    let delimiter = ascii_byte(delimiter, "delimiter")?;
    let quote = ascii_byte(&options.quote, "quote")?;
    if delimiter == quote || matches!(delimiter, b'\n' | b'\r') || matches!(quote, b'\n' | b'\r') {
        return Err(IngestionError::new(
            "InvalidReadOptions",
            "delimiter and quote must be distinct non-newline ASCII bytes",
        ));
    }
    if let Some(escape) = &options.escape {
        let escape = ascii_byte(escape, "escape")?;
        if escape == delimiter || matches!(escape, b'\n' | b'\r') {
            return Err(IngestionError::new(
                "InvalidReadOptions",
                "escape must differ from delimiter and newline",
            ));
        }
    }
    if limits.batch_rows == 0
        || limits.max_parquet_row_group_bytes == 0
        || limits.max_parquet_row_group_bytes > 256 * 1024 * 1024
        || limits.max_parquet_footer_bytes == 0
        || limits.max_parquet_footer_bytes > 8 * 1024 * 1024
        || limits.batch_rows > 65_536
        || limits.max_columns == 0
        || limits.max_columns > 4096
        || limits.max_field_bytes == 0
        || limits.max_field_bytes > 16 * 1024 * 1024
        || limits.max_record_bytes < limits.max_field_bytes
        || limits.max_record_bytes > 64 * 1024 * 1024
        || limits.max_batch_bytes < limits.max_record_bytes
        || limits.max_batch_bytes > 128 * 1024 * 1024
        || limits.max_decompressed_bytes == 0
        || limits.max_decompressed_bytes > prokrust_contracts::MAX_SAFE_JSON_INTEGER
    {
        return Err(IngestionError::new(
            "InvalidReaderLimits",
            "invalid reader row, column, byte, or decompression budget",
        ));
    }
    Ok(())
}

fn ascii_byte(value: &str, name: &str) -> Result<u8> {
    if value.len() != 1 || !value.is_ascii() {
        return Err(IngestionError::new(
            "InvalidReadOptions",
            format!("{name} must be one ASCII byte"),
        ));
    }
    Ok(value.as_bytes()[0])
}
pub fn validate_ingestion(columns: &[TableColumn], ingestion: &TableIngestion) -> Result<()> {
    if ingestion.contract_version != INGESTION_FORMAT_VERSION {
        return Err(IngestionError::new(
            "UnsupportedIngestionVersion",
            &ingestion.contract_version,
        ));
    }
    validate_read_options(
        &TableFormat::Csv,
        &ingestion.read_options,
        &ingestion.limits,
    )?;
    if !(1..=64).contains(&ingestion.max_parallel_workers) {
        return Err(IngestionError::new(
            "InvalidWorkerLimit",
            "maxParallelWorkers must be in 1..64",
        ));
    }
    if columns.is_empty() || columns.len() > ingestion.limits.max_columns as usize {
        return Err(IngestionError::new(
            "InvalidColumns",
            "canonical column count is outside reader budget",
        ));
    }
    let mut names = HashSet::new();
    for column in columns {
        if let Some(delimiter) = &column.multicategorical_delimiter
            && (column.semantic_type != prokrust_api::SemanticType::Multicategorical
                || column.physical_type != PhysicalType::ListUtf8
                || delimiter.is_empty()
                || delimiter.chars().count() > 64)
        {
            return Err(IngestionError::new(
                "InvalidMulticategoricalDelimiter",
                "delimiter requires a multicategorical ListUtf8 column and 1..64 characters",
            ));
        }
        if column.name.len() > 255
            || column.name.is_empty()
            || !column.name.as_bytes()[0].is_ascii_alphabetic() && !column.name.starts_with('_')
            || !column
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || !names.insert(column.name.as_str())
        {
            return Err(IngestionError::new(
                "InvalidColumnName",
                "canonical column names must be unique ASCII identifiers",
            ));
        }
    }
    if let Some(zone) = &ingestion.naive_timezone {
        parse_zone(zone)?;
    }
    let mut mappings = HashSet::new();
    for mapping in &ingestion.columns {
        if !names.contains(mapping.name.as_str()) || !mappings.insert(mapping.name.as_str()) {
            return Err(IngestionError::new(
                "InvalidMapping",
                "mapping target must be a unique declared canonical column",
            ));
        }
        validate_source(&mapping.source)?;
        if let Some(components) = &mapping.source.composite {
            for component in components {
                let component_column = TableColumn {
                    name: "component".into(),
                    physical_type: component.physical_type.clone(),
                    semantic_type: prokrust_api::SemanticType::Ignored,
                    multicategorical_delimiter: None,
                    feature: false,
                };
                let component_recipe = TableIngestion {
                    columns: vec![component.mapping("component")],
                    naive_timezone: ingestion.naive_timezone.clone(),
                    limits: ingestion.limits.clone(),
                    ..TableIngestion::default()
                };
                validate_ingestion(&[component_column], &component_recipe)?;
            }
        }
        let column = columns
            .iter()
            .find(|c| c.name == mapping.name)
            .expect("validated target");
        if (mapping.source.generated_row_id.is_some() || mapping.source.composite.is_some())
            && column.physical_type != PhysicalType::Utf8
        {
            return Err(IngestionError::new(
                "InvalidKeyMapping",
                "generated/composite keys require Utf8 output",
            ));
        }
        let mut tokens = HashSet::new();
        if mapping
            .null_tokens
            .iter()
            .any(|value| !tokens.insert(value))
        {
            return Err(IngestionError::new(
                "InvalidNullTokens",
                "null tokens must be unique",
            ));
        }
        if let Some(boolean) = &mapping.boolean {
            if boolean.true_values.is_empty() || boolean.false_values.is_empty() {
                return Err(IngestionError::new(
                    "InvalidBooleanMapping",
                    "both true and false token sets are required",
                ));
            }
            let mut values = HashSet::new();
            if boolean
                .true_values
                .iter()
                .chain(&boolean.false_values)
                .any(|value| !values.insert(value))
            {
                return Err(IngestionError::new(
                    "InvalidBooleanMapping",
                    "boolean token sets must be disjoint and unique",
                ));
            }
            if values.iter().any(|value| tokens.contains(value)) {
                return Err(IngestionError::new(
                    "InvalidBooleanMapping",
                    "boolean and null tokens must be disjoint",
                ));
            }
            if values.contains(&String::new())
                && mapping
                    .empty_is_null
                    .unwrap_or(column.physical_type != PhysicalType::Utf8)
            {
                return Err(IngestionError::new(
                    "InvalidBooleanMapping",
                    "empty boolean tokens require emptyIsNull:false",
                ));
            }
        }
        if let Some(timestamp) = &mapping.timestamp {
            if timestamp.format.is_some() && timestamp.epoch_unit.is_some() {
                return Err(IngestionError::new(
                    "InvalidTimestampMapping",
                    "format and epochUnit are mutually exclusive",
                ));
            }
            if let Some(zone) = &timestamp.naive_timezone {
                parse_zone(zone)?;
            }
        }
        if let Some(number) = &mapping.number {
            for separator in [&number.decimal_separator, &number.grouping_separator]
                .into_iter()
                .flatten()
            {
                if separator.len() != 1
                    || separator
                        .bytes()
                        .any(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'e' | b'E'))
                {
                    return Err(IngestionError::new(
                        "InvalidNumberMapping",
                        "number separators must be one nonnumeric ASCII byte",
                    ));
                }
            }
            if number.decimal_separator.as_deref().unwrap_or(".")
                == number.grouping_separator.as_deref().unwrap_or("")
            {
                return Err(IngestionError::new(
                    "InvalidNumberMapping",
                    "decimal and grouping separators must differ",
                ));
            }
        }
    }
    Ok(())
}

fn validate_source(source: &ColumnSource) -> Result<()> {
    let count = usize::from(source.name.is_some())
        + usize::from(source.position.is_some())
        + usize::from(source.partition.is_some())
        + usize::from(source.composite.is_some())
        + usize::from(source.generated_row_id.is_some());
    if count != 1 || source.generated_row_id == Some(false) {
        return Err(IngestionError::new(
            "InvalidColumnSource",
            "choose exactly one source name, position, partition, composite, or generatedRowId:true",
        ));
    }
    if let Some(components) = &source.composite {
        if !(1..=32).contains(&components.len()) {
            return Err(IngestionError::new(
                "InvalidCompositeKey",
                "composite key must contain 1..32 components",
            ));
        }
        for component in components {
            if usize::from(component.name.is_some())
                + usize::from(component.position.is_some())
                + usize::from(component.partition.is_some())
                != 1
            {
                return Err(IngestionError::new(
                    "InvalidCompositeKey",
                    "each component requires exactly one source selector",
                ));
            }
        }
    }
    Ok(())
}
fn parse_zone(zone: &str) -> Result<Tz> {
    zone.parse().map_err(|_| {
        IngestionError::new("InvalidTimezone", format!("unknown IANA timezone {zone}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separator_collisions_and_invalid_budgets_are_rejected() {
        let options = ReadOptions::default();
        let limits = ReaderLimits::default();
        validate_read_options(&TableFormat::Csv, &options, &limits).unwrap();
        for delimiter in ["\n", "\r", "\"", "é", ""] {
            let bad = ReadOptions {
                delimiter: Some(delimiter.to_owned()),
                ..options.clone()
            };
            assert_eq!(
                validate_read_options(&TableFormat::Csv, &bad, &limits)
                    .unwrap_err()
                    .code,
                "InvalidReadOptions"
            );
        }
        let limits = ReaderLimits {
            batch_rows: 0,
            ..limits
        };
        assert_eq!(
            validate_read_options(&TableFormat::Csv, &options, &limits)
                .unwrap_err()
                .code,
            "InvalidReaderLimits"
        );
    }

    #[test]
    fn versions_worker_limits_and_timezones_are_closed() {
        let mut recipe = TableIngestion::default();
        assert_eq!(
            validate_ingestion(&[], &recipe).unwrap_err().code,
            "InvalidColumns"
        );
        recipe.max_parallel_workers = 65;
        assert_eq!(
            validate_ingestion(&[], &recipe).unwrap_err().code,
            "InvalidWorkerLimit"
        );
        recipe.contract_version = "unknown".to_owned();
        assert_eq!(
            validate_ingestion(&[], &recipe).unwrap_err().code,
            "UnsupportedIngestionVersion"
        );
        assert!(parse_zone("America/Los_Angeles").is_ok());
        assert_eq!(
            parse_zone("not-a-timezone").unwrap_err().code,
            "InvalidTimezone"
        );
    }
}
