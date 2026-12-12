use crate::{Condition, LocalObjectReference};
use kube::{CustomResource, KubeSchema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Exactly one activation named default per installation namespace. Secret references
/// are local to that namespace; private key material never belongs in spec or status.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "platform.prokrust.ai",
    version = "v1beta1",
    kind = "LicenseActivation",
    doc = "Tracks the installation’s license activation using credentials and identity from Secrets in its administrative namespace.",
    plural = "licenseactivations",
    namespaced,
    status = "LicenseActivationStatus",
    validation = "self.metadata.name == 'default'",
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Ready')].status"
    ),
    printcolumn(name = "Expires", type_ = "string", json_path = ".status.expiresAt")
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LicenseActivationSpec {
    /// HTTPS URL of the license service for activation and renewal. Use the endpoint
    /// provisioned for this installation.
    #[x_kube(validation = "self.startsWith('https://')")]
    pub server_url: String,
    /// Locates the installation credential used to activate the license. Reference the Secret
    /// provisioned for this installation.
    pub credential_secret_ref: LocalObjectReference,
    /// Locates the installation's signing identity. Preserve this reference so the installation
    /// can prove the same identity during renewal.
    pub identity_secret_ref: LocalObjectReference,
    /// Selects where the controller stores the signed entitlement returned by the license
    /// service. The installation uses it to authorize licensed work.
    pub entitlement_secret_ref: LocalObjectReference,
}
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LicenseActivationStatus {
    /// License installation identity. Compare it when checking that an activation belongs to
    /// this installation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation_id: Option<String>,
    /// Identifier assigned to this activation. Use it when investigating an activation or
    /// renewal with the license service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_id: Option<String>,
    /// Identifies the license service verification challenge. Use it to match the DNS record to
    /// the active challenge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge_id: Option<String>,
    /// Name of the DNS TXT record requested by the license service for this activation
    /// challenge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_name: Option<String>,
    /// Value required in the DNS challenge record. Use the value from the current challenge
    /// when completing activation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_value: Option<String>,
    /// Time the current entitlement expires. Check it when activation or renewal is delayed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// Time when the activation becomes due for renewal. Use it with the expiry time to monitor
    /// renewal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renew_after: Option<String>,
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default)]
    pub conditions: Vec<Condition>,
}
