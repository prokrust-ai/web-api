//! Installation license reads use dedicated identities, independent of workspace enrollment.
use super::*;
use kube::Client;

#[derive(Clone, Copy, Default, Serialize)]
pub(super) struct Permissions {
    license_report: bool,
    license_activation: bool,
}

struct Grant {
    provider: String,
    rule: cel::Program,
    permissions: Permissions,
}

pub(super) struct Policy(Vec<Grant>);

impl Policy {
    pub(super) fn compile(config: &Config) -> Result<Self, &'static str> {
        if config.installation_grants.len() > 128 {
            return Err("too many installation grants");
        }
        let mut grants = Vec::new();
        for grant in &config.installation_grants {
            if !config.oidc.providers.contains_key(&grant.provider_ref)
                || !(grant.license_report || grant.license_activation)
            {
                return Err("invalid installation grant");
            }
            grants.push(Grant {
                provider: grant.provider_ref.clone(),
                rule: rules::compile(&grant.rule)?,
                permissions: Permissions {
                    license_report: grant.license_report,
                    license_activation: grant.license_activation,
                },
            });
        }
        Ok(Self(grants))
    }

    pub(super) fn permissions(&self, identity: &Identity) -> Permissions {
        let mut permissions = Permissions::default();
        for grant in &self.0 {
            if grant.provider == identity.provider && rules::matches(&grant.rule, identity) {
                permissions.license_report |= grant.permissions.license_report;
                permissions.license_activation |= grant.permissions.license_activation;
            }
        }
        permissions
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum LicenseRead {
    Report,
    Activation,
}

impl LicenseRead {
    fn for_rpc(path: &str) -> Option<Self> {
        match path.strip_prefix("/prokrust.api.v1alpha1.LicensingService/")? {
            "GetLicenseStatus" | "ListLicenseWorkloads" => Some(Self::Report),
            "GetLicenseActivation" => Some(Self::Activation),
            _ => None,
        }
    }

    fn permitted(self, permissions: Permissions) -> bool {
        match self {
            Self::Report => permissions.license_report,
            Self::Activation => permissions.license_activation,
        }
    }

    fn client(self, auth: Arc<Auth>, id: String) -> Result<Client, &'static str> {
        let namespace = auth.config.installation_namespace.clone();
        let (account, path) = match self {
            Self::Report => (
                "prokrust-installation-license-reader",
                format!(
                    "/api/v1/namespaces/{namespace}/configmaps/{}",
                    prokrust_api::licensing_status::LICENSE_INSTALLATION_USAGE_CONFIGMAP
                ),
            ),
            Self::Activation => (
                "prokrust-installation-activation-reader",
                format!(
                    "/apis/platform.prokrust.ai/v1beta1/namespaces/{namespace}/licenseactivations/default"
                ),
            ),
        };
        let inner = auth.impersonated_client(&namespace, account)?;
        let service = tower::service_fn(move |request: axum::http::Request<kube::client::Body>| {
            let inner = inner.clone();
            let auth = auth.clone();
            let id = id.clone();
            // kube's named GET may append '?' for an empty GetParams.
            let allowed = request.method() == axum::http::Method::GET
                && request.uri().path() == path
                && request.uri().query().unwrap_or("").is_empty();
            async move {
                if !allowed {
                    return Err(policy_error("forbidden"));
                }
                let session = auth.session(&id).await.map_err(policy_error)?;
                if !self.permitted(auth.installation_policy.permissions(&session.identity)) {
                    return Err(policy_error("forbidden"));
                }
                inner.send(request).await
            }
        });
        Ok(Client::new(service, namespace))
    }
}

fn policy_error(reason: &'static str) -> kube::Error {
    let code = match reason {
        "unauthenticated" => 401,
        "forbidden" => 403,
        _ => 503,
    };
    kube::Error::Api(Box::new(kube::core::Status {
        code,
        reason: reason.to_owned(),
        ..Default::default()
    }))
}

pub(super) async fn authenticate(
    auth: Arc<Auth>,
    id: String,
    mut request: Request,
    next: Next,
) -> Response {
    let session = match auth.session(&id).await {
        Ok(s) => s,
        Err(reason) => return failure(reason),
    };
    let Some(read) = LicenseRead::for_rpc(request.uri().path()) else {
        return failure("context_revoked");
    };
    if !read.permitted(auth.installation_policy.permissions(&session.identity)) {
        return failure("forbidden");
    }
    let client = match read.client(auth, id) {
        Ok(client) => client,
        Err(reason) => return failure(reason),
    };
    request
        .extensions_mut()
        .insert(access::CallerClient(client));
    request.extensions_mut().insert(read);
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
