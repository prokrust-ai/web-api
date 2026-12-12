use crate::LocalObjectReference;
use kube::{CustomResource, KubeSchema};
use serde::{Deserialize, Serialize};

/// A namespace-owned eligibility rule within the platform's approved target ceiling.
/// Kubernetes validates structure; the Web API compiles and evaluates the CEL rule
/// against validated subject, email, groups and approved claims. Only boolean true
/// grants a context, and providerRef is always matched outside the expression.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "platform.prokrust.ai",
    version = "v1beta1",
    kind = "ProkrustAccessBinding",
    doc = "Defines which authenticated users are eligible to use a service account in this namespace.",
    plural = "prokrustaccessbindings",
    namespaced,
    printcolumn(name = "Provider", type_ = "string", json_path = ".spec.providerRef"),
    printcolumn(
        name = "ServiceAccount",
        type_ = "string",
        json_path = ".spec.serviceAccountRef.name"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProkrustAccessBindingSpec {
    /// Selects the configured identity provider whose sign-ins may match this binding. Use the
    /// provider ID for the intended users.
    #[schemars(length(min = 1, max = 253))]
    pub provider_ref: String,
    /// Select the workspace service account for eligible users. The platform must also
    /// approve the account for impersonation.
    pub service_account_ref: LocalObjectReference,
    /// CEL expression evaluated against the authenticated user's claims. Require a matching
    /// subject or group to restrict who can select this account.
    #[schemars(length(min = 1, max = 4096))]
    pub rule: String,
    /// Optional name shown when a user selects an access context. Supply it when the service
    /// account name does not distinguish the user's role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 256))]
    pub display_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use kube::CustomResourceExt;
    use serde_json::json;

    #[test]
    fn binding_is_namespaced_bounded_and_has_no_status_controller() {
        let crd = ProkrustAccessBinding::crd();
        assert_eq!(crd.spec.scope, "Namespaced");
        assert!(crd.spec.versions[0].subresources.is_none());
        let value = serde_json::to_value(crd).unwrap();
        let spec = &value["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]["spec"];
        assert_eq!(spec["properties"]["rule"]["maxLength"], 4096);
        assert!(
            spec["required"]
                .as_array()
                .unwrap()
                .contains(&json!("rule"))
        );
    }

    #[test]
    fn cross_namespace_target_and_missing_rule_are_rejected() {
        let valid = json!({"providerRef":"ory", "serviceAccountRef":{"name":"reader"}, "rule":"subject == 'id'"});
        assert!(serde_json::from_value::<ProkrustAccessBindingSpec>(valid.clone()).is_ok());
        let mut invalid = valid.clone();
        invalid["serviceAccountRef"]["namespace"] = json!("other");
        assert!(serde_json::from_value::<ProkrustAccessBindingSpec>(invalid).is_err());
        let mut invalid = valid;
        invalid.as_object_mut().unwrap().remove("rule");
        assert!(serde_json::from_value::<ProkrustAccessBindingSpec>(invalid).is_err());
    }
}
