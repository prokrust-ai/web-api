//! Declarative source interpretation. Omitting `Table.spec.ingestion` preserves
//! the original strict Parquet contract; all new behavior is explicitly versioned.

use kube::KubeSchema;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::PhysicalType;

pub const INGESTION_FORMAT_VERSION: &str = "prokrust.ingestion/v1";

fn ingestion_version() -> String {
    INGESTION_FORMAT_VERSION.into()
}
fn default_header() -> bool {
    true
}
fn default_quote() -> String {
    "\"".into()
}
fn default_workers() -> u16 {
    4
}

#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum SourceCompression {
    #[default]
    Auto,
    Uncompressed,
    Gzip,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ReadOptions {
    /// Use `true` when the first row contains field names. Use `false` and positional mappings
    /// for headerless data.
    #[serde(default = "default_header")]
    pub header: bool,
    /// Sets the field separator. Set it when a delimited file uses a separator such as a
    /// semicolon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delimiter: Option<String>,
    /// Sets the character that encloses a quoted field. Change it if the producer uses a
    /// character other than a double quote.
    #[serde(default = "default_quote")]
    pub quote: String,
    /// Sets the escape character in quoted fields. Use the character emitted by the source file
    /// producer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escape: Option<String>,
    /// Set to `true` when two consecutive quote characters inside a quoted value represent one
    /// literal quote.
    #[serde(default = "default_header")]
    pub double_quote: bool,
    /// `Auto` checks the input for gzip. Select `Gzip` or `Uncompressed` when the input
    /// contract specifies its encoding.
    #[serde(default)]
    pub compression: SourceCompression,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self {
            header: true,
            delimiter: None,
            quote: default_quote(),
            escape: None,
            double_quote: true,
            compression: SourceCompression::Auto,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ReaderLimits {
    /// Caps the size accepted for one Parquet row group. Match the bound to the source layout
    /// and worker capacity.
    #[schemars(range(min = 1, max = 268435456))]
    pub max_parquet_row_group_bytes: u64,
    /// Caps the bytes accepted for Parquet footer metadata. Choose a bound that fits the
    /// metadata in your files.
    #[schemars(range(min = 1, max = 8388608))]
    pub max_parquet_footer_bytes: u32,
    /// Caps rows per input batch. Reduce it when wide rows use too much memory.
    #[schemars(range(min = 1, max = 65536))]
    pub batch_rows: u32,
    /// Caps the size of a batch in bytes. Reduce it to bound worker memory.
    #[schemars(range(min = 1, max = 134217728))]
    pub max_batch_bytes: u32,
    /// Caps the number of columns the reader accepts. Adjust it for the width of the source
    /// schema.
    #[schemars(range(min = 1, max = 4096))]
    pub max_columns: u32,
    /// Caps the byte length of one input record. Increase within the supported range for wide
    /// rows.
    #[schemars(range(min = 1, max = 67108864))]
    pub max_record_bytes: u32,
    /// Caps the byte length of one input field. Set it for the largest legitimate text or
    /// binary value.
    #[schemars(range(min = 1, max = 16777216))]
    pub max_field_bytes: u32,
    /// Caps the size of an input after decompression. Set it for the largest uncompressed input
    /// you expect to read.
    #[schemars(range(min = 1, max = 9007199254740991u64))]
    pub max_decompressed_bytes: u64,
}

impl Default for ReaderLimits {
    fn default() -> Self {
        Self {
            max_parquet_row_group_bytes: 256 * 1024 * 1024,
            max_parquet_footer_bytes: 8 * 1024 * 1024,
            batch_rows: 4096,
            max_batch_bytes: 16 * 1024 * 1024,
            max_columns: 1024,
            max_record_bytes: 8 * 1024 * 1024,
            max_field_bytes: 1024 * 1024,
            max_decompressed_bytes: 1_099_511_627_776,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "[has(self.name), has(self.position), has(self.partition)].filter(x, x).size() == 1"
)]
pub struct KeyComponent {
    /// Read this component from the named source field. Use a name when the source supplies
    /// headers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Read this component from the zero-based field position. Use a position for headerless
    /// input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<u32>,
    /// Read this component from a named partition in the object path. Use it when the
    /// identifier includes a value stored in a directory name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition: Option<String>,
    /// Choose the type used to normalize this component before composing the key. For example,
    /// use `Int64` for a numeric sequence.
    pub physical_type: PhysicalType,
    /// List source tokens that represent missing values, such as `NA`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub null_tokens: Vec<String>,
    /// Set to `true` when an empty source value means missing data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty_is_null: Option<bool>,
    /// Defines how to interpret boolean text. Supply token lists when the source uses a
    /// convention such as `Y` and `N`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boolean: Option<BooleanMapping>,
    /// Defines how to parse input as a timestamp. Set the unit for integer epoch values or the
    /// format for timestamp text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<TimestampMapping>,
    /// Sets the punctuation used in numeric text. Match the decimal and grouping conventions of
    /// the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<NumberMapping>,
    /// Set `Base64` to represent binary input as text. Use it when the source contains bytes
    /// that need a text output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_encoding: Option<BinaryEncoding>,
    /// Set to `true` only when the target can tolerate rounding during conversion to floating
    /// point.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_float_approximation: bool,
}

impl KeyComponent {
    pub fn named(name: impl Into<String>, physical_type: PhysicalType) -> Self {
        Self {
            name: Some(name.into()),
            position: None,
            partition: None,
            physical_type,
            null_tokens: vec![],
            empty_is_null: None,
            boolean: None,
            timestamp: None,
            number: None,
            binary_encoding: None,
            allow_float_approximation: false,
        }
    }
    pub fn mapping(&self, target_name: impl Into<String>) -> ColumnMapping {
        ColumnMapping {
            name: target_name.into(),
            source: ColumnSource {
                name: self.name.clone(),
                position: self.position,
                partition: self.partition.clone(),
                composite: None,
                generated_row_id: None,
            },
            null_tokens: self.null_tokens.clone(),
            empty_is_null: self.empty_is_null,
            boolean: self.boolean.clone(),
            timestamp: self.timestamp.clone(),
            number: self.number.clone(),
            binary_encoding: self.binary_encoding.clone(),
            allow_float_approximation: self.allow_float_approximation,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "[has(self.name), has(self.position), has(self.partition), has(self.composite), has(self.generatedRowId)].filter(x, x).size() == 1"
)]
#[x_kube(validation = "!has(self.generatedRowId) || self.generatedRowId")]
pub struct ColumnSource {
    /// Read the named field from the source. Set a different output `name` to rename it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Read a field by its zero-based position. Use this for input with no header row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<u32>,
    /// Read a named partition value from the object path. For `country=US/`, use `country`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition: Option<String>,
    /// Combines ordered components into one `Utf8` key. Use it when multiple source values
    /// together identify a row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 32))]
    pub composite: Option<Vec<KeyComponent>>,
    /// Set to `true` to derive a `Utf8` identifier from source row identity. Use it when the
    /// source lacks a suitable key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_row_id: Option<bool>,
}

impl ColumnSource {
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: Some(name.into()),
            position: None,
            partition: None,
            composite: None,
            generated_row_id: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BooleanMapping {
    /// List the source tokens to interpret as true, such as `Y`.
    pub true_values: Vec<String>,
    /// List the source tokens to interpret as false, such as `N`.
    pub false_values: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum TimestampUnit {
    Second,
    Millisecond,
    Microsecond,
    Nanosecond,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TimestampMapping {
    /// Use a chrono strftime pattern that matches the source text. Set the date order for
    /// values such as `03/04/2025`; the reader does not infer it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// Set the time zone for a timestamp that has no offset. Use this override if the input
    /// uses a different zone from the table-wide setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub naive_timezone: Option<String>,
    /// Choose the unit used by the source for an integer time since the Unix epoch.
    /// Milliseconds and seconds give different instants for the same integer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch_unit: Option<TimestampUnit>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NumberMapping {
    /// Choose the character that separates whole and fractional digits. Use a comma for values
    /// such as `12,5`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimal_separator: Option<String>,
    /// Choose the character that separates digit groups. Set it when the source represents one
    /// thousand as `1,000` or `1.000`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grouping_separator: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum BinaryEncoding {
    Base64,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ColumnMapping {
    /// Choose the declared output column that receives this mapping's result.
    pub name: String,
    /// Choose exactly one way to obtain the value. Use a source field, a partition value, a
    /// composite key, or a generated row identifier.
    pub source: ColumnSource,
    /// List source tokens that represent missing values, such as `NA`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub null_tokens: Vec<String>,
    /// Set to `true` when an empty source value means missing data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty_is_null: Option<bool>,
    /// Defines how to interpret boolean text. Supply token lists when the source uses a
    /// convention such as `Y` and `N`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boolean: Option<BooleanMapping>,
    /// Defines how to parse input as a timestamp. Set the unit for integer epoch values or the
    /// format for timestamp text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<TimestampMapping>,
    /// Sets the punctuation used in numeric text. Match the decimal and grouping conventions of
    /// the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<NumberMapping>,
    /// Set `Base64` to represent binary input as text. Use it when the source contains bytes
    /// that need a text output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_encoding: Option<BinaryEncoding>,
    /// Set to `true` only when the target can tolerate rounding during conversion to floating
    /// point.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_float_approximation: bool,
}

impl ColumnMapping {
    pub fn named(name: impl Into<String>, source_name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            source: ColumnSource::named(source_name),
            null_tokens: vec![],
            empty_is_null: None,
            boolean: None,
            timestamp: None,
            number: None,
            binary_encoding: None,
            allow_float_approximation: false,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "self.contractVersion == 'prokrust.ingestion/v1'")]
#[x_kube(validation = "self.maxParallelWorkers >= 1 && self.maxParallelWorkers <= 64")]
pub struct TableIngestion {
    /// Identifies the conversion rules used for this table. This API requires
    /// `prokrust.ingestion/v1` when ingestion is enabled.
    #[serde(default = "ingestion_version")]
    pub contract_version: String,
    /// Controls how to parse delimited input. Set options to match the file producer's format.
    #[serde(default)]
    pub read_options: ReadOptions,
    /// Maps source values to declared output columns. Add a mapping when the input name, type,
    /// or representation needs to change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<ColumnMapping>,
    /// Sets the time zone used for timestamps without an offset. Set it when the source uses a
    /// known local time zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub naive_timezone: Option<String>,
    /// Sets the object-key prefix from which to read directory partitions. Use a root ending in
    /// `/` when values occur in `key=value` path segments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_root: Option<String>,
    /// Set to `true` when the producer percent-encodes partition values in paths, such as
    /// spaces written as `%20`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub percent_decode_partition_values: bool,
    /// Bounds the work and memory used by the reader. Set limits supported by the worker and
    /// expected input sizes.
    #[serde(default)]
    pub limits: ReaderLimits,
    /// Caps concurrent conversion workers. Reduce it when conversion competes for cluster
    /// capacity.
    #[serde(default = "default_workers")]
    pub max_parallel_workers: u16,
}

impl Default for TableIngestion {
    fn default() -> Self {
        Self {
            contract_version: ingestion_version(),
            read_options: ReadOptions::default(),
            columns: vec![],
            naive_timezone: None,
            partition_root: None,
            percent_decode_partition_values: false,
            limits: ReaderLimits::default(),
            max_parallel_workers: default_workers(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConversionProgress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 4096))]
    pub planned_units: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 4096))]
    pub completed_units: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 4096))]
    pub active_units: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 4096))]
    pub pending_units: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 4096))]
    pub waiting_for_capacity_pods: Option<u32>,
}
