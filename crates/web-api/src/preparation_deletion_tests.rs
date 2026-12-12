//! Caller-authorized read-only quiescence review; no preparation progression.
use super::*;
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::Mutex;

fn preparation() -> Value {
    json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"SnapshotPreparation",
        "metadata":{"namespace":"tenant","name":"prepare-retired","uid":"prep-uid","resourceVersion":"7","generation":2},
        "spec":{"graphRef":{"name":"graph"},"coverage":{"completeThrough":"2026-11-08T00:00:00Z"},"tables":{"events":{"snapshotTemplate":{}}},"control":{"cancelRequested":true}},
        "status":{"observedGeneration":2,"phase":"Cancelled"}})
}
fn inventory(kind: &str, name: &str, owners: Value) -> Value {
    json!({"apiVersion":if kind=="Workflow" {"argoproj.io/v1alpha1"} else {prokrust_api::resource_api_version(kind).unwrap()},"kind":kind,"metadata":{"namespace":"tenant","name":name,"uid":"inventory-uid","generation":1,"ownerReferences":owners},"spec":{},"status":{"phase":"Succeeded","observedGeneration":1}})
}
#[derive(Clone)]
struct State {
    target: Arc<Mutex<Value>>,
    lists: BTreeMap<String, Vec<Value>>,
    permission: bool,
    unreadable: bool,
    incomplete: bool,
    drift: bool,
    deletes: Arc<Mutex<Vec<Value>>>,
    paths: Arc<Mutex<Vec<String>>>,
}
impl State {
    fn new() -> Self {
        Self {
            target: Arc::new(Mutex::new(preparation())),
            lists: BTreeMap::new(),
            permission: true,
            unreadable: false,
            incomplete: false,
            drift: false,
            deletes: Default::default(),
            paths: Default::default(),
        }
    }
}
async fn server(state: State) -> (Client, tokio::task::JoinHandle<()>) {
    use axum::{
        Json, Router,
        extract::{Request, State as Extract},
        response::IntoResponse,
    };
    async fn handler(Extract(state): Extract<State>, request: Request) -> axum::response::Response {
        assert_eq!(
            request.headers().get("authorization").unwrap(),
            "Bearer caller"
        );
        let path = request.uri().path().to_owned();
        state.paths.lock().await.push(path.clone());
        if path.ends_with("selfsubjectaccessreviews") {
            return Json(json!({"apiVersion":"authorization.k8s.io/v1","kind":"SelfSubjectAccessReview","status":{"allowed":state.permission}})).into_response();
        }
        let name = state.target.lock().await["metadata"]["name"]
            .as_str()
            .unwrap()
            .to_owned();
        if path.ends_with(&format!("/snapshotpreparations/{name}")) {
            if request.method() == axum::http::Method::DELETE {
                let bytes = axum::body::to_bytes(request.into_body(), 16384)
                    .await
                    .unwrap();
                let options: Value = serde_json::from_slice(&bytes).unwrap();
                state.deletes.lock().await.push(options.clone());
                if options["preconditions"]["resourceVersion"]
                    != state.target.lock().await["metadata"]["resourceVersion"]
                {
                    return (axum::http::StatusCode::CONFLICT,Json(json!({"apiVersion":"v1","kind":"Status","code":409,"reason":"Conflict","message":"ResourceVersion precondition failed"}))).into_response();
                }
            } else {
                assert_eq!(request.method(), axum::http::Method::GET);
            }
            return Json(state.target.lock().await.clone()).into_response();
        }
        assert_eq!(
            request.method(),
            axum::http::Method::GET,
            "Review must never create or patch work"
        );
        let plural = path.rsplit('/').next().unwrap();
        assert!(matches!(
            plural,
            "snapshotbuilds"
                | "trainingruns"
                | "trainingstudies"
                | "predictionruns"
                | "inferenceendpoints"
        ));
        if state.unreadable
            || (state.incomplete
                && request
                    .uri()
                    .query()
                    .is_some_and(|q| q.contains("continue=")))
        {
            return (axum::http::StatusCode::FORBIDDEN,Json(json!({"apiVersion":"v1","kind":"Status","code":403,"reason":"Forbidden","message":"inventory hidden"}))).into_response();
        }
        if state.drift && plural == "workflows" {
            state.target.lock().await["metadata"]["resourceVersion"] = json!("8");
        }
        Json(json!({"apiVersion":"v1","kind":"List","metadata":if state.incomplete {json!({"continue":"next-page"})} else {json!({})},"items":state.lists.get(plural).cloned().unwrap_or_default()})).into_response()
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(handler).with_state(state))
            .await
            .unwrap()
    });
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut config = kube::Config::new(format!("http://{address}").parse().unwrap());
    config.auth_info.token = Some("caller".into());
    (Client::try_from(config).unwrap(), task)
}
fn review_request(target: &Value) -> ReviewDeletionRequest {
    ReviewDeletionRequest {
        namespace: "tenant".into(),
        name: target["metadata"]["name"].as_str().unwrap().into(),
        uid: "prep-uid".into(),
        kind: "SnapshotPreparation".into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn cancelled_preparation_retirement_keeps_exact_identity_and_version() {
    let state = State::new();
    let (client, task) = server(state.clone()).await;
    let response = remove(
        client,
        "SnapshotPreparation",
        DeleteResourceRequest {
            namespace: "tenant".into(),
            name: "prepare-retired".into(),
            uid: "prep-uid".into(),
            resource_version: "7".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(response.deletion_requested);
    let deletes = state.deletes.lock().await;
    assert_eq!(
        deletes[0]["preconditions"],
        json!({"uid":"prep-uid","resourceVersion":"7"})
    );
    assert_eq!(deletes[0]["propagationPolicy"], "Orphan");
    task.abort();
}
#[tokio::test]
async fn current_terminal_status_and_complete_caller_inventory_are_required() {
    for scenario in [
        "running",
        "stale",
        "managed",
        "deleting",
        "forbidden",
        "unreadable",
        "incomplete",
    ] {
        let mut state = State::new();
        state.permission = scenario != "forbidden";
        state.unreadable = scenario == "unreadable";
        state.incomplete = scenario == "incomplete";
        {
            let mut target = state.target.lock().await;
            match scenario {
                "running" => target["status"]["phase"] = json!("Running"),
                "stale" => target["status"]["observedGeneration"] = json!(1),
                "managed" => {
                    target["metadata"]["annotations"] =
                        json!({"meta.helm.sh/release-name":"shared"})
                }
                "deleting" => {
                    target["metadata"]["deletionTimestamp"] = json!("2026-10-29T00:00:00Z")
                }
                _ => {}
            }
        }
        let target = state.target.lock().await.clone();
        let (client, task) = server(state.clone()).await;
        assert!(
            !review(client, review_request(&target))
                .await
                .unwrap()
                .allowed,
            "{scenario}"
        );
        assert!(state.deletes.lock().await.is_empty());
        task.abort();
    }
}
#[tokio::test]
async fn active_or_unclean_builds_retain_preparation_but_history_and_replaced_origins_do_not() {
    for (phase, cleanup, origin_uid, blocked) in [
        ("Running", "Clean", "prep-uid", true),
        ("Committing", "Clean", "prep-uid", true),
        ("Failed", "Pending", "prep-uid", true),
        ("Failed", "Clean", "prep-uid", false),
        ("Cancelled", "Clean", "prep-uid", false),
        ("Succeeded", "Clean", "prep-uid", false),
        ("Running", "Pending", "other-uid", false),
    ] {
        let mut state = State::new();
        let mut build = inventory("SnapshotBuild", "build-history", json!([]));
        build["spec"] =
            json!({"request":{"preparation":{"name":"prepare-retired","uid":origin_uid}}});
        build["status"] = json!({"phase":phase,"observedGeneration":1,"cleanup":cleanup});
        state.lists.insert("snapshotbuilds".into(), vec![build]);
        let target = state.target.lock().await.clone();
        let (client, task) = server(state).await;
        assert_eq!(
            review(client, review_request(&target))
                .await
                .unwrap()
                .allowed,
            !blocked,
            "{phase}/{cleanup}/{origin_uid}"
        );
        task.abort();
    }
}
#[tokio::test]
async fn stale_review_is_rejected_before_delete() {
    let state = State::new();
    let (client, task) = server(state.clone()).await;
    let error = remove(
        client,
        "SnapshotPreparation",
        DeleteResourceRequest {
            namespace: "tenant".into(),
            name: "prepare-retired".into(),
            uid: "prep-uid".into(),
            resource_version: "6".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::Aborted);
    assert!(state.deletes.lock().await.is_empty());
    task.abort();
}
