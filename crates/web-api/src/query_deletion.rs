//! Caller-scoped query deletion review and durable, identity-pinned opt-in.
//! Admission repeats authorization. The Operator alone cleans up children.
use crate::{
    deletion::{MAX_INVENTORY, allowed_verb, inventory_error, kind},
    kubernetes::{Kind, api, kube_error},
    proto::prokrust::api::v1alpha1::{
        DeleteResourceRequest, QueryCascadeReview, ResourceReference,
    },
    query_inventory::{self, Target},
};
use connectrpc::{ConnectError, ErrorCode};
use futures::{StreamExt, stream};
use kube::{
    Client,
    api::{ListParams, Patch, PatchParams},
    core::DynamicObject,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const CASCADE: &str = "ml.prokrust.ai/query-cascade";
const MAX_INTENT_SIZE: usize = 128 * 1024;

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    request_id: String,
    query_uid: String,
    reviewed_resource_version: String,
    children: Vec<Target>,
}

fn blocked(reason: impl Into<String>) -> ConnectError {
    ConnectError::new(ErrorCode::FailedPrecondition, reason.into())
}

fn existing(object: &DynamicObject) -> Result<Option<Intent>, ConnectError> {
    let intent = object
        .metadata
        .annotations
        .as_ref()
        .and_then(|map| map.get(CASCADE));
    let finalized = object
        .metadata
        .finalizers
        .as_ref()
        .is_some_and(|values| values.iter().any(|value| value == CASCADE));
    if intent.is_some() != finalized {
        return Err(blocked("Incomplete query deletion request"));
    }
    let Some(raw) = intent else { return Ok(None) };
    let value: Intent =
        serde_json::from_str(raw).map_err(|_| blocked("Invalid query deletion request"))?;
    if raw.len() > MAX_INTENT_SIZE
        || !(8..=64).contains(&value.request_id.chars().count())
        || value.reviewed_resource_version.is_empty()
        || object.metadata.uid.as_deref() != Some(&value.query_uid)
    {
        return Err(blocked(
            "Query deletion request does not match the current resource",
        ));
    }
    query_inventory::validate_targets(&value.children).map_err(blocked)?;
    Ok(Some(value))
}

fn reference(target: &Target) -> ResourceReference {
    ResourceReference {
        kind: target.kind.clone(),
        name: target.name.clone(),
        uid: target.uid.clone(),
        ..Default::default()
    }
}

async fn resources(client: Client, namespace: &str) -> Result<Vec<Value>, ConnectError> {
    let mut result = Vec::new();
    for &name in query_inventory::KINDS {
        let api = api(client.clone(), namespace, kind(name)?.0);
        let mut params = ListParams::default().limit(100);
        loop {
            let page = api.list(&params).await.map_err(inventory_error)?;
            if result.len() + page.items.len() > MAX_INVENTORY {
                return Err(blocked(
                    "Query dependency inventory exceeds the review limit",
                ));
            }
            for item in page.items {
                let mut value =
                    serde_json::to_value(item).map_err(|_| blocked("Invalid query dependency"))?;
                // Kubernetes JSON lists may omit TypeMeta on individual items.
                if !value["kind"].is_null() && value["kind"] != name {
                    return Err(blocked("Unexpected kind in query dependency inventory"));
                }
                value["kind"] = json!(name);
                result.push(value);
            }
            let Some(token) = page.metadata.continue_.filter(|s| !s.is_empty()) else {
                break;
            };
            params = params.continue_token(&token);
        }
    }
    Ok(result)
}

pub(crate) async fn review(
    client: Client,
    namespace: &str,
    query: &DynamicObject,
) -> Result<QueryCascadeReview, ConnectError> {
    let prior = existing(query)?;
    let value = serde_json::to_value(query).map_err(|_| blocked("Invalid PredictionQuery"))?;
    let items = resources(client.clone(), namespace).await?;
    let inventory = if let Some(intent) = &prior {
        let remaining = query_inventory::inventory_remaining(&value, &items, &intent.children)
            .map_err(blocked)?;
        if remaining.children != intent.children {
            return Err(blocked(
                "Query targets changed after the deletion request was accepted",
            ));
        }
        remaining
    } else {
        query_inventory::inventory(&value, &items).map_err(blocked)?
    };
    let mut review = QueryCascadeReview {
        children: inventory.children.iter().map(reference).collect(),
        blockers: inventory.blockers.iter().map(reference).collect(),
        active_count: inventory.active_count,
        ..Default::default()
    };
    if !inventory.blockers.is_empty() {
        review.reason = "Resolve external consumers, managed resources, incomplete lineage or pending work before deletion.".into();
        return Ok(review);
    }
    if inventory.children.is_empty() {
        review.reason = "No dependent resources require cascade deletion.".into();
        return Ok(review);
    }
    query_inventory::validate_targets(&inventory.children).map_err(blocked)?;
    // Bound access checks to avoid overwhelming the API on larger studies.
    let mut checks = Vec::with_capacity(inventory.children.len() + 1);
    if prior.is_none() {
        checks.push((
            "patch",
            "predictionqueries",
            query.metadata.name.clone().unwrap_or_default(),
        ));
    }
    for target in inventory.children {
        checks.push(("delete", kind(&target.kind)?.1, target.name));
    }
    let mut pending = Vec::with_capacity(checks.len());
    for (verb, plural, name) in checks {
        let client = client.clone();
        pending.push(async move {
            let permission = allowed_verb(client, namespace, plural, &name, verb).await;
            (verb, plural, name, permission)
        });
    }
    let decisions = stream::iter(pending).buffered(8).collect::<Vec<_>>().await;
    review.permissions_known = decisions.iter().all(|(_, _, _, p)| p.is_some());
    if let Some((verb, plural, name, permission)) =
        decisions.into_iter().find(|(_, _, _, p)| *p != Some(true))
    {
        review.reason = if permission.is_none() {
            format!("Could not establish permission to {verb} {plural}/{name}")
        } else {
            format!("This identity cannot {verb} {plural}/{name}")
        };
    } else {
        review.allowed = true;
    }
    Ok(review)
}

pub(crate) async fn persist(
    client: Client,
    object: DynamicObject,
    req: &DeleteResourceRequest,
    review: &QueryCascadeReview,
) -> Result<DynamicObject, ConnectError> {
    let selection = req
        .query_cascade
        .as_option()
        .ok_or_else(|| blocked("Missing query deletion selection"))?;
    if !(8..=64).contains(&selection.request_id.chars().count()) {
        return Err(ConnectError::new(
            ErrorCode::InvalidArgument,
            "Query deletion request_id must contain 8..64 characters",
        ));
    }
    if object.metadata.uid.as_deref() != Some(&req.uid)
        || object.metadata.deletion_timestamp.is_some()
        || crate::setup::managed(&object.metadata)
    {
        return Err(blocked(
            "Query identity or ownership changed. Review deletion again.",
        ));
    }
    if !review.allowed || !review.permissions_known || !review.blockers.is_empty() {
        return Err(blocked(&review.reason));
    }
    let mut children: Vec<_> = selection
        .children
        .iter()
        .map(|v| Target {
            kind: v.kind.clone(),
            name: v.name.clone(),
            uid: v.uid.clone(),
        })
        .collect();
    children.sort();
    query_inventory::validate_targets(&children).map_err(blocked)?;
    if children.len() != review.children.len()
        || !children
            .iter()
            .zip(&review.children)
            .all(|(t, r)| t.kind == r.kind && t.name == r.name && t.uid == r.uid)
    {
        return Err(blocked(
            "Query dependencies changed. Review deletion again.",
        ));
    }
    let current = object.metadata.resource_version.as_deref() == Some(&req.resource_version);
    if let Some(prior) = existing(&object)? {
        if prior.request_id != selection.request_id
            || prior.children != children
            || (!current && prior.reviewed_resource_version != req.resource_version)
        {
            return Err(blocked(
                "An accepted query cascade can only be retried with the original request ID and children",
            ));
        }
        return Ok(object);
    }
    if !current {
        return Err(ConnectError::new(
            ErrorCode::Aborted,
            "Query changed. Review deletion again.",
        ));
    }
    let intent = Intent {
        request_id: selection.request_id.clone(),
        query_uid: req.uid.clone(),
        reviewed_resource_version: req.resource_version.clone(),
        children,
    };
    let encoded = serde_json::to_string(&intent)
        .map_err(|_| blocked("Cannot encode query deletion request"))?;
    if encoded.len() > MAX_INTENT_SIZE {
        return Err(blocked("Query deletion request exceeds 128 KiB"));
    }
    let mut finalizers = object.metadata.finalizers.unwrap_or_default();
    finalizers.push(CASCADE.into());
    let patch = json!({"metadata":{
        "uid": req.uid, "resourceVersion": req.resource_version,
        "annotations":{(CASCADE):encoded}, "finalizers":finalizers
    }});
    let accepted = api(client, &req.namespace, Kind::PredictionQuery)
        .patch(&req.name, &PatchParams::default(), &Patch::Merge(patch))
        .await
        .map_err(kube_error)?;
    if existing(&accepted)?.as_ref() != Some(&intent) {
        return Err(blocked("Query deletion request was not persisted exactly"));
    }
    Ok(accepted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deletion, proto::prokrust::api::v1alpha1::ReviewDeletionRequest};
    use axum::{
        Json, Router,
        extract::{Request, State},
        http::{Method, StatusCode},
        response::{IntoResponse, Response},
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::sync::Mutex;

    #[derive(Clone)]
    struct Cluster {
        query: Arc<Mutex<Value>>,
        records: Arc<Mutex<Vec<Value>>>,
        writes: Arc<Mutex<Vec<(Method, Value)>>>,
        deny: Option<&'static str>,
        lose_patch_response: Arc<AtomicBool>,
    }

    fn cluster() -> Cluster {
        let query = json!({"kind":"PredictionQuery","apiVersion":"ml.prokrust.ai/v1beta1","metadata":{
            "namespace":"team","name":"churn","uid":"query-uid","resourceVersion":"7",
            "finalizers":["example.test/keep"]
        },"spec":{}});
        let model = json!({"kind":"Model","apiVersion":"ml.prokrust.ai/v1beta1","metadata":{
            "namespace":"team","name":"fit","uid":"model-uid"
        },"status":{"trainingQueryRef":{"name":"churn","uid":"query-uid"}}});
        Cluster {
            query: Arc::new(Mutex::new(query)),
            records: Arc::new(Mutex::new(vec![model])),
            writes: Default::default(),
            deny: None,
            lose_patch_response: Default::default(),
        }
    }

    async fn handler(State(state): State<Cluster>, request: Request) -> Response {
        assert_eq!(request.headers()["authorization"], "Bearer caller");
        let path = request.uri().path().to_string();
        let continued = request
            .uri()
            .query()
            .is_some_and(|q| q.contains("continue=page2"));
        let method = request.method().clone();
        let bytes = axum::body::to_bytes(request.into_body(), 16384)
            .await
            .unwrap();
        let body: Value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        if path.ends_with("/selfsubjectaccessreviews") {
            let attrs = &body["spec"]["resourceAttributes"];
            assert_eq!(attrs["namespace"], "team");
            let denied = state
                .deny
                .is_some_and(|deny| attrs["resource"] == deny || attrs["verb"] == deny);
            return Json(json!({"apiVersion":"authorization.k8s.io/v1","kind":"SelfSubjectAccessReview","status":{"allowed":!denied}})).into_response();
        }
        assert!(path.starts_with("/apis/ml.prokrust.ai/v1beta1/namespaces/team/"));
        if path.ends_with("/predictionqueries/churn") {
            let mut query = state.query.lock().await;
            // An automatic client retry after response loss carries the stale
            // resource version. The API server rejects it before committing.
            if method == Method::PATCH
                && body["metadata"]["resourceVersion"] != query["metadata"]["resourceVersion"]
            {
                return (StatusCode::CONFLICT, Json(json!({"apiVersion":"v1","kind":"Status","status":"Failure","code":409,"reason":"Conflict","message":"Resource version changed"}))).into_response();
            }
            if method != Method::GET {
                state
                    .writes
                    .lock()
                    .await
                    .push((method.clone(), body.clone()));
            }
            if method == Method::PATCH {
                assert_eq!(body["metadata"]["uid"], query["metadata"]["uid"]);
                assert_eq!(
                    body["metadata"]["finalizers"],
                    json!(["example.test/keep", CASCADE])
                );
                query["metadata"]["annotations"] = body["metadata"]["annotations"].clone();
                query["metadata"]["finalizers"] = body["metadata"]["finalizers"].clone();
                query["metadata"]["resourceVersion"] = json!("8");
                if state.lose_patch_response.swap(false, Ordering::SeqCst) {
                    return (StatusCode::SERVICE_UNAVAILABLE,Json(json!({"apiVersion":"v1","kind":"Status","status":"Failure","code":503,"reason":"ServiceUnavailable","message":"Lost patch response"}))).into_response();
                }
            }
            return Json(query.clone()).into_response();
        }
        assert_eq!(
            method,
            Method::GET,
            "only the Operator may modify dependants"
        );
        if path.ends_with("/models") && !continued {
            return Json(
                json!({"apiVersion":"v1","kind":"List","metadata":{"continue":"page2"},"items":[]}),
            )
            .into_response();
        }
        let plural = path.rsplit('/').next().unwrap();
        let records = state.records.lock().await;
        let rows: Vec<_> = records
            .iter()
            .filter(|item| kind(item["kind"].as_str().unwrap()).unwrap().1 == plural)
            .collect();
        Json(json!({"apiVersion":"v1","kind":"List","metadata":{},"items":rows})).into_response()
    }

    async fn server(state: Cluster) -> (Client, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new().fallback(handler).with_state(state);
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut config = kube::Config::new(format!("http://{address}").parse().unwrap());
        config.auth_info.token = Some("caller".into());
        (Client::try_from(config).unwrap(), task)
    }

    fn request() -> DeleteResourceRequest {
        serde_json::from_value(json!({"namespace":"team","name":"churn","uid":"query-uid","resourceVersion":"7",
            "queryCascade":{"requestId":"selection-123","children":[{"kind":"Model","name":"fit","uid":"model-uid"}]}})).unwrap()
    }

    fn review_request() -> ReviewDeletionRequest {
        serde_json::from_value(
            json!({"namespace":"team","kind":"PredictionQuery","name":"churn","uid":"query-uid"}),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn ordinary_delete_blocks_dependants_and_allows_an_empty_query() {
        let state = cluster();
        let (client, server) = server(state.clone()).await;
        let result = deletion::review(client.clone(), review_request())
            .await
            .unwrap();
        assert!(!result.allowed);
        assert!(result.query_cascade.as_option().unwrap().allowed);
        let mut ordinary = request();
        ordinary.query_cascade = None.into();
        assert!(
            deletion::remove(client.clone(), "PredictionQuery", ordinary.clone())
                .await
                .is_err()
        );
        state.records.lock().await.clear();
        assert!(
            deletion::remove(client.clone(), "PredictionQuery", request())
                .await
                .is_err()
        );
        assert!(state.writes.lock().await.is_empty());
        assert!(
            deletion::remove(client, "PredictionQuery", ordinary)
                .await
                .unwrap()
                .deletion_requested
        );
        assert_eq!(state.writes.lock().await[0].0, Method::DELETE);
        server.abort();
    }

    #[tokio::test]
    async fn lost_patch_response_can_only_replay_exact_review() {
        let state = cluster();
        state.lose_patch_response.store(true, Ordering::SeqCst);
        let (client, server) = server(state.clone()).await;
        assert!(
            deletion::remove(client.clone(), "PredictionQuery", request())
                .await
                .is_err()
        );
        let mut changed = request();
        changed.query_cascade.as_option_mut().unwrap().request_id = "different-selection".into();
        assert!(
            deletion::remove(client.clone(), "PredictionQuery", changed)
                .await
                .is_err()
        );
        assert!(
            deletion::remove(client, "PredictionQuery", request())
                .await
                .unwrap()
                .deletion_requested
        );
        let writes = state.writes.lock().await;
        assert_eq!(writes.len(), 2);
        assert_eq!(writes[0].0, Method::PATCH);
        let intent: Intent = serde_json::from_str(
            writes[0].1["metadata"]["annotations"][CASCADE]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(intent.request_id, "selection-123");
        assert_eq!(intent.children[0].uid, "model-uid");
        assert_eq!(writes[1].0, Method::DELETE);
        assert_eq!(
            writes[1].1["preconditions"],
            json!({"uid":"query-uid","resourceVersion":"8"})
        );
        server.abort();
    }

    #[tokio::test]
    async fn wrong_kind_mixed_stale_and_unapproved_selections_never_write() {
        for deny in [
            None,
            Some("patch"),
            Some("models"),
            Some("predictionqueries"),
        ] {
            let state = Cluster { deny, ..cluster() };
            let (client, server) = server(state.clone()).await;
            if deny.is_some() {
                assert!(
                    deletion::remove(client, "PredictionQuery", request())
                        .await
                        .is_err()
                );
            } else {
                let mut mixed = request();
                mixed.study_children = Some(Default::default()).into();
                let mut stale = request();
                stale.resource_version = "6".into();
                let mut replaced = request();
                replaced.query_cascade.as_option_mut().unwrap().children[0].uid =
                    "replacement".into();
                let mut missing = request();
                missing
                    .query_cascade
                    .as_option_mut()
                    .unwrap()
                    .children
                    .clear();
                for req in [mixed, stale, replaced, missing] {
                    assert!(
                        deletion::remove(client.clone(), "PredictionQuery", req)
                            .await
                            .is_err()
                    );
                }
                assert!(
                    deletion::remove(client.clone(), "TrainingStudy", request())
                        .await
                        .is_err()
                );
                state.records.lock().await.push(json!({"kind":"InferenceEndpoint","apiVersion":"ml.prokrust.ai/v1beta1","metadata":{
                    "namespace":"team","name":"live","uid":"endpoint-uid"
                },"spec":{"modelSource":{"name":"fit","kind":"Model"}}}));
                let review = deletion::review(client.clone(), review_request())
                    .await
                    .unwrap();
                let cascade = review.query_cascade.as_option().unwrap();
                assert!(!review.allowed && !cascade.allowed);
                assert_eq!(cascade.blockers[0].kind, "InferenceEndpoint");
                assert!(
                    deletion::remove(client, "PredictionQuery", request())
                        .await
                        .is_err()
                );
            }
            assert!(state.writes.lock().await.is_empty());
            server.abort();
        }
    }
}
