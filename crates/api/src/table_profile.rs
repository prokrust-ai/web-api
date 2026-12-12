//! Durable platform-owned source profiling. No TableSnapshot is created.
use kube::{CustomResource, KubeSchema};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// The Web API records the accepted profiling request and its identity here. Start a new
/// profile to use different inputs.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "data.prokrust.ai",
    version = "v1beta1",
    kind = "TableProfile",
    doc = "Tracks a request to profile source data, including the execution state and reported results.",
    plural = "tableprofiles",
    namespaced,
    status = "TableProfileStatus",
    validation = "self.spec == oldSelf.spec",
    printcolumn(name = "State", type_ = "string", json_path = ".status.state")
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TableProfileSpec {
    /// The Web API records the workspace's Kubernetes UID. It distinguishes profiles from
    /// different instances of a namespace with the same name.
    pub workspace_uid: String,
    /// The Web API binds the operation to the workspace UID and caller identity. Inspect this
    /// digest when matching an existing request to its caller.
    pub scope_digest: String,
    /// The Web API hashes the canonical request and its scope. Inspect the digest when
    /// diagnosing a retry with a different request body.
    pub body_digest: String,
    /// The Web API records when the request's idempotency key expires. Check this time when
    /// replaying a profile request.
    pub idempotency_expires_at: String,
    /// The Web API records the accepted reference time. Use it to identify when the service
    /// established the profile's point of reference.
    pub reference_time: String,
    /// The Web API stores the canonical `StartTableProfile` request as ProtoJSON without
    /// secrets. Inspect it to see the submitted scope and options.
    #[schemars(extend("x-kubernetes-preserve-unknown-fields" = true))]
    pub request: BTreeMap<String, Value>,
    /// The Web API records the admitted resources and execution settings. The platform
    /// verifies these identities before planning source work.
    #[schemars(extend("x-kubernetes-preserve-unknown-fields" = true))]
    pub execution: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Default, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TableProfileStatus {
    /// State recorded for the profile. Inspect the result on success or the failure details on
    /// an unsuccessful run.
    #[serde(default)]
    pub state: String,
    /// Source usage recorded for this profile. Inspect it when investigating a request budget
    /// or an incomplete scan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-kubernetes-preserve-unknown-fields" = true))]
    pub accounting: Option<BTreeMap<String, Value>>,
    /// Reference to the published result when available. Inspect the artifact to retrieve the
    /// completed output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-kubernetes-preserve-unknown-fields" = true))]
    pub result: Option<BTreeMap<String, Value>>,
    /// Recorded failure details. Inspect the reason and message to locate the failed operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-kubernetes-preserve-unknown-fields" = true))]
    pub failure: Option<BTreeMap<String, Value>>,
    /// Time the controller recorded the terminal outcome. Use it with the start time to
    /// determine elapsed execution time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    /// Reports whether cleanup has finished. A terminal outcome can be visible before all
    /// resources have been released.
    #[serde(default)]
    pub cleanup_complete: bool,
    /// Marks retained profiling history for collection after its retention period. Inspect it
    /// if an older result is no longer available.
    #[serde(default)]
    pub history_expired: bool,
    /// Immutable operation progress references; credentials never belong here.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(extend("x-kubernetes-preserve-unknown-fields" = true))]
    pub execution: BTreeMap<String, Value>,
}
