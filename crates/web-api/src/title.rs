//! Caller-scoped metadata changes. Names, references, spec and status stay untouched.
use crate::{
    kubernetes::{Kind, api, check_uid, kube_error, project, require_nonempty, validate_identity},
    proto::prokrust::api::v1alpha1::{Resource, SetResourceTitleRequest},
};
use connectrpc::{ConnectError, ErrorCode};
use kube::{
    Client,
    api::{Patch, PatchParams},
};
use serde_json::json;

pub(crate) const ANNOTATION: &str = "prokrust.ai/title";

fn invalid(message: &str) -> ConnectError {
    ConnectError::new(ErrorCode::InvalidArgument, message)
}

fn title_kind(kind: &str) -> Result<Kind, ConnectError> {
    Ok(match kind {
        "PredictionQuery" => Kind::PredictionQuery,
        "TrainingRun" => Kind::TrainingRun,
        "TrainingStudy" => Kind::TrainingStudy,
        "Model" => Kind::Model,
        "PredictionRun" => Kind::PredictionRun,
        "InferenceEndpoint" => Kind::InferenceEndpoint,
        "Table" => Kind::Table,
        "TableSnapshot" => Kind::TableSnapshot,
        "Graph" => Kind::Graph,
        "GraphSnapshot" => Kind::GraphSnapshot,
        _ => return Err(invalid("This kind does not support resource titles")),
    })
}

fn normalize(raw: Option<&str>) -> Result<Option<&str>, ConnectError> {
    let title = raw
        .ok_or_else(|| invalid("Supply title explicitly. An empty string clears it."))?
        .trim();
    if title.chars().count() > 120
        || title.contains(char::is_control)
        || title.contains(['\u{2028}', '\u{2029}'])
    {
        return Err(invalid(
            "Use one line of plain text with at most 120 characters.",
        ));
    }
    Ok((!title.is_empty()).then_some(title))
}

pub(crate) async fn set(
    client: Client,
    req: SetResourceTitleRequest,
) -> Result<Resource, ConnectError> {
    validate_identity(&req.namespace, &req.name)?;
    require_nonempty(&req.uid, "uid")?;
    require_nonempty(&req.resource_version, "resource_version")?;
    let kind = title_kind(&req.kind)?;
    let title = normalize(req.title.as_deref())?;
    let api = api(client, &req.namespace, kind);
    let current = api.get(&req.name).await.map_err(kube_error)?;
    check_uid(&current, &req.uid)?;
    if current.metadata.resource_version.as_deref() != Some(&req.resource_version) {
        return Err(ConnectError::new(
            ErrorCode::Aborted,
            "Resource version changed. Refresh before editing the title.",
        ));
    }
    if current.metadata.deletion_timestamp.is_some() {
        return Err(ConnectError::new(
            ErrorCode::FailedPrecondition,
            "Cannot change the title during deletion.",
        ));
    }
    if crate::setup::managed(&current.metadata) {
        return Err(ConnectError::new(
            ErrorCode::FailedPrecondition,
            "Change the title in the owning Helm or GitOps configuration.",
        ));
    }

    // JSON merge patch removes only this key on null. The original UID and
    // resource version fence concurrent changes between the read and write.
    let patch = json!({"metadata":{
        "uid":req.uid, "resourceVersion":req.resource_version,
        "annotations":{(ANNOTATION): title}
    }});
    let updated = api
        .patch(&req.name, &PatchParams::default(), &Patch::Merge(patch))
        .await
        .map_err(kube_error)?;
    check_uid(&updated, &req.uid)?;
    if updated
        .metadata
        .annotations
        .as_ref()
        .and_then(|m| m.get(ANNOTATION))
        .map(String::as_str)
        != title
    {
        return Err(ConnectError::new(
            ErrorCode::FailedPrecondition,
            "The requested title was not persisted.",
        ));
    }
    project(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        body::{Body, to_bytes},
        extract::{Request, State},
        http::{Method, StatusCode},
        response::{IntoResponse, Response},
    };
    use serde_json::Value;
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;

    #[test]
    fn accepts_only_workspace_resource_kinds_and_explicit_single_line_titles() {
        for kind in [
            "PredictionQuery",
            "TrainingRun",
            "TrainingStudy",
            "PredictionRun",
            "InferenceEndpoint",
            "Model",
            "Table",
            "Graph",
            "TableSnapshot",
            "GraphSnapshot",
        ] {
            assert_eq!(title_kind(kind).unwrap().resource().kind, kind);
        }
        for kind in [
            "Namespace",
            "Secret",
            "models",
            "Model/status",
            "Trainingrun",
            "SnapshotBuild",
            "",
        ] {
            assert!(title_kind(kind).is_err());
        }
        let limit = "🌊".repeat(120);
        assert_eq!(normalize(Some(&limit)).unwrap(), Some(limit.as_str()));
        assert_eq!(normalize(Some("   ")).unwrap(), None);
        assert_eq!(normalize(Some("  Sales Δ  ")).unwrap(), Some("Sales Δ"));
        assert!(normalize(None).is_err());
        for bad in ["a\nb", "a\0b", "one\u{2028}two", &"🌊".repeat(121)] {
            assert!(normalize(Some(bad)).is_err());
        }
    }

    #[test]
    fn namespace_title_uses_only_the_shared_key() {
        let mut ns = k8s_openapi::api::core::v1::Namespace::default();
        ns.metadata.annotations =
            Some([("prokrust.ai/workspace-title".into(), "Legacy".into())].into());
        assert_eq!(crate::kubernetes::workspace_title(&ns), None);
        ns.metadata
            .annotations
            .as_mut()
            .unwrap()
            .insert(ANNOTATION.into(), "  Churn  ".into());
        assert_eq!(
            crate::kubernetes::workspace_title(&ns).as_deref(),
            Some("Churn")
        );
    }

    #[derive(Clone)]
    struct Fixture {
        object: Arc<Mutex<Value>>,
        writes: Arc<Mutex<Vec<Value>>>,
    }

    async fn kubernetes(State(state): State<Fixture>, req: Request) -> Response {
        assert_eq!(
            req.uri().path(),
            "/apis/ml.prokrust.ai/v1beta1/namespaces/team/models/model-1"
        );
        let caller = req.headers()["authorization"].to_str().unwrap().to_owned();
        if req.method() == Method::GET {
            return Json(state.object.lock().unwrap().clone()).into_response();
        }
        assert_eq!(req.method(), Method::PATCH);
        assert_eq!(
            req.headers()["content-type"],
            "application/merge-patch+json"
        );
        let patch: Value =
            serde_json::from_slice(&to_bytes(req.into_body(), 4096).await.unwrap()).unwrap();
        if caller == "Bearer reader" {
            return (StatusCode::FORBIDDEN,Json(json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","code":403,"message":"No patch permission"}))).into_response();
        }
        assert_eq!(caller, "Bearer author");
        let mut object = state.object.lock().unwrap();
        let title = &patch["metadata"]["annotations"][ANNOTATION];
        assert_eq!(
            patch,
            json!({"metadata":{"uid":"m-uid","resourceVersion":object["metadata"]["resourceVersion"],"annotations":{(ANNOTATION):title}}})
        );
        let annotations = object["metadata"]["annotations"].as_object_mut().unwrap();
        if title.is_null() {
            annotations.remove(ANNOTATION);
        } else {
            annotations.insert(ANNOTATION.into(), title.clone());
        }
        let mut writes = state.writes.lock().unwrap();
        writes.push(patch);
        object["metadata"]["resourceVersion"] = json!((17 + writes.len()).to_string());
        Json(object.clone()).into_response()
    }

    async fn rpc(app: &Router, caller: &str, fields: Value) -> (StatusCode, Value) {
        let mut body = json!({"kind":"Model","namespace":"team","name":"model-1","uid":"m-uid","resourceVersion":"17"});
        body.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let request = Request::builder()
            .method("POST")
            .uri("/prokrust.api.v1alpha1.CatalogService/SetResourceTitle")
            .header("authorization", format!("Bearer {caller}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        (
            response.status(),
            serde_json::from_slice(&to_bytes(response.into_body(), 8192).await.unwrap()).unwrap(),
        )
    }

    #[tokio::test]
    async fn connect_sets_and_clears_only_the_title_using_the_callers_identity() {
        let state = Fixture {
            object: Arc::new(Mutex::new(json!({
                "kind":"Model","apiVersion":"ml.prokrust.ai/v1beta1",
                "metadata":{"namespace":"team","name":"model-1","uid":"m-uid","resourceVersion":"17","generation":1,
                    "annotations":{"ml.prokrust.ai/query-ref":"retained"}},
                "spec":{"trainingRunRef":{"name":"source","uid":"run-uid"}},"status":{"phase":"Ready"}
            }))),
            writes: Default::default(),
        };
        let server = Router::new().fallback(kubernetes).with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let app = crate::router(Arc::new(kube::Config::new(
            format!("http://{address}").parse().unwrap(),
        )));
        for (caller, fields, code) in [
            ("author", json!({}), "invalid_argument"),
            (
                "author",
                json!({"title":"New","uid":"old"}),
                "failed_precondition",
            ),
            (
                "author",
                json!({"title":"New","resourceVersion":"16"}),
                "aborted",
            ),
            ("reader", json!({"title":"New"}), "permission_denied"),
        ] {
            assert_eq!(rpc(&app, caller, fields).await.1["code"], code);
        }
        {
            let mut object = state.object.lock().unwrap();
            object["metadata"]["annotations"]["argocd.argoproj.io/tracking-id"] =
                json!("app:kind/team/model-1");
        }
        assert_eq!(
            rpc(&app, "author", json!({"title":"New"})).await.1["code"],
            "failed_precondition"
        );
        state.object.lock().unwrap()["metadata"]["annotations"]
            .as_object_mut()
            .unwrap()
            .remove("argocd.argoproj.io/tracking-id");
        assert!(state.writes.lock().unwrap().is_empty());
        let (status, set) = rpc(&app, "author", json!({"title":"  Reviewed model  "})).await;
        assert_eq!(status, StatusCode::OK, "{set}");
        assert_eq!(set["annotations"][ANNOTATION], "Reviewed model");
        assert_eq!(set["resourceVersion"], "18");
        let (status, clear) = rpc(&app, "author", json!({"title":"","resourceVersion":"18"})).await;
        assert_eq!(status, StatusCode::OK, "{clear}");
        assert_eq!(
            clear["annotations"],
            json!({"ml.prokrust.ai/query-ref":"retained"})
        );
        assert_eq!(clear["spec"]["trainingRunRef"]["uid"], "run-uid");
        assert_eq!(clear["status"]["phase"], "Ready");
        assert_eq!(state.writes.lock().unwrap().len(), 2);
        task.abort();
    }
}
