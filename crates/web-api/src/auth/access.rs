use super::*;
use k8s_openapi::api::core::v1::{Namespace, ServiceAccount};
use kube::{Api, Client, ResourceExt, api::ListParams, core::DynamicObject};

#[derive(Clone)]
pub(crate) struct CallerClient(pub Client);
#[derive(Clone)]
pub(crate) struct CallerPrincipal {
    pub(crate) issuer: String,
    pub(crate) subject: String,
    pub(crate) namespace: String,
    pub(crate) namespace_uid: String,
}
#[derive(Clone, Serialize)]
pub(super) struct Context {
    pub id: String,
    pub namespace: String,
    pub service_account: String,
    pub namespace_uid: String,
    pub service_account_uid: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_title: Option<String>,
    #[serde(skip)]
    pub installation_reports: bool,
    #[serde(skip)]
    pub installation_activation: bool,
}
fn ready(namespace: &Namespace, installation: &str) -> bool {
    let annotations = namespace.annotations();
    namespace.metadata.deletion_timestamp.is_none()
        && annotations.get("prokrust.ai/drain").map(String::as_str) != Some("true")
        && namespace.metadata.name.as_deref() != Some(installation)
        && namespace
            .labels()
            .get("prokrust.ai/installation")
            .map(String::as_str)
            == Some(installation)
        && annotations
            .get("prokrust.ai/enrollment-phase")
            .map(String::as_str)
            == Some("Ready")
        && annotations
            .get("prokrust.ai/enrollment-installation")
            .map(String::as_str)
            == Some(installation)
        && namespace
            .metadata
            .uid
            .as_ref()
            .is_some_and(|uid| annotations.get("prokrust.ai/enrollment-uid") == Some(uid))
}
impl Auth {
    pub(super) async fn contexts(&self, identity: &Identity) -> Result<Vec<Context>, &'static str> {
        let mut result = Vec::new();
        let mut namespaces = BTreeMap::new();
        for target in &self.config.targets {
            namespaces
                .entry(target.namespace.as_str())
                .or_insert_with(Vec::new)
                .push(target);
        }
        let resource =
            crate::kubernetes::core_resource("ProkrustAccessBinding", "prokrustaccessbindings");
        for (namespace, targets) in namespaces {
            let ns = match Api::<Namespace>::all(self.broker.clone())
                .get(namespace)
                .await
            {
                Ok(ns) => ns,
                Err(kube::Error::Api(e)) if e.code == 404 => continue,
                Err(_) => return Err("policy_unavailable"),
            };
            if !ready(&ns, &self.config.installation_namespace) {
                continue;
            }
            let bindings =
                Api::<DynamicObject>::namespaced_with(self.broker.clone(), namespace, &resource)
                    .list(&ListParams::default().limit(257))
                    .await
                    .map_err(|_| "policy_unavailable")?;
            if bindings.items.len() > 256
                || bindings
                    .metadata
                    .continue_
                    .as_ref()
                    .is_some_and(|s| !s.is_empty())
            {
                return Err("policy_limit_exceeded");
            }
            for target in targets {
                let mut label = None;
                for binding in &bindings.items {
                    let spec = &binding.data["spec"];
                    if binding.metadata.deletion_timestamp.is_some()
                        || spec["providerRef"].as_str() != Some(identity.provider.as_str())
                        || spec["serviceAccountRef"]["name"].as_str()
                            != Some(target.service_account.as_str())
                    {
                        continue;
                    }
                    let Some(rule) = spec["rule"].as_str() else {
                        continue;
                    };
                    let key = hash(rule.as_bytes());
                    let program = {
                        let mut programs =
                            self.programs.lock().map_err(|_| "policy_unavailable")?;
                        if programs.len() >= 1024 {
                            programs.clear();
                        }
                        programs.entry(key).or_insert_with(||match rules::compile(rule) {Ok(p)=>Some(Arc::new(p)),Err(reason)=>{eprintln!("{}",json!({"event":"invalid_access_rule","namespace":namespace,"binding":binding.name_any(),"reason":reason}));None}}).clone()
                    };
                    if program
                        .as_ref()
                        .is_some_and(|p| rules::matches(p, identity))
                    {
                        label = Some(
                            spec["displayName"]
                                .as_str()
                                .unwrap_or(&target.service_account)
                                .chars()
                                .take(256)
                                .collect::<String>(),
                        );
                        break;
                    }
                }
                let Some(display_name) = label else { continue };
                let sa = match Api::<ServiceAccount>::namespaced(self.broker.clone(), namespace)
                    .get(&target.service_account)
                    .await
                {
                    Ok(sa) => sa,
                    Err(kube::Error::Api(e)) if e.code == 404 => continue,
                    Err(_) => return Err("policy_unavailable"),
                };
                if sa.metadata.deletion_timestamp.is_some() {
                    continue;
                }
                let (Some(namespace_uid), Some(service_account_uid)) =
                    (ns.metadata.uid.clone(), sa.metadata.uid)
                else {
                    continue;
                };
                let id = hash(
                    &serde_json::to_vec(&(
                        namespace,
                        &namespace_uid,
                        &target.service_account,
                        &service_account_uid,
                    ))
                    .map_err(|_| "policy_unavailable")?,
                );
                result.push(Context {
                    id,
                    namespace: namespace.into(),
                    service_account: target.service_account.clone(),
                    namespace_uid,
                    service_account_uid,
                    display_name,
                    workspace_title: crate::kubernetes::workspace_title(&ns),
                    installation_reports: target.installation_reports,
                    installation_activation: target.installation_activation,
                });
            }
        }
        Ok(result)
    }
    pub(super) async fn grant(&self, id: &str, context: &str) -> Result<Context, &'static str> {
        tokio::time::timeout(Duration::from_secs(5), async {
            let session = self.session(id).await?;
            self.contexts(&session.identity)
                .await?
                .into_iter()
                .find(|c| c.id == context)
                .ok_or("context_revoked")
        })
        .await
        .map_err(|_| "policy_unavailable")?
    }
    pub(super) fn scoped_client(
        self: &Arc<Self>,
        session_id: String,
        context_id: String,
        context: &Context,
    ) -> Result<Client, &'static str> {
        let inner = self.impersonated_client(&context.namespace, &context.service_account)?;
        let auth = self.clone();
        let service = tower::service_fn(move |request: axum::http::Request<kube::client::Body>| {
            let inner = inner.clone();
            let auth = auth.clone();
            let session_id = session_id.clone();
            let context_id = context_id.clone();
            async move {
                let grant = auth
                    .grant(&session_id, &context_id)
                    .await
                    .map_err(|_| denied())?;
                let request = constrain_request(request, &grant, &auth.config).await?;
                inner.send(request).await
            }
        });
        Ok(Client::new(service, context.namespace.clone()))
    }

    pub(super) fn impersonated_client(
        &self,
        namespace: &str,
        account: &str,
    ) -> Result<Client, &'static str> {
        let mut config = self.broker_config.clone();
        config.auth_info.impersonate = Some(format!("system:serviceaccount:{namespace}:{account}"));
        config.auth_info.impersonate_groups = None;
        config.auth_info.impersonate_uid = None;
        config.auth_info.impersonate_user_extra = None;
        config
            .headers
            .retain(|(name, _)| !name.as_str().starts_with("impersonate-"));
        crate::kubernetes::client_from_config(config).map_err(|_| "policy_unavailable")
    }
}
async fn constrain_request(
    request: axum::http::Request<kube::client::Body>,
    grant: &Context,
    config: &Config,
) -> Result<axum::http::Request<kube::client::Body>, kube::Error> {
    if request.method() == axum::http::Method::POST
        && request.uri().path() == "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews"
    {
        let (parts, body) = request.into_parts();
        let bytes = axum::body::to_bytes(axum::body::Body::new(body), 16384)
            .await
            .map_err(|_| denied())?;
        let review: Value = serde_json::from_slice(&bytes).map_err(|_| denied())?;
        if review
            .pointer("/spec/resourceAttributes/namespace")
            .and_then(Value::as_str)
            != Some(grant.namespace.as_str())
            || review
                .pointer("/spec/nonResourceAttributes")
                .is_some_and(|v| !v.is_null())
        {
            return Err(denied());
        }
        return Ok(axum::http::Request::from_parts(
            parts,
            kube::client::Body::from(bytes),
        ));
    }
    let host_read = request.method() == axum::http::Method::GET
        && config.artifact_host.as_ref().is_some_and(|host| {
            request.uri().path()
                == format!(
                    "/api/v1/namespaces/{}/serviceaccounts/{}",
                    host.namespace, host.service_account
                )
        });
    if !host_read
        && !allowed_path(
            request.method(),
            request.uri().path(),
            grant,
            &config.installation_namespace,
        )
    {
        return Err(denied());
    }
    Ok(request)
}
fn denied() -> kube::Error {
    kube::Error::Api(Box::new(kube::core::Status {
        message: "Selected identity does not authorize this operation".into(),
        reason: "Forbidden".into(),
        code: 403,
        ..Default::default()
    }))
}
fn allowed_path(
    method: &axum::http::Method,
    path: &str,
    context: &Context,
    installation: &str,
) -> bool {
    if path.contains('%') || path.contains("//") || path.split('/').any(|s| s == "." || s == "..") {
        return false;
    }
    let segments: Vec<_> = path.split('/').collect();
    let namespace = match segments.as_slice() {
        ["", "api", _, "namespaces", ns, ..] => Some(*ns),
        ["", "apis", _, _, "namespaces", ns, ..] => Some(*ns),
        _ => None,
    };
    if namespace == Some(context.namespace.as_str()) {
        return true;
    }
    if *method != axum::http::Method::GET {
        return false;
    }
    match segments.as_slice() {
        [
            "",
            "api",
            "v1",
            "namespaces",
            ns,
            "configmaps",
            "prokrust-license-installation-usage",
        ] => *ns == installation && context.installation_reports,
        [
            "",
            "apis",
            "platform.prokrust.ai",
            "v1beta1",
            "namespaces",
            ns,
            "licenseactivations",
            "default",
        ] => *ns == installation && context.installation_activation,
        _ => false,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn namespace_guard_does_not_turn_ksa_into_cluster_credentials() {
        let mut c = Context {
            id: "id".into(),
            namespace: "team".into(),
            service_account: "reader".into(),
            namespace_uid: "n".into(),
            service_account_uid: "s".into(),
            display_name: "reader".into(),
            workspace_title: None,
            installation_reports: false,
            installation_activation: false,
        };
        let get = axum::http::Method::GET;
        assert!(allowed_path(
            &get,
            "/apis/ml.prokrust.ai/v1beta1/namespaces/team/trainingruns",
            &c,
            "system"
        ));
        for path in [
            "/api/v1/namespaces/other/secrets",
            "/api/v1/secrets",
            "/api/v1/namespaces",
            "/api/v1/namespaces/team%2fother/secrets",
            "/api/v1/namespaces/team/../other/secrets",
        ] {
            assert!(!allowed_path(&get, path, &c, "system"));
        }
        let report = "/api/v1/namespaces/system/configmaps/prokrust-license-installation-usage";
        assert!(!allowed_path(&get, report, &c, "system"));
        let activation =
            "/apis/platform.prokrust.ai/v1beta1/namespaces/system/licenseactivations/default";
        assert!(!allowed_path(&get, activation, &c, "system"));
        c.installation_activation = true;
        assert!(allowed_path(&get, activation, &c, "system"));
        assert!(!allowed_path(&get, report, &c, "system"));
        assert!(!allowed_path(
            &axum::http::Method::PATCH,
            activation,
            &c,
            "system"
        ));
        for path in [
            activation.trim_end_matches("/default"),
            &activation.replace("/default", "/other"),
            &activation.replace("/system/", "/another-installation/"),
        ] {
            assert!(!allowed_path(&get, path, &c, "system"));
        }
        c.installation_activation = false;
        c.installation_reports = true;
        assert!(!allowed_path(&get, activation, &c, "system"));
        assert!(allowed_path(&get, report, &c, "system"));
        assert!(!allowed_path(
            &axum::http::Method::POST,
            report,
            &c,
            "system"
        ));
    }
    #[tokio::test]
    async fn reviews_and_artifact_host_have_exact_read_only_boundaries() {
        let config = Config {
            revision: 1,
            installation_namespace: "system".into(),
            redis_url_file: "unused".into(),
            artifact_host: Some(config::ArtifactHost {
                namespace: "system".into(),
                service_account: "api".into(),
            }),
            oidc: config::Oidc {
                providers: BTreeMap::new(),
            },
            installation_grants: vec![],
            targets: Vec::new(),
        };
        let grant = Context {
            id: "id".into(),
            namespace: "team".into(),
            service_account: "reader".into(),
            namespace_uid: "n".into(),
            service_account_uid: "s".into(),
            display_name: "reader".into(),
            workspace_title: None,
            installation_reports: false,
            installation_activation: false,
        };
        for (method, path, body, allowed) in [
            (
                "POST",
                "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
                json!({"spec":{"resourceAttributes":{"namespace":"team","verb":"get","resource":"secrets"}}}),
                true,
            ),
            (
                "POST",
                "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
                json!({"spec":{"resourceAttributes":{"namespace":"other"}}}),
                false,
            ),
            (
                "POST",
                "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
                json!({"spec":{"resourceAttributes":{"namespace":"team"},"nonResourceAttributes":{"path":"/healthz"}}}),
                false,
            ),
            (
                "GET",
                "/api/v1/namespaces/system/serviceaccounts/api",
                Value::Null,
                true,
            ),
            (
                "POST",
                "/api/v1/namespaces/system/serviceaccounts/api",
                Value::Null,
                false,
            ),
            (
                "GET",
                "/api/v1/namespaces/system/serviceaccounts/controller",
                Value::Null,
                false,
            ),
        ] {
            let request = axum::http::Request::builder()
                .method(method)
                .uri(path)
                .body(kube::client::Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap();
            assert_eq!(
                constrain_request(request, &grant, &config).await.is_ok(),
                allowed,
                "{method} {path} {body}"
            );
        }
    }
    #[test]
    fn enrollment_uid_and_phase_are_authoritative() {
        let mut ns:Namespace=serde_json::from_value(json!({"metadata":{"name":"team","uid":"uid","labels":{"prokrust.ai/installation":"system"},"annotations":{"prokrust.ai/enrollment-phase":"Ready","prokrust.ai/enrollment-uid":"uid","prokrust.ai/enrollment-installation":"system"}}})).unwrap();
        assert!(ready(&ns, "system"));
        ns.metadata.uid = Some("recreated".into());
        assert!(!ready(&ns, "system"));
        ns.metadata.uid = Some("uid".into());
        ns.annotations_mut()
            .insert("prokrust.ai/enrollment-phase".into(), "Draining".into());
        assert!(!ready(&ns, "system"));
    }
}
