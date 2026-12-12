use std::collections::BTreeMap;

use kube::KubeSchema;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(crate) fn dns_label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value.as_bytes()[value.len() - 1].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

pub const MAX_STATUS_BYTES: usize = 65_536;

pub fn validate_status_size<T: Serialize>(status: &T) -> Result<(), String> {
    let size = serde_json::to_vec(status)
        .map_err(|error| format!("status serialization failed: {error}"))?
        .len();
    if size <= MAX_STATUS_BYTES {
        Ok(())
    } else {
        Err(format!(
            "status is {size} bytes; maximum is {MAX_STATUS_BYTES}"
        ))
    }
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LocalObjectReference {
    /// Kubernetes name of the referenced object in the same namespace. Use its `metadata.name`.
    pub name: String,
}

/// Namespace-local connector reference. Legacy references default to S3.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum ConnectionKind {
    #[default]
    S3Connection,
    #[serde(rename = "GCSConnection")]
    GcsConnection,
    BigQueryConnection,
}
impl ConnectionKind {
    pub fn is_s3(&self) -> bool {
        *self == Self::S3Connection
    }
}
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConnectionReference {
    pub name: String,
    #[serde(default, skip_serializing_if = "ConnectionKind::is_s3")]
    pub kind: ConnectionKind,
}
impl From<LocalObjectReference> for ConnectionReference {
    fn from(value: LocalObjectReference) -> Self {
        Self {
            name: value.name,
            kind: ConnectionKind::S3Connection,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "self.sizeBytes >= 0 && self.sizeBytes <= 9007199254740991")]
pub struct ArtifactReference {
    /// Use this location to identify the published artifact during retrieval or diagnostics.
    pub uri: String,
    /// SHA-256 digest of the artifact contents. Compare it with the downloaded bytes to verify
    /// the artifact.
    #[x_kube(validation = "self.matches('^sha256:[0-9a-f]{64}$')")]
    pub digest: String,
    /// Use the recorded media type to identify the artifact representation.
    pub media_type: String,
    /// Use the published byte count when verifying a transferred artifact.
    pub size_bytes: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DigestReference {
    /// Use the immutable URI of the selected artifact. Update it together with its digest when
    /// adopting another version.
    pub uri: String,
    /// Use the SHA-256 digest of the artifact at the selected URI to verify the downloaded
    /// bytes.
    #[x_kube(validation = "self.matches('^sha256:[0-9a-f]{64}$')")]
    pub digest: String,
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PinnedResourceReference {
    /// Use the name of the selected resource in the workspace.
    pub name: String,
    /// Copy the selected resource’s Kubernetes UID to detect replacement under the same name.
    pub uid: String,
    /// Copy the selected resource’s Kubernetes generation to pin the revision that this
    /// operation uses.
    pub generation: i64,
    /// Use the published semantic digest to require the reviewed resource definition.
    #[x_kube(validation = "self.matches('^sha256:[0-9a-f]{64}$')")]
    pub semantic_digest: String,
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyReference {
    pub name: String,
    pub uid: String,
    pub generation: i64,
    #[x_kube(validation = "self.matches('^sha256:[0-9a-f]{64}$')")]
    pub semantic_digest: String,
    pub release_lock: DigestReference,
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ChildReference {
    pub api_version: String,
    pub kind: String,
    pub name: String,
    pub uid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_ordinal: Option<i32>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum ConditionState {
    #[serde(rename = "True")]
    True,
    #[serde(rename = "False")]
    False,
    #[serde(rename = "Unknown")]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Condition {
    #[serde(rename = "type")]
    pub type_: String,
    pub status: ConditionState,
    pub reason: String,
    pub observed_generation: i64,
    pub last_transition_time: String,
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SourceSpan {
    pub start_byte: i64,
    pub end_byte: i64,
    pub start_line: i64,
    pub start_column: i64,
    pub end_line: i64,
    pub end_column: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Diagnostic {
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_span: Option<SourceSpan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related_resource: Option<LocalObjectReference>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Failure {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<ArtifactReference>,
    /// Safe execution stage identifier, when the failing stage is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// Actionable guidance without credentials or raw provider response bodies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_action: Option<String>,
    /// Exact related resource identity in the same namespace as the status owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related_resource: Option<ChildReference>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum DefinitionPhase {
    Pending,
    Validating,
    Blocked,
    Publishing,
    Ready,
    Invalid,
    Degraded,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum WorkflowPhase {
    Pending,
    Validating,
    Freezing,
    WaitingForProducerCapacity,
    Queued,
    Running,
    Verifying,
    Committing,
    Succeeded,
    Cancelling,
    Cancelled,
    Failed,
    Deleting,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PreviousReady {
    pub generation: i64,
    pub semantic_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ArtifactReference>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ResourceRequirements {
    /// Set the minimum CPU and memory that the Kubernetes scheduler must reserve for the
    /// workload.
    pub requests: BTreeMap<String, String>,
    /// Set the CPU or memory ceiling for the workload. Choose limits that fit the namespace
    /// quota and allow the work to complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<BTreeMap<String, String>>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Capabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<bool>,
    pub head: bool,
    pub get: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub put: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum BallistaDisposition {
    Unknown,
    Clean,
    Ambiguous,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BallistaExecutionStatus {
    pub disposition: BallistaDisposition,
    pub query_attempt_ids: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum PublicationPhase {
    None,
    Candidate,
    Committed,
    Rejected,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PublicationStatus {
    pub phase: PublicationPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<ArtifactReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed: Option<ArtifactReference>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProducedModelReference {
    pub name: String,
    pub uid: String,
    pub artifact_digest: String,
}

/// A sealed, immutable history attached to the verified training publication.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrainingDiagnosticsReference {
    pub attempt_uid: String,
    pub manifest: ArtifactReference,
}

/// A trainer Pod observed through the exact owner Workflow and Argo retry node.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrainingDiagnosticAttemptStatus {
    pub uid: String,
    pub workflow_uid: String,
    pub recovery_ordinal: u32,
    pub retry_ordinal: u32,
    pub phase: WorkflowPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<ArtifactReference>,
}

/// Registered before dispatch. Contains only storage and execution identities.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrainingDiagnosticsStatus {
    pub store: PinnedResourceReference,
    pub attempt_root: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 96))]
    pub attempts: Vec<TrainingDiagnosticAttemptStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed: Option<TrainingDiagnosticsReference>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkflowOwnerStatus {
    /// Execution progress reported by the workflow. Inspect it to locate work that is waiting
    /// or still running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<crate::ConversionProgress>,
    /// Resource generation evaluated by the controller. Compare it with metadata.generation to
    /// check whether the status covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    /// Current stage reported by the controller. Use the conditions or failure details to
    /// diagnose why progress stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<WorkflowPhase>,
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Controller findings about this resource. Use the message and field, when available, to
    /// locate a validation or execution problem.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Diagnostic>,
    /// Diagnostics recorded for training. Inspect them to investigate the training inputs,
    /// evaluation, or model result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub training_diagnostics: Option<TrainingDiagnosticsStatus>,
    /// Identifies the resolved inputs for this execution. Compare it when matching an attempt
    /// with its recorded inputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_digest: Option<String>,
    /// Policy revision used for this execution. Inspect it to trace the rules applied to the
    /// workload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_ref: Option<PolicyReference>,
    /// Reference to the recorded execution input. Use it to trace the input actually passed to
    /// a workflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<ArtifactReference>,
    /// Reference to the workload workflow. Inspect that workflow when a run waits, fails, or
    /// needs cleanup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_ref: Option<ChildReference>,
    /// Observations about distributed query attempts and their cleanup. Inspect them before
    /// retrying work with uncertain termination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ballista: Option<BallistaExecutionStatus>,
    /// Current publication state. Inspect the committed artifact when selecting the completed
    /// output of this workflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<PublicationStatus>,
    /// Recorded source resolution. Inspect it to identify the data selected for this operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_resolution: Option<ArtifactReference>,
    /// Reference to the published result when available. Inspect the artifact to retrieve the
    /// completed output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ArtifactReference>,
    /// Published output references. Use these to select a result by identity after the workload
    /// succeeds.
    #[serde(default)]
    pub outputs: crate::ModelOutputs,
    /// Resource identities and publications selected from the configured sources. Inspect them
    /// to trace the exact inputs.
    #[serde(default)]
    pub source_bindings: crate::SourceBindings,
    /// Number of recorded recoveries. Inspect it when a workflow repeatedly resumes after a
    /// failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_count: Option<i32>,
    /// Time the controller recorded the start of execution. Use it when investigating an active
    /// or delayed operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    /// Time the controller recorded the terminal outcome. Use it with the start time to
    /// determine elapsed execution time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    /// Recorded failure details. Inspect the reason and message to locate the failed operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// Superseded failures retained for bounded retry history, not active errors.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failure_history: Vec<Failure>,
}

#[cfg(test)]
mod execution_failure_tests {
    use super::*;

    #[test]
    fn recovered_failure_history_roundtrips_without_becoming_current_failure() {
        let history = serde_json::json!({
            "failureHistory": [{
                "code": "LICENSE_STARTUP_DENIED",
                "message": "Startup identity validation rejected the Pod",
                "retryable": false,
                "at": "2026-11-04T00:00:00Z",
                "stage": "train",
                "suggestedAction": "Inspect the qualified workload identity configuration",
                "relatedResource": {
                    "apiVersion": "v1", "kind": "Pod", "name": "trainer", "uid": "pod-1"
                }
            }]
        });
        let run: WorkflowOwnerStatus = serde_json::from_value(history.clone()).unwrap();
        let build: crate::SnapshotBuildStatus = serde_json::from_value(history.clone()).unwrap();
        let endpoint: crate::InferenceEndpointStatus =
            serde_json::from_value(history.clone()).unwrap();
        for encoded in [
            serde_json::to_value(run).unwrap(),
            serde_json::to_value(build).unwrap(),
            serde_json::to_value(endpoint).unwrap(),
        ] {
            assert!(encoded.get("failure").is_none());
            assert_eq!(encoded["failureHistory"], history["failureHistory"]);
        }
    }
}
