//! Existing workload identity checks for the platform's own artifact storage.
use connectrpc::{ConnectError, ErrorCode};
use k8s_openapi::api::core::v1::ServiceAccount;
use serde_json::Value;
use std::collections::BTreeMap;

fn fail(code: ErrorCode, message: &str) -> ConnectError {
    ConnectError::new(code, message)
}
fn text<'a>(v: &'a Value, p: &str) -> Result<&'a str, ConnectError> {
    v.pointer(p).and_then(Value::as_str).ok_or_else(|| {
        fail(
            ErrorCode::FailedPrecondition,
            "Artifact storage configuration is incomplete",
        )
    })
}
pub(crate) fn prefix_allowed(prefix: &str, allowed: &Value) -> bool {
    allowed.as_array().is_some_and(|a| {
        a.iter().filter_map(Value::as_str).any(|root| {
            prefix.trim_end_matches('/') == root.trim_end_matches('/')
                || prefix.starts_with(&format!("{}/", root.trim_end_matches('/')))
        })
    })
}
fn s3_identity(spec: &Value) -> Result<Option<(&str, &str)>, ConnectError> {
    if spec.pointer("/auth/type").and_then(Value::as_str) != Some("WorkloadIdentity") {
        return Ok(None);
    }
    let provider = text(spec, "/auth/workloadIdentity/provider")?;
    let role = text(spec, "/auth/workloadIdentity/roleArn")?;
    let parsed_role = prokrust_s3::aws_identity::AwsRoleArn::parse(role).map_err(|_| {
        fail(
            ErrorCode::FailedPrecondition,
            "Invalid S3 workload identity role",
        )
    })?;
    if !matches!(provider, "IRSA" | "EKSPodIdentity")
        || spec
            .pointer("/auth/secretRef")
            .is_some_and(|s| !s.is_null())
        || spec["serviceAccountName"]
            .as_str()
            .is_none_or(str::is_empty)
    {
        return Err(fail(
            ErrorCode::FailedPrecondition,
            "Invalid S3 workload identity",
        ));
    }
    let region = text(spec, "/region")?;
    let endpoint = spec["endpoint"].as_str();
    if spec.pointer("/tls/verify").and_then(Value::as_bool) == Some(false)
        || spec
            .pointer("/tls/caBundleSecretRef")
            .is_some_and(|v| !v.is_null())
        || parsed_role.validate_s3_endpoint(region, endpoint).is_err()
    {
        return Err(fail(
            ErrorCode::PermissionDenied,
            "S3 workload identity requires an admitted AWS S3 TLS endpoint",
        ));
    }
    Ok(Some((provider, role)))
}

pub(crate) fn s3_identity_endpoint(spec: &Value) -> Result<String, ConnectError> {
    let (_, role) = s3_identity(spec)?.ok_or_else(|| {
        fail(
            ErrorCode::FailedPrecondition,
            "S3 workload identity missing",
        )
    })?;
    let region = text(spec, "/region")?;
    let suffix = prokrust_s3::aws_identity::AwsRoleArn::parse(role)
        .and_then(|role| role.endpoint_suffix(region))
        .map_err(|_| {
            fail(
                ErrorCode::FailedPrecondition,
                "AWS identity region mismatch",
            )
        })?;
    Ok(spec["endpoint"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("https://s3.dualstack.{region}.{suffix}")))
}

pub(crate) fn validate_s3_identity_account(
    spec: &Value,
    account: &ServiceAccount,
) -> Result<(), ConnectError> {
    let Some((provider, role)) = s3_identity(spec)? else {
        return Ok(());
    };
    let a = identity_annotations(account);
    let allowed = if provider == "IRSA" {
        a.get("eks.amazonaws.com/role-arn").map(String::as_str) == Some(role)
            && a.get("prokrust.ai/aws-identity-provider")
                .is_none_or(|v| v == "IRSA")
            && a.get("prokrust.ai/aws-role-arn").is_none_or(|v| v == role)
            && a.get("eks.amazonaws.com/audience")
                .is_none_or(|v| v == "sts.amazonaws.com")
            && a.get("eks.amazonaws.com/token-expiration")
                .is_none_or(|v| v == "86400")
    } else {
        !a.contains_key("eks.amazonaws.com/role-arn")
            && a.get("prokrust.ai/aws-identity-provider")
                .map(String::as_str)
                == Some(provider)
            && a.get("prokrust.ai/aws-role-arn").map(String::as_str) == Some(role)
    };
    if !allowed
        || account.metadata.deletion_timestamp.is_some()
        || account.metadata.uid.as_deref().is_none_or(str::is_empty)
    {
        return Err(fail(
            ErrorCode::FailedPrecondition,
            "Service account AWS identity does not match the admitted ArtifactStore",
        ));
    }
    Ok(())
}

pub(crate) fn identity_annotations(account: &ServiceAccount) -> BTreeMap<String, String> {
    account
        .metadata
        .annotations
        .as_ref()
        .into_iter()
        .flatten()
        .filter(|(key, _)| {
            key.starts_with("eks.amazonaws.com/")
                || matches!(
                    key.as_str(),
                    "prokrust.ai/aws-identity-provider" | "prokrust.ai/aws-role-arn"
                )
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}
