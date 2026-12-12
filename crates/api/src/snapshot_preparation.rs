//! Durable controller-driven preparation with explicit idempotent commands.
use std::collections::BTreeMap;

use kube::{CustomResource, KubeSchema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    ChildReference, Condition, ConnectorReference, Coverage, PinnedResourceReference,
    ResourceRequirements, SnapshotBuildReference, TableSnapshotSpec,
};

/// No credentials are embedded. Complete source configuration is bound by digest.
#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.snapshotSpec.data.tableRef.name == self.tableRef.name && self.snapshotSpec.data.expectedTableDigest == self.tableRef.semanticDigest && self.tableRef.uid != '' && self.tableRef.generation > 0 && self.connectionUid != '' && self.connectionGeneration > 0 && self.snapshotSpec.data.source.mode == 'ResolveCurrent'"
)]
#[x_kube(
    validation = "!has(self.reuseSnapshotRef) || (self.reuseSnapshotRef.apiVersion == 'data.prokrust.ai/v1beta1' && self.reuseSnapshotRef.kind == 'TableSnapshot' && self.reuseSnapshotRef.name != '' && self.reuseSnapshotRef.uid != '')"
)]
pub struct SnapshotPreparationTable {
    pub table_ref: PinnedResourceReference,
    #[x_kube(validation = "self.matches('^sha256:[0-9a-f]{64}$')")]
    pub table_spec_digest: String,
    pub connection_ref: ConnectorReference,
    pub connection_uid: String,
    pub connection_generation: i64,
    #[x_kube(validation = "self.matches('^sha256:[0-9a-f]{64}$')")]
    pub connection_spec_digest: String,
    #[x_kube(validation = "self.matches('^sha256:[0-9a-f]{64}$')")]
    pub connection_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_runtime_digest: Option<String>,
    pub snapshot_spec: TableSnapshotSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceRequirements>,
    /// Reuse is a reviewed immutable resource instance, never a name-only lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reuse_snapshot_ref: Option<ChildReference>,
    /// Exact retained publication selected by the immutable controller plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reuse_publication: Option<crate::PublishedSnapshotReference>,
}

/// Choose a graph and coverage interval. For each table alias, select a published snapshot or
/// configure a new build.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "data.prokrust.ai",
    version = "v1beta1",
    kind = "SnapshotPreparation",
    doc = "Coordinates the table and graph snapshots needed for a graph at the requested coverage.",
    plural = "snapshotpreparations",
    namespaced,
    status = "SnapshotPreparationStatus",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.outputs) || !has(oldSelf.status.outputs.graphSnapshot) || (has(self.status) && has(self.status.outputs) && has(self.status.outputs.graphSnapshot) && self.status.outputs.graphSnapshot == oldSelf.status.outputs.graphSnapshot)",
    validation = "self.spec.graphRef == oldSelf.spec.graphRef && self.spec.coverage == oldSelf.spec.coverage && self.spec.tables == oldSelf.spec.tables && self.spec.execution == oldSelf.spec.execution",
    validation = "!oldSelf.spec.control.cancelRequested || self.spec.control.cancelRequested",
    validation = "!has(oldSelf.spec.control.retry) || (has(self.spec.control.retry) && self.spec.control.retry.sequence >= oldSelf.spec.control.retry.sequence)",
    validation = "!has(oldSelf.spec.control.retry) || !has(self.spec.control.retry) || self.spec.control.retry.sequence != oldSelf.spec.control.retry.sequence || self.spec.control.retry == oldSelf.spec.control.retry",
    validation = "!has(self.spec.control.retry) || (has(oldSelf.spec.control.retry) ? (self.spec.control.retry.sequence == oldSelf.spec.control.retry.sequence || (self.spec.control.retry.sequence == oldSelf.spec.control.retry.sequence + 1 && has(oldSelf.status) && oldSelf.status.observedCommandSequence == oldSelf.spec.control.retry.sequence)) : self.spec.control.retry.sequence == 1)",
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase")
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotPreparationSpec {
    /// Selects the graph whose table aliases and relations determine the inputs for
    /// preparation.
    pub graph_ref: PreparationGraphReference,
    /// Sets the completeness interval for the preparation's table inputs. Set it to the
    /// interval required by downstream queries.
    pub coverage: Coverage,
    /// Choose how to obtain a snapshot for each graph table alias. Use an existing publication
    /// or request a new build for each alias.
    #[schemars(extend("minProperties" = 1, "maxProperties" = 64, "x-kubernetes-map-type" = "granular"))]
    pub tables: BTreeMap<String, SnapshotPreparationTableIntent>,
    /// Sets build concurrency, compute resources, and the retry policy. Adjust these when
    /// planning a preparation for a different workload.
    #[serde(default)]
    pub execution: SnapshotPreparationExecution,
    /// Groups commands for a running preparation. Use it to cancel work or retry identified
    /// failed steps.
    #[serde(default)]
    pub control: SnapshotPreparationControl,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "size(self.tables) > 0 && size(self.tables) <= 64 && self.tables.all(a, a.matches('^[a-zA-Z_][a-zA-Z0-9_]{0,62}$') && self.tables[a].snapshotSpec.data.coverage.completeThrough == self.coverage.completeThrough && has(self.tables[a].snapshotSpec.data.coverage.completeFrom) == has(self.coverage.completeFrom) && (!has(self.coverage.completeFrom) || self.tables[a].snapshotSpec.data.coverage.completeFrom == self.coverage.completeFrom)) && self.graphRef.uid != '' && self.graphRef.generation > 0"
)]
pub struct SnapshotPreparationPlan {
    #[schemars(pattern(r"^[a-z0-9][a-z0-9-]{7,63}$"))]
    pub request_id: String,
    pub graph_ref: PinnedResourceReference,
    #[x_kube(validation = "self.matches('^sha256:[0-9a-f]{64}$')")]
    pub graph_spec_digest: String,
    pub coverage: Coverage,
    #[schemars(extend("maxProperties" = 64))]
    pub tables: BTreeMap<String, SnapshotPreparationTable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_resources: Option<ResourceRequirements>,
}

#[derive(Clone, Debug, Default, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotPreparationControl {
    /// Set to `true` to request cancellation. Once requested, cancellation cannot be withdrawn.
    #[serde(default)]
    pub cancel_requested: bool,
    /// Requests a manual retry of selected failed builds. Inspect their names, UIDs, and
    /// attempt numbers before submitting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<SnapshotPreparationRetry>,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotPreparationRetry {
    /// Assign an identifier to this retry command. Keep it for a replay of the same command.
    #[schemars(length(min = 8, max = 64))]
    pub command_id: String,
    /// Start the first manual retry at 1. After the controller observes a command, increment by
    /// one for the next command.
    #[schemars(range(min = 1, max = 9007199254740991_u64))]
    pub sequence: u64,
    /// Lists the exact failed attempts to retry. Include only the failures covered by this
    /// command.
    #[schemars(length(min = 1, max = 65))]
    pub failed_build_refs: Vec<SnapshotBuildReference>,
    /// Set replacement compute resources for specific retries. Use a stable table alias as
    /// the key, or `$graph` for the graph step.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(extend("maxProperties" = 65))]
    pub resource_overrides: BTreeMap<String, ResourceRequirements>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum SnapshotPreparationPhase {
    WaitingForDependencies,
    Resolving,
    PreparingTables,
    PreparingGraph,
    Pending,
    Running,
    Ready,
    Failed,
    NeedsReview,
    Cancelling,
    Cancelled,
    Blocked,
}

/// Reservation is persisted before creating the child; retry increments only this ordinal.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotPreparationStep {
    /// Manual retry authority is scoped to this exact selected step and command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_retry_sequence: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<String>,
    #[schemars(range(min = 0, max = 32))]
    pub attempt: u32,
    pub snapshot_name: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_option"
    )]
    pub snapshot_ref: Option<ChildReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_build_ref: Option<SnapshotBuildReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_build_ref: Option<SnapshotBuildReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved_build_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved_request_digest: Option<String>,
    /// Exact launch recipe, retained until the child UID is acknowledged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved_build_request_ref: Option<crate::ArtifactReference>,
    pub phase: SnapshotPreparationPhase,
    #[serde(default)]
    pub reused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
}

/// Exact original-plan pin evidence. Missing observations are unavailable,
/// whereas differing observations require review; neither adopts replacement pins.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PreparationPinDiagnostic {
    pub kind: String,
    pub name: String,
    pub field: String,
    pub expected: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotPreparationStatus {
    /// Reference to the preparation plan the controller accepted. Use it when diagnosing a
    /// change in pinned inputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_plan_ref: Option<crate::ArtifactReference>,
    /// Published output references. Use these to select a result by identity after the workload
    /// succeeds.
    #[serde(default)]
    pub outputs: crate::SnapshotPreparationOutputs,
    /// Resource generation evaluated by the controller. Compare it with metadata.generation to
    /// check whether the status covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    /// Current stage reported by the controller. Use the conditions or failure details to
    /// diagnose why progress stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<SnapshotPreparationPhase>,
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Preparation steps keyed by graph table alias. Inspect the relevant entry when one input
    /// is blocked.
    #[serde(default)]
    #[schemars(extend("maxProperties" = 64))]
    pub tables: BTreeMap<String, SnapshotPreparationStep>,
    /// Progress of the preparation’s graph build step. Inspect the published output for the
    /// final graph snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_snapshot: Option<SnapshotPreparationStep>,
    /// Identifies the preparation problem. Inspect the affected step and any pin diagnostic for
    /// its expected and observed inputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
    /// Sequence of the last retry command acknowledged by the controller. Check it before
    /// submitting the next sequence.
    #[serde(default)]
    pub observed_command_sequence: u64,
    /// Most recent retry command acknowledged by the controller. Match it with the submitted
    /// retry identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_command_id: Option<String>,
    /// Current mismatch or missing observation for a pinned resource. Check the field, expected
    /// value, and observed value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_diagnostic: Option<PreparationPinDiagnostic>,
    /// Retained after recovery so the last exact mismatch remains explainable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pin_mismatch: Option<PreparationPinDiagnostic>,
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PreparationGraphReference {
    /// Use the workspace name of the Graph to prepare.
    #[schemars(length(min = 1, max = 253))]
    pub name: String,
    /// Optionally pins the graph identity that you reviewed. Supply these checks when the name
    /// could resolve to a different graph or definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<ExpectedGraphDefinition>,
}
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExpectedGraphDefinition {
    /// Use the Graph's Kubernetes UID when preparation must use a particular resource instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 128))]
    pub uid: Option<String>,
    /// Use the Graph's published semantic digest when preparation must use a particular
    /// definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(pattern(r"^sha256:[0-9a-f]{64}$"))]
    pub semantic_digest: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PreparationSnapshotReference {
    /// Use the name of the published TableSnapshot in the workspace.
    #[schemars(length(min = 1, max = 253))]
    pub name: String,
    /// Pins the identity of the snapshot selected for reuse. Supply the expected values from
    /// the published snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<crate::ExpectedSnapshotIdentity>,
}
#[derive(Clone, Debug, Default, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotPreparationSnapshotTemplate {
    /// Overrides the shared compute resources for this alias. Use a larger allocation for an
    /// unusually large table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceRequirements>,
}
#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "has(self.snapshotRef) != has(self.snapshotTemplate)")]
#[x_kube(validation = "!has(self.snapshotRef) || self.snapshotRef != null")]
#[x_kube(validation = "!has(self.snapshotTemplate) || self.snapshotTemplate != null")]
pub struct SnapshotPreparationTableIntent {
    /// Overrides the shared execution placement for a new snapshot build of this table
    /// alias. Use a snapshotTable template for a table that needs a distinct node pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Selects an existing TableSnapshot to reuse for this alias. Use it when the required
    /// snapshot has already been published.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_option"
    )]
    pub snapshot_ref: Option<PreparationSnapshotReference>,
    /// Requests a new snapshot for this alias. An empty template uses the preparation's
    /// table-build settings.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_option"
    )]
    pub snapshot_template: Option<SnapshotPreparationSnapshotTemplate>,
}
#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotPreparationExecution {
    /// Selects the shared placement template for snapshot builds that have no more specific
    /// override. The template must allow each snapshot role that uses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Overrides the shared template for the graph snapshot build. Use a snapshotGraph
    /// template when combining the tables needs a different node pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Bounds how many table builds can run at once. Reduce it when capacity or source quotas
    /// limit parallel work.
    #[serde(default = "default_table_concurrency")]
    #[schemars(range(min = 1, max = 64))]
    pub max_concurrent_table_builds: u32,
    /// Sets the compute resources for table builds. Use these shared settings when several
    /// inputs have similar requirements.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_resources: Option<ResourceRequirements>,
    /// Sets the compute resources for the graph build. Increase its memory allocation if
    /// constructing the graph requires more memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_resources: Option<ResourceRequirements>,
    /// Controls automatic build attempts for a preparation. Configure it when a failed step can
    /// recover on retry.
    #[serde(default)]
    pub retry_policy: SnapshotPreparationRetryPolicy,
}
fn default_table_concurrency() -> u32 {
    4
}
fn default_max_attempts() -> u32 {
    3
}
impl Default for SnapshotPreparationExecution {
    fn default() -> Self {
        Self {
            placement_template_ref: None,
            graph_placement_template_ref: None,
            max_concurrent_table_builds: 4,
            table_resources: None,
            graph_resources: None,
            retry_policy: SnapshotPreparationRetryPolicy::default(),
        }
    }
}
#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotPreparationRetryPolicy {
    /// Caps attempts per step, including the first. Set it to 1 when an automatic retry is
    /// unsuitable.
    #[serde(default = "default_max_attempts")]
    #[schemars(range(min = 1, max = 32))]
    pub max_attempts: u32,
}
impl Default for SnapshotPreparationRetryPolicy {
    fn default() -> Self {
        Self { max_attempts: 3 }
    }
}
/// Structural validation shared by admission, operator and advisory previews.
/// Graph alias closure is checked only after the graph is available.
pub fn validate_snapshot_preparation_spec(spec: &SnapshotPreparationSpec) -> Result<(), String> {
    let parse_time = |value: &str| -> Result<k8s_openapi::jiff::Timestamp, String> {
        let timestamp = value
            .parse::<k8s_openapi::jiff::Timestamp>()
            .map_err(|_| "coverage requires valid UTC timestamps".to_owned())?;
        if value != timestamp.to_string() {
            return Err("coverage timestamps must use canonical UTC precision".into());
        }
        Ok(timestamp)
    };
    let through = parse_time(&spec.coverage.complete_through)?;
    if spec
        .coverage
        .complete_from
        .as_deref()
        .map(parse_time)
        .transpose()?
        .is_some_and(|from| from >= through)
    {
        return Err("coverage completeFrom must precede completeThrough".into());
    }
    if spec.graph_ref.name.is_empty() || spec.tables.is_empty() || spec.tables.len() > 64 {
        return Err("graphRef and 1–64 explicit table aliases are required".into());
    }
    if !(1..=64).contains(&spec.execution.max_concurrent_table_builds)
        || !(1..=32).contains(&spec.execution.retry_policy.max_attempts)
    {
        return Err("preparation concurrency or attempt limit is invalid".into());
    }
    for (alias, table) in &spec.tables {
        if alias.is_empty()
            || alias.len() > 63
            || !alias
                .bytes()
                .enumerate()
                .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
        {
            return Err(format!("invalid table alias {alias}"));
        }
        if table.snapshot_ref.is_some() == table.snapshot_template.is_some() {
            return Err(format!(
                "{alias} requires exactly one snapshotRef or snapshotTemplate"
            ));
        }
        if table.snapshot_ref.as_ref().is_some_and(|r| {
            r.name.is_empty()
                || r.expected
                    .as_ref()
                    .is_some_and(|e| e.artifact_digest.is_some() != e.data_identity.is_some())
        }) {
            return Err(format!("{alias} has an invalid snapshot reference"));
        }
    }
    Ok(())
}

fn non_null_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[cfg(test)]
mod intent_tests {
    use super::*;
    use serde_json::json;
    fn spec() -> serde_json::Value {
        json!({"graphRef":{"name":"g"},"coverage":{"completeThrough":"2026-11-08T00:00:00Z"},"tables":{"orders":{"snapshotTemplate":{}}}})
    }
    #[test]
    fn defaults_never_choose_creation() {
        let value: SnapshotPreparationSpec = serde_json::from_value(spec()).unwrap();
        validate_snapshot_preparation_spec(&value).unwrap();
        assert_eq!(value.execution.max_concurrent_table_builds, 4);
        assert_eq!(value.execution.retry_policy.max_attempts, 3);
        for choice in [
            json!({}),
            json!({"snapshotRef":{"name":"s"},"snapshotTemplate":{}}),
        ] {
            let mut v = spec();
            v["tables"]["orders"] = choice;
            let parsed: SnapshotPreparationSpec = serde_json::from_value(v).unwrap();
            assert!(validate_snapshot_preparation_spec(&parsed).is_err());
        }
    }
    #[test]
    fn coverage_requires_valid_canonical_utc_order() {
        for (from, through) in [
            (None, "garbage"),
            (None, "2026-11-08T00:00:00+00:00"),
            (None, "2026-02-30T00:00:00Z"),
            (Some("2026-11-08T00:00:00Z"), "2026-11-08T00:00:00Z"),
        ] {
            let mut value = spec();
            value["coverage"]["completeThrough"] = json!(through);
            if let Some(from) = from {
                value["coverage"]["completeFrom"] = json!(from);
            }
            let parsed: SnapshotPreparationSpec = serde_json::from_value(value).unwrap();
            assert!(validate_snapshot_preparation_spec(&parsed).is_err());
        }
        let mut value = spec();
        value["coverage"]["completeFrom"] = json!("2026-11-08T00:00:00Z");
        value["coverage"]["completeThrough"] = json!("2026-11-08T00:00:00.1Z");
        let parsed: SnapshotPreparationSpec = serde_json::from_value(value).unwrap();
        validate_snapshot_preparation_spec(&parsed).unwrap();
    }
    #[test]
    fn null_and_removed_fields_are_rejected() {
        for choice in [
            json!({"snapshotRef":null,"snapshotTemplate":{}}),
            json!({"snapshotTemplate":null}),
            json!({"snapshotTemplate":{},"resources":{}}),
        ] {
            let mut v = spec();
            v["tables"]["orders"] = choice;
            assert!(serde_json::from_value::<SnapshotPreparationSpec>(v).is_err());
        }
        let mut v = spec();
        v["plan"] = json!({});
        assert!(serde_json::from_value::<SnapshotPreparationSpec>(v).is_err());
    }
}
