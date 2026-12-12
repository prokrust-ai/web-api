//! Study child removal persists one immutable reviewed intent; the controller
//! owns all child cancellation, cleanup and deletion after the browser closes.
use crate::{
    deletion::allowed,
    kubernetes::{Kind, api, kube_error},
    proto::prokrust::api::v1alpha1::{
        DeleteResourceRequest, ResourceReference, StudyChildDeletionReview,
    },
};
use connectrpc::{ConnectError, ErrorCode};
use kube::{
    Client,
    api::{Patch, PatchParams},
    core::DynamicObject,
};
use prokrust_api::{StudyDeleteChildrenIntent, TrainingRunReference, TrainingStudyControl};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn error(message: impl Into<String>) -> ConnectError {
    ConnectError::new(ErrorCode::FailedPrecondition, message)
}

fn recorded(object: &DynamicObject) -> Result<Vec<TrainingRunReference>, ConnectError> {
    let trials = object
        .data
        .pointer("/status/trials")
        .and_then(Value::as_array);
    let mut children = Vec::new();
    let mut names = BTreeSet::new();
    let mut uids = BTreeSet::new();
    for trial in trials.into_iter().flatten() {
        let child: TrainingRunReference = serde_json::from_value(trial["trainingRun"].clone())
            .map_err(|_| error("Study child identity is unavailable; refresh its status"))?;
        if child.name.is_empty()
            || child.uid.is_empty()
            || !names.insert(child.name.clone())
            || !uids.insert(child.uid.clone())
        {
            return Err(error(
                "Study child inventory contains missing or duplicate identities",
            ));
        }
        children.push(child);
    }
    if children.len() > 16 {
        return Err(error(
            "Study child inventory exceeds the reviewed limit of 16",
        ));
    }
    children.sort_by(|a, b| (&a.name, &a.uid).cmp(&(&b.name, &b.uid)));
    Ok(children)
}

fn pending(object: &DynamicObject) -> bool {
    object
        .data
        .pointer("/status/pendingTrial")
        .is_some_and(|v| !v.is_null())
}

fn child_matches(
    study: &DynamicObject,
    expected: &TrainingRunReference,
    child: &DynamicObject,
) -> bool {
    child.metadata.name.as_deref() == Some(expected.name.as_str())
        && child.metadata.uid.as_deref() == Some(expected.uid.as_str())
        && child.metadata.annotations.as_ref().is_some_and(|a| {
            a.get("ml.prokrust.ai/training-study-uid") == study.metadata.uid.as_ref()
                && a.get("ml.prokrust.ai/training-study-name") == study.metadata.name.as_ref()
        })
}

fn active(child: &DynamicObject) -> bool {
    child.metadata.deletion_timestamp.is_some()
        || child.data["status"]["observedGeneration"].as_i64() != child.metadata.generation
        || !matches!(
            child.data["status"]["phase"].as_str(),
            Some("Succeeded" | "Failed" | "Cancelled")
        )
}

pub(crate) async fn review(
    client: Client,
    namespace: &str,
    object: &DynamicObject,
) -> Result<StudyChildDeletionReview, ConnectError> {
    let children = recorded(object)?;
    let mut result = StudyChildDeletionReview {
        children: children
            .iter()
            .map(|child| ResourceReference {
                kind: "TrainingRun".into(),
                name: child.name.clone(),
                uid: child.uid.clone(),
                ..Default::default()
            })
            .collect(),
        allowed: true,
        permissions_known: true,
        ..Default::default()
    };
    if pending(object) {
        result.allowed = false;
        result.reason = "A child creation reservation is unresolved. Wait for its exact result before reviewing deletion.".into();
    }
    for expected in &children {
        let child = api(client.clone(), namespace, Kind::TrainingRun)
            .get(&expected.name)
            .await
            .map_err(kube_error)?;
        if !child_matches(object, expected, &child) {
            return Err(error(format!(
                "TrainingRun/{} no longer matches the recorded Study child identity",
                expected.name
            )));
        }
        result.active_count += u32::from(active(&child));
        match allowed(client.clone(), namespace, "trainingruns", &expected.name).await {
            Some(true) => {}
            permission => {
                result.allowed = false;
                result.permissions_known &= permission.is_some();
                result.reason = if permission.is_some() {
                    format!("This identity cannot delete TrainingRun/{}", expected.name)
                } else {
                    format!(
                        "Delete permission for TrainingRun/{} could not be established",
                        expected.name
                    )
                };
            }
        }
    }
    Ok(result)
}

fn control(
    object: &DynamicObject,
    req: &DeleteResourceRequest,
) -> Result<TrainingStudyControl, ConnectError> {
    let selection = req
        .study_children
        .as_option()
        .ok_or_else(|| error("Study child deletion selection is required"))?;
    if !(8..=64).contains(&selection.request_id.chars().count()) {
        return Err(ConnectError::new(
            ErrorCode::InvalidArgument,
            "Child deletion request_id must contain 8..64 characters",
        ));
    }
    if pending(object) || object.metadata.deletion_timestamp.is_some() {
        return Err(error("Study creation or deletion is already in progress"));
    }
    if object.metadata.uid.as_deref() != Some(req.uid.as_str()) {
        return Err(error("Study identity changed; review deletion again"));
    }
    let expected = recorded(object)?;
    let mut selected = Vec::new();
    for child in &selection.children {
        if child.kind != "TrainingRun" || child.name.is_empty() || child.uid.is_empty() {
            return Err(error("Child removal requires exact TrainingRun identities"));
        }
        selected.push(TrainingRunReference {
            name: child.name.clone(),
            uid: child.uid.clone(),
        });
    }
    selected.sort_by(|a, b| (&a.name, &a.uid).cmp(&(&b.name, &b.uid)));
    if selected != expected {
        return Err(error(
            "Study child inventory changed; review deletion again",
        ));
    }
    if let Some(existing) = object
        .data
        .pointer("/spec/control")
        .filter(|v| !v.is_null())
    {
        let existing: TrainingStudyControl = serde_json::from_value(existing.clone())
            .map_err(|_| error("Existing Study deletion intent is invalid"))?;
        let intent = &existing.delete_children;
        let mut prior = intent.children.clone();
        prior.sort_by(|a, b| (&a.name, &a.uid).cmp(&(&b.name, &b.uid)));
        if intent.request_id != selection.request_id
            || intent.study_uid != req.uid
            || prior != selected
        {
            return Err(error(
                "Study child deletion intent is immutable; existing request cannot change",
            ));
        }
        if object.metadata.resource_version.as_deref() != Some(req.resource_version.as_str())
            && intent.reviewed_resource_version != req.resource_version
        {
            return Err(error("Study version changed; review deletion again"));
        }
        return Ok(existing);
    }
    if object.metadata.resource_version.as_deref() != Some(req.resource_version.as_str()) {
        return Err(ConnectError::new(
            ErrorCode::Aborted,
            "Study version changed; review deletion again",
        ));
    }
    Ok(TrainingStudyControl {
        delete_children: StudyDeleteChildrenIntent {
            request_id: selection.request_id.clone(),
            study_uid: req.uid.clone(),
            reviewed_resource_version: req.resource_version.clone(),
            children: selected,
        },
    })
}

pub(crate) async fn persist(
    client: Client,
    object: DynamicObject,
    req: &DeleteResourceRequest,
) -> Result<DynamicObject, ConnectError> {
    let selected = control(&object, req)?;
    if object
        .data
        .pointer("/spec/control")
        .is_some_and(|v| !v.is_null())
    {
        return Ok(object);
    }
    // UID and RV CAS serialize intent with the controller's child reservation.
    // Admission repeats authorization for the actual caller and every child.
    let accepted = api(client, &req.namespace, Kind::TrainingStudy)
        .patch(
            &req.name,
            &PatchParams::default(),
            &Patch::Merge(json!({
                "metadata": {"uid": req.uid, "resourceVersion": req.resource_version},
                "spec": {"control": &selected}
            })),
        )
        .await
        .map_err(kube_error)?;
    if accepted.metadata.uid.as_deref() != Some(req.uid.as_str())
        || accepted
            .metadata
            .resource_version
            .as_deref()
            .is_none_or(str::is_empty)
        || accepted.data.pointer("/spec/control") != Some(&serde_json::to_value(&selected).unwrap())
    {
        return Err(error(
            "Study intent response does not match the accepted identity and control",
        ));
    }
    Ok(accepted)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn study() -> DynamicObject {
        serde_json::from_value(json!({"apiVersion":"ml.prokrust.ai/v1beta1","kind":"TrainingStudy","metadata":{"name":"study","namespace":"tenant","uid":"study-uid","resourceVersion":"7"},"spec":{},"status":{"trials":[{"trainingRun":{"name":"trial","uid":"child-uid"}}]}})).unwrap()
    }
    fn request() -> DeleteResourceRequest {
        serde_json::from_value(json!({"namespace":"tenant","name":"study","uid":"study-uid","resourceVersion":"7","studyChildren":{"requestId":"delete-request","children":[{"kind":"TrainingRun","name":"trial","uid":"child-uid"}]}})).unwrap()
    }
    #[test]
    fn exact_intent_is_replayable_without_repinning_review() {
        let mut object = study();
        let initial = control(&object, &request()).unwrap();
        object.data["spec"]["control"] = serde_json::to_value(&initial).unwrap();
        object.metadata.resource_version = Some("9".into());
        assert_eq!(control(&object, &request()).unwrap(), initial);
        let mut refreshed = request();
        refreshed.resource_version = "9".into();
        assert_eq!(control(&object, &refreshed).unwrap(), initial);
        refreshed.study_children.as_option_mut().unwrap().request_id = "different-request".into();
        assert!(control(&object, &refreshed).is_err());
    }
    #[test]
    fn reservations_stale_versions_and_replacements_cannot_authorize_children() {
        let mut object = study();
        object.data["status"]["pendingTrial"] = json!({"name":"new-trial"});
        assert!(control(&object, &request()).is_err());
        object.data["status"]
            .as_object_mut()
            .unwrap()
            .remove("pendingTrial");
        object.metadata.resource_version = Some("8".into());
        assert!(control(&object, &request()).is_err());
        let mut child = study();
        child.metadata.name = Some("trial".into());
        child.metadata.uid = Some("replacement".into());
        assert!(!child_matches(
            &object,
            &recorded(&object).unwrap()[0],
            &child
        ));
        let mut incomplete = request();
        incomplete
            .study_children
            .as_option_mut()
            .unwrap()
            .children
            .clear();
        assert!(control(&study(), &incomplete).is_err());
    }
    #[derive(Clone)]
    struct State {
        study: std::sync::Arc<tokio::sync::Mutex<Value>>,
        calls: std::sync::Arc<tokio::sync::Mutex<Vec<(String, Value)>>>,
        deny_child: bool,
        conflict: bool,
        lose_response: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }
    async fn server(state: State) -> (Client, tokio::task::JoinHandle<()>) {
        use axum::{
            Json, Router,
            extract::{Request, State as Extract},
            http::{Method, StatusCode},
            response::IntoResponse,
        };
        async fn handler(Extract(state): Extract<State>, req: Request) -> axum::response::Response {
            assert_eq!(req.headers().get("authorization").unwrap(), "Bearer caller");
            let path = req.uri().path().to_owned();
            let method = req.method().clone();
            let bytes = axum::body::to_bytes(req.into_body(), 16384).await.unwrap();
            let body = if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&bytes).unwrap()
            };
            state
                .calls
                .lock()
                .await
                .push((format!("{method} {path}"), body.clone()));
            if path.ends_with("/selfsubjectaccessreviews") {
                let attr = &body["spec"]["resourceAttributes"];
                assert_eq!(attr["verb"], "delete");
                assert_eq!(attr["namespace"], "tenant");
                let permitted = !(state.deny_child && attr["resource"] == "trainingruns");
                return Json(json!({"apiVersion":"authorization.k8s.io/v1","kind":"SelfSubjectAccessReview","status":{"allowed":permitted}})).into_response();
            }
            if path.ends_with("/trainingruns/trial") {
                assert_eq!(method, Method::GET);
                return Json(json!({"apiVersion":"ml.prokrust.ai/v1beta1","kind":"TrainingRun","metadata":{"name":"trial","namespace":"tenant","uid":"child-uid","generation":1,"annotations":{"ml.prokrust.ai/training-study-uid":"study-uid","ml.prokrust.ai/training-study-name":"study"}},"spec":{},"status":{"phase":"Running","observedGeneration":1}})).into_response();
            }
            if method == Method::GET
                && (path.ends_with("/predictionruns") || path.ends_with("/inferenceendpoints"))
            {
                return Json(json!({"apiVersion":"v1","kind":"List","metadata":{},"items":[]}))
                    .into_response();
            }
            assert!(
                path.ends_with("/trainingstudies/study"),
                "Unexpected dependency or child mutation: {path}"
            );
            if method == Method::PATCH {
                assert_eq!(body.as_object().unwrap().len(), 2);
                assert_eq!(
                    body["metadata"],
                    json!({"uid":"study-uid","resourceVersion":"7"})
                );
                assert_eq!(body["spec"].as_object().unwrap().len(), 1);
                if state.conflict
                    || state.study.lock().await["metadata"]["resourceVersion"]
                        != body["metadata"]["resourceVersion"]
                {
                    return (StatusCode::CONFLICT, Json(json!({"apiVersion":"v1","kind":"Status","status":"Failure","code":409,"reason":"Conflict","message":"Reservation won CAS"}))).into_response();
                }
                let mut study = state.study.lock().await;
                study["spec"]["control"] = body["spec"]["control"].clone();
                study["metadata"]["resourceVersion"] = json!("8");
                if state
                    .lose_response
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"apiVersion":"v1","kind":"Status","status":"Failure","code":503,"reason":"ServiceUnavailable","message":"Response lost after commit"}))).into_response();
                }
            }
            Json(state.study.lock().await.clone()).into_response()
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new().fallback(handler).with_state(state);
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut config = kube::Config::new(format!("http://{address}").parse().unwrap());
        config.auth_info.token = Some("caller".into());
        (Client::try_from(config).unwrap(), task)
    }
    fn state() -> State {
        State {
            study: std::sync::Arc::new(tokio::sync::Mutex::new(
                serde_json::to_value(study()).unwrap(),
            )),
            calls: Default::default(),
            deny_child: false,
            conflict: false,
            lose_response: Default::default(),
        }
    }
    #[tokio::test]
    async fn default_preserves_children_and_reviewed_intent_survives_lost_response() {
        for selected in [false, true] {
            let state = state();
            state
                .lose_response
                .store(selected, std::sync::atomic::Ordering::SeqCst);
            let (client, task) = server(state.clone()).await;
            let mut req = request();
            if !selected {
                req.study_children = None.into();
            }
            let first = crate::deletion::remove(client.clone(), "TrainingStudy", req.clone()).await;
            if selected {
                assert!(first.is_err());
                assert!(
                    !state
                        .calls
                        .lock()
                        .await
                        .iter()
                        .any(|(call, _)| call.starts_with("DELETE"))
                );
                let replay = crate::deletion::remove(client, "TrainingStudy", req)
                    .await
                    .unwrap();
                assert!(replay.deletion_requested);
                assert_eq!(
                    state.study.lock().await["spec"]["control"]["deleteChildren"]["reviewedResourceVersion"],
                    "7"
                );
            } else {
                assert!(first.unwrap().deletion_requested);
            }
            let calls = state.calls.lock().await;
            let patches: Vec<_> = calls
                .iter()
                .filter(|(call, _)| call.starts_with("PATCH"))
                .collect();
            if selected {
                assert!(!patches.is_empty());
                assert!(patches.iter().all(|(_, body)| body == &patches[0].1));
            } else {
                assert!(patches.is_empty());
            }
            let deletes: Vec<_> = calls
                .iter()
                .filter(|(call, _)| call.starts_with("DELETE"))
                .collect();
            assert_eq!(deletes.len(), 1);
            assert_eq!(
                deletes[0].1["preconditions"],
                json!({"uid":"study-uid","resourceVersion":if selected {"8"} else {"7"}})
            );
            assert!(deletes[0].0.ends_with("/trainingstudies/study"));
            task.abort();
        }
    }
    #[tokio::test]
    async fn child_denial_or_reservation_conflict_never_deletes_study() {
        for deny in [true, false] {
            let mut state = state();
            state.deny_child = deny;
            state.conflict = !deny;
            let (client, task) = server(state.clone()).await;
            assert!(
                crate::deletion::remove(client, "TrainingStudy", request())
                    .await
                    .is_err()
            );
            let calls = state.calls.lock().await;
            assert!(!calls.iter().any(|(call, _)| call.starts_with("DELETE")));
            if deny {
                assert!(!calls.iter().any(|(call, _)| call.starts_with("PATCH")));
            }
            task.abort();
        }
    }
}
