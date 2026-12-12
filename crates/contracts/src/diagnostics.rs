//! Versioned, bounded training-observation artifacts. These records never own
//! training outcome, checkpoint selection, or resource authorization.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::{
    ArtifactReference, ContractError, MAX_SAFE_JSON_INTEGER, Outcome, Validate, invalid,
    validate_bounded_string, validate_constant, validate_dns_label, validate_sha256_digest,
    validate_utc_timestamp,
};

pub const TRAINING_DIAGNOSTICS_API_VERSION: &str = "diagnostics.prokrust.ai/v1";
pub const TRAINING_DIAGNOSTICS_DEFINITION_MEDIA_TYPE: &str =
    "application/vnd.prokrust.training-diagnostics-definition.v1+json";
pub const TRAINING_DIAGNOSTICS_CHUNK_MEDIA_TYPE: &str =
    "application/vnd.prokrust.training-diagnostics-chunk.v1+json";
pub const TRAINING_DIAGNOSTICS_INDEX_PAGE_MEDIA_TYPE: &str =
    "application/vnd.prokrust.training-diagnostics-index-page.v1+json";
pub const TRAINING_DIAGNOSTICS_INDEX_MEDIA_TYPE: &str =
    "application/vnd.prokrust.training-diagnostics-index.v1+json";
pub const TRAINING_DIAGNOSTICS_HEAD_MEDIA_TYPE: &str =
    "application/vnd.prokrust.training-diagnostics-head.v1+json";
pub const TRAINING_DIAGNOSTICS_MANIFEST_MEDIA_TYPE: &str =
    "application/vnd.prokrust.training-diagnostics-manifest.v1+json";
pub const MAX_TRAINING_DIAGNOSTIC_METRICS: usize = 64;
pub const MAX_TRAINING_DIAGNOSTIC_RECORDS: usize = 4096;
pub const MAX_TRAINING_DIAGNOSTIC_CHUNKS_PER_PAGE: usize = 128;
pub const MAX_TRAINING_DIAGNOSTIC_INDEX_PAGES: usize = 1024;
pub const MAX_TRAINING_DIAGNOSTIC_DEFINITION_BYTES: u64 = 128 * 1024;
pub const MAX_TRAINING_DIAGNOSTIC_CHUNK_BYTES: u64 = 1024 * 1024;
pub const MAX_TRAINING_DIAGNOSTIC_INDEX_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_TRAINING_DIAGNOSTIC_HEAD_BYTES: u64 = 16 * 1024;
pub const MAX_TRAINING_DIAGNOSTIC_MANIFEST_BYTES: u64 = 128 * 1024;
pub const MAX_TRAINING_DIAGNOSTIC_LOCATOR_BYTES: u64 = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticsIdentity {
    pub namespace: String,
    pub run_uid: String,
    pub workflow_uid: String,
    /// The actual fitting Pod UID, never its reusable name.
    pub attempt_uid: String,
    pub input_digest: String,
}

impl Validate for TrainingDiagnosticsIdentity {
    fn validate(&self) -> Result<(), ContractError> {
        validate_dns_label(&self.namespace, "diagnostics.namespace")?;
        for (value, field) in [
            (&self.run_uid, "diagnostics.runUid"),
            (&self.workflow_uid, "diagnostics.workflowUid"),
            (&self.attempt_uid, "diagnostics.attemptUid"),
        ] {
            identifier(value, field)?;
        }
        validate_sha256_digest(&self.input_digest, "diagnostics.inputDigest")
    }
}

/// Create-once discovery record for a fitting retry whose Pod was garbage-collected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticsLocator {
    pub api_version: String,
    pub kind: String,
    pub identity: TrainingDiagnosticsIdentity,
    pub retry_ordinal: u32,
}

impl Validate for TrainingDiagnosticsLocator {
    fn validate(&self) -> Result<(), ContractError> {
        header(&self.api_version, &self.kind, "TrainingDiagnosticsLocator")?;
        self.identity.validate()?;
        if self.retry_ordinal > 2 {
            return invalid(
                "locator.retryOrdinal",
                "must be within the three fitting attempts",
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrainingMetricDirection {
    Minimize,
    Maximize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrainingMetricSplit {
    Train,
    Validation,
    Test,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrainingMetricPhase {
    Online,
    Evaluation,
    FinalEvaluation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrainingDiagnosticsEvaluationMode {
    Full,
    ValidationOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingMetricDescriptor {
    pub key: String,
    pub display_name: String,
    pub unit: String,
    pub split: TrainingMetricSplit,
    pub phase: TrainingMetricPhase,
    pub direction: Option<TrainingMetricDirection>,
    /// Exact mathematical reduction, e.g. mean over roots, not mean of means.
    pub reduction: String,
    pub count_unit: String,
    /// Bounded non-sensitive semantics (K, horizon, threshold, transform/version).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, String>,
}

impl Validate for TrainingMetricDescriptor {
    fn validate(&self) -> Result<(), ContractError> {
        metric_key(&self.key)?;
        validate_bounded_string(&self.display_name, 1, 160, "metric.displayName")?;
        validate_bounded_string(&self.unit, 1, 64, "metric.unit")?;
        validate_bounded_string(&self.reduction, 1, 256, "metric.reduction")?;
        validate_bounded_string(&self.count_unit, 1, 64, "metric.countUnit")?;
        metadata(&self.parameters, 16, "metric.parameters")?;
        if self.split == TrainingMetricSplit::Test
            && self.phase != TrainingMetricPhase::FinalEvaluation
        {
            return invalid(
                "metric.phase",
                "test metrics may only describe final evaluation",
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticsDefinition {
    pub api_version: String,
    pub kind: String,
    pub identity: TrainingDiagnosticsIdentity,
    pub created_at: String,
    pub backend: String,
    pub device_count: u32,
    /// String preserves seeds outside JavaScript's safe integer range.
    pub seed: String,
    pub evaluation_mode: TrainingDiagnosticsEvaluationMode,
    pub selection_metric: String,
    pub sampling_interval_ms: u64,
    pub metrics: Vec<TrainingMetricDescriptor>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub provenance: BTreeMap<String, String>,
}

impl Validate for TrainingDiagnosticsDefinition {
    fn validate(&self) -> Result<(), ContractError> {
        header(
            &self.api_version,
            &self.kind,
            "TrainingDiagnosticsDefinition",
        )?;
        self.identity.validate()?;
        validate_utc_timestamp(&self.created_at, "diagnostics.createdAt")?;
        validate_bounded_string(&self.backend, 1, 64, "diagnostics.backend")?;
        if self.device_count > 256 {
            return invalid("diagnostics.deviceCount", "must be at most 256");
        }
        if self.seed.parse::<u64>().is_err()
            || self
                .seed
                .parse::<u64>()
                .is_ok_and(|value| value.to_string() != self.seed)
        {
            return invalid("diagnostics.seed", "must be a decimal uint64 string");
        }
        if !(100..=3_600_000).contains(&self.sampling_interval_ms) {
            return invalid(
                "diagnostics.samplingIntervalMs",
                "must be between 100 and 3600000",
            );
        }
        if self.metrics.is_empty() || self.metrics.len() > MAX_TRAINING_DIAGNOSTIC_METRICS {
            return invalid(
                "diagnostics.metrics",
                "must contain 1 to 64 metric definitions",
            );
        }
        let mut keys = HashSet::new();
        for descriptor in &self.metrics {
            descriptor.validate()?;
            if !keys.insert(&descriptor.key) {
                return Err(ContractError::Duplicate {
                    field: "diagnostics.metrics.key",
                });
            }
            if self.evaluation_mode == TrainingDiagnosticsEvaluationMode::ValidationOnly
                && descriptor.split == TrainingMetricSplit::Test
            {
                return invalid(
                    "diagnostics.metrics",
                    "ValidationOnly diagnostics cannot declare test metrics",
                );
            }
        }
        let Some(selection) = self
            .metrics
            .iter()
            .find(|metric| metric.key == self.selection_metric)
        else {
            return invalid(
                "diagnostics.selectionMetric",
                "must identify a declared metric",
            );
        };
        if selection.split != TrainingMetricSplit::Validation
            || selection.phase != TrainingMetricPhase::Evaluation
            || selection.direction.is_none()
        {
            return invalid(
                "diagnostics.selectionMetric",
                "must be a directional validation evaluation metric",
            );
        }
        metadata(&self.provenance, 32, "diagnostics.provenance")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticPosition {
    pub elapsed_ms: u64,
    /// Human-facing, one-based epoch; absent before fitting.
    pub epoch: Option<u64>,
    /// Completed optimizer updates in this attempt; zero is valid.
    pub optimizer_step: Option<u64>,
}

impl Validate for TrainingDiagnosticPosition {
    fn validate(&self) -> Result<(), ContractError> {
        safe(self.elapsed_ms, "diagnostics.elapsedMs")?;
        if let Some(epoch) = self.epoch {
            positive(epoch, "diagnostics.epoch")?;
        }
        if let Some(step) = self.optimizer_step {
            safe(step, "diagnostics.optimizerStep")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrainingDiagnosticStage {
    Preparing,
    Training,
    Validating,
    FinalEvaluation,
    Packaging,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticMetricValue {
    pub metric_key: String,
    pub value: f64,
    pub count: Option<u64>,
    pub weight_sum: Option<f64>,
}

impl Validate for TrainingDiagnosticMetricValue {
    fn validate(&self) -> Result<(), ContractError> {
        metric_key(&self.metric_key)?;
        finite(self.value, "metric.value")?;
        if let Some(count) = self.count {
            positive(count, "metric.count")?;
        }
        if let Some(weight) = self.weight_sum {
            finite(weight, "metric.weightSum")?;
            if weight <= 0.0 {
                return invalid("metric.weightSum", "must be positive");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingCheckpointSelection {
    pub checkpoint_id: String,
    pub epoch: u64,
    pub metric_key: String,
    pub value: f64,
    /// Actual observation coordinate; never inferred from the current progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<TrainingDiagnosticPosition>,
}

impl Validate for TrainingCheckpointSelection {
    fn validate(&self) -> Result<(), ContractError> {
        identifier(&self.checkpoint_id, "selection.checkpointId")?;
        positive(self.epoch, "selection.epoch")?;
        metric_key(&self.metric_key)?;
        finite(self.value, "selection.value")?;
        if let Some(position) = &self.position {
            position.validate()?;
            if position.epoch.is_some_and(|epoch| epoch != self.epoch) {
                return invalid("selection.position", "epoch must match selected epoch");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum TrainingDiagnosticEvent {
    Stage {
        stage: TrainingDiagnosticStage,
    },
    Metric {
        metric: TrainingDiagnosticMetricValue,
        window_start: Option<TrainingDiagnosticPosition>,
    },
    Evaluation {
        evaluation_id: String,
        checkpoint_id: String,
        metrics: Vec<TrainingDiagnosticMetricValue>,
    },
    CheckpointSelected {
        selection: TrainingCheckpointSelection,
    },
    Gap {
        dropped_records: u64,
        reason: String,
    },
    Terminal {
        outcome: Outcome,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticRecord {
    /// One-based, monotonically increasing within the exact attempt.
    pub sequence: u64,
    pub recorded_at: String,
    pub position: TrainingDiagnosticPosition,
    pub event: TrainingDiagnosticEvent,
}

impl Validate for TrainingDiagnosticRecord {
    fn validate(&self) -> Result<(), ContractError> {
        positive(self.sequence, "diagnostics.sequence")?;
        validate_utc_timestamp(&self.recorded_at, "diagnostics.recordedAt")?;
        self.position.validate()?;
        match &self.event {
            TrainingDiagnosticEvent::Stage { .. } => Ok(()),
            TrainingDiagnosticEvent::Metric {
                metric,
                window_start,
            } => {
                metric.validate()?;
                if let Some(start) = window_start {
                    start.validate()?;
                    if start.elapsed_ms > self.position.elapsed_ms
                        || matches!((start.optimizer_step, self.position.optimizer_step), (Some(a), Some(b)) if a > b)
                    {
                        return invalid("metric.windowStart", "must not follow its observation");
                    }
                }
                Ok(())
            }
            TrainingDiagnosticEvent::Evaluation {
                evaluation_id,
                checkpoint_id,
                metrics,
            } => {
                identifier(evaluation_id, "evaluation.evaluationId")?;
                identifier(checkpoint_id, "evaluation.checkpointId")?;
                if metrics.is_empty() || metrics.len() > MAX_TRAINING_DIAGNOSTIC_METRICS {
                    return invalid("evaluation.metrics", "must contain 1 to 64 metrics");
                }
                let mut keys = HashSet::new();
                for metric in metrics {
                    metric.validate()?;
                    if !keys.insert(&metric.metric_key) {
                        return Err(ContractError::Duplicate {
                            field: "evaluation.metrics.metricKey",
                        });
                    }
                }
                Ok(())
            }
            TrainingDiagnosticEvent::CheckpointSelected { selection } => {
                selection.validate()?;
                if self.position.epoch != Some(selection.epoch) {
                    return invalid("selection.epoch", "must equal observation epoch");
                }
                Ok(())
            }
            TrainingDiagnosticEvent::Gap {
                dropped_records,
                reason,
            } => {
                positive(*dropped_records, "gap.droppedRecords")?;
                validate_bounded_string(reason, 1, 512, "gap.reason")
            }
            TrainingDiagnosticEvent::Terminal { reason, .. } => {
                validate_bounded_string(reason, 1, 512, "terminal.reason")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticsChunk {
    pub api_version: String,
    pub kind: String,
    pub identity: TrainingDiagnosticsIdentity,
    pub records: Vec<TrainingDiagnosticRecord>,
}

impl Validate for TrainingDiagnosticsChunk {
    fn validate(&self) -> Result<(), ContractError> {
        header(&self.api_version, &self.kind, "TrainingDiagnosticsChunk")?;
        self.identity.validate()?;
        if self.records.is_empty() || self.records.len() > MAX_TRAINING_DIAGNOSTIC_RECORDS {
            return invalid("chunk.records", "must contain 1 to 4096 records");
        }
        let mut previous = None;
        let mut previous_epoch = None;
        let mut previous_step = None;
        for record in &self.records {
            record.validate()?;
            if let Some((sequence, elapsed)) = previous
                && (record.sequence <= sequence || record.position.elapsed_ms < elapsed)
            {
                return invalid(
                    "chunk.records",
                    "sequence must increase and elapsed time must not decrease",
                );
            }
            if matches!((previous_epoch, record.position.epoch), (Some(a), Some(b)) if a > b)
                || matches!((previous_step, record.position.optimizer_step), (Some(a), Some(b)) if a > b)
            {
                return invalid(
                    "chunk.records",
                    "epoch and optimizer step must not decrease within an attempt",
                );
            }
            previous_epoch = record.position.epoch.or(previous_epoch);
            previous_step = record.position.optimizer_step.or(previous_step);
            previous = Some((record.sequence, record.position.elapsed_ms));
        }
        Ok(())
    }
}

/// Exact sampled point retained in an index summary; never an interpolated value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingMetricPoint {
    pub sequence: u64,
    pub position: TrainingDiagnosticPosition,
    pub value: f64,
    pub count: Option<u64>,
    pub weight_sum: Option<f64>,
}

impl Validate for TrainingMetricPoint {
    fn validate(&self) -> Result<(), ContractError> {
        positive(self.sequence, "point.sequence")?;
        self.position.validate()?;
        finite(self.value, "point.value")?;
        if let Some(count) = self.count {
            positive(count, "point.count")?;
        }
        if let Some(weight) = self.weight_sum {
            finite(weight, "point.weightSum")?;
            if weight <= 0.0 {
                return invalid("point.weightSum", "must be positive");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingMetricSummary {
    pub metric_key: String,
    pub point_count: u64,
    pub first: TrainingMetricPoint,
    pub minimum: TrainingMetricPoint,
    pub maximum: TrainingMetricPoint,
    pub last: TrainingMetricPoint,
    /// Readers must not connect summary points across missing observations.
    pub has_gaps: bool,
}

impl Validate for TrainingMetricSummary {
    fn validate(&self) -> Result<(), ContractError> {
        metric_key(&self.metric_key)?;
        positive(self.point_count, "summary.pointCount")?;
        for point in [&self.first, &self.minimum, &self.maximum, &self.last] {
            point.validate()?;
            if point.sequence < self.first.sequence
                || point.sequence > self.last.sequence
                || point.position.elapsed_ms < self.first.position.elapsed_ms
                || point.position.elapsed_ms > self.last.position.elapsed_ms
                || point.value < self.minimum.value
                || point.value > self.maximum.value
            {
                return invalid(
                    "summary.points",
                    "must lie within first/last and minimum/maximum bounds",
                );
            }
        }
        if self.point_count > self.last.sequence - self.first.sequence + 1 {
            return invalid("summary.pointCount", "exceeds sequence span");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticsRangeReference {
    pub artifact: ArtifactReference,
    pub first_sequence: u64,
    pub last_sequence: u64,
    pub first_elapsed_ms: u64,
    pub last_elapsed_ms: u64,
    pub summaries: Vec<TrainingMetricSummary>,
    pub has_gaps: bool,
}

impl Validate for TrainingDiagnosticsRangeReference {
    fn validate(&self) -> Result<(), ContractError> {
        self.artifact.validate()?;
        positive(self.first_sequence, "range.firstSequence")?;
        positive(self.last_sequence, "range.lastSequence")?;
        safe(self.first_elapsed_ms, "range.firstElapsedMs")?;
        safe(self.last_elapsed_ms, "range.lastElapsedMs")?;
        if self.first_sequence > self.last_sequence || self.first_elapsed_ms > self.last_elapsed_ms
        {
            return invalid("range", "bounds must be ordered");
        }
        if self.summaries.len() > MAX_TRAINING_DIAGNOSTIC_METRICS {
            return invalid("range.summaries", "must contain at most 64 metrics");
        }
        let mut keys = HashSet::new();
        for summary in &self.summaries {
            summary.validate()?;
            if !keys.insert(&summary.metric_key) {
                return Err(ContractError::Duplicate {
                    field: "range.summaries.metricKey",
                });
            }
            if summary.first.sequence < self.first_sequence
                || summary.last.sequence > self.last_sequence
                || summary.first.position.elapsed_ms < self.first_elapsed_ms
                || summary.last.position.elapsed_ms > self.last_elapsed_ms
            {
                return invalid("range.summaries", "summary falls outside artifact range");
            }
            if summary.has_gaps && !self.has_gaps {
                return invalid("range.hasGaps", "must preserve summary gaps");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticsIndexPage {
    pub api_version: String,
    pub kind: String,
    pub identity: TrainingDiagnosticsIdentity,
    pub chunks: Vec<TrainingDiagnosticsRangeReference>,
}

impl Validate for TrainingDiagnosticsIndexPage {
    fn validate(&self) -> Result<(), ContractError> {
        header(
            &self.api_version,
            &self.kind,
            "TrainingDiagnosticsIndexPage",
        )?;
        self.identity.validate()?;
        if self.chunks.is_empty() || self.chunks.len() > MAX_TRAINING_DIAGNOSTIC_CHUNKS_PER_PAGE {
            return invalid("indexPage.chunks", "must contain 1 to 128 chunks");
        }
        ranges(
            &self.chunks,
            TRAINING_DIAGNOSTICS_CHUNK_MEDIA_TYPE,
            MAX_TRAINING_DIAGNOSTIC_CHUNK_BYTES,
        )?;
        Ok(())
    }
}

/// Bounded root of immutable sealed pages plus the currently growing tail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticsIndex {
    pub api_version: String,
    pub kind: String,
    pub identity: TrainingDiagnosticsIdentity,
    pub pages: Vec<TrainingDiagnosticsRangeReference>,
    pub tail: Vec<TrainingDiagnosticsRangeReference>,
}

impl Validate for TrainingDiagnosticsIndex {
    fn validate(&self) -> Result<(), ContractError> {
        header(&self.api_version, &self.kind, "TrainingDiagnosticsIndex")?;
        self.identity.validate()?;
        if self.pages.len() > MAX_TRAINING_DIAGNOSTIC_INDEX_PAGES
            || self.tail.len() > MAX_TRAINING_DIAGNOSTIC_CHUNKS_PER_PAGE
        {
            return invalid("index", "page or tail limit exceeded");
        }
        ranges(
            &self.pages,
            TRAINING_DIAGNOSTICS_INDEX_PAGE_MEDIA_TYPE,
            MAX_TRAINING_DIAGNOSTIC_INDEX_BYTES,
        )?;
        ranges(
            &self.tail,
            TRAINING_DIAGNOSTICS_CHUNK_MEDIA_TYPE,
            MAX_TRAINING_DIAGNOSTIC_CHUNK_BYTES,
        )?;
        if let (Some(page), Some(tail)) = (self.pages.last(), self.tail.first())
            && (page.last_sequence >= tail.first_sequence
                || page.last_elapsed_ms > tail.first_elapsed_ms)
        {
            return invalid("index.tail", "must follow sealed pages without overlap");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrainingDiagnosticsCompleteness {
    Recording,
    Complete,
    Partial,
    Unavailable,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticsProgress {
    pub stage: TrainingDiagnosticStage,
    pub position: TrainingDiagnosticPosition,
    pub epoch_limit: Option<u64>,
    /// Fully completed epochs, including zero before the first validation finishes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_epochs: Option<u64>,
    pub selected_checkpoint: Option<TrainingCheckpointSelection>,
}

impl Validate for TrainingDiagnosticsProgress {
    fn validate(&self) -> Result<(), ContractError> {
        self.position.validate()?;
        if let Some(completed) = self.completed_epochs {
            safe(completed, "progress.completedEpochs")?;
            if self.position.epoch.is_some_and(|epoch| completed > epoch)
                || self.epoch_limit.is_some_and(|limit| completed > limit)
            {
                return invalid(
                    "progress.completedEpochs",
                    "cannot exceed current epoch or limit",
                );
            }
        }
        if let Some(limit) = self.epoch_limit {
            positive(limit, "progress.epochLimit")?;
            if self.position.epoch.is_some_and(|epoch| epoch > limit) {
                return invalid("progress.epochLimit", "must not precede current epoch");
            }
        }
        if let Some(selection) = &self.selected_checkpoint {
            selection.validate()?;
            if self
                .position
                .epoch
                .is_some_and(|epoch| selection.epoch > epoch)
            {
                return invalid("progress.selectedCheckpoint", "cannot be in a future epoch");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticsHead {
    pub api_version: String,
    pub kind: String,
    pub identity: TrainingDiagnosticsIdentity,
    pub revision: u64,
    pub updated_at: String,
    pub definition: ArtifactReference,
    pub index: Option<ArtifactReference>,
    pub last_sequence: u64,
    pub progress: TrainingDiagnosticsProgress,
    pub completeness: TrainingDiagnosticsCompleteness,
    pub dropped_records: u64,
    pub terminal_manifest: Option<ArtifactReference>,
}

impl Validate for TrainingDiagnosticsHead {
    fn validate(&self) -> Result<(), ContractError> {
        header(&self.api_version, &self.kind, "TrainingDiagnosticsHead")?;
        self.identity.validate()?;
        positive(self.revision, "head.revision")?;
        validate_utc_timestamp(&self.updated_at, "head.updatedAt")?;
        reference(
            &self.definition,
            TRAINING_DIAGNOSTICS_DEFINITION_MEDIA_TYPE,
            MAX_TRAINING_DIAGNOSTIC_DEFINITION_BYTES,
        )?;
        if let Some(index) = &self.index {
            reference(
                index,
                TRAINING_DIAGNOSTICS_INDEX_MEDIA_TYPE,
                MAX_TRAINING_DIAGNOSTIC_INDEX_BYTES,
            )?;
        }
        safe(self.last_sequence, "head.lastSequence")?;
        safe(self.dropped_records, "head.droppedRecords")?;
        self.progress.validate()?;
        if self.last_sequence > 0 && self.index.is_none() {
            return invalid("head.index", "committed records require an index");
        }
        if self.completeness == TrainingDiagnosticsCompleteness::Complete
            && (self.dropped_records != 0 || self.terminal_manifest.is_none())
        {
            return invalid(
                "head.completeness",
                "complete requires a terminal manifest and no dropped records",
            );
        }
        if let Some(manifest) = &self.terminal_manifest {
            reference(
                manifest,
                TRAINING_DIAGNOSTICS_MANIFEST_MEDIA_TYPE,
                MAX_TRAINING_DIAGNOSTIC_MANIFEST_BYTES,
            )?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrainingDiagnosticsSealedBy {
    Trainer,
    Operator,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticsManifest {
    pub api_version: String,
    pub kind: String,
    pub identity: TrainingDiagnosticsIdentity,
    pub revision: u64,
    pub sealed_by: TrainingDiagnosticsSealedBy,
    pub progress: TrainingDiagnosticsProgress,
    pub created_at: String,
    pub completed_at: String,
    pub definition: ArtifactReference,
    pub index: Option<ArtifactReference>,
    pub last_sequence: u64,
    /// Fitting-attempt outcome, not authority for the enclosing TrainingRun.
    pub outcome: Outcome,
    pub completeness: TrainingDiagnosticsCompleteness,
    pub dropped_records: u64,
    pub reason: String,
}

impl Validate for TrainingDiagnosticsManifest {
    fn validate(&self) -> Result<(), ContractError> {
        header(&self.api_version, &self.kind, "TrainingDiagnosticsManifest")?;
        self.identity.validate()?;
        positive(self.revision, "manifest.revision")?;
        self.progress.validate()?;
        validate_utc_timestamp(&self.created_at, "manifest.createdAt")?;
        validate_utc_timestamp(&self.completed_at, "manifest.completedAt")?;
        reference(
            &self.definition,
            TRAINING_DIAGNOSTICS_DEFINITION_MEDIA_TYPE,
            MAX_TRAINING_DIAGNOSTIC_DEFINITION_BYTES,
        )?;
        if let Some(index) = &self.index {
            reference(
                index,
                TRAINING_DIAGNOSTICS_INDEX_MEDIA_TYPE,
                MAX_TRAINING_DIAGNOSTIC_INDEX_BYTES,
            )?;
        }
        safe(self.last_sequence, "manifest.lastSequence")?;
        safe(self.dropped_records, "manifest.droppedRecords")?;
        if self.last_sequence > 0 && self.index.is_none() {
            return invalid("manifest.index", "committed records require an index");
        }
        if !matches!(
            self.completeness,
            TrainingDiagnosticsCompleteness::Complete | TrainingDiagnosticsCompleteness::Partial
        ) {
            return invalid(
                "manifest.completeness",
                "sealed history must be Complete or Partial",
            );
        }
        if self.completeness == TrainingDiagnosticsCompleteness::Complete
            && (self.dropped_records != 0 || self.sealed_by != TrainingDiagnosticsSealedBy::Trainer)
        {
            return invalid(
                "manifest.completeness",
                "Complete requires a Trainer seal and no dropped observations",
            );
        }
        validate_bounded_string(&self.reason, 1, 512, "manifest.reason")
    }
}

/// Optional reference copied into the retained model and verified final report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrainingDiagnosticsReference {
    pub attempt_uid: String,
    pub manifest: ArtifactReference,
}

impl Validate for TrainingDiagnosticsReference {
    fn validate(&self) -> Result<(), ContractError> {
        identifier(&self.attempt_uid, "diagnostics.attemptUid")?;
        reference(
            &self.manifest,
            TRAINING_DIAGNOSTICS_MANIFEST_MEDIA_TYPE,
            MAX_TRAINING_DIAGNOSTIC_MANIFEST_BYTES,
        )
    }
}

/// Call after reading a verified definition and chunk. Keeps undeclared series,
/// selection-criterion substitutions and test leakage out of shared history.
pub fn validate_training_diagnostic_records(
    definition: &TrainingDiagnosticsDefinition,
    chunk: &TrainingDiagnosticsChunk,
) -> Result<(), ContractError> {
    definition.validate()?;
    chunk.validate()?;
    if definition.identity != chunk.identity {
        return invalid("chunk.identity", "does not match the definition");
    }
    for record in &chunk.records {
        let validate_metric = |metric: &TrainingDiagnosticMetricValue, online: bool| {
            let Some(descriptor) = definition
                .metrics
                .iter()
                .find(|entry| entry.key == metric.metric_key)
            else {
                return invalid("record.metricKey", "metric is not declared");
            };
            if online != (descriptor.phase == TrainingMetricPhase::Online) {
                return invalid(
                    "record.metricKey",
                    "observation phase does not match metric definition",
                );
            }
            Ok(())
        };
        match &record.event {
            TrainingDiagnosticEvent::Metric { metric, .. } => validate_metric(metric, true)?,
            TrainingDiagnosticEvent::Evaluation { metrics, .. } => {
                for metric in metrics {
                    validate_metric(metric, false)?;
                }
            }
            TrainingDiagnosticEvent::CheckpointSelected { selection }
                if selection.metric_key != definition.selection_metric =>
            {
                return invalid(
                    "selection.metricKey",
                    "does not match the declared selection criterion",
                );
            }
            _ => {}
        }
    }
    Ok(())
}

fn header(api: &str, kind: &str, expected: &'static str) -> Result<(), ContractError> {
    validate_constant(
        api,
        TRAINING_DIAGNOSTICS_API_VERSION,
        "diagnostics.apiVersion",
    )?;
    validate_constant(kind, expected, "diagnostics.kind")
}
fn identifier(value: &str, field: &'static str) -> Result<(), ContractError> {
    validate_bounded_string(value, 1, 128, field)?;
    if matches!(value, "." | "..")
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return invalid(field, "must be a bounded safe identity, not a path");
    }
    Ok(())
}
fn metric_key(value: &str) -> Result<(), ContractError> {
    validate_bounded_string(value, 1, 128, "metric.key")?;
    if !value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-' | b'@')
    }) {
        return invalid("metric.key", "contains unsupported characters");
    }
    Ok(())
}
fn safe(value: u64, field: &'static str) -> Result<(), ContractError> {
    if value > MAX_SAFE_JSON_INTEGER {
        return invalid(field, "must be at most 2^53-1");
    }
    Ok(())
}
fn positive(value: u64, field: &'static str) -> Result<(), ContractError> {
    safe(value, field)?;
    if value == 0 {
        return invalid(field, "must be positive");
    }
    Ok(())
}
fn finite(value: f64, field: &'static str) -> Result<(), ContractError> {
    if !value.is_finite() {
        return invalid(field, "must be finite");
    }
    Ok(())
}
fn metadata(
    values: &BTreeMap<String, String>,
    limit: usize,
    field: &'static str,
) -> Result<(), ContractError> {
    if values.len() > limit {
        return invalid(field, "too many metadata entries");
    }
    for (key, value) in values {
        validate_bounded_string(key, 1, 64, field)?;
        validate_bounded_string(value, 1, 512, field)?;
    }
    Ok(())
}
fn reference(value: &ArtifactReference, media_type: &str, limit: u64) -> Result<(), ContractError> {
    value.validate()?;
    if value.media_type != media_type {
        return invalid(
            "diagnostics.artifact.mediaType",
            "unexpected diagnostic artifact type",
        );
    }
    if value.size_bytes == 0 || value.size_bytes > limit {
        return invalid(
            "diagnostics.artifact.sizeBytes",
            "diagnostic artifact exceeds its byte limit or is empty",
        );
    }
    Ok(())
}
fn ranges(
    values: &[TrainingDiagnosticsRangeReference],
    media_type: &str,
    limit: u64,
) -> Result<(), ContractError> {
    let mut previous = None;
    let mut unique = HashSet::new();
    for value in values {
        value.validate()?;
        reference(&value.artifact, media_type, limit)?;
        if !unique.insert(&value.artifact.uri) {
            return Err(ContractError::Duplicate {
                field: "index.artifact.uri",
            });
        }
        if let Some((sequence, elapsed)) = previous
            && (value.first_sequence <= sequence || value.first_elapsed_ms < elapsed)
        {
            return invalid("index.ranges", "must be ordered without overlap");
        }
        previous = Some((value.last_sequence, value.last_elapsed_ms));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> TrainingDiagnosticsIdentity {
        TrainingDiagnosticsIdentity {
            namespace: "workspace-a".into(),
            run_uid: "run-a".into(),
            workflow_uid: "workflow-a".into(),
            attempt_uid: "pod-a".into(),
            input_digest: format!("sha256:{}", "1".repeat(64)),
        }
    }
    fn artifact(kind: &str) -> ArtifactReference {
        ArtifactReference {
            uri: format!("s3://bucket/workspace-a/attempts/pod-a/{kind}.json"),
            digest: format!("sha256:{}", "2".repeat(64)),
            media_type: format!("application/vnd.prokrust.training-diagnostics-{kind}.v1+json"),
            size_bytes: 1024,
        }
    }
    fn position() -> TrainingDiagnosticPosition {
        TrainingDiagnosticPosition {
            elapsed_ms: 1200,
            epoch: Some(1),
            optimizer_step: Some(4),
        }
    }
    fn descriptor(
        key: &str,
        phase: TrainingMetricPhase,
        split: TrainingMetricSplit,
    ) -> TrainingMetricDescriptor {
        TrainingMetricDescriptor {
            key: key.into(),
            display_name: key.into(),
            unit: "log loss".into(),
            split,
            phase,
            direction: Some(TrainingMetricDirection::Minimize),
            reduction: "sum of root losses / root count".into(),
            count_unit: "roots".into(),
            parameters: BTreeMap::new(),
        }
    }
    fn definition() -> TrainingDiagnosticsDefinition {
        TrainingDiagnosticsDefinition {
            api_version: TRAINING_DIAGNOSTICS_API_VERSION.into(),
            kind: "TrainingDiagnosticsDefinition".into(),
            identity: identity(),
            created_at: "2026-11-12T06:00:00Z".into(),
            backend: "cpu".into(),
            device_count: 0,
            seed: u64::MAX.to_string(),
            evaluation_mode: TrainingDiagnosticsEvaluationMode::ValidationOnly,
            selection_metric: "validation/loss".into(),
            sampling_interval_ms: 5000,
            metrics: vec![
                descriptor(
                    "train/objective",
                    TrainingMetricPhase::Online,
                    TrainingMetricSplit::Train,
                ),
                descriptor(
                    "validation/loss",
                    TrainingMetricPhase::Evaluation,
                    TrainingMetricSplit::Validation,
                ),
            ],
            provenance: BTreeMap::new(),
        }
    }
    fn metric() -> TrainingDiagnosticMetricValue {
        TrainingDiagnosticMetricValue {
            metric_key: "train/objective".into(),
            value: 0.7,
            count: Some(15),
            weight_sum: Some(15.0),
        }
    }
    fn selection() -> TrainingCheckpointSelection {
        TrainingCheckpointSelection {
            checkpoint_id: "epoch-1".into(),
            epoch: 1,
            metric_key: "validation/loss".into(),
            value: 0.72,
            position: Some(position()),
        }
    }
    fn record() -> TrainingDiagnosticRecord {
        TrainingDiagnosticRecord {
            sequence: 1,
            recorded_at: "2026-11-12T06:00:01Z".into(),
            position: position(),
            event: TrainingDiagnosticEvent::Metric {
                metric: metric(),
                window_start: Some(TrainingDiagnosticPosition::default()),
            },
        }
    }
    fn chunk() -> TrainingDiagnosticsChunk {
        TrainingDiagnosticsChunk {
            api_version: TRAINING_DIAGNOSTICS_API_VERSION.into(),
            kind: "TrainingDiagnosticsChunk".into(),
            identity: identity(),
            records: vec![record()],
        }
    }
    fn point(sequence: u64, value: f64) -> TrainingMetricPoint {
        TrainingMetricPoint {
            sequence,
            position: position(),
            value,
            count: Some(15),
            weight_sum: Some(15.0),
        }
    }
    fn range(kind: &str, first: u64, last: u64) -> TrainingDiagnosticsRangeReference {
        TrainingDiagnosticsRangeReference {
            artifact: artifact(kind),
            first_sequence: first,
            last_sequence: last,
            first_elapsed_ms: 1200,
            last_elapsed_ms: 1200,
            summaries: vec![TrainingMetricSummary {
                metric_key: "train/objective".into(),
                point_count: last - first + 1,
                first: point(first, 0.7),
                minimum: point(first, 0.7),
                maximum: point(last, 0.7),
                last: point(last, 0.7),
                has_gaps: false,
            }],
            has_gaps: false,
        }
    }
    fn progress() -> TrainingDiagnosticsProgress {
        TrainingDiagnosticsProgress {
            stage: TrainingDiagnosticStage::Completed,
            position: position(),
            epoch_limit: Some(12),
            completed_epochs: Some(1),
            selected_checkpoint: Some(selection()),
        }
    }
    fn manifest() -> TrainingDiagnosticsManifest {
        TrainingDiagnosticsManifest {
            api_version: TRAINING_DIAGNOSTICS_API_VERSION.into(),
            kind: "TrainingDiagnosticsManifest".into(),
            identity: identity(),
            revision: 3,
            sealed_by: TrainingDiagnosticsSealedBy::Trainer,
            progress: progress(),
            created_at: "2026-11-12T06:00:00Z".into(),
            completed_at: "2026-11-12T06:01:00Z".into(),
            definition: artifact("definition"),
            index: Some(artifact("index")),
            last_sequence: 1,
            outcome: Outcome::Succeeded,
            completeness: TrainingDiagnosticsCompleteness::Complete,
            dropped_records: 0,
            reason: "fitting completed".into(),
        }
    }

    #[test]
    fn identity_and_integer_boundaries_reject_ambiguous_history() {
        let mut id = identity();
        id.attempt_uid = "../other-attempt".into();
        assert!(id.validate().is_err());
        let mut row = record();
        row.sequence = MAX_SAFE_JSON_INTEGER + 1;
        assert!(row.validate().is_err());
        row = record();
        row.position.epoch = Some(0);
        assert!(row.validate().is_err());
        let mut def = definition();
        def.seed = "18446744073709551615".into();
        assert!(def.validate().is_ok());
        for seed in ["+1", "01", "18446744073709551616"] {
            def.seed = seed.into();
            assert!(def.validate().is_err());
        }
    }

    #[test]
    fn online_values_must_be_finite_with_real_support() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut m = metric();
            m.value = value;
            assert!(m.validate().is_err());
        }
        let mut m = metric();
        m.count = Some(0);
        assert!(m.validate().is_err());
        m = metric();
        m.weight_sum = Some(0.0);
        assert!(m.validate().is_err());
        m = metric();
        m.value = 0.0;
        assert!(m.validate().is_ok());
    }

    #[test]
    fn chunk_order_and_window_bounds_are_monotonic() {
        let mut c = chunk();
        c.records.push(record());
        assert!(c.validate().is_err());
        c.records[1].sequence = 2;
        assert!(c.validate().is_ok());
        c.records[1].position.optimizer_step = Some(3);
        assert!(c.validate().is_err());
        c.records[1].position = position();
        c.records[1].position.elapsed_ms = 1199;
        assert!(c.validate().is_err());
        let mut r = record();
        if let TrainingDiagnosticEvent::Metric { window_start, .. } = &mut r.event {
            window_start.as_mut().unwrap().elapsed_ms = 1300;
        }
        assert!(r.validate().is_err());
    }

    #[test]
    fn summaries_preserve_real_extrema_and_range_identity() {
        let mut r = range("chunk", 1, 2);
        assert!(r.validate().is_ok());
        r.summaries[0].minimum.value = 0.8;
        assert!(r.validate().is_err());
        r = range("chunk", 1, 2);
        r.summaries[0].last.sequence = 3;
        assert!(r.validate().is_err());
        r = range("chunk", 1, 2);
        r.summaries[0].has_gaps = true;
        assert!(r.validate().is_err());
        r.has_gaps = true;
        assert!(r.validate().is_ok());
    }

    #[test]
    fn indexes_reject_overlap_wrong_media_and_excess_pages() {
        let mut index = TrainingDiagnosticsIndex {
            api_version: TRAINING_DIAGNOSTICS_API_VERSION.into(),
            kind: "TrainingDiagnosticsIndex".into(),
            identity: identity(),
            pages: vec![range("index-page", 1, 2)],
            tail: vec![range("chunk", 3, 3)],
        };
        assert!(index.validate().is_ok());
        index.tail[0] = range("chunk", 2, 3);
        assert!(index.validate().is_err());
        index.tail[0] = range("definition", 3, 3);
        assert!(index.validate().is_err());
        index.tail.clear();
        index.pages = vec![range("index-page", 1, 2); MAX_TRAINING_DIAGNOSTIC_INDEX_PAGES + 1];
        assert!(index.validate().is_err());
    }

    #[test]
    fn partial_and_controller_seals_cannot_claim_complete() {
        let mut m = manifest();
        assert!(m.validate().is_ok());
        m.dropped_records = 1;
        assert!(m.validate().is_err());
        m.completeness = TrainingDiagnosticsCompleteness::Partial;
        assert!(m.validate().is_ok());
        m.dropped_records = 0;
        m.sealed_by = TrainingDiagnosticsSealedBy::Operator;
        m.completeness = TrainingDiagnosticsCompleteness::Complete;
        assert!(m.validate().is_err());
        m.completeness = TrainingDiagnosticsCompleteness::Partial;
        assert!(m.validate().is_ok());
        m.index = None;
        assert!(m.validate().is_err());
    }

    #[test]
    fn descriptors_enforce_selection_and_evaluation_boundaries() {
        let def = definition();
        let c = chunk();
        assert!(validate_training_diagnostic_records(&def, &c).is_ok());
        let mut wrong = def.clone();
        wrong.metrics[0].split = TrainingMetricSplit::Test;
        assert!(wrong.validate().is_err());
        wrong.metrics[0].phase = TrainingMetricPhase::FinalEvaluation;
        assert!(wrong.validate().is_err());
        wrong.evaluation_mode = TrainingDiagnosticsEvaluationMode::Full;
        assert!(wrong.validate().is_ok());
        assert!(validate_training_diagnostic_records(&wrong, &c).is_err());
        let mut c = c;
        c.identity.attempt_uid = "pod-b".into();
        assert!(validate_training_diagnostic_records(&def, &c).is_err());
        c.identity = identity();
        c.records[0].event = TrainingDiagnosticEvent::CheckpointSelected {
            selection: TrainingCheckpointSelection {
                metric_key: "train/objective".into(),
                ..selection()
            },
        };
        assert!(validate_training_diagnostic_records(&def, &c).is_err());
    }

    #[test]
    fn locator_and_progress_preserve_exact_attempt_coordinates() {
        let mut locator = TrainingDiagnosticsLocator {
            api_version: TRAINING_DIAGNOSTICS_API_VERSION.into(),
            kind: "TrainingDiagnosticsLocator".into(),
            identity: identity(),
            retry_ordinal: 2,
        };
        locator.validate().unwrap();
        locator.retry_ordinal = 3;
        assert!(locator.validate().is_err());
        let mut progress = progress();
        progress.completed_epochs = Some(0);
        progress.validate().unwrap();
        progress.completed_epochs = Some(13);
        assert!(progress.validate().is_err());
        let mut selection = selection();
        selection.position.as_mut().unwrap().epoch = Some(2);
        assert!(selection.validate().is_err());
    }
}
