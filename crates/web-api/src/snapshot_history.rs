//! Namespace-scoped snapshot history. Counts are metadata-only to the browser;
//! full snapshot rows are returned only when a history is expanded.
use crate::{
    kubernetes::{Kind, api, kube_error, project, validate_identity},
    proto::prokrust::api::v1alpha1::{ListSnapshotHistoryRequest, ListSnapshotHistoryResponse},
};
use connectrpc::{ConnectError, ErrorCode};
use kube::{Client, api::ListParams, core::DynamicObject};
use serde::{Deserialize, Serialize};
fn error(code: ErrorCode, message: &str) -> ConnectError {
    ConnectError::new(code, message)
}
#[derive(Deserialize, Serialize)]
struct Cursor {
    created_seconds: i64,
    created_nanos: i32,
    uid: String,
}
async fn inventory(
    client: Client,
    namespace: &str,
    kind: Kind,
) -> Result<Vec<DynamicObject>, ConnectError> {
    let api = api(client, namespace, kind);
    let mut token: Option<String> = None;
    let mut objects = Vec::new();
    let mut bytes = 0usize;
    loop {
        let mut params = ListParams::default().limit(500);
        if let Some(token) = &token {
            params = params.continue_token(token);
        }
        let page = api.list(&params).await.map_err(kube_error)?;
        bytes = bytes.saturating_add(
            serde_json::to_vec(&page.items)
                .map_err(|_| error(ErrorCode::Internal, "History projection failed"))?
                .len(),
        );
        if bytes > 16 * 1024 * 1024 {
            return Err(error(
                ErrorCode::ResourceExhausted,
                "Snapshot history exceeds bounded namespace metadata bytes",
            ));
        }
        objects.extend(page.items);
        if objects.len() > 10_000 {
            return Err(error(
                ErrorCode::ResourceExhausted,
                "Snapshot history exceeds bounded namespace inventory; narrow or archive history before continuing",
            ));
        }
        token = page.metadata.continue_.filter(|s| !s.is_empty());
        if token.is_none() {
            break;
        }
    }
    Ok(objects)
}
fn order(object: &DynamicObject) -> (i64, i32, String) {
    let timestamp = object.metadata.creation_timestamp.as_ref().map(|t| t.0);
    (
        timestamp.map(|t| t.as_second()).unwrap_or_default(),
        timestamp.map(|t| t.subsec_nanosecond()).unwrap_or_default(),
        object.metadata.uid.clone().unwrap_or_default(),
    )
}
fn state(object: &DynamicObject) -> &str {
    let status = &object.data["status"];
    if status["observedGeneration"].as_i64() != object.metadata.generation {
        return "Running";
    }
    match status["phase"].as_str().unwrap_or("") {
        "Failed" | "Corrupt" => return "Failed",
        "Cancelled" | "Canceled" => return "Cancelled",
        _ => {}
    }
    if status["conditions"].as_array().is_some_and(|conditions| {
        conditions.iter().any(|c| {
            c["type"] == "Ready"
                && c["status"] == "True"
                && c["observedGeneration"].as_i64() == object.metadata.generation
        })
    }) {
        return "Ready";
    }
    "Running"
}
pub(crate) async fn list(
    client: Client,
    req: ListSnapshotHistoryRequest,
) -> Result<ListSnapshotHistoryResponse, ConnectError> {
    validate_identity(
        &req.namespace,
        if req.parent_name.is_empty() {
            "default"
        } else {
            &req.parent_name
        },
    )?;
    if req.page_size < 0 || req.page_size > 100 || req.page_token.len() > 2048 {
        return Err(error(
            ErrorCode::InvalidArgument,
            "History page size must be 0..100 and cursor bounded",
        ));
    }
    let (snapshot, parent, reference) = match req.snapshot_kind.as_str() {
        "TableSnapshot" => (Kind::TableSnapshot, Kind::Table, "tableRef"),
        "GraphSnapshot" => (Kind::GraphSnapshot, Kind::Graph, "graphRef"),
        _ => {
            return Err(error(
                ErrorCode::InvalidArgument,
                "Expected TableSnapshot or GraphSnapshot",
            ));
        }
    };
    if req.parent_name.is_empty() && !req.orphaned_only {
        return Err(error(
            ErrorCode::InvalidArgument,
            "Choose a parent name or orphan history",
        ));
    }
    if req.orphaned_only && !req.parent_name.is_empty() {
        return Err(error(
            ErrorCode::InvalidArgument,
            "Choose either a parent name or orphan history",
        ));
    }
    let parents = if req.orphaned_only {
        Some(
            inventory(client.clone(), &req.namespace, parent)
                .await?
                .into_iter()
                .filter_map(|o| o.metadata.name)
                .collect::<std::collections::BTreeSet<_>>(),
        )
    } else {
        None
    };
    let mut objects = inventory(client, &req.namespace, snapshot).await?;
    objects.retain(|o| {
        let name = o.data["spec"]["data"][reference]["name"]
            .as_str()
            .unwrap_or("");
        if let Some(parents) = &parents {
            !parents.contains(name)
        } else {
            name == req.parent_name
        }
    });
    objects.sort_by_key(|o| std::cmp::Reverse(order(o)));
    let mut result = ListSnapshotHistoryResponse {
        total_count: objects.len() as u32,
        ..Default::default()
    };
    for object in &objects {
        match state(object) {
            "Running" => result.running_count += 1,
            "Failed" => result.failed_count += 1,
            _ => {}
        }
    }
    if req.page_size == 0 {
        return Ok(result);
    }
    let cursor = if req.page_token.is_empty() {
        None
    } else {
        Some(
            serde_json::from_str::<Cursor>(&req.page_token).map_err(|_| {
                error(
                    ErrorCode::InvalidArgument,
                    "Invalid snapshot history cursor",
                )
            })?,
        )
    };
    if let Some(cursor) = cursor {
        objects.retain(|o| {
            order(o)
                < (
                    cursor.created_seconds,
                    cursor.created_nanos,
                    cursor.uid.clone(),
                )
        });
    }
    let limit = req.page_size as usize;
    if objects.len() > limit {
        let last = &objects[limit - 1];
        let (created_seconds, created_nanos, uid) = order(last);
        result.next_page_token = serde_json::to_string(&Cursor {
            created_seconds,
            created_nanos,
            uid,
        })
        .map_err(|_| error(ErrorCode::Internal, "History cursor projection failed"))?;
        objects.truncate(limit);
    }
    result.resources = objects.into_iter().map(project).collect::<Result<_, _>>()?;
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn current_failure_wins_and_completion_requires_current_ready() {
        let mut object: DynamicObject = serde_json::from_value(json!({
            "apiVersion":"data.prokrust.ai/v1beta1", "kind":"TableSnapshot",
            "metadata":{"name":"s", "generation":2},
            "status":{"phase":"Failed", "observedGeneration":2,
                "conditions":[{"type":"Ready", "status":"True", "observedGeneration":2}]}
        }))
        .unwrap();
        assert_eq!(state(&object), "Failed");
        object.data["status"]["phase"] = json!("Succeeded");
        assert_eq!(state(&object), "Ready");
        object.data["status"]["conditions"][0]["observedGeneration"] = json!(1);
        assert_eq!(state(&object), "Running");
        object.data["status"]["phase"] = json!("Cancelled");
        assert_eq!(state(&object), "Cancelled");
    }
    #[test]
    fn history_orders_fractional_timestamps_numerically() {
        let first: DynamicObject = serde_json::from_value(json!({
            "apiVersion":"data.prokrust.ai/v1beta1", "kind":"TableSnapshot",
            "metadata":{"name":"a", "uid":"a", "creationTimestamp":"2026-10-21T12:00:00Z"}
        }))
        .unwrap();
        let later: DynamicObject = serde_json::from_value(json!({
            "apiVersion":"data.prokrust.ai/v1beta1", "kind":"TableSnapshot",
            "metadata":{"name":"b", "uid":"b", "creationTimestamp":"2026-10-21T12:00:00.1Z"}
        }))
        .unwrap();
        assert!(order(&later) > order(&first));
    }
    #[test]
    fn stale_ready_is_not_reported_ready() {
        let object:DynamicObject=serde_json::from_value(json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"TableSnapshot","metadata":{"name":"s","generation":2},"status":{"phase":"Succeeded","observedGeneration":1,"conditions":[{"type":"Ready","status":"True","observedGeneration":1}]}})).unwrap();
        assert_eq!(state(&object), "Running");
    }

    #[derive(Default)]
    struct Inventory {
        snapshots: Vec<serde_json::Value>,
        deny_parents: bool,
        requests: Vec<String>,
    }
    type Store = std::sync::Arc<std::sync::Mutex<Inventory>>;
    async fn mock_request(
        axum::extract::State(store): axum::extract::State<Store>,
        request: axum::extract::Request,
    ) -> impl axum::response::IntoResponse {
        assert_eq!(request.method(), axum::http::Method::GET);
        let path = request.uri().path().to_string();
        let mut state = store.lock().unwrap();
        state.requests.push(path.clone());
        let parents = path == "/apis/data.prokrust.ai/v1beta1/namespaces/tenant/tables";
        if parents && state.deny_parents {
            return (
                axum::http::StatusCode::FORBIDDEN,
                axum::Json(json!({
                    "kind":"Status", "status":"Failure", "reason":"Forbidden",
                    "message":"parent inventory forbidden", "code":403
                })),
            );
        }
        assert!(
            parents || path == "/apis/data.prokrust.ai/v1beta1/namespaces/tenant/tablesnapshots"
        );
        let items = if parents {
            vec![
                json!({"apiVersion":"data.prokrust.ai/v1beta1", "kind":"Table",
                "metadata":{"name":"orders", "namespace":"tenant"}}),
            ]
        } else {
            state.snapshots.clone()
        };
        (
            axum::http::StatusCode::OK,
            axum::Json(json!({
                "apiVersion":"v1", "kind":"List", "metadata":{}, "items":items
            })),
        )
    }
    async fn fixture() -> (Client, Store, tokio::task::JoinHandle<()>) {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let store = Store::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = axum::Router::new()
            .fallback(mock_request)
            .with_state(store.clone());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let config = kube::Config::new(format!("http://{addr}").parse().unwrap());
        (
            crate::kubernetes::client_from_config(config).unwrap(),
            store,
            server,
        )
    }
    fn snapshot(name: &str, parent: &str, created: &str, phase: &str) -> serde_json::Value {
        json!({"apiVersion":"data.prokrust.ai/v1beta1", "kind":"TableSnapshot",
            "metadata":{"name":name,"namespace":"tenant","uid":name,"generation":1,
                "creationTimestamp":created},
            "spec":{"data":{"tableRef":{"name":parent}}},
            "status":{"phase":phase,"observedGeneration":1,"conditions":[{
                "type":"Ready","status":if phase == "Succeeded" {"True"} else {"False"},
                "observedGeneration":1}]}})
    }
    fn request(size: i32) -> ListSnapshotHistoryRequest {
        ListSnapshotHistoryRequest {
            namespace: "tenant".into(),
            snapshot_kind: "TableSnapshot".into(),
            parent_name: "orders".into(),
            page_size: size,
            ..Default::default()
        }
    }
    #[tokio::test]
    async fn counts_only_returns_no_rows_and_filters_parent_with_grouped_state() {
        let (client, store, server) = fixture().await;
        let time = "2026-10-21T00:00:00Z";
        store.lock().unwrap().snapshots = vec![
            snapshot("ready", "orders", time, "Succeeded"),
            snapshot("failed", "orders", time, "Failed"),
            snapshot("running", "orders", time, "Running"),
            snapshot("cancelled", "orders", time, "Cancelled"),
            snapshot("other", "users", time, "Failed"),
        ];
        let counts = list(client, request(0)).await.unwrap();
        assert_eq!(
            (
                counts.total_count,
                counts.running_count,
                counts.failed_count
            ),
            (4, 1, 1)
        );
        assert!(counts.resources.is_empty());
        assert!(counts.next_page_token.is_empty());
        assert_eq!(store.lock().unwrap().requests.len(), 1);
        server.abort();
    }
    #[tokio::test]
    async fn newest_cursor_survives_newer_insert_without_duplicates_or_fractional_misorder() {
        let (client, store, server) = fixture().await;
        store.lock().unwrap().snapshots = vec![
            snapshot("base", "orders", "2026-10-21T00:00:00Z", "Succeeded"),
            snapshot("fraction", "orders", "2026-10-21T00:00:00.1Z", "Succeeded"),
            snapshot("latest", "orders", "2026-10-21T00:00:01Z", "Succeeded"),
        ];
        let first = list(client.clone(), request(2)).await.unwrap();
        assert_eq!(
            first
                .resources
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            vec!["latest", "fraction"]
        );
        assert!(!first.next_page_token.is_empty());
        store.lock().unwrap().snapshots.push(snapshot(
            "inserted",
            "orders",
            "2026-10-21T00:00:02Z",
            "Succeeded",
        ));
        let second = list(
            client,
            ListSnapshotHistoryRequest {
                page_token: first.next_page_token,
                ..request(2)
            },
        )
        .await
        .unwrap();
        assert_eq!(second.total_count, 4);
        assert_eq!(
            second
                .resources
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            vec!["base"]
        );
        assert!(second.next_page_token.is_empty());
        server.abort();
    }
    #[tokio::test]
    async fn orphan_history_does_not_treat_forbidden_parent_inventory_as_missing() {
        let (client, store, server) = fixture().await;
        store.lock().unwrap().deny_parents = true;
        let result = list(
            client,
            ListSnapshotHistoryRequest {
                parent_name: String::new(),
                orphaned_only: true,
                ..request(10)
            },
        )
        .await
        .unwrap_err();
        assert_eq!(result.code, ErrorCode::PermissionDenied);
        assert_eq!(
            store.lock().unwrap().requests,
            vec!["/apis/data.prokrust.ai/v1beta1/namespaces/tenant/tables"]
        );
        server.abort();
    }
}
