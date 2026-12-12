//! List saved queries by most recent definition update, across Kubernetes pages.
use std::{cmp::Reverse, collections::BTreeMap};

use connectrpc::{ConnectError, ErrorCode};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, Time};
use kube::{
    Client,
    api::{ListParams, VersionMatch},
};
use serde::{Deserialize, Serialize};

use crate::{
    kubernetes::{Kind, api, kube_error, project},
    proto::prokrust::api::v1alpha1::ListResourcesResponse,
};

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Order {
    deleting: bool,
    updated: Reverse<Option<Time>>,
    name: String,
}

fn order(meta: &ObjectMeta) -> Order {
    // Kubernetes records time per field manager. Ignore status writers and
    // managers that only own metadata. Older objects may lack managed fields.
    let updated = meta
        .managed_fields
        .iter()
        .flatten()
        .filter(|entry| entry.subresource.as_deref().unwrap_or_default().is_empty())
        .filter(|entry| {
            entry
                .fields_v1
                .as_ref()
                .is_some_and(|f| f.0.get("f:spec").is_some())
        })
        .filter_map(|entry| entry.time.as_ref())
        .max()
        .or(meta.creation_timestamp.as_ref());
    Order {
        deleting: meta.deletion_timestamp.is_some(),
        updated: Reverse(updated.cloned()),
        name: meta.name.clone().unwrap_or_default(),
    }
}

#[derive(Deserialize, Serialize)]
struct Cursor {
    namespace: String,
    version: String,
    after: Order,
}

pub(crate) async fn list(
    client: Client,
    namespace: &str,
    limit: usize,
    token: &str,
) -> Result<ListResourcesResponse, ConnectError> {
    let queries = api(client, namespace, Kind::PredictionQuery);
    let mut params = ListParams::default().limit(500);
    let mut version = String::new();
    let mut after = None;
    if !token.is_empty() {
        let invalid = || ConnectError::new(ErrorCode::InvalidArgument, "Invalid query page token");
        if token.len() > 2048 {
            return Err(invalid());
        }
        let cursor: Cursor = serde_json::from_str(token).map_err(|_| invalid())?;
        if cursor.namespace != namespace || cursor.version.is_empty() || cursor.version == "0" {
            return Err(invalid());
        }
        params = params.at(&cursor.version).matching(VersionMatch::Exact);
        after = Some(cursor.after);
    }

    // Kubernetes lists by key, so sort before applying the public page limit.
    // Retain at most one output page plus a lookahead, even in large workspaces.
    let mut best = BTreeMap::new();
    loop {
        let page = queries.list(&params).await.map_err(kube_error)?;
        if version.is_empty() {
            version = page.metadata.resource_version.unwrap_or_default();
        }
        for item in page.items {
            let key = order(&item.metadata);
            if after.as_ref().is_some_and(|last| &key <= last) {
                continue;
            }
            best.insert(key, item);
            if best.len() > limit + 1 {
                best.pop_last();
            }
        }
        let Some(next) = page.metadata.continue_.filter(|s| !s.is_empty()) else {
            break;
        };
        params = ListParams::default().limit(500).continue_token(&next);
    }
    let mut next_page_token = String::new();
    if best.len() > limit {
        best.pop_last();
        let Some((last, _)) = best.last_key_value() else {
            return Err(ConnectError::new(
                ErrorCode::Internal,
                "Missing query page boundary",
            ));
        };
        next_page_token = serde_json::to_string(&Cursor {
            namespace: namespace.into(),
            version: version.clone(),
            after: last.clone(),
        })
        .map_err(|_| ConnectError::new(ErrorCode::Internal, "Query page token encoding failed"))?;
    }
    Ok(ListResourcesResponse {
        resources: best.into_values().map(project).collect::<Result<_, _>>()?,
        next_page_token,
        resource_version: version,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kubernetes::Kubernetes;
    use crate::proto::prokrust::api::v1alpha1::ListResourcesRequest;
    use axum::{Json, Router, extract::Query, routing::get};
    use serde_json::{Value, json};

    async fn inventory(Query(params): Query<BTreeMap<String, String>>) -> Json<Value> {
        let mut metadata = json!({"resourceVersion": "42"});
        let items = if params.contains_key("continue") {
            assert_eq!(params["continue"], "more");
            json!([
                {"metadata": {"name": "z-edited", "creationTimestamp": "2026-10-01T00:00:00Z",
                    "managedFields": [
                        {"time":"2026-10-05T00:00:00Z","fieldsV1":{"f:spec":{"f:pql":{}}}},
                        {"time":"2026-10-02T00:00:00Z","fieldsV1":{"f:spec":{}}}
                    ]}},
                {"metadata":{"name":"pending","deletionTimestamp":"2026-10-08T00:00:00Z",
                    "creationTimestamp":"2026-10-07T00:00:00Z"}}
            ])
        } else {
            if params.contains_key("resourceVersion") {
                assert_eq!(params["resourceVersion"], "42");
                assert_eq!(params["resourceVersionMatch"], "Exact");
            }
            metadata["continue"] = json!("more");
            json!([
                {"metadata":{"name":"a-created","creationTimestamp":"2026-10-03T00:00:00Z"}},
                {"metadata":{"name":"b-created","creationTimestamp":"2026-10-03T00:00:00Z",
                    "managedFields":[
                        {"time":"2026-10-07T00:00:00Z","subresource":"status","fieldsV1":{"f:status":{}}},
                        {"time":"2026-10-06T00:00:00Z","fieldsV1":{"f:metadata":{}}}
                    ]}}
            ])
        };
        Json(
            json!({"apiVersion":"ml.prokrust.ai/v1beta1", "kind":"PredictionQueryList", "metadata":metadata, "items":items}),
        )
    }

    #[tokio::test]
    async fn newest_definitions_first_across_kubernetes_and_api_pages() {
        let app = Router::new().route(
            "/apis/ml.prokrust.ai/v1beta1/namespaces/team-a/predictionqueries",
            get(inventory),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let config = kube::Config::new(format!("http://{addr}").parse().unwrap());
        let state = Kubernetes::new(config.clone());
        let client = crate::kubernetes::client_from_config(config).unwrap();
        let mut request = ListResourcesRequest {
            namespace: "team-a".into(),
            page_size: 2,
            ..Default::default()
        };
        let first = state
            .list(client.clone(), Kind::PredictionQuery, request.clone())
            .await
            .unwrap();
        assert_eq!(first.resource_version, "42");
        assert_eq!(
            first
                .resources
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["z-edited", "a-created"]
        );
        assert!(!first.next_page_token.is_empty());
        request.page_token = first.next_page_token;
        let second = state
            .list(client.clone(), Kind::PredictionQuery, request.clone())
            .await
            .unwrap();
        assert_eq!(
            second
                .resources
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["b-created", "pending"]
        );
        assert!(second.next_page_token.is_empty());
        request.namespace = "team-b".into();
        assert_eq!(
            state
                .list(client, Kind::PredictionQuery, request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        server.abort();
    }
}
