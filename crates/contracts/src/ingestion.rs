//! Versioned conversion wire artifacts. Existing source and final manifest
//! contracts are unchanged; these artifacts bind the normalization lineage.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

use crate::{ArtifactReference, ContractError, MAX_SAFE_JSON_INTEGER, SourceObject, Validate};

pub const CONVERSION_PLAN_FORMAT_VERSION: &str = "prokrust.conversion-plan/v1";
pub const CONVERSION_WORK_FORMAT_VERSION: &str = "prokrust.conversion-work/v1";
pub const CONVERSION_RECEIPT_FORMAT_VERSION: &str = "prokrust.conversion-receipt/v1";
pub const CONVERSION_REPORT_FORMAT_VERSION: &str = "prokrust.conversion-report/v1";
pub const NORMALIZATION_REPORT_FORMAT_VERSION: &str = "prokrust.normalization-report/v1";
pub const NORMALIZATION_VALIDATION_REPORT_FORMAT_VERSION: &str = "prokrust.validation-report/v1";
pub const CONVERSION_FAILURE_INDEX_FORMAT_VERSION: &str = "prokrust.conversion-failure-index/v1";
pub const CONVERSION_FAILURE_INDEX_MEDIA_TYPE: &str =
    "application/vnd.prokrust.conversion-failure-index.v1+json";
pub const CONVERSION_PLAN_MEDIA_TYPE: &str = "application/vnd.prokrust.conversion-plan.v1+json";
pub const CONVERSION_WORK_MEDIA_TYPE: &str = "application/vnd.prokrust.conversion-work.v1+json";
pub const CONVERSION_RECEIPT_MEDIA_TYPE: &str =
    "application/vnd.prokrust.conversion-receipt.v1+json";
pub const CONVERSION_REPORT_MEDIA_TYPE: &str = "application/vnd.prokrust.conversion-report.v1+json";
pub const WORKFLOW_POLICY_FORMAT_VERSION: &str = "prokrust.policy/v3";
pub const INGESTION_FORMAT_VERSION: &str = "prokrust.ingestion/v1";
pub const WORKFLOW_PROGRAM_FORMAT_VERSION: &str = "prokrust.workflow-execution/v1";
pub const EXTERNAL_SOURCE_MANIFEST_V2_CONTRACT: &str = "sources.prokrust.ai/v2#S3ObjectManifest";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FrozenConversionPlan {
    pub contract_version: String,
    pub execution_digest: String,
    pub normalizer_version: String,
    pub timezone_database_version: String,
    pub recipe_digest: String,
    pub units: Vec<ArtifactReference>,
}

impl Validate for FrozenConversionPlan {
    fn validate(&self) -> Result<(), ContractError> {
        version(&self.contract_version, CONVERSION_PLAN_FORMAT_VERSION)?;
        crate::validate_digest_string(&self.execution_digest)?;
        crate::validate_digest_string(&self.recipe_digest)?;
        bounded(
            &self.normalizer_version,
            1,
            128,
            "conversionPlan.normalizerVersion",
        )?;
        bounded(
            &self.timezone_database_version,
            1,
            128,
            "conversionPlan.timezoneDatabaseVersion",
        )?;
        if self.units.len() > 4096 {
            return crate::invalid("conversionPlan.units", "requires at most 4096 units");
        }
        let mut units = HashSet::new();
        for unit in &self.units {
            unit.validate()?;
            if unit.media_type != CONVERSION_WORK_MEDIA_TYPE || !units.insert(&unit.uri) {
                return crate::invalid(
                    "conversionPlan.units",
                    "must be unique conversion-work artifacts",
                );
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversionSourceSlice {
    pub source_ordinal: u32,
    pub source: SourceObject,
    pub raw_artifact: ArtifactReference,
    pub source_schema_digest: String,
    pub source_fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_group_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_row_count: Option<u64>,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_group_start: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_group_end: Option<usize>,
    pub logical_row_start: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_rows: Option<u64>,
}

impl Validate for ConversionSourceSlice {
    fn validate(&self) -> Result<(), ContractError> {
        if self.source_ordinal >= 10_000_000 {
            return crate::invalid(
                "conversionWork.sources.sourceOrdinal",
                "exceeds source inventory bound",
            );
        }
        self.source.validate()?;
        self.raw_artifact.validate()?;
        if self.raw_artifact.size_bytes != self.source.size_bytes {
            return crate::invalid(
                "conversionWork.sources.rawArtifact",
                "staged byte count must match pinned source",
            );
        }
        crate::validate_digest_string(&self.source_schema_digest)?;
        if !(1..=4096).contains(&self.source_fields.len()) {
            return crate::invalid(
                "conversionWork.sources.sourceFields",
                "requires 1..4096 fields",
            );
        }
        for field in &self.source_fields {
            bounded(field, 0, 16_384, "conversionWork.sources.sourceFields")?;
        }
        if self.logical_row_start > MAX_SAFE_JSON_INTEGER
            || self.estimated_bytes > MAX_SAFE_JSON_INTEGER
            || self
                .source_row_count
                .is_some_and(|rows| rows > MAX_SAFE_JSON_INTEGER)
            || self
                .expected_rows
                .is_some_and(|rows| rows > MAX_SAFE_JSON_INTEGER)
            || self
                .expected_rows
                .and_then(|rows| rows.checked_add(self.logical_row_start))
                .is_some_and(|end| end > MAX_SAFE_JSON_INTEGER)
        {
            return crate::invalid(
                "conversionWork.sources",
                "logical row coordinates exceed safe JSON range",
            );
        }
        match (self.row_group_start, self.row_group_end) {
            (None, None) if self.row_group_count.is_none() && self.source_row_count.is_none() => {}
            (Some(start), Some(end))
                if start <= end
                    && self
                        .row_group_count
                        .is_some_and(|count| end <= count && count <= 1_000_000)
                    && self.expected_rows.is_some()
                    && self.source_row_count.is_some() => {}
            _ => {
                return crate::invalid(
                    "conversionWork.sources",
                    "Parquet slices require ordered paired row-group bounds and expectedRows",
                );
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversionWork {
    pub contract_version: String,
    pub execution_digest: String,
    pub recipe_digest: String,
    pub ordinal: usize,
    pub sources: Vec<ConversionSourceSlice>,
}

impl Validate for ConversionWork {
    fn validate(&self) -> Result<(), ContractError> {
        version(&self.contract_version, CONVERSION_WORK_FORMAT_VERSION)?;
        crate::validate_digest_string(&self.execution_digest)?;
        crate::validate_digest_string(&self.recipe_digest)?;
        if self.ordinal >= 4096 || !(1..=32).contains(&self.sources.len()) {
            return crate::invalid(
                "conversionWork",
                "ordinal/source count exceeds worker bounds",
            );
        }
        self.sources.iter().try_for_each(Validate::validate)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversionFieldSummary {
    pub name: String,
    pub physical_type: String,
    pub nullable: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversionReceipt {
    pub contract_version: String,
    pub execution_digest: String,
    pub work: ArtifactReference,
    pub sources: Vec<ConversionSourceSlice>,
    pub objects: Vec<ArtifactReference>,
    pub object_row_counts: Vec<u64>,
    pub row_count: u64,
    pub schema: Vec<ConversionFieldSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub internal_columns: Vec<ConversionFieldSummary>,
    pub report: ArtifactReference,
}

impl Validate for ConversionReceipt {
    fn validate(&self) -> Result<(), ContractError> {
        version(&self.contract_version, CONVERSION_RECEIPT_FORMAT_VERSION)?;
        crate::validate_digest_string(&self.execution_digest)?;
        self.work.validate()?;
        self.report.validate()?;
        if self.work.media_type != CONVERSION_WORK_MEDIA_TYPE
            || self.report.media_type != CONVERSION_REPORT_MEDIA_TYPE
        {
            return crate::invalid(
                "conversionReceipt",
                "work/report media types do not match conversion contracts",
            );
        }
        if !(1..=32).contains(&self.sources.len())
            || self.objects.len() > 100_000
            || self.objects.len() != self.object_row_counts.len()
            || self.objects.is_empty() != (self.row_count == 0)
            || self.row_count > MAX_SAFE_JSON_INTEGER
            || self
                .object_row_counts
                .iter()
                .try_fold(0u64, |sum, count| sum.checked_add(*count))
                != Some(self.row_count)
        {
            return crate::invalid(
                "conversionReceipt",
                "object row counts do not conserve rows or exceed bounds",
            );
        }
        self.sources.iter().try_for_each(Validate::validate)?;
        let mut objects = HashSet::new();
        for object in &self.objects {
            object.validate()?;
            if object.media_type != "application/vnd.apache.parquet" || !objects.insert(&object.uri)
            {
                return crate::invalid(
                    "conversionReceipt.objects",
                    "requires unique canonical Parquet objects",
                );
            }
        }
        if !(1..=1024).contains(&self.schema.len()) {
            return crate::invalid("conversionReceipt.schema", "invalid column count");
        }
        let mut names = HashSet::new();
        for field in &self.schema {
            bounded(&field.name, 1, 255, "conversionReceipt.schema.name")?;
            if !names.insert(&field.name)
                || !matches!(
                    field.physical_type.as_str(),
                    "Boolean"
                        | "Int64"
                        | "Float64"
                        | "Utf8"
                        | "TimestampNanosecondUtc"
                        | "ListBoolean"
                        | "ListInt64"
                        | "ListUtf8"
                )
            {
                return crate::invalid(
                    "conversionReceipt.schema",
                    "requires unique canonical columns",
                );
            }
        }
        if !self.internal_columns.is_empty()
            && (self.internal_columns.len() != 2
                || self.internal_columns[0].name != "$prokrust_source_ordinal"
                || self.internal_columns[1].name != "$prokrust_logical_row"
                || self.internal_columns.iter().any(|field| {
                    field.physical_type != "Int64" || field.nullable || names.contains(&field.name)
                }))
        {
            return crate::invalid(
                "conversionReceipt.internalColumns",
                "invalid frozen lineage column profile",
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversionOmittedColumns {
    pub object_key: String,
    pub columns: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversionDiagnostic {
    pub object_key: String,
    pub logical_record: Option<u64>,
    pub column: Option<String>,
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversionReport {
    pub contract_version: String,
    pub work: ArtifactReference,
    pub row_count: u64,
    pub null_counts: BTreeMap<String, u64>,
    pub omitted_columns: Vec<ConversionOmittedColumns>,
    pub normalizer_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_row_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approximated_values: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ConversionDiagnostic>,
}

impl Validate for ConversionReport {
    fn validate(&self) -> Result<(), ContractError> {
        version(&self.contract_version, CONVERSION_REPORT_FORMAT_VERSION)?;
        self.work.validate()?;
        if self.work.media_type != CONVERSION_WORK_MEDIA_TYPE
            || self.row_count > MAX_SAFE_JSON_INTEGER
            || self.null_counts.len() > 1024
            || self
                .null_counts
                .values()
                .any(|count| *count > self.row_count)
            || self.omitted_columns.len() > 32
            || self.diagnostics.len() > 12
            || self
                .approximated_values
                .is_some_and(|count| count > MAX_SAFE_JSON_INTEGER)
        {
            return crate::invalid(
                "conversionReport",
                "invalid counts, work identity, or diagnostics bound",
            );
        }
        bounded(
            &self.normalizer_version,
            1,
            128,
            "conversionReport.normalizerVersion",
        )?;
        if self
            .max_row_bytes
            .is_some_and(|count| count > MAX_SAFE_JSON_INTEGER)
        {
            return crate::invalid("conversionReport.maxRowBytes", "exceeds safe JSON range");
        }
        for name in self.null_counts.keys() {
            bounded(name, 1, 255, "conversionReport.nullCounts")?;
        }
        for omitted in &self.omitted_columns {
            bounded(
                &omitted.object_key,
                1,
                1024,
                "conversionReport.omittedColumns.objectKey",
            )?;
            if omitted.columns.len() > 4096 {
                return crate::invalid(
                    "conversionReport.omittedColumns",
                    "too many omitted columns",
                );
            }
            for name in &omitted.columns {
                bounded(name, 0, 16_384, "conversionReport.omittedColumns.columns")?;
            }
        }
        for diagnostic in &self.diagnostics {
            bounded(
                &diagnostic.object_key,
                1,
                1024,
                "conversionReport.diagnostics.objectKey",
            )?;
            bounded(
                &diagnostic.code,
                1,
                128,
                "conversionReport.diagnostics.code",
            )?;
            bounded(
                &diagnostic.message,
                1,
                2048,
                "conversionReport.diagnostics.message",
            )?;
            if let Some(column) = &diagnostic.column {
                bounded(column, 1, 255, "conversionReport.diagnostics.column")?;
            }
            if diagnostic
                .logical_record
                .is_some_and(|row| row > MAX_SAFE_JSON_INTEGER)
            {
                return crate::invalid(
                    "conversionReport.diagnostics.logicalRecord",
                    "exceeds safe JSON range",
                );
            }
        }
        Ok(())
    }
}

fn version(actual: &str, expected: &str) -> Result<(), ContractError> {
    if actual != expected {
        return crate::invalid(
            "conversion.contractVersion",
            "unsupported conversion contract",
        );
    }
    Ok(())
}

/// One bounded summary for a completely gathered normalization execution.
/// Full unit receipts/reports remain immutable referenced artifacts; display samples do
/// not claim to enumerate all omitted source columns.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NormalizationReport {
    pub contract_version: String,
    pub execution_digest: String,
    pub normalizer_version: String,
    pub timezone_database_version: String,
    pub plan: ArtifactReference,
    pub row_count: u64,
    pub work_units: u32,
    pub completed_work_units: u32,
    pub null_counts: BTreeMap<String, u64>,
    pub approximated_values: u64,
    pub max_row_bytes: u64,
    pub omitted_column_count: u64,
    pub omitted_columns: Vec<ConversionOmittedColumns>,
    pub omitted_columns_truncated: bool,
    pub unit_reports: Vec<ArtifactReference>,
    /// Complete receipt closure for new gathers. Omitted by early native v1
    /// writers, whose receipts remain direct final-manifest inputs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unit_receipts: Vec<ArtifactReference>,
}

impl Validate for NormalizationReport {
    fn validate(&self) -> Result<(), ContractError> {
        version(&self.contract_version, NORMALIZATION_REPORT_FORMAT_VERSION)?;
        crate::validate_digest_string(&self.execution_digest)?;
        self.plan.validate()?;
        if self.plan.media_type != CONVERSION_PLAN_MEDIA_TYPE
            || self.work_units > 4096
            || self.work_units == 0
                && (self.row_count != 0 || self.max_row_bytes != 0 || self.approximated_values != 0)
            || self.completed_work_units != self.work_units
            || self.unit_reports.len() != self.work_units as usize
            || self.unit_receipts.len() > 4096
            || !self.unit_receipts.is_empty()
                && self.unit_receipts.len() != self.work_units as usize
            || self.null_counts.len() > 1024
            || self
                .null_counts
                .values()
                .any(|count| *count > self.row_count)
            || [
                self.row_count,
                self.approximated_values,
                self.max_row_bytes,
                self.omitted_column_count,
            ]
            .into_iter()
            .any(|count| count > MAX_SAFE_JSON_INTEGER)
            || self.omitted_columns.len() > 12
        {
            return crate::invalid(
                "normalizationReport",
                "invalid completed coverage, counters, plan, or sample bounds",
            );
        }
        bounded(
            &self.normalizer_version,
            1,
            128,
            "normalizationReport.normalizerVersion",
        )?;
        bounded(
            &self.timezone_database_version,
            1,
            128,
            "normalizationReport.timezoneDatabaseVersion",
        )?;
        for name in self.null_counts.keys() {
            bounded(name, 1, 255, "normalizationReport.nullCounts")?;
        }
        for omitted in &self.omitted_columns {
            bounded(
                &omitted.object_key,
                1,
                1024,
                "normalizationReport.omittedColumns.objectKey",
            )?;
            if omitted.columns.len() > 12 {
                return crate::invalid(
                    "normalizationReport.omittedColumns",
                    "too many display columns",
                );
            }
            for name in &omitted.columns {
                bounded(name, 0, 255, "normalizationReport.omittedColumns.columns")?;
            }
        }
        let mut reports = HashSet::new();
        for report in &self.unit_reports {
            report.validate()?;
            if report.media_type != CONVERSION_REPORT_MEDIA_TYPE || !reports.insert(&report.uri) {
                return crate::invalid(
                    "normalizationReport.unitReports",
                    "must reference unique conversion unit reports",
                );
            }
        }
        let mut receipts = HashSet::new();
        for receipt in &self.unit_receipts {
            receipt.validate()?;
            if receipt.media_type != CONVERSION_RECEIPT_MEDIA_TYPE || !receipts.insert(&receipt.uri)
            {
                return crate::invalid(
                    "normalizationReport.unitReceipts",
                    "must reference unique conversion unit receipts",
                );
            }
        }
        Ok(())
    }
}

fn bounded(value: &str, min: usize, max: usize, field: &'static str) -> Result<(), ContractError> {
    if value.len() < min || value.len() > max {
        return crate::invalid(field, "string exceeds contract bounds");
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversionFailureIndex {
    pub contract_version: String,
    pub owner_uid: String,
    pub execution_digest: String,
    pub workflow_uid: String,
    pub reports: Vec<ArtifactReference>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NormalizationValidationReport {
    pub contract_version: String,
    pub execution_digest: String,
    pub normalization_report: ArtifactReference,
    pub diagnostics: Vec<ConversionDiagnostic>,
    pub validated_row_count: u64,
}

impl Validate for NormalizationValidationReport {
    fn validate(&self) -> Result<(), ContractError> {
        version(
            &self.contract_version,
            NORMALIZATION_VALIDATION_REPORT_FORMAT_VERSION,
        )?;
        crate::validate_digest_string(&self.execution_digest)?;
        self.normalization_report.validate()?;
        if self.normalization_report.media_type != CONVERSION_REPORT_MEDIA_TYPE
            || self.diagnostics.len() > 2
            || self.validated_row_count > MAX_SAFE_JSON_INTEGER
        {
            return crate::invalid(
                "validationReport",
                "invalid report identity, row count or diagnostic bounds",
            );
        }
        for diagnostic in &self.diagnostics {
            bounded(
                &diagnostic.object_key,
                1,
                1024,
                "validationReport.diagnostics.objectKey",
            )?;
            bounded(
                &diagnostic.code,
                1,
                128,
                "validationReport.diagnostics.code",
            )?;
            bounded(
                &diagnostic.message,
                1,
                2048,
                "validationReport.diagnostics.message",
            )?;
            if let Some(column) = &diagnostic.column {
                bounded(column, 1, 255, "validationReport.diagnostics.column")?;
            }
            if diagnostic
                .logical_record
                .is_some_and(|record| record > MAX_SAFE_JSON_INTEGER)
            {
                return crate::invalid(
                    "validationReport.diagnostics.logicalRecord",
                    "exceeds safe JSON range",
                );
            }
        }
        Ok(())
    }
}

impl Validate for ConversionFailureIndex {
    fn validate(&self) -> Result<(), ContractError> {
        version(
            &self.contract_version,
            CONVERSION_FAILURE_INDEX_FORMAT_VERSION,
        )?;
        bounded(&self.owner_uid, 1, 128, "conversionFailureIndex.ownerUid")?;
        bounded(
            &self.workflow_uid,
            1,
            128,
            "conversionFailureIndex.workflowUid",
        )?;
        crate::validate_digest_string(&self.execution_digest)?;
        if !(1..=16).contains(&self.reports.len()) {
            return crate::invalid("conversionFailureIndex.reports", "requires 1..16 reports");
        }
        let mut reports = HashSet::new();
        for report in &self.reports {
            report.validate()?;
            if report.media_type != CONVERSION_REPORT_MEDIA_TYPE || !reports.insert(&report.uri) {
                return crate::invalid(
                    "conversionFailureIndex.reports",
                    "requires unique conversion-report references",
                );
            }
        }
        if serde_json::to_vec(self)
            .map_err(|error| ContractError::Json(error.to_string()))?
            .len()
            > 65536
        {
            return crate::invalid("conversionFailureIndex", "exceeds 64 KiB");
        }
        Ok(())
    }
}
