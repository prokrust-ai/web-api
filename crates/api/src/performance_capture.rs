//! Bounded native performance capture, independent of the target's outcome.
use crate::ArtifactReference;
use kube::{CustomResource, KubeSchema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Select the workload to profile, the capture mode, and its duration.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "platform.prokrust.ai",
    version = "v1beta1",
    kind = "PerformanceCapture",
    doc = "Requests a performance capture for a target workload and records the resulting artifacts.",
    plural = "performancecaptures",
    namespaced,
    status = "PerformanceCaptureStatus",
    validation = "self.spec == oldSelf.spec",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.identity) || (has(self.status) && has(self.status.identity) && self.status.identity == oldSelf.status.identity)",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.artifact) || (has(self.status) && has(self.status.artifact) && self.status.artifact == oldSelf.status.artifact)",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.flamegraph) || (has(self.status) && has(self.status.flamegraph) && self.status.flamegraph == oldSelf.status.flamegraph)",
    printcolumn(name = "State", type_ = "string", json_path = ".status.phase")
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PerformanceCaptureSpec {
    /// UID of the enrolled namespace. Admission fixes this value so a recreated workspace
    /// cannot inherit the capture.
    pub workspace_uid: String,
    /// Identifies the workload to profile. Include its current object UID so a replacement with
    /// the same name cannot become the target.
    pub target_ref: PerformanceTargetReference,
    /// Cpu samples a running process. Cuda profiles a training window and must be armed before
    /// the initial plan is frozen.
    pub mode: PerformanceCaptureMode,
    /// Upper time bound for this capture. Choose a shorter window for a brief CPU spike or a
    /// longer window for intermittent activity.
    #[serde(default = "default_duration")]
    #[schemars(range(min = 5, max = 120))]
    pub duration_seconds: u32,
    /// CPU sampling frequency in samples per second. A higher rate can resolve shorter activity
    /// at the cost of more sampling work.
    #[serde(default = "default_sample_rate")]
    #[schemars(range(min = 19, max = 99))]
    pub sample_rate_hz: u32,
    /// Arm CUDA capture before launch. Select a training step window here to capture steps
    /// other than the default first eight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<PerformanceCaptureTrigger>,
}
fn default_duration() -> u32 {
    30
}
fn default_sample_rate() -> u32 {
    49
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PerformanceTargetReference {
    /// Selects the workload type that owns the process of interest, such as TrainingRun for a
    /// trainer or BallistaCluster for an executor.
    pub kind: PerformanceTargetKind,
    /// Name of the target resource. Use the name of the workload whose performance you are
    /// investigating.
    pub name: String,
    /// UID of that resource. Copy it from the live target so the capture refers to that exact
    /// instance.
    pub uid: String,
    /// Identifies one execution attempt. Use it when a retry and an earlier attempt belong to
    /// the same target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_uid: Option<String>,
    /// UID of the selected pod. Supply it when several pods or containers are eligible, such
    /// as multiple Ballista executors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod_uid: Option<String>,
    /// Container within the selected pod. Use the name reported for the target process when a
    /// pod has multiple containers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_name: Option<String>,
}
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
pub enum PerformanceTargetKind {
    SnapshotBuild,
    TrainingRun,
    PredictionRun,
    InferenceEndpoint,
    BallistaCluster,
    /// An installation-provisioned connector Service, resolved through its protected control record.
    ConnectorService,
}
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
pub enum PerformanceCaptureMode {
    Cpu,
    Cuda,
}
#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PerformanceCaptureTrigger {
    /// Reserved stage selector. Stage-based triggers report Unsupported in this release. Use a
    /// step window for a CUDA capture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// Reserved epoch selector. Epoch-based triggers report Unsupported in this release. Use
    /// firstStep and stepCount for a supported window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<u32>,
    /// First training step in the CUDA capture window. Choose a later step to skip warm-up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 1000000))]
    pub first_step: Option<u32>,
    /// Number of training steps to collect after the window starts. Choose a smaller count to
    /// limit the size and overhead of the trace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 128))]
    pub step_count: Option<u32>,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
pub enum PerformanceCapturePhase {
    #[default]
    Pending,
    Armed,
    Capturing,
    Finalizing,
    Ready,
    Partial,
    Failed,
    Unsupported,
    Cancelled,
}
#[derive(Clone, Debug, Default, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PerformanceCaptureStatus {
    /// Current stage reported by the controller. Use the conditions or failure details to
    /// diagnose why progress stopped.
    #[serde(default)]
    pub phase: PerformanceCapturePhase,
    /// Machine-readable reason for the current capture state. Inspect the message for details
    /// about that reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Controller details for the reported reason. Inspect the message to identify the target
    /// or operation that needs attention.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Reference to the capture job. Inspect it to diagnose a capture that did not finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_ref: Option<crate::ChildReference>,
    /// Identifies the capture target selected by the controller. Compare it with the intended
    /// workload when reviewing a capture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<PerformanceCaptureIdentity>,
    /// Time the controller recorded the start of execution. Use it when investigating an active
    /// or delayed operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    /// Time the controller recorded the terminal outcome. Use it with the start time to
    /// determine elapsed execution time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    /// Reference to the captured profiling data. Use it to retrieve the output for this target
    /// and capture interval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ArtifactReference>,
    /// Reference to the published flame graph when available. Open the artifact to inspect
    /// where the profiled workload spent time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flamegraph: Option<ArtifactReference>,
    /// Reports whether cleanup has finished. A terminal outcome can be visible before all
    /// resources have been released.
    #[serde(default)]
    pub cleanup_complete: bool,
}
#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PerformanceCaptureIdentity {
    pub namespace_uid: String,
    pub target_uid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_uid: Option<String>,
    pub pod_name: String,
    pub pod_uid: String,
    pub node_name: String,
    pub container_name: String,
    pub container_id: String,
    pub image_id: String,
}
