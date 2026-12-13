//! Caller-authorized, identity-pinned deletion. Reference inventory is advisory:
//! normal Kubernetes DELETE is atomic for the target UID/version, not its users.
use crate::{
    kubernetes::{Kind, api, kube_error, project, validate_identity},
    proto::prokrust::api::v1alpha1::{
        DeleteResourceRequest, DeleteResourceResponse, ResourceReference, ReviewDeletionRequest,
        ReviewDeletionResponse, StudyChildDeletionReview,
    },
};
use connectrpc::{ConnectError, ErrorCode};
use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
};
use kube::{
    Api, Client,
    api::{DeleteParams, ListParams, Preconditions, PropagationPolicy},
    core::DynamicObject,
};
use serde_json::Value;
use std::time::Duration;
const TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const MAX_INVENTORY: usize = 10_000;
const KINDS: &[(&str, Kind, &str)] = &[
    ("SnapshotBuild", Kind::SnapshotBuild, "snapshotbuilds"),
    ("ArtifactStore", Kind::ArtifactStore, "artifactstores"),
    ("ProkrustPolicy", Kind::ProkrustPolicy, "prokrustpolicies"),
    ("BallistaCluster", Kind::BallistaCluster, "ballistaclusters"),
    ("Table", Kind::Table, "tables"),
    ("Graph", Kind::Graph, "graphs"),
    ("TableSnapshot", Kind::TableSnapshot, "tablesnapshots"),
    ("GraphSnapshot", Kind::GraphSnapshot, "graphsnapshots"),
    (
        "PredictionQuery",
        Kind::PredictionQuery,
        "predictionqueries",
    ),
    ("TrainingRun", Kind::TrainingRun, "trainingruns"),
    ("TrainingStudy", Kind::TrainingStudy, "trainingstudies"),
    ("Model", Kind::Model, "models"),
    ("PredictionRun", Kind::PredictionRun, "predictionruns"),
    (
        "InferenceEndpoint",
        Kind::InferenceEndpoint,
        "inferenceendpoints",
    ),
    (
        "SnapshotPreparation",
        Kind::SnapshotPreparation,
        "snapshotpreparations",
    ),
];
fn err(code: ErrorCode, message: &str) -> ConnectError {
    ConnectError::new(code, message)
}
pub(crate) fn kind(value: &str) -> Result<(Kind, &'static str), ConnectError> {
    KINDS
        .iter()
        .find(|(name, _, _)| *name == value)
        .map(|(_, k, r)| (*k, *r))
        .ok_or_else(|| err(ErrorCode::InvalidArgument, "Unsupported resource kind"))
}
fn singleton(name: &str) -> bool {
    matches!(name, "ProkrustPolicy" | "ArtifactStore" | "BallistaCluster")
}
fn matches_ref(value: &Value, actual_kind: &str, target_kind: &str, name: &str, uid: &str) -> bool {
    actual_kind == target_kind
        && value.get("name").and_then(Value::as_str) == Some(name)
        && value
            .get("uid")
            .or_else(|| value.pointer("/expected/uid"))
            .and_then(Value::as_str)
            .is_none_or(|u| u == uid)
}
fn connection_ref(value: &Value, target_kind: &str, name: &str, uid: &str) -> bool {
    matches_ref(
        value,
        value
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("S3Connection"),
        target_kind,
        name,
        uid,
    )
}
fn source_ref(value: &Value, target_kind: &str, name: &str, uid: &str) -> bool {
    value["kind"].as_str() == Some(target_kind)
        && value["name"].as_str() == Some(name)
        && value
            .pointer("/expected/producerUid")
            .and_then(Value::as_str)
            .is_none_or(|expected| expected == uid)
}
// A retained artifact replaces producer history as the execution dependency.
// Until that exact output is bound, the consumer still needs its original producer.
fn typed_input_ref(
    source: &Value,
    binding: &Value,
    artifact_kind: &str,
    target_kind: &str,
    name: &str,
    uid: &str,
) -> bool {
    let output = &binding["output"];
    if matches_ref(output, artifact_kind, target_kind, name, uid) {
        return true;
    }
    let producer = &binding["producer"];
    if producer["kind"] == source["kind"]
        && producer["name"] == source["name"]
        && producer["uid"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    {
        let exact_output = ["name", "uid"]
            .into_iter()
            .all(|key| output[key].as_str().is_some_and(|value| !value.is_empty()))
            && output["artifactDigest"].as_str().is_some_and(|digest| {
                prokrust_contracts::validate_sha256_digest(digest, "artifactDigest").is_ok()
            })
            && (artifact_kind != "GraphSnapshot"
                || output["dataIdentity"].as_str().is_some_and(|digest| {
                    prokrust_contracts::validate_sha256_digest(digest, "dataIdentity").is_ok()
                }));
        if exact_output && source["kind"].as_str() != Some(artifact_kind) {
            return false;
        }
        return producer["kind"].as_str() == Some(target_kind)
            && matches_ref(producer, target_kind, target_kind, name, uid);
    }
    source_ref(source, target_kind, name, uid)
}
fn released_build(object: &DynamicObject) -> bool {
    object.metadata.generation.is_some()
        && object.data["status"]["observedGeneration"].as_i64() == object.metadata.generation
        && matches!(
            object.data["status"]["phase"].as_str(),
            Some("Succeeded" | "Failed" | "Cancelled")
        )
        && object.data["status"]["cleanup"] == "Clean"
}
// Explicit schema paths avoid treating an output backreference (for example
// TrainingRun.status.outputs.model) as an input and creating undeletable cycles.
fn references(
    object: &DynamicObject,
    source_kind: &str,
    target_kind: &str,
    name: &str,
    uid: &str,
) -> bool {
    if target_kind == "SnapshotPreparation" && source_kind == "SnapshotBuild" {
        let origin = &object.data["spec"]["request"]["preparation"];
        return origin["name"] == name && origin["uid"] == uid && !released_build(object);
    }
    if matches!(
        target_kind,
        "S3Connection" | "GCSConnection" | "BigQueryConnection" | "CatalogConnection"
    ) && matches!(
        source_kind,
        "TableSnapshot"
            | "GraphSnapshot"
            | "TrainingRun"
            | "TrainingStudy"
            | "PredictionRun"
            | "SnapshotPreparation"
    ) {
        // Frozen execution artifacts may retain a source after a mutable Table
        // changes its connection. Without an authoritative artifact index,
        // retain connections conservatively while any execution is active.
        let status = &object.data["status"];
        let current = status["observedGeneration"].as_i64() == object.metadata.generation;
        let terminal = status["phase"]
            .as_str()
            .is_some_and(|phase| matches!(phase, "Succeeded" | "Failed" | "Cancelled"));
        if !current || !terminal {
            return true;
        }
    }
    let spec = &object.data["spec"];
    if matches!(
        source_kind,
        "TrainingRun" | "TrainingStudy" | "PredictionRun" | "InferenceEndpoint"
    ) {
        let bindings = &object.data["status"]["sourceBindings"];
        let input = if source_kind == "TrainingStudy" {
            &spec["template"]
        } else {
            spec
        };
        for (source_key, binding_key, artifact_kind) in [
            ("graphSnapshotSource", "graphSnapshot", "GraphSnapshot"),
            ("modelSource", "model", "Model"),
        ] {
            if typed_input_ref(
                &input[source_key],
                &bindings[binding_key],
                artifact_kind,
                target_kind,
                name,
                uid,
            ) {
                return true;
            }
        }
    }
    let r = |path: &str, expected: &str| {
        spec.pointer(path)
            .is_some_and(|v| matches_ref(v, expected, target_kind, name, uid))
    };
    let default_target = name == "default";
    if default_target && target_kind == "ProkrustPolicy" && source_kind != "ProkrustPolicy" {
        return true;
    }
    if default_target
        && target_kind == "ArtifactStore"
        && matches!(
            source_kind,
            "BallistaCluster"
                | "Table"
                | "Graph"
                | "PredictionQuery"
                | "TableSnapshot"
                | "GraphSnapshot"
                | "TrainingRun"
                | "TrainingStudy"
                | "Model"
                | "PredictionRun"
                | "InferenceEndpoint"
                | "SnapshotPreparation"
        )
    {
        return true;
    }
    if default_target
        && target_kind == "BallistaCluster"
        && matches!(
            source_kind,
            "TableSnapshot"
                | "GraphSnapshot"
                | "TrainingRun"
                | "TrainingStudy"
                | "PredictionRun"
                | "SnapshotPreparation"
        )
    {
        return true;
    }
    match source_kind {
        "Table" => connection_ref(&spec["source"]["connectionRef"], target_kind, name, uid),
        "BigQueryConnection" => {
            connection_ref(&spec["stagingConnectionRef"], target_kind, name, uid)
        }
        "BallistaCluster" => r("/artifactStoreRef", "ArtifactStore"),
        "Graph" => spec["tables"].as_object().is_some_and(|tables| {
            tables
                .values()
                .any(|table| matches_ref(&table["tableRef"], "Table", target_kind, name, uid))
        }),
        "TableSnapshot" => r("/data/tableRef", "Table"),
        "SnapshotBuild" => {
            object
                .data
                .pointer("/spec/request/snapshotRef/kind")
                .and_then(Value::as_str)
                == Some(target_kind)
                && r("/request/snapshotRef", target_kind)
                && !released_build(object)
        }
        "GraphSnapshot" => {
            r("/data/graphRef", "Graph")
                || spec["data"]["tableSnapshots"]
                    .as_object()
                    .is_some_and(|tables| {
                        tables.values().any(|reference| {
                            matches_ref(reference, "TableSnapshot", target_kind, name, uid)
                        })
                    })
        }
        "PredictionQuery" => r("/graphRef", "Graph"),
        "TrainingRun" => r("/queryRef", "PredictionQuery"),
        "TrainingStudy" => {
            r("/template/queryRef", "PredictionQuery")
                || object.data["status"]["trials"]
                    .as_array()
                    .is_some_and(|trials| {
                        trials.iter().any(|trial| {
                            matches_ref(
                                &trial["trainingRun"],
                                "TrainingRun",
                                target_kind,
                                name,
                                uid,
                            ) || matches_ref(&trial["modelRef"], "Model", target_kind, name, uid)
                        })
                    })
        }
        "Model" => r("/trainingRunRef", "TrainingRun"),
        "PredictionRun" => {
            r("/queryRef", "PredictionQuery")
                || connection_ref(
                    &spec["output"]["destination"]["connectionRef"],
                    target_kind,
                    name,
                    uid,
                )
        }
        "InferenceEndpoint" => {
            matches_ref(
                &object.data["status"]["resolved"]["modelRef"],
                "Model",
                target_kind,
                name,
                uid,
            ) || matches_ref(
                &object.data["status"]["resolved"]["graphSnapshotRef"],
                "GraphSnapshot",
                target_kind,
                name,
                uid,
            )
        }
        "SnapshotPreparation" => {
            r("/graphRef", "Graph")
                || spec["tables"].as_object().is_some_and(|tables| {
                    tables.values().any(|table| {
                        matches_ref(
                            &table["snapshotRef"],
                            "TableSnapshot",
                            target_kind,
                            name,
                            uid,
                        )
                    })
                })
        }
        "ProkrustPolicy" => {
            (target_kind == "BallistaCluster" && spec["ballista"]["clusterName"] == name)
                || (target_kind == "S3Connection"
                    && spec["authorization"]["connections"]["rules"]
                        .as_array()
                        .is_some_and(|rules| {
                            rules.iter().any(|rule| rule["connectionName"] == name)
                        }))
                || (target_kind == "CatalogConnection"
                    && spec["authorization"]["connections"]["catalogRules"]
                        .as_array()
                        .is_some_and(|rules| {
                            rules.iter().any(|rule| rule["connectionName"] == name)
                        }))
                || spec["authorization"]["connections"]["gcpRules"]
                    .as_array()
                    .is_some_and(|rules| {
                        rules.iter().any(|rule| {
                            rule["connectionKind"] == target_kind && rule["connectionName"] == name
                        })
                    })
        }
        _ => false,
    }
}
// Inventory only kinds with possible input edges. A namespaced singleton uses
// exact GET, so a caller with named policy read does not need policy LIST.
fn consumer_kinds(target: &str) -> Vec<(&'static str, Kind)> {
    KINDS
        .iter()
        .filter(|(source, _, _)| match target {
            "ProkrustPolicy" => *source != "ProkrustPolicy",
            "ArtifactStore" => matches!(
                *source,
                "BallistaCluster"
                    | "Table"
                    | "Graph"
                    | "PredictionQuery"
                    | "TableSnapshot"
                    | "GraphSnapshot"
                    | "TrainingRun"
                    | "TrainingStudy"
                    | "Model"
                    | "PredictionRun"
                    | "InferenceEndpoint"
                    | "SnapshotPreparation"
            ),
            "BallistaCluster" => matches!(
                *source,
                "ProkrustPolicy"
                    | "TableSnapshot"
                    | "GraphSnapshot"
                    | "TrainingRun"
                    | "TrainingStudy"
                    | "PredictionRun"
                    | "SnapshotPreparation"
            ),
            "S3Connection" | "GCSConnection" | "BigQueryConnection" | "CatalogConnection" => {
                matches!(
                    *source,
                    "ProkrustPolicy"
                        | "ArtifactStore"
                        | "Table"
                        | "SnapshotPreparation"
                        | "BigQueryConnection"
                        | "TableSnapshot"
                        | "GraphSnapshot"
                        | "TrainingRun"
                        | "TrainingStudy"
                        | "PredictionRun"
                )
            }
            "Table" => matches!(*source, "Graph" | "TableSnapshot" | "SnapshotPreparation"),
            "Graph" => matches!(
                *source,
                "GraphSnapshot" | "PredictionQuery" | "SnapshotPreparation"
            ),
            "TableSnapshot" => matches!(
                *source,
                "GraphSnapshot" | "SnapshotPreparation" | "SnapshotBuild"
            ),
            "GraphSnapshot" => matches!(
                *source,
                "TrainingRun"
                    | "TrainingStudy"
                    | "PredictionRun"
                    | "InferenceEndpoint"
                    | "SnapshotBuild"
            ),
            "PredictionQuery" => {
                matches!(*source, "TrainingRun" | "TrainingStudy" | "PredictionRun")
            }
            "TrainingRun" => matches!(
                *source,
                "Model" | "TrainingStudy" | "PredictionRun" | "InferenceEndpoint"
            ),
            "TrainingStudy" => matches!(*source, "PredictionRun" | "InferenceEndpoint"),
            "Model" => matches!(
                *source,
                "TrainingStudy" | "PredictionRun" | "InferenceEndpoint"
            ),
            "SnapshotPreparation" => matches!(
                *source,
                "SnapshotBuild"
                    | "TrainingRun"
                    | "TrainingStudy"
                    | "PredictionRun"
                    | "InferenceEndpoint"
            ),
            _ => false,
        })
        .map(|(name, kind, _)| (*name, *kind))
        .collect()
}
pub(crate) async fn allowed(
    client: Client,
    namespace: &str,
    resource: &str,
    name: &str,
) -> Option<bool> {
    allowed_verb(client, namespace, resource, name, "delete").await
}
pub(crate) async fn allowed_verb(
    client: Client,
    namespace: &str,
    resource: &str,
    name: &str,
    verb: &str,
) -> Option<bool> {
    let (_, kind, _) = KINDS.iter().find(|(_, _, plural)| *plural == resource)?;
    let identity = kind.resource();
    let review = SelfSubjectAccessReview {
        spec: SelfSubjectAccessReviewSpec {
            resource_attributes: Some(ResourceAttributes {
                group: Some(identity.group),
                version: Some(identity.version),
                resource: Some(resource.into()),
                verb: Some(verb.into()),
                name: Some(name.into()),
                namespace: Some(namespace.into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let result = tokio::time::timeout(
        TIMEOUT,
        Api::<SelfSubjectAccessReview>::all(client).create(&Default::default(), &review),
    )
    .await
    .ok()?
    .ok()?
    .status?;
    if result.evaluation_error.is_some_and(|s| !s.is_empty()) {
        None
    } else {
        Some(result.allowed && !result.denied.unwrap_or(false))
    }
}
pub(crate) fn inventory_error(error: kube::Error) -> ConnectError {
    if matches!(&error,kube::Error::Api(e) if e.code==403) {
        err(
            ErrorCode::PermissionDenied,
            "Cannot read complete dependency inventory with this identity; deletion is unavailable",
        )
    } else {
        kube_error(error)
    }
}
async fn list_dependants(
    client: Client,
    namespace: &str,
    target_kind: &str,
    name: &str,
    uid: &str,
) -> Result<Vec<ResourceReference>, ConnectError> {
    let mut result = Vec::new();
    let mut inspected = 0;
    for (kind_name, kind) in consumer_kinds(target_kind) {
        let scoped = api(client.clone(), namespace, kind);
        if singleton(kind_name) {
            if let Some(object) = scoped.get_opt("default").await.map_err(inventory_error)?
                && references(&object, kind_name, target_kind, name, uid)
            {
                result.push(ResourceReference {
                    kind: kind_name.into(),
                    name: "default".into(),
                    uid: object.metadata.uid.unwrap_or_default(),
                    ..Default::default()
                });
            }
            continue;
        }
        let mut continuation: Option<String> = None;
        loop {
            let mut params = ListParams::default().limit(100);
            if let Some(token) = &continuation {
                params = params.continue_token(token);
            }
            let page = scoped.list(&params).await.map_err(inventory_error)?;
            inspected += page.items.len();
            if inspected > MAX_INVENTORY {
                return Err(err(
                    ErrorCode::ResourceExhausted,
                    "Dependency inventory exceeds the bounded review limit; use an administrator-reviewed deletion workflow",
                ));
            }
            for object in page.items {
                if object.metadata.uid.as_deref() == Some(uid) {
                    continue;
                }
                if references(&object, kind_name, target_kind, name, uid) {
                    result.push(ResourceReference {
                        kind: kind_name.into(),
                        name: object.metadata.name.unwrap_or_default(),
                        uid: object.metadata.uid.unwrap_or_default(),
                        ..Default::default()
                    });
                }
            }
            continuation = page.metadata.continue_.filter(|s| !s.is_empty());
            if continuation.is_none() {
                break;
            }
        }
    }
    Ok(result)
}
// Snapshot controllers own orderly Workflow shutdown. Background propagation lets
// their finalizer finish before native garbage collection removes runtime history.
// Artifact bytes in object storage are outside Kubernetes ownership deletion.
fn background_kind(kind: &str) -> bool {
    matches!(
        kind,
        "TableSnapshot" | "GraphSnapshot" | "TrainingRun" | "PredictionRun"
    )
}
fn resume_orphan_deletion(object: &DynamicObject, kind: &str) -> bool {
    background_kind(kind)
        && object.metadata.deletion_timestamp.is_some()
        && object
            .metadata
            .deletion_grace_period_seconds
            .is_none_or(|seconds| seconds == 0)
        && object.metadata.finalizers.as_ref().is_some_and(|values| {
            values
                .iter()
                .filter(|value| value.as_str() == "orphan")
                .count()
                == 1
                && !values.iter().any(|value| value == "foregroundDeletion")
        })
}
fn propagation(kind: &str) -> PropagationPolicy {
    if background_kind(kind) {
        PropagationPolicy::Background
    } else {
        PropagationPolicy::Orphan
    }
}
fn retention_notice(kind: &str) -> String {
    if kind == "PredictionQuery" {
        return "Query deletion uses orphan propagation and requires an explicit cascade when dependants exist. Explicit cascade cancels active work and removes the reviewed records and their execution Workflows. Shared snapshots, source data and externally stored artifacts are retained.".into();
    }
    let propagation = if background_kind(kind) {
        "Execution deletion requests background propagation: controller finalizers govern shutdown, then Kubernetes may remove owned execution Workflows and runtime history."
    } else {
        "Deletion requests orphan propagation; existing controllers may clean execution Workflows and runtime history before removing their finalizers."
    };
    let preparation = if kind == "SnapshotPreparation" {
        " Preparation history deletion preserves snapshots and completed build history. Active associated builds must finish cancellation first."
    } else {
        ""
    };
    format!(
        "Dependency inventory is a best-effort review, not a lock: new references can appear concurrently. Deletion atomically checks this resource UID and version. {propagation} Finalizers are never bypassed.{preparation} Stored artifact objects are retained; this operation does not delete object-storage bytes."
    )
}
fn blocked(object: &DynamicObject, kind: &str) -> Option<&'static str> {
    if crate::setup::managed(&object.metadata) {
        return Some(
            "Resource is managed by Helm or GitOps; delete it through its owning configuration",
        );
    }
    if object.metadata.deletion_timestamp.is_some() {
        if resume_orphan_deletion(object, kind) {
            // First native DELETE can advance generation without changing spec;
            // observedGeneration may legitimately remain at its terminal value.
            // Resume still requires caller DELETE permission and full dependency
            // review below; only native propagation is changed by normal DELETE.
            return None;
        }
        return Some("Deletion is already in progress; finalizers remain controller-owned");
    }
    // These long-running direct runtimes do not yet expose a reviewed drain and
    // retirement contract. Orphaning their Deployments would leave compute alive.
    if matches!(kind, "BallistaCluster" | "InferenceEndpoint") {
        return Some(
            "UI deletion is unavailable for direct runtimes until a drain-and-retirement operation can cleanly stop their scheduler/executor or serving workloads",
        );
    }
    if kind == "TrainingStudy" {
        return object.data.pointer("/status/pendingTrial").filter(|v| !v.is_null()).map(|_| {
            "A Study child creation reservation is unresolved. Wait for its exact result before deletion"
        });
    }
    if matches!(
        kind,
        "TrainingRun"
            | "PredictionRun"
            | "TableSnapshot"
            | "GraphSnapshot"
            | "SnapshotPreparation"
            | "SnapshotBuild"
    ) {
        let status = &object.data["status"];
        let current = status["observedGeneration"].as_i64() == object.metadata.generation;
        let terminal = status["phase"].as_str().is_some_and(|p| {
            matches!(p, "Succeeded" | "Failed" | "Cancelled")
                || (matches!(
                    kind,
                    "SnapshotPreparation" | "TableSnapshot" | "GraphSnapshot"
                ) && matches!(p, "Ready" | "NeedsReview"))
        });
        if !current || !terminal {
            return Some(
                "Cancel running work and wait for current terminal status before deleting its record. Snapshot preparation must finish or reach a review-required state first",
            );
        }
    }
    None
}
pub(crate) async fn review(
    client: Client,
    req: ReviewDeletionRequest,
) -> Result<ReviewDeletionResponse, ConnectError> {
    validate_identity(&req.namespace, &req.name)?;
    if req.uid.is_empty() {
        return Err(err(ErrorCode::InvalidArgument, "uid is required"));
    }
    let (kind, plural) = kind(&req.kind)?;
    let object = api(client.clone(), &req.namespace, kind)
        .get(&req.name)
        .await
        .map_err(kube_error)?;
    if object.metadata.uid.as_deref() != Some(req.uid.as_str()) {
        return Err(err(ErrorCode::Aborted, "Resource identity changed"));
    }
    let permission = allowed(client.clone(), &req.namespace, plural, &req.name).await;
    let mut reason = blocked(&object, &req.kind).unwrap_or("").to_string();
    let mut dependants = Vec::new();
    let mut query_cascade = None;
    if req.kind == "PredictionQuery" && permission == Some(true) && reason.is_empty() {
        // Ordinary removal and cascade authorization are independent. A fully
        // reviewed query with children is eligible only for the latter.
        match tokio::time::timeout(
            TIMEOUT,
            crate::query_deletion::review(client.clone(), &req.namespace, &object),
        )
        .await
        {
            Ok(Ok(value)) => {
                dependants = value.children.clone();
                for blocker in &value.blockers {
                    if !dependants.iter().any(|item| item.uid == blocker.uid) {
                        dependants.push(blocker.clone());
                    }
                }
                if !dependants.is_empty() {
                    reason = if value.allowed {
                        "This query has dependants. Review them before choosing cascade deletion."
                            .into()
                    } else {
                        value.reason.clone()
                    };
                    query_cascade = Some(value);
                }
            }
            Ok(Err(error)) => {
                reason = error
                    .message
                    .unwrap_or_else(|| "Query dependency review failed".into())
            }
            Err(_) => reason = "Query dependency review timed out. Retry before deleting.".into(),
        }
    } else if permission == Some(true) && reason.is_empty() {
        match tokio::time::timeout(TIMEOUT,list_dependants(client.clone(),&req.namespace,&req.kind,&req.name,&req.uid)).await {
            Ok(Ok(values))=>{dependants=values;if !dependants.is_empty() {reason="Referenced by other resources or retained by active execution; finish that work or resolve its references before deletion".into();}},
            Ok(Err(e))=>reason=e.message.unwrap_or_else(|| "Dependency inventory failed; deletion is unavailable until a complete review succeeds".into()),
            Err(_)=>reason="Dependency inventory timed out; deletion is unavailable until a complete review succeeds".into(),
        }
    }
    if permission != Some(true) {
        reason = if permission.is_some() {
            "This identity cannot delete this resource"
        } else {
            "Delete permission could not be established; retry access review"
        }
        .into();
    }
    let study_children = if req.kind == "TrainingStudy" {
        let mut child_review = if permission == Some(true) {
            match tokio::time::timeout(
                TIMEOUT,
                crate::study_deletion::review(client, &req.namespace, &object),
            )
            .await
            {
                Ok(Ok(value)) => value,
                Ok(Err(error)) => StudyChildDeletionReview {
                    reason: error
                        .message
                        .unwrap_or_else(|| "Complete child identity review is unavailable".into()),
                    ..Default::default()
                },
                Err(_) => StudyChildDeletionReview {
                    reason: "Child review timed out; no child deletion is authorized".into(),
                    ..Default::default()
                },
            }
        } else {
            StudyChildDeletionReview {
                reason: reason.clone(),
                ..Default::default()
            }
        };
        if !reason.is_empty() {
            child_review.allowed = false;
            if child_review.reason.is_empty() {
                child_review.reason = reason.clone();
            }
        }
        Some(child_review)
    } else {
        None
    };
    Ok(ReviewDeletionResponse {
        allowed: permission == Some(true) && reason.is_empty(),
        permissions_known: permission.is_some(),
        reason,
        managed: crate::setup::managed(&object.metadata),
        finalizers: object.metadata.finalizers.clone().unwrap_or_default(),
        retention_notice: retention_notice(&req.kind),
        resource: Some(project(object)?).into(),
        dependants,
        study_children: study_children.into(),
        query_cascade: query_cascade.into(),
        ..Default::default()
    })
}
pub(crate) async fn remove(
    client: Client,
    kind_name: &str,
    req: DeleteResourceRequest,
) -> Result<DeleteResourceResponse, ConnectError> {
    if req.resource_version.is_empty() {
        return Err(err(
            ErrorCode::InvalidArgument,
            "resource_version is required",
        ));
    }
    if req.query_cascade.is_set() && kind_name != "PredictionQuery" {
        return Err(err(
            ErrorCode::InvalidArgument,
            "A query cascade is only valid for PredictionQuery",
        ));
    }
    if req.study_children.is_set() && kind_name != "TrainingStudy" {
        return Err(err(
            ErrorCode::InvalidArgument,
            "Child deletion is only valid for TrainingStudy",
        ));
    }
    let mut checked = review(
        client.clone(),
        ReviewDeletionRequest {
            namespace: req.namespace.clone(),
            name: req.name.clone(),
            uid: req.uid.clone(),
            kind: kind_name.into(),
            ..Default::default()
        },
    )
    .await?;
    if req.query_cascade.is_set() {
        let review = checked.query_cascade.as_option().ok_or_else(|| {
            err(
                ErrorCode::FailedPrecondition,
                if checked.reason.is_empty() {
                    "No reviewed query children are available"
                } else {
                    &checked.reason
                },
            )
        })?;
        if !review.allowed {
            return Err(err(ErrorCode::FailedPrecondition, &review.reason));
        }
    } else if !checked.allowed {
        return Err(err(ErrorCode::FailedPrecondition, &checked.reason));
    }
    let Some(resource) = checked.resource.as_option() else {
        return Err(err(ErrorCode::Internal, "Deletion review has no resource"));
    };
    if !req.study_children.is_set()
        && !req.query_cascade.is_set()
        && resource.resource_version != req.resource_version
    {
        return Err(err(
            ErrorCode::Aborted,
            "Resource changed; review deletion again",
        ));
    }
    let (kind, _) = kind(kind_name)?;
    let mut version = req.resource_version.clone();
    if req.query_cascade.is_set() {
        let approval = checked
            .query_cascade
            .as_option()
            .ok_or_else(|| err(ErrorCode::Internal, "Query review missing"))?;
        let object = api(client.clone(), &req.namespace, kind)
            .get(&req.name)
            .await
            .map_err(kube_error)?;
        let persisted =
            crate::query_deletion::persist(client.clone(), object, &req, approval).await?;
        version = persisted.metadata.resource_version.clone().ok_or_else(|| {
            err(
                ErrorCode::DataLoss,
                "Query deletion intent lacks resource version",
            )
        })?;
        checked.resource = Some(project(persisted)?).into();
    } else if req.study_children.is_set() {
        let child_review = checked
            .study_children
            .as_option()
            .ok_or_else(|| err(ErrorCode::Internal, "Child deletion review is missing"))?;
        if !child_review.allowed {
            return Err(err(ErrorCode::FailedPrecondition, &child_review.reason));
        }
        let object = api(client.clone(), &req.namespace, kind)
            .get(&req.name)
            .await
            .map_err(kube_error)?;
        let persisted = crate::study_deletion::persist(client.clone(), object, &req).await?;
        version = persisted.metadata.resource_version.clone().ok_or_else(|| {
            err(
                ErrorCode::DataLoss,
                "Study intent response lacks resource version",
            )
        })?;
        checked.resource = Some(project(persisted)?).into();
    } else if kind_name == "TrainingStudy"
        && resource
            .spec
            .as_option()
            .and_then(|spec| serde_json::to_value(spec).ok())
            .is_some_and(|spec| spec.pointer("/control/deleteChildren").is_some())
    {
        return Err(err(
            ErrorCode::FailedPrecondition,
            "Existing Study child deletion intent cannot be cleared; review its original child removal request",
        ));
    }
    let params = DeleteParams {
        preconditions: Some(Preconditions {
            uid: Some(req.uid),
            resource_version: Some(version),
        }),
        propagation_policy: Some(propagation(kind_name)),
        ..Default::default()
    };
    api(client, &req.namespace, kind)
        .delete(&req.name, &params)
        .await
        .map_err(kube_error)?;
    Ok(DeleteResourceResponse {
        resource: checked.resource,
        deletion_requested: true,
        ..Default::default()
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn object(spec: Value) -> DynamicObject {
        serde_json::from_value(json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"Graph","metadata":{"name":"source","namespace":"tenant","uid":"uid","resourceVersion":"7","generation":1},"spec":spec})).unwrap()
    }
    #[test]
    fn typed_pending_and_bound_inputs_are_retained_without_confusing_outputs() {
        let mut consumer = object(
            json!({"graphSnapshotSource":{"kind":"SnapshotPreparation","name":"future"},"modelSource":{"kind":"TrainingStudy","name":"study","expected":{"producerUid":"study-original"}}}),
        );
        assert!(references(
            &consumer,
            "PredictionRun",
            "SnapshotPreparation",
            "future",
            "any-uid"
        ));
        assert!(references(
            &consumer,
            "PredictionRun",
            "TrainingStudy",
            "study",
            "study-original"
        ));
        assert!(!references(
            &consumer,
            "PredictionRun",
            "TrainingStudy",
            "study",
            "replacement"
        ));
        consumer.data["status"]["sourceBindings"] = json!({"graphSnapshot":{"producer":{"kind":"SnapshotPreparation","name":"future","uid":"bound-prep"},"output":{"name":"data","uid":"bound-data"}},"model":{"output":{"name":"model","uid":"bound-model"}}});
        assert!(references(
            &consumer,
            "PredictionRun",
            "GraphSnapshot",
            "data",
            "bound-data"
        ));
        assert!(references(
            &consumer,
            "PredictionRun",
            "Model",
            "model",
            "bound-model"
        ));
        consumer.data["status"]["outputs"] = json!({"model":{"name":"own-output","uid":"own-uid"}});
        assert!(!references(
            &consumer,
            "PredictionRun",
            "Model",
            "own-output",
            "own-uid"
        ));
    }
    #[test]
    fn references_are_kind_aware_and_cover_policy_and_implicit_inputs() {
        let graph = object(json!({"tables":{"a":{"tableRef":{"name":"same"}}}}));
        assert!(references(&graph, "Graph", "Table", "same", "old"));
        assert!(!references(&graph, "Graph", "Model", "same", "old"));
        let store =
            object(json!({"storage":{"backend":"S3","s3":{"bucket":"same","prefix":"tenant/"}}}));
        assert!(!references(
            &store,
            "ArtifactStore",
            "S3Connection",
            "same",
            "old"
        ));
        assert!(!references(
            &store,
            "ArtifactStore",
            "GCSConnection",
            "same",
            "old"
        ));
        let policy = object(
            json!({"ballista":{"clusterName":"default"},"authorization":{"connections":{"rules":[{"connectionName":"same"}],"gcpRules":[{"connectionKind":"BigQueryConnection","connectionName":"bq"}]}}}),
        );
        assert!(references(
            &policy,
            "ProkrustPolicy",
            "S3Connection",
            "same",
            "old"
        ));
        assert!(references(
            &policy,
            "ProkrustPolicy",
            "BigQueryConnection",
            "bq",
            "old"
        ));
        assert!(!references(
            &policy,
            "ProkrustPolicy",
            "GCSConnection",
            "same",
            "old"
        ));
        assert!(references(
            &graph,
            "Graph",
            "ArtifactStore",
            "default",
            "old"
        ));
        assert!(references(
            &graph,
            "Graph",
            "ProkrustPolicy",
            "default",
            "old"
        ));
        let model = object(json!({"trainingRunRef":{"name":"run","uid":"old"}}));
        assert!(references(&model, "Model", "TrainingRun", "run", "old"));
        assert!(!references(
            &model,
            "Model",
            "TrainingRun",
            "run",
            "replacement"
        ));
    }
    #[test]
    fn typed_dependency_inventory_covers_pending_and_retained_output_states() {
        let digest = format!("sha256:{}", "a".repeat(64));
        for (producer_kind, artifact_kind, source_key, binding_key, consumers) in [
            (
                "SnapshotPreparation",
                "GraphSnapshot",
                "graphSnapshotSource",
                "graphSnapshot",
                vec![
                    "TrainingRun",
                    "TrainingStudy",
                    "PredictionRun",
                    "InferenceEndpoint",
                ],
            ),
            (
                "TrainingRun",
                "Model",
                "modelSource",
                "model",
                vec!["PredictionRun", "InferenceEndpoint"],
            ),
            (
                "TrainingStudy",
                "Model",
                "modelSource",
                "model",
                vec!["PredictionRun", "InferenceEndpoint"],
            ),
        ] {
            for consumer_kind in consumers {
                let inventory = consumer_kinds(producer_kind);
                assert!(
                    inventory.iter().any(|(kind, _)| *kind == consumer_kind),
                    "{producer_kind} must inventory {consumer_kind}"
                );
                let input = json!({source_key:{"kind":producer_kind,"name":"upstream"}});
                let spec = if consumer_kind == "TrainingStudy" {
                    json!({"template":input})
                } else {
                    input
                };
                let mut consumer = object(spec);
                assert!(references(
                    &consumer,
                    consumer_kind,
                    producer_kind,
                    "upstream",
                    "producer-uid"
                ));
                consumer.data["status"]["sourceBindings"] = json!({binding_key:{"producer":{"kind":producer_kind,"name":"upstream","uid":"producer-uid"}}});
                assert!(references(
                    &consumer,
                    consumer_kind,
                    producer_kind,
                    "upstream",
                    "producer-uid"
                ));
                assert!(!references(
                    &consumer,
                    consumer_kind,
                    producer_kind,
                    "upstream",
                    "replacement"
                ));
                consumer.data["status"]["sourceBindings"][binding_key]["output"] =
                    json!({"name":"retained","uid":"artifact-uid","artifactDigest":"invalid"});
                assert!(
                    references(
                        &consumer,
                        consumer_kind,
                        producer_kind,
                        "upstream",
                        "producer-uid"
                    ),
                    "partial/corrupt binding cannot release producer history"
                );
                let output = if artifact_kind == "GraphSnapshot" {
                    json!({"name":"retained","uid":"artifact-uid","artifactDigest":digest,"dataIdentity":digest})
                } else {
                    json!({"name":"retained","uid":"artifact-uid","artifactDigest":digest})
                };
                consumer.data["status"]["sourceBindings"][binding_key]["output"] = output;
                assert!(
                    !references(
                        &consumer,
                        consumer_kind,
                        producer_kind,
                        "upstream",
                        "producer-uid"
                    ),
                    "bound retained output permits producer history deletion"
                );
                assert!(
                    consumer_kinds(artifact_kind)
                        .iter()
                        .any(|(kind, _)| *kind == consumer_kind)
                );
                assert!(references(
                    &consumer,
                    consumer_kind,
                    artifact_kind,
                    "retained",
                    "artifact-uid"
                ));
                assert!(!references(
                    &consumer,
                    consumer_kind,
                    artifact_kind,
                    "retained",
                    "replacement"
                ));
            }
        }
    }
    #[test]
    fn pending_endpoint_target_and_retained_serving_artifact_remain_independent() {
        let digest = format!("sha256:{}", "a".repeat(64));
        let mut endpoint = object(json!({"modelSource":{"kind":"TrainingStudy","name":"next"}}));
        endpoint.data["status"]["sourceBindings"] = json!({"model":{"producer":{"kind":"TrainingStudy","name":"previous","uid":"previous-uid"},"output":{"name":"served","uid":"served-uid","artifactDigest":digest}}});
        assert!(references(
            &endpoint,
            "InferenceEndpoint",
            "TrainingStudy",
            "next",
            "next-uid"
        ));
        assert!(!references(
            &endpoint,
            "InferenceEndpoint",
            "TrainingStudy",
            "previous",
            "previous-uid"
        ));
        assert!(references(
            &endpoint,
            "InferenceEndpoint",
            "Model",
            "served",
            "served-uid"
        ));
        let mut direct = object(
            json!({"modelSource":{"kind":"Model","name":"direct","expected":{"producerUid":"direct-uid"}}}),
        );
        assert!(references(
            &direct,
            "InferenceEndpoint",
            "Model",
            "direct",
            "direct-uid"
        ));
        direct.data["status"]["sourceBindings"] = json!({"model":{"producer":{"kind":"Model","name":"direct","uid":"direct-uid"},"output":{"name":"direct","uid":"direct-uid","artifactDigest":digest}}});
        assert!(references(
            &direct,
            "InferenceEndpoint",
            "Model",
            "direct",
            "direct-uid"
        ));
    }
    #[test]
    fn fresh_core_deletion_inventory_uses_only_installed_resource_kinds() {
        let core = prokrust_api::crds()
            .into_iter()
            .map(|crd| crd.spec.names.kind)
            .collect::<std::collections::BTreeSet<_>>();
        assert!(
            consumer_kinds("ProkrustPolicy")
                .into_iter()
                .all(|(name, _)| core.contains(name))
        );
        assert!(
            consumer_kinds("ArtifactStore")
                .into_iter()
                .all(|(name, _)| core.contains(name))
        );
    }

    #[test]
    fn staging_destinations_and_current_serving_bindings_are_references() {
        let staging =
            object(json!({"stagingConnectionRef":{"kind":"GCSConnection","name":"stage"}}));
        assert!(references(
            &staging,
            "BigQueryConnection",
            "GCSConnection",
            "stage",
            "uid"
        ));
        let mut prediction = object(
            json!({"output":{"destination":{"connectionRef":{"kind":"BigQueryConnection","name":"export"}}}}),
        );
        prediction.data["status"] = json!({"phase":"Succeeded","observedGeneration":1});
        assert!(references(
            &prediction,
            "PredictionRun",
            "BigQueryConnection",
            "export",
            "uid"
        ));
        let mut endpoint = object(json!({"modelRef":{"name":"new"}}));
        endpoint.data["status"] = json!({"resolved":{"modelRef":{"name":"old","uid":"old-uid"}}});
        assert!(references(
            &endpoint,
            "InferenceEndpoint",
            "Model",
            "old",
            "old-uid"
        ));
        assert!(!references(
            &endpoint,
            "InferenceEndpoint",
            "Model",
            "old",
            "replacement"
        ));
    }
    #[test]
    fn active_execution_retains_connections_even_after_table_source_edits() {
        let mut run = object(json!({"tableRef":{"name":"edited-table"}}));
        run.data["status"] = json!({"phase":"Running","observedGeneration":1});
        assert!(references(
            &run,
            "TableSnapshot",
            "S3Connection",
            "old-source",
            "uid"
        ));
        run.data["status"]["phase"] = json!("Succeeded");
        assert!(!references(
            &run,
            "TableSnapshot",
            "S3Connection",
            "old-source",
            "uid"
        ));
    }
    #[test]
    fn active_stale_and_direct_runtime_records_are_not_deletable() {
        let mut preparation = object(json!({}));
        preparation.data["status"] = json!({"observedGeneration":1,"phase":"Running","conditions":[{"type":"Ready","status":"True"}]});
        assert!(blocked(&preparation, "SnapshotPreparation").is_some());
        preparation.data["status"]["phase"] = json!("Ready");
        assert!(blocked(&preparation, "SnapshotPreparation").is_none());
        preparation.data["status"]["observedGeneration"] = json!(0);
        assert!(blocked(&preparation, "SnapshotPreparation").is_some());
        assert!(blocked(&preparation, "InferenceEndpoint").is_some());
        assert!(blocked(&preparation, "BallistaCluster").is_some());
    }
    #[derive(Clone)]
    struct MockState {
        target: std::sync::Arc<tokio::sync::Mutex<Value>>,
        delete_allowed: bool,
        dependent: bool,
        unreadable: bool,
        incomplete: bool,
        deletes: std::sync::Arc<tokio::sync::Mutex<Vec<Value>>>,
    }
    async fn mock(state: MockState) -> (Client, tokio::task::JoinHandle<()>) {
        use axum::{
            Json, Router,
            extract::{Request, State},
            http::StatusCode,
            response::IntoResponse,
        };
        async fn handler(
            State(state): State<MockState>,
            request: Request,
        ) -> axum::response::Response {
            if request
                .headers()
                .get("authorization")
                .is_none_or(|value| value != "Bearer caller")
            {
                return (StatusCode::UNAUTHORIZED, Json(json!({"apiVersion":"v1","kind":"Status","status":"Failure","code":401,"reason":"Unauthorized","message":"caller required"}))).into_response();
            }
            let path = request.uri().path().to_owned();
            if path == "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews" {
                let body = axum::body::to_bytes(request.into_body(), 16384)
                    .await
                    .unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(body["spec"]["resourceAttributes"]["name"], "source");
                assert_eq!(body["spec"]["resourceAttributes"]["namespace"], "tenant");
                assert_eq!(body["spec"]["resourceAttributes"]["verb"], "delete");
                return (StatusCode::CREATED,Json(json!({"apiVersion":"authorization.k8s.io/v1","kind":"SelfSubjectAccessReview","status":{"allowed":state.delete_allowed}}))).into_response();
            }
            if path.ends_with("/tables/source")
                || path.ends_with("/tablesnapshots/source")
                || path.ends_with("/graphsnapshots/source")
                || path.ends_with("/trainingruns/source")
                || path.ends_with("/predictionruns/source")
            {
                if request.method() == axum::http::Method::DELETE {
                    let body = axum::body::to_bytes(request.into_body(), 16384)
                        .await
                        .unwrap();
                    state
                        .deletes
                        .lock()
                        .await
                        .push(serde_json::from_slice(&body).unwrap());
                }
                return Json(state.target.lock().await.clone()).into_response();
            }
            if state.incomplete
                && (path.ends_with("/graphs") || path.ends_with("/graphsnapshots"))
                && request
                    .uri()
                    .query()
                    .is_none_or(|query| !query.contains("continue="))
            {
                return Json(json!({"apiVersion":"v1","kind":"List","metadata":{"continue":"next-page"},"items":[]})).into_response();
            }
            if (state.unreadable || state.incomplete)
                && (path.ends_with("/graphs") || path.ends_with("/graphsnapshots"))
            {
                return (StatusCode::FORBIDDEN,Json(json!({"apiVersion":"v1","kind":"Status","status":"Failure","code":403,"reason":"Forbidden","message":"inventory hidden"}))).into_response();
            }
            let items = if state.dependent && path.ends_with("/graphsnapshots") {
                vec![
                    json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"GraphSnapshot","metadata":{"name":"using-source","namespace":"tenant","uid":"graph-snapshot-uid","resourceVersion":"1","generation":1},"spec":{"data":{"tableSnapshots":{"a":{"name":"source","uid":"uid"}}}}}),
                ]
            } else if state.dependent && path.ends_with("/graphs") {
                vec![
                    json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"Graph","metadata":{"name":"using-source","namespace":"tenant","uid":"graph-uid","resourceVersion":"1","generation":1},"spec":{"tables":{"alias":{"tableRef":{"name":"source"}}}}}),
                ]
            } else {
                vec![]
            };
            Json(json!({"apiVersion":"v1","kind":"List","metadata":{},"items":items}))
                .into_response()
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = Router::new().fallback(handler).with_state(state);
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut config = kube::Config::new(format!("http://{address}").parse().unwrap());
        config.auth_info.token = Some("caller".into());
        (Client::try_from(config).unwrap(), task)
    }
    fn mock_state() -> MockState {
        MockState {
            target: std::sync::Arc::new(tokio::sync::Mutex::new(
                json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"Table","metadata":{"name":"source","namespace":"tenant","uid":"uid","resourceVersion":"7","generation":1,"finalizers":["example.test/retained"]},"spec":{}}),
            )),
            delete_allowed: true,
            dependent: false,
            unreadable: false,
            incomplete: false,
            deletes: Default::default(),
        }
    }
    fn delete_request(uid: &str, version: &str) -> DeleteResourceRequest {
        DeleteResourceRequest {
            namespace: "tenant".into(),
            name: "source".into(),
            uid: uid.into(),
            resource_version: version.into(),
            ..Default::default()
        }
    }
    #[tokio::test]
    async fn delete_requires_permission_identity_version_and_complete_inventory() {
        for scenario in [
            "permission",
            "replacement",
            "version",
            "dependent",
            "unreadable",
            "incomplete",
        ] {
            let mut state = mock_state();
            state.delete_allowed = scenario != "permission";
            state.dependent = scenario == "dependent";
            state.unreadable = scenario == "unreadable";
            state.incomplete = scenario == "incomplete";
            let (client, task) = mock(state.clone()).await;
            let request = delete_request(
                if scenario == "replacement" {
                    "other"
                } else {
                    "uid"
                },
                if scenario == "version" { "6" } else { "7" },
            );
            let error = remove(client, "Table", request).await.unwrap_err();
            assert!(
                matches!(
                    error.code,
                    ErrorCode::FailedPrecondition | ErrorCode::Aborted
                ),
                "{scenario}: {error:?}"
            );
            assert!(
                state.deletes.lock().await.is_empty(),
                "{scenario} must not issue DELETE"
            );
            task.abort();
        }
    }
    #[tokio::test]
    async fn delete_uses_exact_atomic_pins_orphans_children_and_preserves_finalizers() {
        let state = mock_state();
        let (client, task) = mock(state.clone()).await;
        let response = remove(client, "Table", delete_request("uid", "7"))
            .await
            .unwrap();
        assert!(response.deletion_requested);
        let requests = state.deletes.lock().await;
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0]["preconditions"],
            json!({"uid":"uid","resourceVersion":"7"})
        );
        assert_eq!(requests[0]["propagationPolicy"], "Orphan");
        assert!(requests[0].get("finalizers").is_none());
        assert_eq!(
            state.target.lock().await["metadata"]["finalizers"],
            json!(["example.test/retained"])
        );
        task.abort();
    }
    #[test]
    fn preparation_cannot_be_removed_while_an_actual_owned_child_is_active() {
        let mut child = object(json!({"request":{"preparation":{"name":"prep","uid":"prep-uid"}}}));
        child.metadata.owner_references=Some(vec![serde_json::from_value(json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"SnapshotPreparation","name":"prep","uid":"prep-uid"})).unwrap()]);
        child.data["status"] = json!({"phase":"Running","observedGeneration":1});
        assert!(references(
            &child,
            "SnapshotBuild",
            "SnapshotPreparation",
            "prep",
            "prep-uid"
        ));
        child.data["status"]["phase"] = json!("Succeeded");
        child.data["status"]["cleanup"] = json!("Clean");
        assert!(!references(
            &child,
            "SnapshotBuild",
            "SnapshotPreparation",
            "prep",
            "prep-uid"
        ));
    }
    #[tokio::test]
    async fn execution_background_delete_and_resume_native_orphan_with_atomic_pins() {
        for kind in [
            "TableSnapshot",
            "GraphSnapshot",
            "TrainingRun",
            "PredictionRun",
        ] {
            for resume in [false, true] {
                let state = mock_state();
                {
                    let mut target = state.target.lock().await;
                    target["kind"] = json!(kind);
                    target["status"] = json!({"phase":"Failed","observedGeneration":1});
                    if resume {
                        target["metadata"]["generation"] = json!(2);
                        target["metadata"]["deletionTimestamp"] = json!("2026-10-22T12:00:00Z");
                        target["metadata"]["deletionGracePeriodSeconds"] = json!(0);
                        target["metadata"]["finalizers"] =
                            json!(["orphan", "example.test/retained"]);
                    }
                }
                let (client, task) = mock(state.clone()).await;
                let result = remove(client, kind, delete_request("uid", "7")).await;
                assert!(result.is_ok(), "{kind} resume={resume}: {result:?}");
                let deletes = state.deletes.lock().await;
                assert_eq!(deletes.len(), 1);
                assert_eq!(deletes[0]["propagationPolicy"], "Background");
                assert_eq!(
                    deletes[0]["preconditions"],
                    json!({"uid":"uid","resourceVersion":"7"})
                );
                assert!(deletes[0].get("finalizers").is_none());
                assert_eq!(
                    state.target.lock().await["metadata"]["finalizers"],
                    if resume {
                        json!(["orphan", "example.test/retained"])
                    } else {
                        json!(["example.test/retained"])
                    }
                );
                task.abort();
            }
        }
    }

    #[test]
    fn only_zero_grace_native_orphan_execution_can_resume() {
        let mut value = object(json!({}));
        value.metadata.deletion_timestamp =
            Some(serde_json::from_value(json!("2026-10-22T12:00:00Z")).unwrap());
        value.metadata.generation = Some(2);
        value.metadata.finalizers = Some(vec!["orphan".into(), "example.test/retained".into()]);
        value.data["status"] = json!({"phase":"Failed","observedGeneration":1});
        for kind in [
            "TableSnapshot",
            "GraphSnapshot",
            "TrainingRun",
            "PredictionRun",
        ] {
            assert!(resume_orphan_deletion(&value, kind));
            assert!(blocked(&value, kind).is_none());
            for grace in [Some(1), Some(-1)] {
                let mut changed = value.clone();
                changed.metadata.deletion_grace_period_seconds = grace;
                assert!(blocked(&changed, kind).is_some());
            }
            for finals in [
                vec![],
                vec!["example.test/retained"],
                vec!["foregroundDeletion"],
                vec!["orphan", "foregroundDeletion"],
                vec!["orphan", "orphan"],
            ] {
                let mut changed = value.clone();
                changed.metadata.finalizers = Some(finals.into_iter().map(String::from).collect());
                assert!(blocked(&changed, kind).is_some());
            }
            let mut managed = value.clone();
            managed.metadata.annotations = Some(
                [(
                    String::from("argocd.argoproj.io/tracking-id"),
                    String::from("owned"),
                )]
                .into(),
            );
            assert!(blocked(&managed, kind).is_some());
            let mut active = value.clone();
            active.metadata.deletion_timestamp = None;
            active.metadata.generation = Some(1);
            active.data["status"] = json!({"phase":"Running","observedGeneration":1});
            assert!(blocked(&active, kind).is_some());
            let mut stale = active.clone();
            stale.data["status"] = json!({"phase":"Failed","observedGeneration":0});
            assert!(blocked(&stale, kind).is_some());
            assert!(retention_notice(kind).contains("background propagation"));
            assert!(retention_notice(kind).contains("does not delete object-storage bytes"));
        }
        for (kind, _, _) in KINDS {
            if background_kind(kind) {
                continue;
            }
            assert!(!resume_orphan_deletion(&value, kind));
            assert!(blocked(&value, kind).is_some());
            assert!(matches!(propagation(kind), PropagationPolicy::Orphan));
            assert!(retention_notice(kind).contains("orphan propagation"));
        }
    }
    #[tokio::test]
    async fn snapshot_resume_cannot_bypass_permission_identity_or_resource_version() {
        for scenario in [
            "permission",
            "replacement",
            "version",
            "dependent",
            "unreadable",
            "incomplete",
        ] {
            let mut state = mock_state();
            state.delete_allowed = scenario != "permission";
            state.dependent = scenario == "dependent";
            state.unreadable = scenario == "unreadable";
            state.incomplete = scenario == "incomplete";
            {
                let mut target = state.target.lock().await;
                target["kind"] = json!("TableSnapshot");
                target["metadata"]["generation"] = json!(2);
                target["metadata"]["deletionTimestamp"] = json!("2026-10-22T12:00:00Z");
                target["metadata"]["finalizers"] = json!(["orphan"]);
                target["status"] = json!({"phase":"Failed","observedGeneration":1});
            }
            let (client, task) = mock(state.clone()).await;
            let error = remove(
                client,
                "TableSnapshot",
                delete_request(
                    if scenario == "replacement" {
                        "other"
                    } else {
                        "uid"
                    },
                    if scenario == "version" { "6" } else { "7" },
                ),
            )
            .await
            .unwrap_err();
            assert!(matches!(
                error.code,
                ErrorCode::FailedPrecondition | ErrorCode::Aborted
            ));
            assert!(state.deletes.lock().await.is_empty());
            task.abort();
        }
    }
}

#[cfg(test)]
#[path = "preparation_deletion_tests.rs"]
mod preparation_deletion_tests;
