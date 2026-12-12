//! Bounded credential diagnostics. Never retain SDK errors or request/response data.
use aws_sdk_sts::error::{ProvideErrorMetadata, SdkError};
use serde::Serialize;
use std::error::Error;
use std::fmt;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AwsCredentialDiagnostic {
    pub provider: &'static str,
    pub stage: &'static str,
    pub category: &'static str,
    pub acquisition: &'static str,
    pub elapsed_ms: u64,
    pub service_code: Option<&'static str>,
    pub http_status: Option<u16>,
    pub retryable: bool,
}
impl AwsCredentialDiagnostic {
    pub(crate) fn new(
        provider: &'static str,
        stage: &'static str,
        category: &'static str,
        retryable: bool,
    ) -> Self {
        Self {
            provider,
            stage,
            category,
            acquisition: "Unknown",
            elapsed_ms: 0,
            service_code: None,
            http_status: None,
            retryable,
        }
    }
    pub(crate) fn sdk<E: ProvideErrorMetadata>(
        provider: &'static str,
        stage: &'static str,
        started: Instant,
        error: &SdkError<E>,
    ) -> Self {
        let mut value = match error {
            SdkError::TimeoutError(_) => Self::new(provider, stage, "Timeout", true),
            SdkError::ConstructionFailure(_) => Self::new(provider, stage, "Configuration", false),
            SdkError::DispatchFailure(_) => Self::new(provider, stage, "TransportUnknown", true),
            SdkError::ResponseError(_) => Self::new(provider, stage, "ResponseDecode", true),
            SdkError::ServiceError(service) => {
                let code = match service.err().code() {
                    Some("AccessDenied" | "AccessDeniedException") => "AccessDenied",
                    Some("InvalidIdentityToken") => "InvalidIdentityToken",
                    Some("ExpiredToken" | "ExpiredTokenException") => "ExpiredToken",
                    Some("IDPCommunicationError") => "IDPCommunicationError",
                    Some("IDPRejectedClaim") => "IDPRejectedClaim",
                    Some("Throttling" | "ThrottlingException") => "Throttling",
                    Some("ServiceUnavailable" | "ServiceUnavailableException") => {
                        "ServiceUnavailable"
                    }
                    _ => "Unknown",
                };
                let mut value = Self::new(
                    provider,
                    stage,
                    if code == "AccessDenied" {
                        "PermissionDenied"
                    } else {
                        "Service"
                    },
                    code != "AccessDenied",
                );
                value.service_code = Some(code);
                value
            }
            _ => Self::new(provider, stage, "Unknown", true),
        };
        value.http_status = error
            .raw_response()
            .map(|response| response.status().as_u16());
        value.elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        value
    }
    /// Only return our bounded type. Never stringify an arbitrary error chain.
    pub fn find(error: &(dyn Error + 'static)) -> Option<Self> {
        let mut next = Some(error);
        for _ in 0..16 {
            let current = next?;
            if let Some(value) = current.downcast_ref::<Self>() {
                return Some(value.clone());
            }
            next = current.source();
        }
        None
    }
}
impl fmt::Display for AwsCredentialDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let safe = serde_json::to_string(self).map_err(|_| fmt::Error)?;
        f.write_str(&safe)
    }
}
impl Error for AwsCredentialDiagnostic {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timeout_is_retryable_without_retaining_raw_cause() {
        let error: SdkError<aws_sdk_sts::operation::get_caller_identity::GetCallerIdentityError> =
            SdkError::timeout_error(std::io::Error::other("Bearer secret"));
        let safe =
            AwsCredentialDiagnostic::sdk("IRSA", "CallerVerification", Instant::now(), &error);
        assert_eq!(safe.category, "Timeout");
        assert!(safe.retryable);
        assert!(!safe.to_string().contains("secret"));
    }
    #[test]
    fn raw_sdk_messages_never_escape_safe_diagnostic() {
        let raw = "SECRET_TOKEN=eyJ.secret AWS_SECRET_ACCESS_KEY=never-print https://secret.example/?token=private";
        let error: SdkError<aws_sdk_sts::operation::get_caller_identity::GetCallerIdentityError> =
            SdkError::construction_failure(std::io::Error::other(raw));
        let safe = AwsCredentialDiagnostic::sdk("IRSA", "ProviderExchange", Instant::now(), &error);
        assert_eq!(safe.category, "Configuration");
        assert!(!safe.retryable);
        assert!(safe.to_string().len() < 512);
        assert!(!format!("{safe:?} {safe}").contains("secret"));
        assert!(safe.source().is_none());
        let wrapped =
            aws_credential_types::provider::error::CredentialsError::provider_error(safe.clone());
        assert_eq!(AwsCredentialDiagnostic::find(&wrapped), Some(safe));
    }
}
