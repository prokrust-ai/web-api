//! Same-namespace intent references and controller-owned exact bindings.
use crate::{ProducedModelReference, PublishedSnapshotReference};
use kube::KubeSchema;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum GraphSnapshotSourceKind {
    SnapshotPreparation,
    GraphSnapshot,
}
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum ModelSourceKind {
    TrainingStudy,
    TrainingRun,
    Model,
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "has(self.artifactDigest) == has(self.dataIdentity)")]
pub struct ExpectedSnapshotIdentity {
    /// Copy the snapshot’s Kubernetes UID to require the exact resource instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 128))]
    pub uid: Option<String>,
    /// Use the published artifact digest to require the same artifact bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(pattern(r"^sha256:[0-9a-f]{64}$"))]
    pub artifact_digest: Option<String>,
    /// Copy the data identity from the expected snapshot publication when the workload must use
    /// that exact dataset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(pattern(r"^sha256:[0-9a-f]{64}$"))]
    pub data_identity: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExpectedModelIdentity {
    /// Use the output resource’s Kubernetes UID to detect a replacement with the same name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 128))]
    pub uid: Option<String>,
    /// Use the published artifact digest when the workload must consume the same artifact
    /// bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(pattern(r"^sha256:[0-9a-f]{64}$"))]
    pub artifact_digest: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GraphSnapshotSourceExpected {
    /// Pin the producer’s Kubernetes UID to detect deletion and recreation under the same name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 128))]
    pub producer_uid: Option<String>,
    /// Pin the resolved output when a producer must return a specific graph snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<ExpectedSnapshotIdentity>,
}
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ModelSourceExpected {
    /// Pin the producer’s Kubernetes UID to detect deletion and recreation under the same name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 128))]
    pub producer_uid: Option<String>,
    /// Pin the resolved output when a producer must return a specific model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<ExpectedModelIdentity>,
}
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.kind != 'GraphSnapshot' || !has(self.expected) || !has(self.expected.producerUid) || !has(self.expected.output) || !has(self.expected.output.uid) || self.expected.producerUid == self.expected.output.uid"
)]
pub struct GraphSnapshotSource {
    /// Use the Kubernetes kind of the selected resource. Supported kinds are GraphSnapshot and
    /// SnapshotPreparation.
    pub kind: GraphSnapshotSourceKind,
    /// Use the Kubernetes name of that resource in this workspace. Choose another name to use a
    /// different graph snapshot source.
    #[schemars(length(min = 1, max = 253))]
    pub name: String,
    /// Supply the expected identities when the workload must use a previously reviewed source
    /// or output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<GraphSnapshotSourceExpected>,
}
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.kind != 'Model' || !has(self.expected) || !has(self.expected.producerUid) || !has(self.expected.output) || !has(self.expected.output.uid) || self.expected.producerUid == self.expected.output.uid"
)]
pub struct ModelSource {
    /// Use the Kubernetes kind of the selected resource. Supported kinds are Model,
    /// TrainingRun, and TrainingStudy.
    pub kind: ModelSourceKind,
    /// Use the Kubernetes name of that resource in this workspace. Choose another name to use a
    /// different model source.
    #[schemars(length(min = 1, max = 253))]
    pub name: String,
    /// Supply the expected identities when the workload must use a previously reviewed source
    /// or output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<ModelSourceExpected>,
}
/// Persist before waiting on output. Never adopt another UID after this point.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProducerBinding {
    #[schemars(
        length(min = 1, max = 32),
        pattern(r"^(SnapshotPreparation|GraphSnapshot|TrainingStudy|TrainingRun|Model)$")
    )]
    pub kind: String,
    #[schemars(length(min = 1, max = 253))]
    pub name: String,
    #[schemars(length(min = 1, max = 128))]
    pub uid: String,
    #[schemars(pattern(r"^sha256:[0-9a-f]{64}$"))]
    pub intent_digest: String,
}
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GraphSnapshotSourceBinding {
    pub producer: ProducerBinding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<PublishedSnapshotReference>,
}
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ModelSourceBinding {
    pub producer: ProducerBinding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub training_run: Option<crate::TrainingRunReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<ProducedModelReference>,
}
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SourceBindings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_snapshot: Option<GraphSnapshotSourceBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelSourceBinding>,
}
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ModelOutputs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ProducedModelReference>,
}
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotPreparationOutputs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_snapshot: Option<PublishedSnapshotReference>,
}
