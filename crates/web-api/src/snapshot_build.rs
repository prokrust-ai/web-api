//! Explicit snapshot attempts; immutable data never doubles as cancellation state.
use crate::{
    kubernetes::{Kind, api, check_uid, kube_error, project, validate_identity},
    proto::prokrust::api::v1alpha1::*,
};
use connectrpc::{ConnectError, ErrorCode};
use kube::{
    Client,
    api::{Patch, PatchParams, PostParams},
    core::DynamicObject,
};
use serde_json::{Value, json};
fn err(code: ErrorCode, message: &str) -> ConnectError {
    ConnectError::new(code, message)
}
pub(crate) fn snapshot_kind(kind: &str) -> Result<Kind, ConnectError> {
    match kind {
        "TableSnapshot" => Ok(Kind::TableSnapshot),
        "GraphSnapshot" => Ok(Kind::GraphSnapshot),
        _ => Err(err(
            ErrorCode::InvalidArgument,
            "Expected TableSnapshot or GraphSnapshot",
        )),
    }
}
/// Match the Operator's typed immutable-data projection, including nullable defaults.
pub(crate) fn data_request_digest(snapshot: &DynamicObject) -> Result<String, ConnectError> {
    fn project<T: serde::de::DeserializeOwned + serde::Serialize>(value: &Value) -> Option<Value> {
        serde_json::to_value(serde_json::from_value::<T>(value.clone()).ok()?).ok()
    }
    let data = &snapshot.data["spec"]["data"];
    let value = match snapshot.types.as_ref().map(|types| types.kind.as_str()) {
        Some("TableSnapshot") => project::<prokrust_api::TableSnapshotData>(data),
        Some("GraphSnapshot") => project::<prokrust_api::GraphSnapshotData>(data),
        _ => None,
    }
    .ok_or_else(|| {
        err(
            ErrorCode::DataLoss,
            "Snapshot data does not match its current contract",
        )
    })?;
    prokrust_contracts::canonical_sha256(&value)
        .map_err(|_| err(ErrorCode::DataLoss, "Snapshot data cannot be pinned"))
}
pub(crate) async fn authorize_target(
    client: Client,
    namespace: &str,
    build: &DynamicObject,
) -> Result<(), ConnectError> {
    let target = &build.data["spec"]["request"]["snapshotRef"];
    let name = target["name"]
        .as_str()
        .ok_or_else(|| err(ErrorCode::DataLoss, "Build target missing"))?;
    validate_identity(namespace, name)?;
    let snapshot = api(
        client,
        namespace,
        snapshot_kind(target["kind"].as_str().unwrap_or_default())?,
    )
    .get(name)
    .await
    .map_err(kube_error)?;
    check_uid(&snapshot, target["uid"].as_str().unwrap_or_default())
}
pub(crate) async fn cancel(
    client: Client,
    req: CancelResourceRequest,
) -> Result<CancelBuildResponse, ConnectError> {
    validate_identity(&req.namespace, &req.name)?;
    let builds = api(client.clone(), &req.namespace, Kind::SnapshotBuild);
    let current = builds.get(&req.name).await.map_err(kube_error)?;
    check_uid(&current, &req.uid)?;
    if req.resource_version.is_empty()
        || current.metadata.resource_version.as_deref() != Some(&req.resource_version)
    {
        return Err(err(
            ErrorCode::Aborted,
            "Build changed; refresh before cancellation",
        ));
    }
    authorize_target(client, &req.namespace, &current).await?;
    let phase = current.data["status"]["phase"].as_str().unwrap_or_default();
    let disposition = match phase {
        "Committing" => CancellationDisposition::TooLate,
        "Succeeded" | "Failed" | "Cancelled" => CancellationDisposition::AlreadyTerminal,
        _ => CancellationDisposition::Requested,
    };
    let resource = if disposition == CancellationDisposition::Requested
        && current.data.pointer("/spec/control/cancelRequested") != Some(&json!(true))
    {
        builds.patch(&req.name,&PatchParams { field_manager: Some("prokrust-web-controls".into()), ..Default::default() },&Patch::Merge(json!({"metadata":{"uid":req.uid,"resourceVersion":current.metadata.resource_version},"spec":{"control":{"cancelRequested":true}}}))).await.map_err(kube_error)?
    } else {
        current
    };
    Ok(CancelBuildResponse {
        resource: Some(project(resource)?).into(),
        disposition: disposition.into(),
        ..Default::default()
    })
}
pub(crate) async fn retry(
    state: &crate::kubernetes::Kubernetes,
    client: Client,
    req: RetrySnapshotRequest,
) -> Result<Resource, ConnectError> {
    validate_identity(&req.namespace, &req.name)?;
    if req.request_id.len() < 8
        || req.request_id.len() > 64
        || !req
            .request_id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(err(
            ErrorCode::InvalidArgument,
            "Bounded requestId required",
        ));
    }
    let target = api(client.clone(), &req.namespace, snapshot_kind(&req.kind)?)
        .get(&req.name)
        .await
        .map_err(kube_error)?;
    check_uid(&target, &req.uid)?;
    let data_digest = data_request_digest(&target)?;
    let ordinal = target
        .data
        .pointer("/status/lastAttemptOrdinal")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .checked_add(1)
        .filter(|v| *v <= u64::from(u32::MAX))
        .ok_or_else(|| err(ErrorCode::FailedPrecondition, "Attempt ordinal exhausted"))?;
    let name = format!(
        "build-{}",
        &prokrust_contracts::canonical_sha256(
            &json!({"snapshotUid":req.uid,"requestId":req.request_id})
        )
        .map_err(|_| err(ErrorCode::Internal, "Build identity failed"))?[7..31]
    );
    let mut request = json!({"requestId":req.request_id,"snapshotRef":{"kind":req.kind,"name":req.name,"uid":req.uid},"dataRequestDigest":data_digest,"ordinal":ordinal});
    if let Some(reference) = req.placement_template_ref.as_option() {
        request["placementTemplateRef"] = json!({"name":reference.name});
    }
    if let Some(resources) = req.resources.as_option() {
        request["resources"] = serde_json::to_value(resources)
            .map_err(|_| err(ErrorCode::InvalidArgument, "Invalid resources"))?;
    }
    if let Some(digest) = target
        .data
        .pointer("/status/sourceResolution/resolution/digest")
    {
        request["sourceResolutionDigest"] = digest.clone();
    }
    let builds = api(client.clone(), &req.namespace, Kind::SnapshotBuild);
    if let Some(existing) = builds.get_opt(&name).await.map_err(kube_error)? {
        return existing_request(existing, request);
    }
    state
        .validate_placement(
            client,
            Kind::SnapshotBuild,
            &req.namespace,
            &json!({"request":request}),
        )
        .await?;
    if target.metadata.deletion_timestamp.is_some()
        || target
            .data
            .pointer("/status/publication")
            .is_some_and(|v| !v.is_null())
        || target
            .data
            .pointer("/status/activeBuildRef")
            .is_some_and(|v| !v.is_null())
    {
        return Err(err(
            ErrorCode::FailedPrecondition,
            "Snapshot is published, deleting, or has an active build",
        ));
    }
    let previous: prokrust_api::SnapshotBuildReference =
        serde_json::from_value(target.data["status"]["lastBuildRef"].clone()).map_err(|_| {
            err(
                ErrorCode::FailedPrecondition,
                "Previous failed Build identity is unavailable; wait for exact cleanup evidence",
            )
        })?;
    let prior = builds.get(&previous.name).await.map_err(kube_error)?;
    validate_previous_attempt(&target, &prior, &previous, &req.kind, &data_digest)?;
    let object:DynamicObject=serde_json::from_value(json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"SnapshotBuild","metadata":{"namespace":req.namespace,"name":name},"spec":{"request":request,"control":{"cancelRequested":false}}})).map_err(|_|err(ErrorCode::InvalidArgument,"Invalid build request"))?;
    match builds.create(&PostParams::default(), &object).await {
        Ok(created) => project(created),
        Err(kube::Error::Api(error)) if error.code == 409 => {
            let existing = builds.get(&name).await.map_err(kube_error)?;
            existing_request(existing, request)
        }
        Err(error) => Err(kube_error(error)),
    }
}
fn validate_previous_attempt(
    target: &DynamicObject,
    previous: &DynamicObject,
    reference: &prokrust_api::SnapshotBuildReference,
    kind: &str,
    data_digest: &str,
) -> Result<(), ConnectError> {
    let request = &previous.data["spec"]["request"];
    if reference.name.is_empty()
        || reference.uid.is_empty()
        || previous.metadata.name.as_deref() != Some(&reference.name)
        || previous.metadata.uid.as_deref() != Some(&reference.uid)
        || target.metadata.generation.is_none()
        || target.data["status"]["observedGeneration"].as_i64() != target.metadata.generation
        || !crate::snapshot_preparation::clean_failed_build(previous)
        || request["snapshotRef"]["kind"] != kind
        || request["snapshotRef"]["name"].as_str() != target.metadata.name.as_deref()
        || request["snapshotRef"]["uid"].as_str() != target.metadata.uid.as_deref()
        || request["ordinal"].as_u64() != Some(u64::from(reference.ordinal))
        || target.data["status"]["lastAttemptOrdinal"].as_u64()
            != Some(u64::from(reference.ordinal))
        || request["dataRequestDigest"] != data_digest
    {
        return Err(err(
            ErrorCode::FailedPrecondition,
            "Retry requires the exact current failed Build with verified Clean cleanup and unchanged snapshot data",
        ));
    }
    Ok(())
}

fn existing_request(existing: DynamicObject, mut request: Value) -> Result<Resource, ConnectError> {
    let previous = &existing.data["spec"]["request"];
    // Controller state is server-derived, not part of the idempotent client body.
    request["ordinal"] = previous["ordinal"].clone();
    request
        .as_object_mut()
        .ok_or_else(|| err(ErrorCode::Internal, "Invalid build request"))?
        .remove("sourceResolutionDigest");
    if let Some(value) = previous.get("sourceResolutionDigest") {
        request["sourceResolutionDigest"] = value.clone();
    }
    if previous != &request {
        return Err(err(
            ErrorCode::AlreadyExists,
            "Build requestId has a different body",
        ));
    }
    project(existing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::sync::Mutex;
    fn data_fixture() -> Value {
        json!({"tableRef":{"name":"orders","uid":"table-uid","generation":1,"semanticDigest":format!("sha256:{}","a".repeat(64))},"expectedTableDigest":format!("sha256:{}","a".repeat(64)),"source":{"mode":"ResolveCurrent"},"coverage":{"completeThrough":"2026-10-29T00:00:00.000000000Z"}})
    }
    #[test]
    fn snapshot_identity_uses_typed_nullable_coverage_and_rejects_changed_data() {
        let mut snapshot: DynamicObject = serde_json::from_value(json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"TableSnapshot","metadata":{"name":"orders"},"spec":{"data":data_fixture()}})).unwrap();
        let expected = data_request_digest(&snapshot).unwrap();
        assert_ne!(
            prokrust_contracts::canonical_sha256(&snapshot.data["spec"]["data"]).unwrap(),
            expected
        );
        snapshot.data["spec"]["data"]["coverage"]["completeFrom"] = Value::Null;
        assert_eq!(data_request_digest(&snapshot).unwrap(), expected);
        snapshot.data["spec"]["data"]["coverage"]["completeThrough"] =
            json!("2026-10-30T00:00:00.000000000Z");
        assert_ne!(data_request_digest(&snapshot).unwrap(), expected);
        snapshot.data["spec"]["data"]["unknown"] = json!(true);
        assert!(data_request_digest(&snapshot).is_err());
    }
    #[derive(Clone)]
    struct State {
        snapshot: Arc<Mutex<Value>>,
        build: Arc<Mutex<Option<Value>>>,
        previous: Arc<Mutex<Value>>,
        race: bool,
    }
    async fn server(
        race: bool,
    ) -> (
        crate::kubernetes::Kubernetes,
        Client,
        State,
        tokio::task::JoinHandle<()>,
    ) {
        use axum::{
            Json, Router,
            extract::{Request, State as Extract},
            http::StatusCode,
            response::IntoResponse,
        };
        async fn handler(
            Extract(state): Extract<State>,
            request: Request,
        ) -> axum::response::Response {
            assert_eq!(request.headers()["authorization"], "Bearer caller");
            if request.uri().path().contains("/tablesnapshots/") {
                return Json(state.snapshot.lock().await.clone()).into_response();
            }
            if request.uri().path().ends_with("/snapshotbuilds/previous") {
                return Json(state.previous.lock().await.clone()).into_response();
            }
            if request.method() == axum::http::Method::POST {
                let bytes = axum::body::to_bytes(request.into_body(), 64 * 1024)
                    .await
                    .unwrap();
                let mut body: Value = serde_json::from_slice(&bytes).unwrap();
                body["metadata"]["uid"] = json!("build-uid");
                body["metadata"]["resourceVersion"] = json!("1");
                *state.build.lock().await = Some(body.clone());
                if !state.race {
                    return Json(body).into_response();
                }
                return (StatusCode::CONFLICT,Json(json!({"kind":"Status","code":409,"reason":"AlreadyExists","message":"concurrent create"}))).into_response();
            }
            if let Some(build) = state.build.lock().await.clone() {
                return Json(build).into_response();
            }
            (
                StatusCode::NOT_FOUND,
                Json(
                    json!({"kind":"Status","code":404,"reason":"NotFound","message":"not created"}),
                ),
            )
                .into_response()
        }
        let snapshot = json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"TableSnapshot","metadata":{"namespace":"tenant","name":"orders","uid":"snapshot-uid","generation":1},"spec":{"data":data_fixture()},"status":{"phase":"Failed","observedGeneration":1,"lastAttemptOrdinal":1,"lastBuildRef":{"name":"previous","uid":"previous-uid","ordinal":1}}});
        let digest =
            data_request_digest(&serde_json::from_value(snapshot.clone()).unwrap()).unwrap();
        let previous = json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"SnapshotBuild","metadata":{"namespace":"tenant","name":"previous","uid":"previous-uid","generation":1},"spec":{"request":{"snapshotRef":{"kind":"TableSnapshot","name":"orders","uid":"snapshot-uid"},"ordinal":1,"dataRequestDigest":digest}},"status":{"phase":"Failed","cleanup":"Clean","observedGeneration":1}});
        let state = State {
            snapshot: Arc::new(Mutex::new(snapshot)),
            previous: Arc::new(Mutex::new(previous)),
            build: Default::default(),
            race,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new().fallback(handler).with_state(state.clone());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut config = kube::Config::new(format!("http://{address}").parse().unwrap());
        config.auth_info.token = Some("caller".into());
        let _ = rustls::crypto::ring::default_provider().install_default();
        (
            crate::kubernetes::Kubernetes::new(config.clone()),
            Client::try_from(config).unwrap(),
            state,
            task,
        )
    }
    fn request() -> RetrySnapshotRequest {
        RetrySnapshotRequest {
            namespace: "tenant".into(),
            kind: "TableSnapshot".into(),
            name: "orders".into(),
            uid: "snapshot-uid".into(),
            request_id: "request-123".into(),
            ..Default::default()
        }
    }
    #[tokio::test]
    async fn replay_survives_source_checkpoint_active_claim_and_ordinal_progress() {
        let (backend, client, state, task) = server(false).await;
        let first = retry(&backend, client.clone(), request()).await.unwrap();
        state.snapshot.lock().await["status"] = json!({"lastAttemptOrdinal":1,"activeBuildRef":{"name":first.name,"uid":first.uid},"sourceResolution":{"resolution":{"digest":format!("sha256:{}","a".repeat(64))}}});
        let replay = retry(&backend, client.clone(), request()).await.unwrap();
        assert_eq!(first.uid, replay.uid);
        let mut changed = request();
        changed.resources =
            Some(serde_json::from_value(json!({"requests":{"memory":"4Gi"}})).unwrap()).into();
        assert_eq!(
            retry(&backend, client, changed).await.unwrap_err().code,
            ErrorCode::AlreadyExists
        );
        task.abort();
    }
    #[tokio::test]
    async fn concurrent_same_request_adopts_exact_created_build() {
        let (backend, client, _, task) = server(true).await;
        assert_eq!(
            retry(&backend, client, request()).await.unwrap().uid,
            "build-uid"
        );
        task.abort();
    }
    #[tokio::test]
    async fn standalone_retry_never_creates_before_exact_current_clean_failure() {
        for case in [
            "missing", "replaced", "stale", "cleaning", "deleting", "target", "ordinal", "data",
        ] {
            let (backend, client, state, task) = server(false).await;
            match case {
                "missing" => state.snapshot.lock().await["status"]["lastBuildRef"] = Value::Null,
                "replaced" => state.previous.lock().await["metadata"]["uid"] = json!("replacement"),
                "stale" => state.previous.lock().await["status"]["observedGeneration"] = json!(0),
                "cleaning" => state.previous.lock().await["status"]["cleanup"] = json!("Cleaning"),
                "deleting" => {
                    state.previous.lock().await["metadata"]["deletionTimestamp"] =
                        json!("2026-10-30T12:00:00Z")
                }
                "target" => {
                    state.previous.lock().await["spec"]["request"]["snapshotRef"]["uid"] =
                        json!("other")
                }
                "ordinal" => state.previous.lock().await["spec"]["request"]["ordinal"] = json!(2),
                "data" => {
                    state.previous.lock().await["spec"]["request"]["dataRequestDigest"] =
                        json!("changed")
                }
                _ => unreachable!(),
            }
            assert_eq!(
                retry(&backend, client, request()).await.unwrap_err().code,
                ErrorCode::FailedPrecondition,
                "{case}"
            );
            assert!(state.build.lock().await.is_none(), "{case}");
            task.abort();
        }
    }
}
