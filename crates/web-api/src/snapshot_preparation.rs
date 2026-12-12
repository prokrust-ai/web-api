//! Caller-authorized intent and advisory preview. Only the Operator binds inputs and advances work.
use crate::{
    kubernetes::{
        Kind, Kubernetes, api, kube_error, normalize_struct_numbers, project, validate_identity,
    },
    proto::prokrust::api::v1alpha1::{
        CancelResourceRequest, CreateResourceRequest, GetResourceRequest, Resource,
        RetrySnapshotPreparationRequest,
    },
};
use connectrpc::{ConnectError, ErrorCode};
use kube::{
    Client,
    api::{Patch, PatchParams, PostParams},
    core::DynamicObject,
};
use prokrust_api::{SnapshotPreparationRetry, SnapshotPreparationSpec, SnapshotPreparationStatus};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
const API_VERSION: &str = prokrust_api::DATA_API_VERSION;
fn error(code: ErrorCode, msg: &str) -> ConnectError {
    ConnectError::new(code, msg)
}
fn invalid(msg: &str) -> ConnectError {
    error(ErrorCode::InvalidArgument, msg)
}

fn intent(req: &CreateResourceRequest) -> Result<Value, ConnectError> {
    validate_identity(&req.namespace, &req.name)?;
    let mut value =
        serde_json::to_value(&req.spec).map_err(|_| invalid("Preparation intent is required"))?;
    normalize_struct_numbers(&mut value)?;
    if value["tables"].as_object().is_some_and(|tables| {
        tables.values().any(|table| {
            ["snapshotRef", "snapshotTemplate"]
                .into_iter()
                .any(|key| table.get(key).is_some_and(Value::is_null))
        })
    }) {
        return Err(invalid("Snapshot alternatives cannot be null"));
    }
    let spec: SnapshotPreparationSpec = serde_json::from_value(value)
        .map_err(|e| invalid(&format!("Invalid preparation intent: {e}")))?;
    prokrust_api::validate_snapshot_preparation_spec(&spec).map_err(|e| invalid(&e))?;
    if spec.control != Default::default() {
        return Err(invalid(
            "New preparation cannot contain retry/cancel commands",
        ));
    }
    let mut value =
        serde_json::to_value(spec).map_err(|_| invalid("Invalid preparation intent"))?;
    value
        .as_object_mut()
        .expect("typed preparation is an object")
        .remove("control");
    Ok(value)
}

pub(crate) async fn create(
    state: &Kubernetes,
    client: Client,
    req: CreateResourceRequest,
) -> Result<Resource, ConnectError> {
    let spec = intent(&req)?;
    state
        .validate_placement(
            client.clone(),
            Kind::SnapshotPreparation,
            &req.namespace,
            &spec,
        )
        .await?;
    // No dependency reads: the same admission boundary as kubectl captures caller authority.
    let object: DynamicObject = serde_json::from_value(json!({"apiVersion":API_VERSION,"kind":"SnapshotPreparation","metadata":{"namespace":req.namespace,"name":req.name},"spec":spec}))
        .map_err(|_| invalid("Invalid preparation intent"))?;
    project(
        api(client, &req.namespace, Kind::SnapshotPreparation)
            .create(&PostParams::default(), &object)
            .await
            .map_err(kube_error)?,
    )
}

pub(crate) async fn preview(
    state: &Kubernetes,
    client: Client,
    req: CreateResourceRequest,
) -> Result<Resource, ConnectError> {
    let spec = intent(&req)?;
    let resolved = state
        .validate_placement(
            client.clone(),
            Kind::SnapshotPreparation,
            &req.namespace,
            &spec,
        )
        .await?;
    let mut dependencies = Vec::new();
    let mut alias_validation = "Pending graph availability";
    let mut references = vec![(
        Kind::Graph,
        "Graph",
        spec["graphRef"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    )];
    if let Some(tables) = spec["tables"].as_object() {
        for table in tables.values() {
            if let Some(name) = table["snapshotRef"]["name"].as_str() {
                references.push((Kind::TableSnapshot, "TableSnapshot", name.to_owned()));
            }
        }
    }
    for (kind, kind_name, name) in references {
        let observation = match api(client.clone(), &req.namespace, kind).get(&name).await {
            Ok(object) => {
                if kind_name == "Graph"
                    && let Some(aliases) = object
                        .data
                        .pointer("/spec/tables")
                        .and_then(Value::as_object)
                {
                    alias_validation = if spec["tables"]
                        .as_object()
                        .is_some_and(|tables| tables.keys().eq(aliases.keys()))
                    {
                        "Aliases match observed graph; controller revalidates before binding"
                    } else {
                        "InvalidInput: explicit table aliases differ from observed graph"
                    };
                }
                json!({"kind":kind_name,"name":name,"availability":if crate::artifacts::ready(&object).is_ok() {"Ready"} else {"Pending"}})
            }
            Err(kube::Error::Api(e)) if e.code == 404 => {
                json!({"kind":kind_name,"name":name,"availability":"Missing"})
            }
            Err(kube::Error::Api(e)) if e.code == 403 => {
                json!({"kind":kind_name,"name":name,"availability":"Forbidden"})
            }
            Err(e) => return Err(kube_error(e)),
        };
        dependencies.push(observation);
    }
    // Preview proves neither artifact compatibility nor binding. Missing dependencies never prevent create.
    serde_json::from_value(json!({"namespace":req.namespace,"name":req.name,"spec":spec,"status":{"advisory":true,"resolvedPlacement":resolved,"dependencies":dependencies,"aliasValidation":alias_validation,"prospectiveTables":spec["tables"],"resourceEstimates":{"requestedExecution":spec["execution"],"capacityReserved":false,"estimatedUsage":"Unavailable until controller resolution"},"message":"Read-only observations; no inputs bound, work reserved or reusable publication verified."}}))
        .map_err(|_| error(ErrorCode::Internal, "Preview projection failed"))
}

pub(crate) async fn get(client: Client, req: GetResourceRequest) -> Result<Resource, ConnectError> {
    validate_identity(&req.namespace, &req.name)?;
    project(
        api(client, &req.namespace, Kind::SnapshotPreparation)
            .get(&req.name)
            .await
            .map_err(kube_error)?,
    )
}

fn retry_command(
    owner: &DynamicObject,
    req: &RetrySnapshotPreparationRequest,
) -> Result<Option<SnapshotPreparationRetry>, ConnectError> {
    crate::kubernetes::check_uid(owner, &req.uid)?;
    if owner.metadata.deletion_timestamp.is_some() {
        return Err(invalid("Deleting preparation cannot retry"));
    }
    let spec: SnapshotPreparationSpec = serde_json::from_value(owner.data["spec"].clone())
        .map_err(|_| invalid("Invalid persisted preparation"))?;
    let status: SnapshotPreparationStatus =
        serde_json::from_value(owner.data.get("status").cloned().unwrap_or(json!({})))
            .map_err(|_| invalid("Invalid preparation status"))?;
    let command: SnapshotPreparationRetry = serde_json::from_value(json!({
        "commandId":req.command_id,"sequence":req.sequence,
        "failedBuildRefs": req.failed_build_refs.iter().map(|r| json!({"name":r.name,"uid":r.uid,"ordinal":r.ordinal})).collect::<Vec<_>>(),
        "resourceOverrides":req.resource_overrides,
    })).map_err(|_| invalid("Invalid retry command"))?;
    if command.command_id.len() < 8
        || command.command_id.len() > 64
        || command.failed_build_refs.is_empty()
        || command.failed_build_refs.len() > 65
        || command.sequence > 9_007_199_254_740_991
    {
        return Err(invalid(
            "Retry requires bounded command identity and explicit failed builds",
        ));
    }
    if let Some(previous) = &spec.control.retry {
        if previous.command_id == command.command_id {
            return if previous == &command {
                Ok(None)
            } else {
                Err(error(
                    ErrorCode::Aborted,
                    "Command ID already has another body",
                ))
            };
        }
        if previous.sequence > status.observed_command_sequence {
            return Err(error(
                ErrorCode::Aborted,
                "Previous retry command is not observed yet",
            ));
        }
    }
    if matches!(
        status.phase,
        Some(
            prokrust_api::SnapshotPreparationPhase::Ready
                | prokrust_api::SnapshotPreparationPhase::Cancelled
        )
    ) || spec.control.cancel_requested
        || req.resource_version.is_empty()
        || owner.metadata.resource_version.as_deref() != Some(&req.resource_version)
        || command.sequence != status.observed_command_sequence + 1
    {
        return Err(error(
            ErrorCode::Aborted,
            "Preparation control changed; refresh before retrying",
        ));
    }
    let mut allowed = BTreeMap::new();
    for (alias, step) in status
        .tables
        .iter()
        .map(|(a, s)| (a.as_str(), s))
        .chain(status.graph_snapshot.iter().map(|s| ("$graph", s)))
    {
        if !step.reused
            && matches!(step.phase, prokrust_api::SnapshotPreparationPhase::Failed)
            && let Some(build) = &step.last_build_ref
        {
            allowed.insert(alias, build);
        }
    }
    let mut seen = BTreeSet::new();
    for build in &command.failed_build_refs {
        if !seen.insert(&build.uid) || !allowed.values().any(|candidate| *candidate == build) {
            return Err(error(
                ErrorCode::Aborted,
                "Retry does not match a failed build in this preparation",
            ));
        }
    }
    if command.resource_overrides.keys().any(|key| {
        !allowed
            .get(key.as_str())
            .is_some_and(|build| command.failed_build_refs.contains(build))
    }) {
        return Err(invalid(
            "Resource overrides must target selected failed steps",
        ));
    }
    Ok(Some(command))
}

pub(crate) fn clean_failed_build(build: &DynamicObject) -> bool {
    build.metadata.deletion_timestamp.is_none()
        && build.metadata.generation.is_some()
        && build.data["status"]["observedGeneration"].as_i64() == build.metadata.generation
        && build.data["status"]["phase"] == "Failed"
        && build.data["status"]["cleanup"] == "Clean"
}

pub(crate) async fn retry(
    _state: &Kubernetes,
    client: Client,
    req: RetrySnapshotPreparationRequest,
) -> Result<Resource, ConnectError> {
    validate_identity(&req.namespace, &req.name)?;
    let resource = api(client.clone(), &req.namespace, Kind::SnapshotPreparation);
    let owner = resource.get(&req.name).await.map_err(kube_error)?;
    let Some(command) = retry_command(&owner, &req)? else {
        return project(owner);
    };
    for build_ref in &command.failed_build_refs {
        let build = api(client.clone(), &req.namespace, Kind::SnapshotBuild)
            .get(&build_ref.name)
            .await
            .map_err(kube_error)?;
        crate::kubernetes::check_uid(&build, &build_ref.uid)?;
        if !clean_failed_build(&build) {
            return Err(error(
                ErrorCode::FailedPrecondition,
                "Failed build cleanup must finish before retry",
            ));
        }
    }
    project(resource.patch(&req.name, &PatchParams { field_manager: Some("prokrust-web-controls".into()), ..Default::default() }, &Patch::Merge(json!({"metadata":{"uid":req.uid,"resourceVersion":req.resource_version},"spec":{"control":{"retry":command}}}))).await.map_err(kube_error)?)
}

pub(crate) async fn cancel(
    client: Client,
    req: CancelResourceRequest,
) -> Result<Resource, ConnectError> {
    validate_identity(&req.namespace, &req.name)?;
    let resource = api(client, &req.namespace, Kind::SnapshotPreparation);
    let owner = resource.get(&req.name).await.map_err(kube_error)?;
    crate::kubernetes::check_uid(&owner, &req.uid)?;
    if owner.metadata.deletion_timestamp.is_some() {
        return Err(invalid(
            "Deletion is pending; controller cleanup must finish",
        ));
    }
    if owner.data.pointer("/spec/control/cancelRequested") == Some(&json!(true)) {
        return project(owner);
    }
    if req.resource_version.is_empty()
        || owner.metadata.resource_version.as_deref() != Some(&req.resource_version)
    {
        return Err(error(
            ErrorCode::Aborted,
            "Preparation changed; refresh before cancelling",
        ));
    }
    project(resource.patch(&req.name, &PatchParams { field_manager: Some("prokrust-web-controls".into()), ..Default::default() }, &Patch::Merge(json!({"metadata":{"uid":req.uid,"resourceVersion":req.resource_version},"spec":{"control":{"cancelRequested":true}}}))).await.map_err(kube_error)?)
}

#[cfg(test)]
mod command_tests {
    use super::*;
    #[test]
    fn complete_one_apply_examples_use_public_intent_without_generated_pins() {
        use serde::Deserialize;
        for yaml in [
            include_str!("../../../docs/examples/one-apply-run.yaml"),
            include_str!("../../../docs/examples/one-apply-study.yaml"),
        ] {
            let mut kinds = BTreeSet::new();
            for document in serde_yaml::Deserializer::from_str(yaml) {
                let resource = Value::deserialize(document).unwrap();
                let kind = resource["kind"].as_str().unwrap();
                kinds.insert(kind.to_owned());
                let spec = resource["spec"].clone();
                match kind {
                    "Table" => {
                        serde_json::from_value::<prokrust_api::TableSpec>(spec).unwrap();
                    }
                    "Graph" => {
                        serde_json::from_value::<prokrust_api::GraphSpec>(spec).unwrap();
                    }
                    "PredictionQuery" => {
                        serde_json::from_value::<prokrust_api::PredictionQuerySpec>(spec).unwrap();
                    }
                    "SnapshotPreparation" => {
                        let spec = serde_json::from_value::<SnapshotPreparationSpec>(spec).unwrap();
                        prokrust_api::validate_snapshot_preparation_spec(&spec).unwrap();
                        assert_eq!(spec.tables.len(), 2);
                    }
                    "TrainingRun" => {
                        serde_json::from_value::<prokrust_api::TrainingRunSpec>(spec).unwrap();
                    }
                    "TrainingStudy" => {
                        let study = serde_json::from_value::<prokrust_api::TrainingStudySpec>(spec)
                            .unwrap();
                        assert_eq!(study.max_trials, 4);
                    }
                    "PredictionRun" => {
                        serde_json::from_value::<prokrust_api::PredictionRunSpec>(spec).unwrap();
                    }
                    "InferenceEndpoint" => {
                        serde_json::from_value::<prokrust_api::InferenceEndpointSpec>(spec)
                            .unwrap();
                    }
                    "SyntheticConnection" => {}
                    unexpected => panic!("Unexpected example kind {unexpected}"),
                }
            }
            assert!(
                kinds.contains("SnapshotPreparation")
                    && kinds.contains("PredictionRun")
                    && kinds.contains("InferenceEndpoint")
            );
            for forbidden in [
                "uid:",
                "artifactDigest:",
                "dataIdentity:",
                "status:",
                "plan:",
                "control:",
            ] {
                assert!(
                    !yaml.contains(forbidden),
                    "Example contains generated/control data {forbidden}"
                );
            }
        }
    }
    fn create_request() -> CreateResourceRequest {
        serde_json::from_value(json!({"namespace":"team-a","name":"intent-only","spec":{"graphRef":{"name":"future-graph"},"coverage":{"completeThrough":"2026-11-08T00:00:00Z"},"tables":{"users":{"snapshotTemplate":{}},"orders":{"snapshotRef":{"name":"future-reference"}}}}})).unwrap()
    }
    #[test]
    fn public_intent_requires_explicit_choices_and_rejects_legacy_plans() {
        let req = create_request();
        let parsed = intent(&req).unwrap();
        assert_eq!(parsed["execution"]["maxConcurrentTableBuilds"], 4);
        assert_eq!(parsed["execution"]["retryPolicy"]["maxAttempts"], 3);
        for entry in [
            json!({}),
            json!({"snapshotRef":{"name":"x"},"snapshotTemplate":{}}),
            json!({"snapshotTemplate":null}),
            json!({"snapshotTemplate":{},"resources":{}}),
        ] {
            let mut value = serde_json::to_value(&req).unwrap();
            value["spec"]["tables"]["users"] = entry;
            assert!(intent(&serde_json::from_value(value).unwrap()).is_err());
        }
        let old: CreateResourceRequest = serde_json::from_value(
            json!({"namespace":"team-a","name":"old-plan","spec":{"plan":{}}}),
        )
        .unwrap();
        assert!(intent(&old).is_err());
    }
    #[tokio::test]
    async fn create_submits_once_without_reading_future_dependencies_and_preview_never_writes() {
        use axum::{
            Json, Router,
            http::StatusCode,
            routing::{get, post},
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let writes = Arc::new(AtomicUsize::new(0));
        let unexpected = Arc::new(AtomicUsize::new(0));
        let count = writes.clone();
        let fallback_count = unexpected.clone();
        let app = Router::new()
            .route("/apis/data.prokrust.ai/v1beta1/namespaces/team-a/snapshotpreparations", post(move |Json(mut object): Json<Value>| {
                let count = count.clone();
                async move { count.fetch_add(1, Ordering::SeqCst); object["metadata"]["uid"] = json!("new-uid"); object["metadata"]["resourceVersion"] = json!("1"); Json(object) }
            }))
            .route("/apis/data.prokrust.ai/v1beta1/namespaces/team-a/graphs/future-graph", get(|| async { (StatusCode::NOT_FOUND, Json(json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","message":"missing graph","code":404}))) }))
            .route("/apis/data.prokrust.ai/v1beta1/namespaces/team-a/tablesnapshots/future-reference", get(|| async { (StatusCode::NOT_FOUND, Json(json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","message":"missing snapshot","code":404}))) }))
            .fallback(move || { let count = fallback_count.clone(); async move { count.fetch_add(1, Ordering::SeqCst); StatusCode::INTERNAL_SERVER_ERROR } });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = kube::Config::new(
            format!("http://{}", listener.local_addr().unwrap())
                .parse()
                .unwrap(),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = Client::try_from(config.clone()).unwrap();
        let state = Kubernetes::new(config);
        let created = create(&state, client.clone(), create_request())
            .await
            .unwrap();
        assert_eq!(created.uid, "new-uid");
        assert_eq!(writes.load(Ordering::SeqCst), 1);
        assert_eq!(unexpected.load(Ordering::SeqCst), 0);
        let previewed = preview(&state, client, create_request()).await.unwrap();
        let status = serde_json::to_value(previewed.status).unwrap();
        assert_eq!(status["advisory"], true);
        assert!(
            status["dependencies"]
                .as_array()
                .unwrap()
                .iter()
                .all(|dependency| dependency["availability"] == "Missing")
        );
        assert_eq!(writes.load(Ordering::SeqCst), 1);
        assert_eq!(unexpected.load(Ordering::SeqCst), 0);
        server.abort();
    }
    fn owner() -> DynamicObject {
        serde_json::from_value(json!({"apiVersion":API_VERSION,"kind":"SnapshotPreparation","metadata":{"name":"prepare-test","namespace":"team-a","uid":"prep-uid","resourceVersion":"7","generation":1},"spec":{"graphRef":{"name":"graph"},"coverage":{"completeThrough":"2026-10-28T00:00:00.000000000Z"},"tables":{"events":{"snapshotTemplate":{}}},"control":{"cancelRequested":false}},"status":{"observedCommandSequence":0,"tables":{},"graphSnapshot":{"attempt":1,"snapshotName":"graph-data","phase":"Failed","lastBuildRef":{"name":"build-1","uid":"build-uid","ordinal":1}}}})).unwrap()
    }
    fn request() -> RetrySnapshotPreparationRequest {
        serde_json::from_value(json!({"namespace":"team-a","name":"prepare-test","uid":"prep-uid","resourceVersion":"7","commandId":"command-123","sequence":"1","failedBuildRefs":[{"name":"build-1","uid":"build-uid","ordinal":1}]})).unwrap()
    }
    #[test]
    fn retry_is_idempotent_by_body_and_never_resets_status() {
        let mut owner = owner();
        let req = request();
        let before = owner.data["status"].clone();
        let command = retry_command(&owner, &req).unwrap().unwrap();
        owner.data["spec"]["control"]["retry"] = serde_json::to_value(command).unwrap();
        assert!(retry_command(&owner, &req).unwrap().is_none());
        assert_eq!(owner.data["status"], before);
        let mut changed = req;
        changed.failed_build_refs[0].uid = "replacement".into();
        assert_eq!(
            retry_command(&owner, &changed).unwrap_err().code,
            ErrorCode::Aborted
        );
    }
    #[test]
    fn changed_uid_version_cancel_and_wrong_failed_build_are_rejected() {
        let owner = owner();
        let mut req = request();
        req.uid = "replacement".into();
        assert!(retry_command(&owner, &req).is_err());
        req = request();
        req.resource_version = "6".into();
        assert!(retry_command(&owner, &req).is_err());
        req = request();
        req.failed_build_refs[0].uid = "another-build".into();
        assert!(retry_command(&owner, &req).is_err());
        let mut cancelled = owner;
        cancelled.data["spec"]["control"]["cancelRequested"] = json!(true);
        assert!(retry_command(&cancelled, &request()).is_err());
    }
}
