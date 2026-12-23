//! Opt-in, single-entity inference on a ready workspace endpoint.
//! Only namespace enrollment uses the broker. Resource reads and the separate
//! predict permission check use the active caller. KServe receives no credentials.
mod kserve;
mod schema;
#[cfg(test)]
mod tests;

use crate::{
    auth::access::{CallerClient, CallerPrincipal},
    kubernetes::{Kubernetes, Workspace},
};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use kserve::Error;
use kube::Api;
use prokrust_api::{ConditionState, InferenceEndpoint, InferenceEndpointPhase, RequestContext};
use prokrust_contracts::validate_sha256_digest;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{sync::Semaphore, time::timeout};

type Result<T> = std::result::Result<T, Error>;
const INVALID: Error = Error {
    status: StatusCode::BAD_REQUEST,
    code: "INVALID_PLAYGROUND_REQUEST",
    message: "Check the endpoint identity, entity, time and event rows.",
};
const DENIED: Error = Error {
    status: StatusCode::FORBIDDEN,
    code: "PREDICT_FORBIDDEN",
    message: "Your workspace identity cannot run predictions on this endpoint.",
};
const STALE: Error = Error {
    status: StatusCode::CONFLICT,
    code: "ENDPOINT_CHANGED",
    message: "The endpoint changed or is not ready. Refresh the endpoint.",
};
const UNAVAILABLE: Error = Error {
    status: StatusCode::SERVICE_UNAVAILABLE,
    code: "PLAYGROUND_UNAVAILABLE",
    message: "Could not verify the endpoint or access permissions. Try again.",
};
const LIMIT: Error = Error {
    status: StatusCode::PAYLOAD_TOO_LARGE,
    code: "INFERENCE_LIMIT_EXCEEDED",
    message: "Reduce the size or number of event rows.",
};
const BUSY: Error = Error {
    status: StatusCode::TOO_MANY_REQUESTS,
    code: "INFERENCE_OVERLOADED",
    message: "The playground is busy. Try again shortly.",
};

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let mut response = (
            self.status,
            Json(json!({"code":self.code,"message":self.message})),
        )
            .into_response();
        if matches!(self.code, "TEMPORAL_INDEX_WARMING" | "INFERENCE_OVERLOADED") {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
        }
        response
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Input {
    namespace: String,
    name: String,
    uid: String,
    revision_digest: String,
    entity_id: Option<String>,
    timestamp_ns: Option<String>,
    context: Option<String>,
}

struct Playground {
    kube: Arc<Kubernetes>,
    slots: Semaphore,
}

pub(crate) fn routes(state: Arc<Kubernetes>) -> Router {
    if std::env::var("PROKRUST_INFERENCE_PLAYGROUND").as_deref() != Ok("true") {
        return Router::new();
    }
    Router::new()
        .route(
            "/prokrust.api.v1alpha1.PlaygroundService/Describe",
            post(describe),
        )
        .route(
            "/prokrust.api.v1alpha1.PlaygroundService/Predict",
            post(predict),
        )
        .with_state(Arc::new(Playground {
            kube: state,
            slots: Semaphore::new(8),
        }))
}

async fn describe(State(state): State<Arc<Playground>>, req: Request) -> Response {
    handle(&state, req, false).await
}
async fn predict(State(state): State<Arc<Playground>>, req: Request) -> Response {
    handle(&state, req, true).await
}
async fn handle(state: &Playground, req: Request, predict: bool) -> Response {
    let mut response = timeout(Duration::from_secs(55), execute(state, req, predict))
        .await
        .unwrap_or(Err(Error {
            status: StatusCode::GATEWAY_TIMEOUT,
            code: "PLAYGROUND_TIMEOUT",
            message: "The playground request timed out.",
        }))
        .map(Json)
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn execute(state: &Playground, req: Request, predict: bool) -> Result<Value> {
    let (parts, body) = req.into_parts();
    let caller = if let Some(caller) = parts.extensions.get::<CallerClient>() {
        caller.0.clone()
    } else {
        state
            .kube
            .client(&connectrpc::RequestContext::new(parts.headers.clone()))
            .map_err(|_| Error {
                status: StatusCode::UNAUTHORIZED,
                code: "UNAUTHENTICATED",
                message: "Authentication required.",
            })?
    };
    if !parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.split(';').next())
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(INVALID);
    }
    let _permit = state.slots.try_acquire().map_err(|_| BUSY)?;
    let bytes = timeout(
        Duration::from_secs(5),
        axum::body::to_bytes(body, if predict { 2 * 1024 * 1024 } else { 4096 }),
    )
    .await
    .map_err(|_| INVALID)?
    .map_err(|_| LIMIT)?;
    let input: Input = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if !kserve::label(&input.namespace)
        || !kserve::label(&input.name)
        || input.name.len() + "-predictor".len() > 63
        || input.uid.is_empty()
        || input.uid.len() > 128
        || validate_sha256_digest(&input.revision_digest, "revision").is_err()
        || predict != input.entity_id.is_some()
        || input
            .entity_id
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.len() > 1024)
        || !predict && (input.timestamp_ns.is_some() || input.context.is_some())
    {
        return Err(INVALID);
    }
    let principal = parts.extensions.get::<CallerPrincipal>();
    if principal.is_some_and(|p| p.namespace != input.namespace) {
        return Err(DENIED);
    }
    let api = Api::<InferenceEndpoint>::namespaced(caller.clone(), &input.namespace);
    let endpoint = timeout(Duration::from_secs(8), async {
        match crate::deletion::allowed_verb(
            caller.clone(),
            &input.namespace,
            "inferenceendpoints",
            &input.name,
            "predict",
        )
        .await
        {
            Some(true) => {}
            Some(false) => return Err(DENIED),
            None => return Err(UNAVAILABLE),
        }
        let workspace = Workspace::get(&state.kube, &input.namespace, true)
            .await
            .map_err(|_| DENIED)?;
        if principal.is_some_and(|p| p.namespace_uid != workspace.uid) {
            return Err(DENIED);
        }
        read_endpoint(&api, &input).await
    })
    .await
    .map_err(|_| UNAVAILABLE)??;
    let revision = ready(&endpoint, &input)?;
    let policy = endpoint.spec.request_context.as_ref();
    if let Some(raw) = &input.context {
        validate_context(raw, policy.ok_or(INVALID)?)?;
    }
    let predictor = kserve::connect(
        &input.namespace,
        &input.name,
        revision.model,
        revision.graph,
    )
    .await?;
    if predictor.context != policy.is_some() {
        return Err(STALE);
    }
    let Some(entity) = &input.entity_id else {
        let mut description = json!({"entityDatatype":predictor.entity_datatype, "temporal":predictor.temporal, "tables":[]});
        if let Some(ns) = predictor.complete_through_ns {
            description["completeThroughNs"] = json!(ns);
        }
        if let Some(policy) = policy {
            description["maxBytes"] = json!(policy.max_bytes);
            description["tables"] =
                schema::tables(caller, &input.namespace, &endpoint, policy).await;
        }
        return Ok(description);
    };
    let time = input.timestamp_ns.as_deref();
    let baseline = predictor.infer(entity, time, None).await?;
    let mut result = json!({"baseline":baseline});
    if let Some(context) = &input.context {
        result["withEvent"] = predictor.infer(entity, time, Some(context)).await?;
    }
    // A rollout or replacement while the predictor was running invalidates both rows.
    let current = read_endpoint(&api, &input).await?;
    if ready(&current, &input)? != revision {
        return Err(STALE);
    }
    Ok(result)
}

async fn read_endpoint(api: &Api<InferenceEndpoint>, input: &Input) -> Result<InferenceEndpoint> {
    api.get(&input.name).await.map_err(|e| match e {
        kube::Error::Api(e) if matches!(e.code, 401 | 403) => DENIED,
        kube::Error::Api(e) if e.code == 404 => STALE,
        _ => UNAVAILABLE,
    })
}

#[derive(PartialEq)]
struct Revision<'a> {
    model: &'a str,
    graph: &'a str,
    service_uid: &'a str,
    generation: i64,
}

fn ready<'a>(endpoint: &'a InferenceEndpoint, input: &Input) -> Result<Revision<'a>> {
    let meta = &endpoint.metadata;
    let generation = meta.generation.filter(|n| *n > 0).ok_or(STALE)?;
    let status = endpoint.status.as_ref().ok_or(STALE)?;
    let service = status.inference_service_ref.as_ref().ok_or(STALE)?;
    let revision = Some(input.revision_digest.as_str());
    if meta.namespace.as_ref() != Some(&input.namespace)
        || meta.name.as_ref() != Some(&input.name)
        || meta.uid.as_ref() != Some(&input.uid)
        || meta.deletion_timestamp.is_some()
        || status.observed_generation != Some(generation)
        || status.phase != Some(InferenceEndpointPhase::Ready)
        || !status.conditions.iter().any(|c| {
            c.type_ == "Ready"
                && c.status == ConditionState::True
                && c.observed_generation == generation
        })
        || status.desired_revision_digest.as_deref() != revision
        || status.available_revision_digest.as_deref() != revision
        || service.kind != "InferenceService"
        || service.api_version != "serving.kserve.io/v1beta1"
        || service.name != input.name
        || service.uid.is_empty()
        || service.execution_digest.as_deref() != revision
    {
        return Err(STALE);
    }
    let model = status.loaded_model_digest.as_deref().ok_or(STALE)?;
    let graph = status.loaded_graph_digest.as_deref().ok_or(STALE)?;
    validate_sha256_digest(model, "model").map_err(|_| STALE)?;
    validate_sha256_digest(graph, "graph").map_err(|_| STALE)?;
    Ok(Revision {
        model,
        graph,
        service_uid: &service.uid,
        generation,
    })
}

fn validate_context(raw: &str, policy: &RequestContext) -> Result<()> {
    if raw.len() > policy.max_bytes as usize {
        return Err(LIMIT);
    }
    let rows: Value = serde_json::from_str(raw).map_err(|_| INVALID)?;
    let events = rows.as_object().filter(|m| !m.is_empty()).ok_or(INVALID)?;
    for (alias, entries) in events {
        let table = policy
            .tables
            .iter()
            .find(|t| &t.alias == alias)
            .ok_or(INVALID)?;
        let entries = entries
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or(INVALID)?;
        if entries.len() > table.max_rows as usize {
            return Err(LIMIT);
        }
        if entries
            .iter()
            .any(|r| r.as_object().is_none_or(|m| m.is_empty()))
        {
            return Err(INVALID);
        }
    }
    Ok(())
}
