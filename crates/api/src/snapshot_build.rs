//! Durable snapshot identity and independently cancellable build attempts.
use kube::{CustomResource, KubeSchema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    ArtifactReference, BallistaExecutionStatus, ChildReference, Condition, ConversionProgress,
    Diagnostic, Failure, PolicyReference, ResourceRequirements,
};

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.kind in ['TableSnapshot', 'GraphSnapshot'] && self.name != '' && self.uid != ''"
)]
pub struct SnapshotReference {
    /// Use `TableSnapshot` for a table build or `GraphSnapshot` for a graph build.
    pub kind: String,
    /// Use the target snapshot's name in this workspace.
    pub name: String,
    /// Copy the UID from the target snapshot. This prevents an old attempt from publishing to a
    /// replacement with the same name.
    pub uid: String,
}

/// Exact captured input; names alone never authorize graph input reuse.
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PublishedSnapshotReference {
    /// Workspace name of the snapshot. Check the UID as well when selecting a specific
    /// publication.
    pub name: String,
    /// Kubernetes UID of the published snapshot. Use it to detect a replacement with the same
    /// name.
    pub uid: String,
    /// Use the artifact digest from the snapshot publication. This checks that the build
    /// consumes the intended published artifact.
    pub artifact_digest: String,
    /// Use the data identity from the same publication. This pins the selected source data.
    pub data_identity: String,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum SnapshotPhase {
    Pending,
    Building,
    Ready,
    Failed,
    Blocked,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotBuildReference {
    /// Name of the SnapshotBuild attempt. Inspect that resource for its execution state.
    pub name: String,
    /// UID of the SnapshotBuild. Match this value to distinguish a specific attempt from a
    /// replacement resource.
    pub uid: String,
    /// Attempt number for this snapshot. Compare it with the selected build when inspecting or
    /// retrying an attempt.
    #[schemars(range(min = 1))]
    pub ordinal: u32,
}

/// Only complete verified closures may be committed here. Inventories stay in artifacts.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotSourceCheckpoint {
    pub request_digest: String,
    pub data_identity: String,
    pub resolution: ArtifactReference,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_inputs: Option<ArtifactReference>,
    pub consistency: SourceConsistency,
    pub producer_build_uid: String,
    pub resolved_at: String,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum SourceConsistency {
    /// Provider-neutral checkpoint bound to the admitted connector resolution.
    ConnectorSnapshot,
    ObjectVersions,
    ConditionalObjects,
    Manifest,
    BigQuerySnapshot,
    LakehouseSnapshot,
}

/// Stable publication remains readable after build/workflow history is collected.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotPublication {
    pub root: ArtifactReference,
    pub result: ArtifactReference,
    pub data_identity: String,
    pub artifact_digest: String,
    pub producer_build_uid: String,
    pub provenance: ArtifactReference,
    pub committed_at: String,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotStatus {
    /// Resource generation evaluated by the controller. Compare it with metadata.generation to
    /// check whether the status covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    /// Current stage reported by the controller. Use the conditions or failure details to
    /// diagnose why progress stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<SnapshotPhase>,
    /// Identifies the selected source data. Use the published identity to pin a downstream
    /// operation to this snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_identity: Option<String>,
    /// Recorded source resolution. Inspect it to identify the data selected for this operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_resolution: Option<SnapshotSourceCheckpoint>,
    /// Immutable initial source selection, committed before any extraction starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_selection: Option<ArtifactReference>,
    /// SnapshotBuild that currently owns the attempt. Inspect its conditions while the snapshot
    /// is building.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_build_ref: Option<SnapshotBuildReference>,
    /// Most recent build to release the snapshot claim. Inspect that attempt to determine the
    /// outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_build_ref: Option<SnapshotBuildReference>,
    /// Last allocated attempt number. Compare it with build references to locate the most
    /// recent attempt.
    #[serde(default)]
    pub last_attempt_ordinal: u32,
    /// Verified snapshot publication. Use its root and result references to locate the
    /// committed snapshot and its data identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<SnapshotPublication>,
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Controller findings about this resource. Use the message and field, when available, to
    /// locate a validation or execution problem.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Diagnostic>,
    /// Recorded failure details. Inspect the reason and message to locate the failed operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PreparationBuildOrigin {
    /// Identifies the SnapshotPreparation that owns the step. Use it to find the overall
    /// preparation.
    pub name: String,
    /// Pins the parent preparation's Kubernetes UID. Use it to identify the exact parent if a
    /// name was reused.
    pub uid: String,
    /// Records the table alias or graph step that needs this attempt. Inspect it to locate a
    /// failure in the preparation.
    pub step: String,
    /// The preparation controller records the command identifier that launched this step. Use
    /// it to trace the attempt to its command.
    pub command_id: String,
    /// Records the preparation command sequence for this attempt. Use it to distinguish later
    /// manual retries.
    pub sequence: u64,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotBuildRequest {
    /// Selects an approved template for the build Pod. Choose a template that permits
    /// snapshotTable for a TableSnapshot or snapshotGraph for a GraphSnapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Identifies this build request across submissions. Reuse the same identifier when
    /// replaying the same request.
    #[schemars(length(min = 8, max = 64), pattern(r"^[a-z0-9][a-z0-9-]{7,63}$"))]
    pub request_id: String,
    /// Selects the snapshot that will receive the build result. Use the target object's name,
    /// kind, and UID together.
    pub snapshot_ref: SnapshotReference,
    /// Use the digest of the snapshot's data request. It binds the attempt to the snapshot
    /// inputs selected at submission.
    pub data_request_digest: String,
    /// Identifies the attempt number for this snapshot. Use it to distinguish an initial build
    /// from a retry.
    #[schemars(range(min = 1))]
    pub ordinal: u32,
    /// Pins a retained source resolution when one already exists. A retry can then use the same
    /// resolved source inputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_resolution_digest: Option<String>,
    /// Records the parent SnapshotPreparation when that controller launches the build. Use
    /// these fields to trace which step issued it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preparation: Option<PreparationBuildOrigin>,
    /// Controls Kubernetes compute resources for this attempt. Use it when the build needs a
    /// different CPU or memory allocation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceRequirements>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotBuildControl {
    /// Set to `true` to request cancellation of this attempt. Watch the build status for
    /// completion.
    #[serde(default)]
    pub cancel_requested: bool,
}

/// Identify the exact snapshot and build attempt. Use the control field to request
/// cancellation.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "data.prokrust.ai",
    version = "v1beta1",
    kind = "SnapshotBuild",
    doc = "Tracks the work of building a snapshot, from the build request to its result or failure.",
    plural = "snapshotbuilds",
    namespaced,
    status = "SnapshotBuildStatus",
    validation = "self.spec.request == oldSelf.spec.request",
    validation = "!oldSelf.spec.control.cancelRequested || self.spec.control.cancelRequested",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.phase) || !(oldSelf.status.phase in ['Committing', 'Succeeded']) || self.spec.control == oldSelf.spec.control",
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase")
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotBuildSpec {
    /// Fixes the target snapshot, its inputs, and the identity of this attempt. A retry creates
    /// a separate attempt.
    pub request: SnapshotBuildRequest,
    /// Carries commands for the current build attempt. Use it when execution must stop.
    #[serde(default)]
    pub control: SnapshotBuildControl,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum SnapshotBuildPhase {
    Pending,
    Admitted,
    Running,
    Candidate,
    Committing,
    Succeeded,
    Blocked,
    Failed,
    Cancelling,
    Cancelled,
}

impl SnapshotBuildPhase {
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
    pub fn can_cancel(&self) -> bool {
        !self.is_terminal() && !matches!(self, Self::Committing)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum BuildCleanupDisposition {
    Pending,
    Clean,
    Ambiguous,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotBuildStatus {
    /// Platform-owned connector scan progress; reservations precede source grants.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[schemars(extend("x-kubernetes-preserve-unknown-fields" = true))]
    pub connector: std::collections::BTreeMap<String, serde_json::Value>,
    /// Resource generation evaluated by the controller. Compare it with metadata.generation to
    /// check whether the status covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    /// Current stage reported by the controller. Use the conditions or failure details to
    /// diagnose why progress stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<SnapshotBuildPhase>,
    /// Stage of the underlying workflow. Inspect it alongside the build phase to distinguish
    /// queueing, execution, and publication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_phase: Option<crate::WorkflowPhase>,
    /// Identifies the resolved inputs for this execution. Compare it when matching an attempt
    /// with its recorded inputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_digest: Option<String>,
    /// Reference to the execution plan captured for this build. Use it to identify the plan
    /// across retries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_plan_ref: Option<ChildReference>,
    /// Policy revision used for this execution. Inspect it to trace the rules applied to the
    /// workload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_ref: Option<PolicyReference>,
    /// Reference to the workload workflow. Inspect that workflow when a run waits, fails, or
    /// needs cleanup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_ref: Option<ChildReference>,
    /// Reference to the recorded execution input. Use it to trace the input actually passed to
    /// a workflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<ArtifactReference>,
    /// Artifact proposed for publication. Inspect the target snapshot publication to identify
    /// the committed result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<ArtifactReference>,
    /// Immutable commitment intent is persisted before writing publication objects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication_intent: Option<ArtifactReference>,
    /// Reference to the published result when available. Inspect the artifact to retrieve the
    /// completed output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ArtifactReference>,
    /// Disposition of remote build work. Inspect it before retrying an attempt whose cleanup is
    /// uncertain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<BuildCleanupDisposition>,
    /// Observations about distributed query attempts and their cleanup. Inspect them before
    /// retrying work with uncertain termination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ballista: Option<BallistaExecutionStatus>,
    /// Execution progress reported by the workflow. Inspect it to locate work that is waiting
    /// or still running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<ConversionProgress>,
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
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Controller findings about this resource. Use the message and field, when available, to
    /// locate a validation or execution problem.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Diagnostic>,
}
