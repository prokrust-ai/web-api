//! Validation for Prokrust-mounted external-account credentials. Ordinary ADC
//! remains SDK-owned; this boundary accepts only the projected Kubernetes JWT.
use crate::ContractError;
use serde_json::Value;

pub fn validate_projected_gcp_federation(value: &Value) -> Result<(), ContractError> {
    let invalid = || ContractError::InvalidField {
        field: "gcpFederation",
        reason: "requires projected JWT file credentials and approved Google STS/IAM endpoints",
    };
    let source = value["credential_source"].as_object().ok_or_else(invalid)?;
    // The SDK selects AWS before file in its untagged source enum. Reject
    // mixed sources and future modes instead of relying on file's presence.
    if value["type"] != "external_account"
        || value["subject_token_type"] != "urn:ietf:params:oauth:token-type:jwt"
        || value["token_url"] != "https://sts.googleapis.com/v1/token"
        || value
            .get("universe_domain")
            .is_some_and(|domain| !domain.is_null() && domain != "googleapis.com")
        || value
            .get("client_secret")
            .is_some_and(|secret| !secret.is_null())
        || source.get("file").and_then(Value::as_str) != Some("/var/run/prokrust/gcp/token")
        || source.keys().any(|key| key != "file" && key != "format")
    {
        return Err(invalid());
    }
    if let Some(format) = source.get("format").filter(|v| !v.is_null()) {
        let format = format.as_object().ok_or_else(invalid)?;
        if format
            .keys()
            .any(|key| key != "type" && key != "subject_token_field_name")
        {
            return Err(invalid());
        }
        match format.get("type").and_then(Value::as_str) {
            Some("text") if !format.contains_key("subject_token_field_name") => {}
            Some("json")
                if format
                    .get("subject_token_field_name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| {
                        !name.is_empty() && !name.chars().any(char::is_control)
                    }) => {}
            _ => return Err(invalid()),
        }
    }
    if value
        .get("service_account_impersonation_url")
        .is_some_and(|url| {
            !url.as_str().is_some_and(|url| {
                url.strip_prefix(
                    "https://iamcredentials.googleapis.com/v1/projects/-/serviceAccounts/",
                )
                .and_then(|rest| rest.strip_suffix(":generateAccessToken"))
                .is_some_and(|account| {
                    !account.is_empty()
                        && !account.contains(['/', '?', '#'])
                        && !account.chars().any(char::is_control)
                })
            })
        })
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid() -> Value {
        json!({"type":"external_account","subject_token_type":"urn:ietf:params:oauth:token-type:jwt","token_url":"https://sts.googleapis.com/v1/token","credential_source":{"file":"/var/run/prokrust/gcp/token"}})
    }

    #[test]
    fn allows_documented_file_formats_and_google_impersonation() {
        let mut value = valid();
        validate_projected_gcp_federation(&value).unwrap();
        value["universe_domain"] = json!("googleapis.com");
        validate_projected_gcp_federation(&value).unwrap();
        for format in [
            Value::Null,
            json!({"type":"text"}),
            json!({"type":"json","subject_token_field_name":"token"}),
        ] {
            value["credential_source"]["format"] = format;
            validate_projected_gcp_federation(&value).unwrap();
        }
        value["service_account_impersonation_url"] = json!(
            "https://iamcredentials.googleapis.com/v1/projects/-/serviceAccounts/worker@example.iam.gserviceaccount.com:generateAccessToken"
        );
        validate_projected_gcp_federation(&value).unwrap();
    }

    #[test]
    fn rejects_aws_and_other_mixed_source_modes_even_with_valid_file() {
        for (key, field) in [
            ("environment_id", json!("aws1")),
            (
                "region_url",
                json!("http://169.254.169.254/latest/meta-data/placement/availability-zone"),
            ),
            (
                "regional_cred_verification_url",
                json!("https://sts.{region}.amazonaws.com"),
            ),
            (
                "imdsv2_session_token_url",
                json!("http://169.254.169.254/latest/api/token"),
            ),
            ("url", json!("https://attacker.example/credentials")),
            ("executable", json!({"command":"sh /tmp/token"})),
            ("headers", json!({"x-token":"value"})),
            (
                "future_source",
                json!({"endpoint":"https://attacker.example"}),
            ),
        ] {
            let mut value = valid();
            value["credential_source"][key] = field;
            assert!(validate_projected_gcp_federation(&value).is_err(), "{key}");
        }
        let mut aws = valid();
        aws["subject_token_type"] = json!("urn:ietf:params:aws:token-type:aws4_request");
        assert!(validate_projected_gcp_federation(&aws).is_err());
    }

    #[test]
    fn rejects_unsupported_formats_non_jwt_and_non_google_endpoints() {
        for format in [
            json!({"type":"xml"}),
            json!({"type":"json"}),
            json!({"type":"json","subject_token_field_name":""}),
            json!({"type":"text","url":"https://attacker.example"}),
        ] {
            let mut value = valid();
            value["credential_source"]["format"] = format;
            assert!(validate_projected_gcp_federation(&value).is_err());
        }
        for (key, field) in [
            ("subject_token_type", Value::Null),
            ("universe_domain", json!("attacker.example")),
            ("universe_domain", json!(123)),
            ("client_secret", json!("embedded-static-client-secret")),
            ("token_url", json!("https://attacker.example/token")),
            (
                "service_account_impersonation_url",
                json!(
                    "https://iamcredentials.googleapis.com/v1/projects/-/serviceAccounts/a/b:generateAccessToken"
                ),
            ),
            (
                "service_account_impersonation_url",
                json!("https://attacker.example:generateAccessToken"),
            ),
        ] {
            let mut value = valid();
            value[key] = field;
            assert!(validate_projected_gcp_federation(&value).is_err(), "{key}");
        }
    }
}
