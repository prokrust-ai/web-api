//! Namespace setup uses only the caller's Kubernetes identity. Access reviews are
//! advisory; every resource operation independently passes Kubernetes RBAC.
use crate::{
    kubernetes::{Kind, Kubernetes, validate_identity},
    proto::prokrust::api::v1alpha1::{
        GetNamespaceSetupResponse, GetResourceRequest, SetupResourceCapabilities,
    },
};
use connectrpc::{ConnectError, ErrorCode};
use k8s_openapi::{
    api::{
        authorization::v1::{
            ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
        },
        core::v1::ConfigMap,
    },
    apimachinery::pkg::apis::meta::v1::ObjectMeta,
};
use kube::{Api, Client, api::PostParams};
use serde_json::{Value, json};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(15);
const TEMPLATE: &str = "prokrust-policy-defaults";
const MAX_TEMPLATE_BYTES: usize = 262_144;

pub(crate) fn managed(meta: &ObjectMeta) -> bool {
    let annotations = meta.annotations.as_ref();
    let labels = meta.labels.as_ref();
    annotations.is_some_and(|m| {
        m.contains_key("argocd.argoproj.io/tracking-id")
            || m.contains_key("meta.helm.sh/release-name")
    }) || labels.is_some_and(|m| {
        m.get("app.kubernetes.io/managed-by")
            .is_some_and(|s| s == "Helm")
            || m.contains_key("argocd.argoproj.io/instance")
    })
}

fn attributes(namespace: &str, resource: &str, verb: &str) -> ResourceAttributes {
    ResourceAttributes {
        namespace: Some(namespace.into()),
        group: Some(prokrust_api::PLATFORM_API_GROUP.into()),
        version: Some(prokrust_api::RESOURCE_VERSION.into()),
        resource: Some(resource.into()),
        verb: Some(verb.into()),
        // Creation authorization has no resourceName; exact default is enforced by API/CRD.
        name: (verb != "create").then(|| "default".into()),
        ..Default::default()
    }
}

async fn capability(client: Client, namespace: &str, resource: &str, verb: &str) -> Option<bool> {
    let review = SelfSubjectAccessReview {
        spec: SelfSubjectAccessReviewSpec {
            resource_attributes: Some(attributes(namespace, resource, verb)),
            ..Default::default()
        },
        ..Default::default()
    };
    let result = tokio::time::timeout(
        TIMEOUT,
        Api::<SelfSubjectAccessReview>::all(client).create(&PostParams::default(), &review),
    )
    .await
    .ok()?
    .ok()?;
    let status = result.status?;
    if status
        .evaluation_error
        .as_deref()
        .is_some_and(|s| !s.is_empty())
    {
        return None;
    }
    Some(status.allowed && !status.denied.unwrap_or(false))
}

async fn capabilities(
    client: Client,
    namespace: &str,
    resource: &str,
    mutable: bool,
) -> SetupResourceCapabilities {
    let (get, create, update) = tokio::join!(
        capability(client.clone(), namespace, resource, "get"),
        capability(client.clone(), namespace, resource, "create"),
        async {
            if mutable {
                capability(client, namespace, resource, "update").await
            } else {
                Some(false)
            }
        }
    );
    let known = get.is_some() && create.is_some() && update.is_some();
    SetupResourceCapabilities {
        get: get.unwrap_or(false),
        create: create.unwrap_or(false),
        update: update.unwrap_or(false),
        known,
        message: if known {
            String::new()
        } else {
            "Access review unavailable; permissions are unknown. Resource operations still require caller authorization.".into()
        },
        ..Default::default()
    }
}

fn template_spec(cm: &ConfigMap, namespace: &str) -> Result<Value, ConnectError> {
    let error = || {
        ConnectError::new(
            ErrorCode::FailedPrecondition,
            "Installed policy template is invalid; ask the platform administrator to repair it",
        )
    };
    if cm.metadata.name.as_deref() != Some(TEMPLATE)
        || cm.metadata.namespace.as_deref() != Some(namespace)
        || cm.immutable != Some(true)
        || cm
            .metadata
            .annotations
            .as_ref()
            .and_then(|a| a.get("prokrust.ai/policy-namespace"))
            .map(String::as_str)
            != Some(namespace)
    {
        return Err(error());
    }
    let raw = cm
        .data
        .as_ref()
        .and_then(|d| d.get("spec.json"))
        .ok_or_else(error)?;
    if raw.len() > MAX_TEMPLATE_BYTES {
        return Err(error());
    }
    let spec: Value = serde_json::from_str(raw).map_err(|_| error())?;
    if !spec.is_object()
        || spec
            .pointer("/execution/contractVersion")
            .and_then(Value::as_str)
            != Some("prokrust.policy/v3")
    {
        return Err(error());
    }
    Ok(spec)
}

pub(crate) async fn read(
    state: &Kubernetes,
    client: Client,
    namespace: &str,
) -> Result<GetNamespaceSetupResponse, ConnectError> {
    validate_identity(namespace, "default")?;
    let (store, policy, ballista) = tokio::join!(
        capabilities(client.clone(), namespace, "artifactstores", false),
        capabilities(client.clone(), namespace, "prokrustpolicies", true),
        capabilities(client.clone(), namespace, "ballistaclusters", true)
    );
    let mut defaults = None;
    let mut forbidden = false;
    let mut guidance = "Review the admitted artifact roots and service accounts, then create ArtifactStore/default with its inline S3 or GCS configuration. Existing store configuration is immutable.".to_string();
    if policy.get {
        let req = GetResourceRequest {
            namespace: namespace.into(),
            name: "default".into(),
            ..Default::default()
        };
        match tokio::time::timeout(
            TIMEOUT,
            state.get(client.clone(), Kind::ProkrustPolicy, req),
        )
        .await
        {
            Ok(Ok(resource)) => {
                defaults = Some(serde_json::to_value(resource.spec).map_err(|_| {
                    ConnectError::new(ErrorCode::Internal, "Policy projection failed")
                })?);
            }
            Ok(Err(e)) if e.code == ErrorCode::NotFound => {}
            Ok(Err(e)) if e.code == ErrorCode::PermissionDenied => {
                forbidden = true;
            }
            _ => {
                guidance.push_str(" Existing policy could not be read; refresh before editing.");
            }
        }
    } else if policy.known {
        forbidden = true;
    }
    if defaults.is_none() && !forbidden {
        match tokio::time::timeout(
            TIMEOUT,
            Api::<ConfigMap>::namespaced(client, namespace).get(TEMPLATE),
        )
        .await
        {
            Ok(Ok(cm)) => match template_spec(&cm, namespace) {
                Ok(spec) => defaults = Some(spec),
                Err(_) => guidance.push_str(" Installed policy defaults are invalid; ask the platform administrator to repair the immutable namespace-bound template. Capability and resource reads remain available."),
            },
            Ok(Err(kube::Error::Api(e))) if e.code == 403 => {
                forbidden = true;
            }
            Ok(Err(kube::Error::Api(e))) if e.code == 404 => {}
            _ => {
                guidance.push_str(" Installed policy defaults could not be read.");
            }
        }
    }
    if defaults.is_none() {
        guidance.push_str(" No caller-readable installed policy defaults are available. Supply a complete platform-reviewed policy manifest; release images and lock references are not guessed.");
    }
    serde_json::from_value(json!({"artifactStore":store,"prokrustPolicy":policy,"ballistaCluster":ballista,"installedPolicyDefaults":defaults,"defaultPolicyAvailable":defaults.is_some(),"guidance":guidance,"policyDefaultsForbidden":forbidden}))
        .map_err(|_| ConnectError::new(ErrorCode::Internal,"Setup projection failed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capability_targets_cannot_authorize_another_resource_or_named_create() {
        let create = attributes("team-a", "prokrustpolicies", "create");
        assert_eq!(create.namespace.as_deref(), Some("team-a"));
        assert!(create.name.is_none());
        assert_eq!(create.group.as_deref(), Some("platform.prokrust.ai"));
        assert_eq!(
            attributes("team-a", "artifactstores", "get")
                .name
                .as_deref(),
            Some("default")
        );
    }
    #[test]
    fn templates_require_frozen_namespace_bound_objects_and_bounded_json() {
        let mut cm: ConfigMap = serde_json::from_value(json!({"metadata":{"name":TEMPLATE,"namespace":"team-a","annotations":{"prokrust.ai/policy-namespace":"team-a"}},"immutable":true,"data":{"spec.json":"{\"execution\":{\"contractVersion\":\"prokrust.policy/v3\"}}"}})).unwrap();
        assert!(template_spec(&cm, "team-a").is_ok());
        assert!(template_spec(&cm, "team-b").is_err());
        cm.immutable = Some(false);
        assert!(template_spec(&cm, "team-a").is_err());
        cm.immutable = Some(true);
        cm.data
            .as_mut()
            .unwrap()
            .insert("spec.json".into(), "x".repeat(MAX_TEMPLATE_BYTES + 1));
        assert!(template_spec(&cm, "team-a").is_err());
    }
    #[test]
    fn managed_policies_are_detected_for_all_supported_ownership_markers() {
        for (kind, key, value) in [
            (
                "annotations",
                "argocd.argoproj.io/tracking-id",
                "app:group/Policy:ns/default",
            ),
            ("annotations", "meta.helm.sh/release-name", "operator"),
            ("labels", "app.kubernetes.io/managed-by", "Helm"),
            ("labels", "argocd.argoproj.io/instance", "demo"),
        ] {
            let m: ObjectMeta = serde_json::from_value(json!({kind:{key:value}})).unwrap();
            assert!(managed(&m));
        }
        assert!(!managed(&ObjectMeta::default()));
    }
    #[tokio::test]
    async fn setup_capabilities_and_defaults_never_borrow_server_credentials() {
        use axum::{
            Json, Router,
            http::{HeaderMap, StatusCode, header::AUTHORIZATION},
            response::IntoResponse,
            routing::{get, post},
        };
        use connectrpc::RequestContext;
        use kube::Config;
        async fn review(headers: HeaderMap, Json(body): Json<Value>) -> impl IntoResponse {
            let caller = headers
                .get(AUTHORIZATION)
                .and_then(|s| s.to_str().ok())
                .unwrap_or("");
            assert!(!caller.contains("privileged"));
            let a = &body["spec"]["resourceAttributes"];
            assert_eq!(a["namespace"], "team-a");
            assert_eq!(a["group"], "platform.prokrust.ai");
            assert!(matches!(
                a["resource"].as_str(),
                Some("artifactstores" | "prokrustpolicies")
            ));
            if a["verb"] == "create" {
                assert!(a.get("name").is_none());
            } else {
                assert_eq!(a["name"], "default");
            }
            let allowed = caller == "Bearer reader" && a["verb"] == "get";
            Json(
                json!({"apiVersion":"authorization.k8s.io/v1","kind":"SelfSubjectAccessReview","metadata":{},"spec":body["spec"],"status":{"allowed":allowed}}),
            )
        }
        async fn policy(headers: HeaderMap) -> axum::response::Response {
            if headers.get(AUTHORIZATION).and_then(|s| s.to_str().ok()) != Some("Bearer reader") {
                return (StatusCode::FORBIDDEN,Json(json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","code":403}))).into_response();
            }
            Json(json!({"kind":"ProkrustPolicy","apiVersion":"platform.prokrust.ai/v1beta1","metadata":{"name":"default","namespace":"team-a","uid":"policy-1","resourceVersion":"42","generation":1},"spec":{"execution":{"contractVersion":"prokrust.policy/v3"},"unknownAdvancedField":{"keep":true}}})).into_response()
        }
        let app = Router::new()
            .route(
                "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
                post(review),
            )
            .route(
                "/apis/platform.prokrust.ai/v1beta1/namespaces/team-a/prokrustpolicies/default",
                get(policy),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut config = Config::new(format!("http://{addr}").parse().unwrap());
        config
            .headers
            .push((AUTHORIZATION, "Bearer privileged".parse().unwrap()));
        let state = Kubernetes::new(config);
        for (token, allowed) in [("reader", true), ("denied", false)] {
            let mut h = HeaderMap::new();
            h.insert(AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
            let client = state.client(&RequestContext::new(h)).unwrap();
            let result = read(&state, client, "team-a").await.unwrap();
            let value = serde_json::to_value(result).unwrap();
            assert_eq!(value["artifactStore"]["known"], true);
            assert_eq!(
                value["artifactStore"]
                    .get("get")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                allowed
            );
            assert!(
                !value["prokrustPolicy"]
                    .get("update")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            );
            assert_eq!(
                value
                    .get("defaultPolicyAvailable")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                allowed
            );
            if allowed {
                assert_eq!(
                    value["installedPolicyDefaults"]["unknownAdvancedField"]["keep"],
                    true
                );
            } else {
                assert_eq!(value["policyDefaultsForbidden"], true);
                assert!(
                    value
                        .get("installedPolicyDefaults")
                        .is_none_or(Value::is_null)
                );
            }
        }
        server.abort();
    }

    #[tokio::test]
    async fn invalid_optional_template_keeps_capabilities_and_resource_reads_available() {
        use axum::{
            Json, Router,
            routing::{get, post},
        };
        let app = Router::new()
            .route("/apis/authorization.k8s.io/v1/selfsubjectaccessreviews", post(|Json(body): Json<Value>| async move {
                Json(json!({"apiVersion":"authorization.k8s.io/v1","kind":"SelfSubjectAccessReview","metadata":{},"spec":body["spec"],"status":{"allowed":true}}))
            }))
            .route("/apis/platform.prokrust.ai/v1beta1/namespaces/team-a/prokrustpolicies/default", get(|| async {
                (axum::http::StatusCode::NOT_FOUND, Json(json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":404})))
            }))
            .route("/api/v1/namespaces/team-a/configmaps/prokrust-policy-defaults", get(|| async {
                Json(json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":TEMPLATE,"namespace":"team-a"},"immutable":false,"data":{"spec.json":"bad json"}}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let config = kube::Config::new(format!("http://{addr}").parse().unwrap());
        let client = crate::kubernetes::client_from_config(config.clone()).unwrap();
        let result = read(&Kubernetes::new(config), client, "team-a")
            .await
            .unwrap();
        assert!(result.artifact_store.get);
        assert!(result.prokrust_policy.create);
        assert!(!result.default_policy_available && !result.installed_policy_defaults.is_set());
        assert!(result.guidance.contains("defaults are invalid"));
        server.abort();
    }

    #[tokio::test]
    async fn unavailable_access_reviews_are_unknown_and_cannot_enable_actions() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server =
            tokio::spawn(async move { axum::serve(listener, axum::Router::new()).await.unwrap() });
        let caps = capabilities(
            crate::kubernetes::client_from_config(kube::Config::new(
                format!("http://{addr}").parse().unwrap(),
            ))
            .unwrap(),
            "team-a",
            "artifactstores",
            false,
        )
        .await;
        assert!(!caps.known && !caps.get && !caps.create && !caps.update);
        assert!(!caps.message.is_empty());
        server.abort();
    }
    #[tokio::test]
    async fn managed_policy_update_stops_before_any_write_and_singletons_reject_other_names() {
        use crate::proto::prokrust::api::v1alpha1::{CreateResourceRequest, UpdateResourceRequest};
        use axum::{Json, Router, routing::get};
        let app=Router::new().route("/apis/platform.prokrust.ai/v1beta1/namespaces/team-a/prokrustpolicies/default",get(|| async { Json(json!({"kind":"ProkrustPolicy","apiVersion":"platform.prokrust.ai/v1beta1","metadata":{"name":"default","namespace":"team-a","uid":"policy-1","resourceVersion":"42","annotations":{"argocd.argoproj.io/tracking-id":"demo:platform.prokrust.ai/ProkrustPolicy:team-a/default"}},"spec":{"keep":true}})) }).put(|| async { axum::http::StatusCode::INTERNAL_SERVER_ERROR }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let config = kube::Config::new(format!("http://{addr}").parse().unwrap());
        let client = crate::kubernetes::client_from_config(config.clone()).unwrap();
        let state = Kubernetes::new(config);
        let update:UpdateResourceRequest=serde_json::from_value(json!({"namespace":"team-a","name":"default","uid":"policy-1","resourceVersion":"42","spec":{"keep":false}})).unwrap();
        let failure = state
            .update(client.clone(), Kind::ProkrustPolicy, update)
            .await
            .unwrap_err();
        assert_eq!(failure.code, ErrorCode::FailedPrecondition);
        for kind in [Kind::ArtifactStore, Kind::ProkrustPolicy] {
            let req: CreateResourceRequest = serde_json::from_value(
                json!({"namespace":"team-a","name":"other","spec":{"keep":true}}),
            )
            .unwrap();
            assert_eq!(
                state
                    .create(client.clone(), kind, req)
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::InvalidArgument
            );
            assert_eq!(
                state
                    .get(
                        client.clone(),
                        kind,
                        GetResourceRequest {
                            namespace: "team-a".into(),
                            name: "other".into(),
                            ..Default::default()
                        }
                    )
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::InvalidArgument
            );
        }
        server.abort();
    }
}
