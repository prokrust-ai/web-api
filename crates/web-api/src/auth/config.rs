use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Config {
    pub revision: u64,
    pub installation_namespace: String,
    pub redis_url_file: String,
    pub oidc: Oidc,
    pub artifact_host: Option<ArtifactHost>,
    #[serde(default)]
    pub targets: Vec<Target>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub installation_grants: Vec<InstallationGrant>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ArtifactHost {
    pub namespace: String,
    pub service_account: String,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Oidc {
    pub providers: BTreeMap<String, Provider>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Provider {
    pub issuer: String,
    pub client_id: String,
    pub client_secret_file: Option<String>,
    #[serde(default = "scopes")]
    pub scopes: Vec<String>,
    pub groups_claim: Option<String>,
    #[serde(default)]
    pub claims: Vec<String>,
}
fn scopes() -> Vec<String> {
    vec!["openid".into(), "email".into()]
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Target {
    pub namespace: String,
    pub service_account: String,
    #[serde(default)]
    pub installation_reports: bool,
    // Keep the Redis config digest stable when upgrading an existing target.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub installation_activation: bool,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct InstallationGrant {
    pub provider_ref: String,
    pub rule: String,
    #[serde(default)]
    pub license_report: bool,
    #[serde(default)]
    pub license_activation: bool,
}

impl Config {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.revision == 0
            || self.revision > 9_007_199_254_740_991
            || self.oidc.providers.is_empty()
            || self.oidc.providers.len() > 16
            || self.targets.len() > 128
        {
            return Err("invalid auth configuration bounds");
        }
        crate::kubernetes::validate_identity(&self.installation_namespace, "default")
            .map_err(|_| "invalid installation namespace")?;
        if let Some(host) = &self.artifact_host {
            crate::kubernetes::validate_identity(&host.namespace, &host.service_account)
                .map_err(|_| "invalid artifact host")?;
            if host.namespace != self.installation_namespace {
                return Err("artifact host must be in installation namespace");
            }
        }
        let mut targets = std::collections::BTreeSet::new();
        for target in &self.targets {
            crate::kubernetes::validate_identity(&target.namespace, &target.service_account)
                .map_err(|_| "invalid auth target")?;
            if target.namespace == self.installation_namespace
                || !targets.insert((&target.namespace, &target.service_account))
            {
                return Err("duplicate target or system namespace delegation");
            }
        }
        for (id, provider) in &self.oidc.providers {
            if id.is_empty()
                || id.len() > 63
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
            {
                return Err("invalid provider id");
            }
            let url = reqwest::Url::parse(&provider.issuer).map_err(|_| "invalid issuer URL")?;
            if url.scheme() != "https"
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
                || provider.client_id.is_empty()
            {
                return Err("issuer requires exact HTTPS URL");
            }
            if provider.scopes.len() > 16
                || !provider.scopes.iter().any(|s| s == "openid")
                || provider.scopes.iter().any(|s| s == "offline_access")
                || provider.claims.len() > 32
            {
                return Err("invalid scopes or claims");
            }
            // Standard token credentials/protocol fields never become rule inputs.
            for claim in provider.claims.iter().chain(provider.groups_claim.iter()) {
                if claim.len() > 256
                    || [
                        "access_token",
                        "refresh_token",
                        "id_token",
                        "client_secret",
                        "nonce",
                        "at_hash",
                        "c_hash",
                    ]
                    .contains(&claim.as_str())
                {
                    return Err("forbidden authorization claim");
                }
            }
        }
        Ok(())
    }
}
