//! Authenticated native capture controls. Every operation uses the caller's Kubernetes identity.
use crate::kubernetes::Kubernetes;
use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use kube::{
    Api, ResourceExt,
    api::{ListParams, Patch, PatchParams, PostParams},
    core::{ApiResource, DynamicObject, GroupVersionKind},
};
use prokrust_api::{
    PerformanceCapture, PerformanceCaptureSpec, PerformanceTargetKind, PerformanceTargetReference,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Input {
    namespace: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    uid: String,
    #[serde(default)]
    target_ref: Option<PerformanceTargetReference>,
    #[serde(default)]
    spec: Option<PerformanceCaptureSpec>,
    #[serde(default)]
    artifact: String,
}
pub(crate) fn routes(state: Arc<Kubernetes>) -> Router {
    Router::new()
        .route(
            "/prokrust.performance.v1.PerformanceService/{operation}",
            post(handle),
        )
        .with_state(state)
}
fn failure(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({"message":message}))).into_response()
}
fn target_api(
    client: kube::Client,
    namespace: &str,
    kind: PerformanceTargetKind,
) -> Api<DynamicObject> {
    if kind == PerformanceTargetKind::ConnectorService {
        return Api::namespaced_with(
            client,
            namespace,
            &ApiResource::from_gvk_with_plural(
                &GroupVersionKind::gvk("", "v1", "Service"),
                "services",
            ),
        );
    }
    let (kind, plural) = match kind {
        PerformanceTargetKind::SnapshotBuild => ("SnapshotBuild", "snapshotbuilds"),
        PerformanceTargetKind::TrainingRun => ("TrainingRun", "trainingruns"),
        PerformanceTargetKind::PredictionRun => ("PredictionRun", "predictionruns"),
        PerformanceTargetKind::InferenceEndpoint => ("InferenceEndpoint", "inferenceendpoints"),
        PerformanceTargetKind::BallistaCluster => ("BallistaCluster", "ballistaclusters"),
        PerformanceTargetKind::ConnectorService => unreachable!(),
    };
    Api::namespaced_with(
        client,
        namespace,
        &crate::kubernetes::core_resource(kind, plural),
    )
}
async fn handle(
    State(state): State<Arc<Kubernetes>>,
    Path(operation): Path<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let client = if let Some(caller) = parts.extensions.get::<crate::auth::access::CallerClient>() {
        Ok(caller.0.clone())
    } else {
        state.client(&connectrpc::RequestContext::new(parts.headers))
    };
    let client = match client {
        Ok(v) => v,
        Err(_) => return failure(StatusCode::UNAUTHORIZED, "Authentication required"),
    };
    let bytes = match axum::body::to_bytes(body, 16384).await {
        Ok(v) => v,
        Err(_) => return failure(StatusCode::BAD_REQUEST, "Capture request exceeds limit"),
    };
    let input: Input = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return failure(StatusCode::BAD_REQUEST, "Invalid capture request"),
    };
    if crate::kubernetes::validate_identity(
        &input.namespace,
        if input.name.is_empty() {
            "capture"
        } else {
            &input.name
        },
    )
    .is_err()
    {
        return failure(StatusCode::BAD_REQUEST, "Invalid resource identity");
    }
    if parts
        .extensions
        .get::<crate::auth::access::CallerPrincipal>()
        .is_some_and(|p| p.namespace != input.namespace)
    {
        return failure(StatusCode::FORBIDDEN, "Workspace context differs");
    }
    if operation == "Download" {
        return download_capture(&state, client, input).await;
    }
    let result = execute(&state, client, &operation, input).await;
    let mut response = match result {
        Ok(value) => Json(value).into_response(),
        Err((status, message)) => failure(status, &message),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}
type Result<T> = std::result::Result<T, (StatusCode, String)>;
fn kube_error(e: kube::Error) -> (StatusCode, String) {
    let status = match &e {
        kube::Error::Api(e) => StatusCode::from_u16(e.code).unwrap_or(StatusCode::BAD_GATEWAY),
        _ => StatusCode::BAD_GATEWAY,
    };
    (
        status,
        if status == StatusCode::FORBIDDEN {
            "Workspace permission denied"
        } else {
            "Capture resource request failed"
        }
        .into(),
    )
}
fn bad(message: &str) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, message.into())
}

/// Service captures resolve only installation-owned connector roots. Reading the
/// core Service alone never grants access to the backing source connection.
async fn authorize_target(
    state: &Kubernetes,
    client: kube::Client,
    namespace: &str,
    target: &PerformanceTargetReference,
) -> Result<(String, Option<Vec<(std::net::SocketAddr, String)>>)> {
    let object = target_api(client.clone(), namespace, target.kind)
        .get(&target.name)
        .await
        .map_err(kube_error)?;
    if object.uid().as_deref() != Some(&target.uid) || object.metadata.deletion_timestamp.is_some()
    {
        return Err(bad("Target identity changed"));
    }
    if target.kind != PerformanceTargetKind::ConnectorService {
        return Ok((target.uid.clone(), None));
    }
    use k8s_openapi::api::core::v1::{ConfigMap, Namespace};
    use prokrust_connector_control::runtime::{PinnedRuntime, RuntimePurpose, resolve_endpoints};
    let broker =
        crate::kubernetes::client_from_config(state.broker_config.clone()).map_err(kube_error)?;
    let namespaces = Api::<Namespace>::all(broker.clone());
    let records = Api::<ConfigMap>::namespaced(broker.clone(), namespace);
    let (workspace, installation, record) = tokio::try_join!(
        namespaces.get(namespace),
        namespaces.get(&state.broker_config.default_namespace),
        records.get(&target.name),
    )
    .map_err(kube_error)?;
    let workspace_uid = workspace
        .uid()
        .ok_or_else(|| bad("Workspace identity missing"))?;
    let installation_uid = installation
        .uid()
        .ok_or_else(|| bad("Installation identity missing"))?;
    if workspace.metadata.deletion_timestamp.is_some()
        || installation.metadata.deletion_timestamp.is_some()
    {
        return Err(bad("Connector workspace is deleting"));
    }
    let labels = record
        .metadata
        .labels
        .as_ref()
        .ok_or_else(|| bad("Connector root identity missing"))?;
    let connection_uid = labels
        .get("prokrust.ai/connector-uid")
        .ok_or_else(|| bad("Connector root identity missing"))?;
    if connection_uid.is_empty()
        || target.name != format!("connector-{connection_uid}")
        || labels
            .get("prokrust.ai/connector-platform-root")
            .map(String::as_str)
            != Some("control")
        || labels.get("prokrust.ai/connector-workspace-uid") != Some(&workspace_uid)
        || labels.get("prokrust.ai/connector-installation-uid") != Some(&installation_uid)
        || record.uid().as_deref().is_none_or(str::is_empty)
        || record.metadata.deletion_timestamp.is_some()
        || !record.owner_references().is_empty()
    {
        return Err(bad("Connector root identity changed"));
    }
    let annotations = record
        .metadata
        .annotations
        .as_ref()
        .ok_or_else(|| bad("Connector root reference missing"))?;
    let field = |key: &str| {
        annotations
            .get(key)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| bad("Connector root reference missing"))
    };
    let registry = state
        .connectors
        .current()
        .map_err(|_| bad("Connector registry unavailable"))?;
    let (provider, kind) = registry
        .lookup(
            field("prokrust.ai/connector-api-version")?,
            field("prokrust.ai/connector-kind")?,
        )
        .map_err(|_| bad("Connector provider unavailable"))?;
    // Deliberately caller-scoped: the broker may read only protected runtime roots.
    let connection = Api::<DynamicObject>::namespaced_with(client, namespace, &kind.resource)
        .get(field("prokrust.ai/connector-name")?)
        .await
        .map_err(kube_error)?;
    if connection.uid().as_deref() != Some(connection_uid) {
        return Err(bad("Connector connection identity changed"));
    }
    let pinned = PinnedRuntime::read(
        provider,
        namespace,
        &workspace_uid,
        &installation_uid,
        &connection,
        RuntimePurpose::ExistingWork,
    )
    .map_err(|_| bad("Connector runtime unavailable"))?;
    let epoch = record
        .data
        .as_ref()
        .and_then(|d| d.get("epoch"))
        .and_then(|s| s.parse::<u64>().ok());
    if pinned.service != target.name
        || pinned.service_uid != target.uid
        || epoch != Some(pinned.admission_epoch)
    {
        return Err(bad("Connector runtime identity changed"));
    }
    let endpoints = resolve_endpoints(broker, &pinned)
        .await
        .map_err(|_| bad("Connector runtime endpoints unavailable"))?;
    let owner = connection.data["status"]["runtime"]["deploymentUID"]
        .as_str()
        .filter(|uid| !uid.is_empty())
        .ok_or_else(|| bad("Connector deployment identity missing"))?;
    Ok((owner.into(), Some(endpoints)))
}

async fn pod_belongs(
    client: kube::Client,
    namespace: &str,
    pod: &k8s_openapi::api::core::v1::Pod,
    target: &str,
) -> Result<bool> {
    let mut owners = pod.owner_references().to_vec();
    for _ in 0..8 {
        let Some(owner) = owners.into_iter().find(|o| o.controller == Some(true)) else {
            return Ok(false);
        };
        if owner.uid == target {
            return Ok(true);
        }
        let (group, version, plural) = match owner.kind.as_str() {
            "Workflow" => ("argoproj.io", "v1alpha1", "workflows"),
            "Deployment" => ("apps", "v1", "deployments"),
            "ReplicaSet" => ("apps", "v1", "replicasets"),
            "Job" => ("batch", "v1", "jobs"),
            "InferenceService" => ("serving.kserve.io", "v1beta1", "inferenceservices"),
            "Revision" => ("serving.knative.dev", "v1", "revisions"),
            "Configuration" => ("serving.knative.dev", "v1", "configurations"),
            "Service" => ("serving.knative.dev", "v1", "services"),
            _ => return Ok(false),
        };
        let ar = ApiResource::from_gvk_with_plural(
            &GroupVersionKind::gvk(group, version, &owner.kind),
            plural,
        );
        if owner.api_version != ar.api_version {
            return Ok(false);
        }
        let parent = match Api::<DynamicObject>::namespaced_with(client.clone(), namespace, &ar)
            .get_opt(&owner.name)
            .await
        {
            Ok(Some(parent)) => parent,
            // The target itself was authorized before inventory. An unrelated
            // owner chain the caller cannot prove does not identify this Pod.
            Ok(None) => return Ok(false),
            Err(kube::Error::Api(status)) if status.code == 403 => return Ok(false),
            Err(error) => return Err(kube_error(error)),
        };
        if parent.uid().as_deref() != Some(&owner.uid) {
            return Ok(false);
        }
        owners = parent.owner_references().to_vec();
    }
    Ok(false)
}
fn running_target_container(container: &k8s_openapi::api::core::v1::ContainerStatus) -> bool {
    container
        .state
        .as_ref()
        .is_some_and(|s| s.running.is_some())
        && !["wait", "istio-proxy", "queue-proxy"].contains(&container.name.as_str())
}

async fn download_capture(state: &Kubernetes, client: kube::Client, input: Input) -> Response {
    let Ok(_permit) = state.artifact_slots.clone().try_acquire_owned() else {
        return failure(
            StatusCode::TOO_MANY_REQUESTS,
            "Another artifact is being read; retry shortly",
        );
    };
    let result = async {
        let capture = Api::<PerformanceCapture>::namespaced(client.clone(), &input.namespace)
            .get(&input.name)
            .await
            .map_err(kube_error)?;
        if capture.uid().as_deref() != Some(&input.uid) {
            return Err(bad("Capture identity changed"));
        }
        let reference = capture
            .status
            .as_ref()
            .and_then(|s| s.artifact.as_ref())
            .ok_or_else(|| bad("Capture artifact unavailable"))?;
        let bytes = crate::artifacts::performance_bytes(
            state,
            client,
            &input.namespace,
            &input.uid,
            reference,
        )
        .await
        .map_err(|_| bad("Capture artifact could not be verified"))?;
        let mut response = bytes.into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            axum::http::HeaderValue::from_str(&reference.media_type)
                .map_err(|_| bad("Invalid artifact media type"))?,
        );
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        Ok(response)
    }
    .await;
    match result {
        Ok(response) => response,
        Err((status, message)) => failure(status, &message),
    }
}
async fn execute(
    state: &Kubernetes,
    client: kube::Client,
    operation: &str,
    input: Input,
) -> Result<Value> {
    let captures = Api::<PerformanceCapture>::namespaced(client.clone(), &input.namespace);
    match operation {
        "Create" => {
            let mut spec = input
                .spec
                .ok_or_else(|| bad("Capture specification required"))?;
            if !(5..=120).contains(&spec.duration_seconds)
                || !(19..=99).contains(&spec.sample_rate_hz)
            {
                return Err(bad("Capture duration or rate exceeds bounds"));
            }
            authorize_target(state, client.clone(), &input.namespace, &spec.target_ref).await?;
            let broker = crate::kubernetes::client_from_config(state.broker_config.clone())
                .map_err(kube_error)?;
            let namespace = Api::<k8s_openapi::api::core::v1::Namespace>::all(broker)
                .get(&input.namespace)
                .await
                .map_err(kube_error)?;
            spec.workspace_uid = namespace
                .uid()
                .ok_or_else(|| bad("Workspace identity missing"))?;
            let mut object = PerformanceCapture::new(&input.name, spec);
            object.metadata.namespace = Some(input.namespace);
            Ok(serde_json::to_value(
                captures
                    .create(&PostParams::default(), &object)
                    .await
                    .map_err(kube_error)?,
            )
            .map_err(|_| bad("Capture encoding failed"))?)
        }
        "Targets" => {
            let target = input
                .target_ref
                .ok_or_else(|| bad("Target reference required"))?;
            let (owner_uid, endpoints) =
                authorize_target(state, client.clone(), &input.namespace, &target).await?;
            let pods = Api::<k8s_openapi::api::core::v1::Pod>::namespaced(
                client.clone(),
                &input.namespace,
            )
            .list(&ListParams::default().limit(256))
            .await
            .map_err(kube_error)?;
            if pods.metadata.continue_.is_some_and(|s| !s.is_empty()) {
                return Err(bad("Target inventory exceeds limit"));
            }
            let mut targets = vec![];
            for pod in pods.items {
                if pod.metadata.deletion_timestamp.is_some() {
                    continue;
                }
                if let Some(status) = &pod.status {
                    let containers = status.container_statuses.as_deref().unwrap_or_default();
                    if !containers.iter().any(running_target_container)
                        || !pod_belongs(client.clone(), &input.namespace, &pod, &owner_uid).await?
                    {
                        continue;
                    }
                    for container in containers.iter().filter(|c| running_target_container(c)) {
                        if let Some(endpoints) = &endpoints {
                            let image = pod
                                .spec
                                .as_ref()
                                .and_then(|s| {
                                    s.containers.iter().find(|c| c.name == container.name)
                                })
                                .and_then(|c| c.image.as_deref());
                            if container.name != "runtime"
                                || !endpoints.iter().any(|(address, digest)| {
                                    status
                                        .pod_ip
                                        .as_deref()
                                        .and_then(|ip| ip.parse::<std::net::IpAddr>().ok())
                                        == Some(address.ip())
                                        && image.is_some_and(|image| {
                                            image.ends_with(&format!("@{digest}"))
                                        })
                                })
                            {
                                continue;
                            }
                        }
                        targets.push(json!({"podUid":pod.uid(),"podName":pod.name_any(),"containerName":container.name,"imageId":container.image_id}));
                    }
                }
            }
            Ok(json!({"targets":targets}))
        }
        "List" => {
            let target = input
                .target_ref
                .ok_or_else(|| bad("Target reference required"))?;
            authorize_target(state, client.clone(), &input.namespace, &target).await?;
            let list = captures
                .list(&ListParams::default().limit(256))
                .await
                .map_err(kube_error)?;
            if list
                .metadata
                .continue_
                .as_ref()
                .is_some_and(|s| !s.is_empty())
            {
                return Err(bad("Capture history exceeds bounded page"));
            }
            Ok(
                json!({"items":list.items.into_iter().filter(|c|c.spec.target_ref.uid==target.uid).collect::<Vec<_>>()}),
            )
        }
        "Get" | "Cancel" | "View" => {
            let capture = captures.get(&input.name).await.map_err(kube_error)?;
            if capture.uid().as_deref() != Some(&input.uid) {
                return Err(bad("Capture identity changed"));
            }
            if operation == "Cancel" {
                let patch = json!({"metadata":{"uid":input.uid,"resourceVersion":capture.metadata.resource_version,"annotations":{"ml.prokrust.ai/cancel":"true"}}});
                return serde_json::to_value(
                    captures
                        .patch(&input.name, &PatchParams::default(), &Patch::Merge(&patch))
                        .await
                        .map_err(kube_error)?,
                )
                .map_err(|_| bad("Capture encoding failed"));
            }
            if operation == "Download" || operation == "View" {
                let status = capture
                    .status
                    .as_ref()
                    .ok_or_else(|| bad("Capture has no result"))?;
                let reference = if operation == "View" || input.artifact == "flamegraph" {
                    &status.flamegraph
                } else {
                    &status.artifact
                };
                let reference = reference
                    .as_ref()
                    .ok_or_else(|| bad("Capture artifact unavailable"))?;
                let bytes = crate::artifacts::performance_bytes(
                    state,
                    client,
                    &input.namespace,
                    &input.uid,
                    reference,
                )
                .await
                .map_err(|_| bad("Capture artifact could not be verified"))?;
                if operation == "View" {
                    return serde_json::from_slice(&bytes).map_err(|_| bad("Invalid flamegraph"));
                }
                return Err(bad("Use the capture download endpoint"));
            }
            serde_json::to_value(capture).map_err(|_| bad("Capture encoding failed"))
        }
        _ => Err((StatusCode::NOT_FOUND, "Unknown capture operation".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{HeaderMap, Request as HttpRequest},
        routing::get,
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn serving_targets_require_caller_authority_and_proven_pod_ancestry() {
        let owner = |api: &str, kind: &str, name: &str, uid: &str| json!({"apiVersion":api,"kind":kind,"name":name,"uid":uid,"controller":true});
        let pod = |name: &str, owner: Value| {
            json!({"apiVersion":"v1","kind":"Pod",
                "metadata":{"name":name,"uid":format!("{name}-uid"),"ownerReferences":[owner]},
                "status":{"containerStatuses":[{"name":"kserve-container","image":"server",
                    "imageID":"image-id","ready":true,"restartCount":0,
                    "state":{"running":{"startedAt":"2026-11-13T00:00:00Z"}}}]}})
        };
        let pods = json!({"apiVersion":"v1","kind":"PodList","metadata":{},"items":[
            pod("unreadable",owner("batch/v1","Job","private-job","job-uid")),
            pod("vanished",owner("apps/v1","ReplicaSet","missing","missing-uid")),
            pod("stale",owner("apps/v1","ReplicaSet","serving","replaced-uid")),
            pod("serving",owner("apps/v1","ReplicaSet","serving","replica-uid")),
        ]});
        let replicas = json!({"apiVersion":"apps/v1","kind":"ReplicaSet","metadata":{
            "name":"serving","uid":"replica-uid","ownerReferences":[
                owner("apps/v1","Deployment","serving","deployment-uid")]}});
        let deployment = json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":{
            "name":"serving","uid":"deployment-uid","ownerReferences":[
                owner("serving.kserve.io/v1beta1","InferenceService","serving","service-uid")]}});
        let service = json!({"apiVersion":"serving.kserve.io/v1beta1","kind":"InferenceService",
            "metadata":{"name":"serving","uid":"service-uid","ownerReferences":[
                owner("ml.prokrust.ai/v1beta1","InferenceEndpoint","endpoint","endpoint-uid")]}});
        let endpoint = json!({"apiVersion":"ml.prokrust.ai/v1beta1","kind":"InferenceEndpoint",
            "metadata":{"name":"endpoint","uid":"endpoint-uid"}});
        let kube_router = Router::new().fallback(get(move |request: Request| {
            let caller = request.headers().get(header::AUTHORIZATION).is_some_and(|v| v == "Bearer caller");
            let path = request.uri().path();
            let (code, value) = match (caller, path) {
                (true, "/apis/ml.prokrust.ai/v1beta1/namespaces/team/inferenceendpoints/endpoint") => (StatusCode::OK, endpoint.clone()),
                (true, "/api/v1/namespaces/team/pods") => (StatusCode::OK, pods.clone()),
                (true, "/apis/apps/v1/namespaces/team/replicasets/serving") => (StatusCode::OK, replicas.clone()),
                (true, "/apis/apps/v1/namespaces/team/deployments/serving") => (StatusCode::OK, deployment.clone()),
                (true, "/apis/serving.kserve.io/v1beta1/namespaces/team/inferenceservices/serving") => (StatusCode::OK, service.clone()),
                (true, "/apis/apps/v1/namespaces/team/replicasets/missing") => (StatusCode::NOT_FOUND,
                    json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":"NotFound","code":404})),
                _ => (StatusCode::FORBIDDEN,
                    json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":"Forbidden","code":403})),
            };
            async move { (code, Json(value)) }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, kube_router).await.unwrap() });
        let router = routes(Arc::new(Kubernetes::new(kube::Config::new(
            format!("http://{address}").parse().unwrap(),
        ))));
        for (bearer, target_uid, expected) in [
            ("denied", "endpoint-uid", StatusCode::FORBIDDEN),
            ("caller", "replacement-uid", StatusCode::BAD_REQUEST),
            ("caller", "endpoint-uid", StatusCode::OK),
        ] {
            let response = router
                .clone()
                .oneshot(
                    HttpRequest::builder()
                        .method("POST")
                        .uri("/prokrust.performance.v1.PerformanceService/Targets")
                        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            json!({"namespace":"team","targetRef":{
                    "kind":"InferenceEndpoint","name":"endpoint","uid":target_uid}})
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), expected);
            if expected == StatusCode::OK {
                let bytes = axum::body::to_bytes(response.into_body(), 16384)
                    .await
                    .unwrap();
                assert_eq!(
                    serde_json::from_slice::<Value>(&bytes).unwrap(),
                    json!({"targets":[
                        {"podUid":"serving-uid","podName":"serving","containerName":"kserve-container","imageId":"image-id"}
                    ]})
                );
            }
        }
        server.abort();
    }
    #[tokio::test]
    async fn connector_capture_requires_caller_service_read_and_owned_control_root() {
        let kube_router = Router::new()
            .route("/api/v1/namespaces/team/services/connector-source-uid", get(|headers: HeaderMap| async move {
                if headers.get("authorization").is_none_or(|v| v != "Bearer caller") {
                    return (StatusCode::FORBIDDEN, Json(json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":"Forbidden","code":403}))).into_response();
                }
                Json(json!({"apiVersion":"v1","kind":"Service","metadata":{"name":"connector-source-uid","uid":"service-uid"}})).into_response()
            }))
            .route("/api/v1/namespaces/{name}", get(|Path(name): Path<String>| async move {
                Json(json!({"apiVersion":"v1","kind":"Namespace","metadata":{"name":name,"uid":format!("{name}-uid")}}))
            }))
            .route("/api/v1/namespaces/team/configmaps/connector-source-uid", get(|| async {
                Json(json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"connector-source-uid","uid":"control-uid","labels":{"prokrust.ai/connector-uid":"source-uid","prokrust.ai/connector-platform-root":"control","prokrust.ai/connector-workspace-uid":"foreign","prokrust.ai/connector-installation-uid":"system-uid"}}}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, kube_router).await.unwrap() });
        let mut config = kube::Config::new(format!("http://{address}").parse().unwrap());
        config.default_namespace = "system".into();
        config.headers.push((
            header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer privileged"),
        ));
        let router = routes(Arc::new(Kubernetes::new(config)));
        for (bearer, uid, expected) in [
            ("denied", "service-uid", StatusCode::FORBIDDEN),
            ("caller", "replaced", StatusCode::BAD_REQUEST),
            ("caller", "service-uid", StatusCode::BAD_REQUEST),
        ] {
            let response = router.clone().oneshot(HttpRequest::builder().method("POST")
                .uri("/prokrust.performance.v1.PerformanceService/Targets")
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"namespace":"team","targetRef":{"kind":"ConnectorService","name":"connector-source-uid","uid":uid}}).to_string())).unwrap()).await.unwrap();
            assert_eq!(response.status(), expected);
        }
        server.abort();
    }
    #[tokio::test]
    async fn native_capture_routes_require_caller_identity_and_exact_capture_uid() {
        let kube_router=Router::new().route("/apis/platform.prokrust.ai/v1beta1/namespaces/team/performancecaptures/capture",get(|headers:HeaderMap|async move{
            if headers.get("authorization").is_none_or(|v|v!="Bearer caller") {return (StatusCode::FORBIDDEN,Json(json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":"Forbidden","code":403}))).into_response()}
            Json(json!({"apiVersion":"platform.prokrust.ai/v1beta1","kind":"PerformanceCapture","metadata":{"name":"capture","namespace":"team","uid":"capture-uid"},"spec":{"workspaceUid":"workspace-uid","targetRef":{"kind":"TrainingRun","name":"run","uid":"run-uid"},"mode":"Cpu"},"status":{"phase":"Ready"}})).into_response()
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, kube_router).await.unwrap() });
        let mut config = kube::Config::new(format!("http://{address}").parse().unwrap());
        config.headers.push((
            header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer privileged"),
        ));
        let router = routes(Arc::new(Kubernetes::new(config)));
        for (bearer, uid, expected) in [
            (None, "capture-uid", StatusCode::UNAUTHORIZED),
            (Some("denied"), "capture-uid", StatusCode::FORBIDDEN),
            (Some("caller"), "capture-uid", StatusCode::OK),
            (Some("caller"), "replacement", StatusCode::BAD_REQUEST),
        ] {
            let mut request = HttpRequest::builder()
                .method("POST")
                .uri("/prokrust.performance.v1.PerformanceService/Get")
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(token) = bearer {
                request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
            }
            let response = router
                .clone()
                .oneshot(
                    request
                        .body(Body::from(
                            json!({"namespace":"team","name":"capture","uid":uid}).to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), expected);
        }
        server.abort();
    }
}
