//! Preserve bounded protocol accounting and fixed diagnostics without provider text.
use base64::{Engine, engine::general_purpose};
use buffa::{Message, MessageName};
use connectrpc::{ConnectError, ErrorDetail};
use prokrust_connector_proto::prokrust::connector::v1::{
    Diagnostic, FailureDetail, Usage, UsageCounter,
};

pub(super) fn sanitize(error: ConnectError, generic_message: &'static str) -> ConnectError {
    let mut sanitized = ConnectError::new(error.code, generic_message);
    let Some(detail) = decode_detail(&error) else {
        return sanitized;
    };
    let reason = match detail.reason.as_str() {
        "AUTHORIZATION_MISMATCH"
        | "ARTIFACT_IO"
        | "ARTIFACT_INVALID"
        | "SOURCE_ACCESS_DENIED"
        | "SOURCE_IDENTITY_MISMATCH" => detail.reason.as_str(),
        "RUNTIME_OVERLOADED"
        | "BUDGET_EXCEEDED"
        | "SOURCE_METADATA_LIMIT"
        | "SOURCE_RESPONSE_LIMIT"
            if error.code == connectrpc::ErrorCode::ResourceExhausted =>
        {
            detail.reason.as_str()
        }
        _ => "",
    };
    if reason == "AUTHORIZATION_MISMATCH" {
        let fixed_message = match error.message.as_deref() {
            Some("peer or expected connection does not match this runtime") => {
                "peer or expected connection does not match this runtime"
            }
            Some("artifact reference is outside its authorized immutable binding") => {
                "artifact reference is outside its authorized immutable binding"
            }
            Some("execution input does not bind this runtime identity") => {
                "execution input does not bind this runtime identity"
            }
            Some("output is outside the runtime staging binding") => {
                "output is outside the runtime staging binding"
            }
            Some("attempt output is outside its admitted run staging root") => {
                "attempt output is outside its admitted run staging root"
            }
            Some("attempt budget exceeds its admitted run budget") => {
                "attempt budget exceeds its admitted run budget"
            }
            Some("planning request differs from the immutable execution input") => {
                "planning request differs from the immutable execution input"
            }
            Some("caller is not the authorized planner") => "caller is not the authorized planner",
            _ => generic_message,
        };
        sanitized.message = Some(fixed_message.into());
    }
    let usage = detail.usage.as_option().and_then(sanitized_usage);
    if !reason.is_empty() || usage.is_some() {
        sanitized = sanitized.with_detail(ErrorDetail::from_message(
            FailureDetail::FULL_NAME,
            &FailureDetail {
                reason: reason.into(),
                usage: usage.into(),
                diagnostics: planning_concurrency_diagnostic(reason, &detail)
                    .into_iter()
                    .collect(),
                retry_same_plan: reason == "RUNTIME_OVERLOADED" && detail.retry_same_plan,
                // Never copy provider prose, debug fields or a provider-selected backoff.
                ..Default::default()
            },
        ));
    }
    sanitized
}

fn planning_concurrency_diagnostic(reason: &str, detail: &FailureDetail) -> Option<Diagnostic> {
    let [diagnostic] = detail.diagnostics.as_slice() else {
        return None;
    };
    if reason != "RUNTIME_OVERLOADED"
        || diagnostic.code != "PLANNING_CONCURRENCY_LIMIT"
        || diagnostic.field_path != "controlConcurrency"
    {
        return None;
    }
    let limit = diagnostic.message.parse::<u32>().ok()?;
    if !(1..=1024).contains(&limit) || diagnostic.message != limit.to_string() {
        return None;
    }
    Some(Diagnostic {
        code: "PLANNING_CONCURRENCY_LIMIT".into(),
        field_path: "controlConcurrency".into(),
        message: limit.to_string(),
        ..Default::default()
    })
}

fn decode_detail(error: &ConnectError) -> Option<FailureDetail> {
    let mut matches = error
        .details
        .iter()
        .filter(|detail| detail.type_url == FailureDetail::FULL_NAME);
    let detail = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let value = detail
        .value
        .as_deref()
        .filter(|value| value.len() <= 8192)?;
    let bytes = general_purpose::STANDARD_NO_PAD
        .decode(value)
        .or_else(|_| general_purpose::STANDARD.decode(value))
        .ok()?;
    FailureDetail::decode_from_slice(&bytes).ok()
}

fn sanitized_usage(usage: &Usage) -> Option<Usage> {
    if usage.invocation_id.is_empty()
        || usage.invocation_id.len() > 128
        || !usage
            .invocation_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return None;
    }
    let counter = |value: Option<&UsageCounter>| {
        value
            .map(|value| UsageCounter {
                value: value.value,
                certainty: value.certainty,
                ..Default::default()
            })
            .into()
    };
    Some(Usage {
        source_bytes: counter(usage.source_bytes.as_option()),
        staged_bytes: counter(usage.staged_bytes.as_option()),
        source_rows: counter(usage.source_rows.as_option()),
        source_requests: counter(usage.source_requests.as_option()),
        billed_bytes: counter(usage.billed_bytes.as_option()),
        r#final: usage.r#final,
        invocation_id: usage.invocation_id.clone(),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use connectrpc::ErrorCode;
    use prokrust_connector_proto::prokrust::connector::v1::{Diagnostic, UsageCertainty};

    #[test]
    fn exhausted_planning_slots_preserve_only_the_bounded_limit() {
        for (code, value, expected) in [
            (ErrorCode::ResourceExhausted, "2", Some("2")),
            (ErrorCode::ResourceExhausted, "busy: private source", None),
            (ErrorCode::ResourceExhausted, "1025", None),
            (ErrorCode::PermissionDenied, "2", None),
        ] {
            let detail = FailureDetail {
                reason: "RUNTIME_OVERLOADED".into(),
                diagnostics: vec![Diagnostic {
                    code: "PLANNING_CONCURRENCY_LIMIT".into(),
                    field_path: "controlConcurrency".into(),
                    message: value.into(),
                    ..Default::default()
                }],
                retry_same_plan: true,
                ..Default::default()
            };
            let err = ConnectError::new(code, "private source")
                .with_detail(ErrorDetail::from_message(FailureDetail::FULL_NAME, &detail));
            let clean = sanitize(err, "connector error");
            let detail = decode_detail(&clean).unwrap_or_default();
            assert_eq!(
                detail.diagnostics.first().map(|d| d.message.as_str()),
                expected
            );
            assert_eq!(detail.retry_same_plan, code == ErrorCode::ResourceExhausted);
            assert!(
                !serde_json::to_string(&clean)
                    .unwrap()
                    .contains("private source")
            );
        }
    }

    #[test]
    fn normal_unary_and_stream_decoders_preserve_only_fixed_detail_and_usage() {
        let usage = Usage {
            invocation_id: "winning-invocation".into(),
            r#final: true,
            source_bytes: UsageCounter {
                value: 13,
                certainty: UsageCertainty::Exact.into(),
                ..Default::default()
            }
            .into(),
            ..Default::default()
        };
        let detail = FailureDetail {
            reason: "AUTHORIZATION_MISMATCH".into(),
            diagnostics: vec![Diagnostic {
                message: "Bearer private-source-secret".into(),
                ..Default::default()
            }],
            usage: usage.clone().into(),
            retry_same_plan: true,
            ..Default::default()
        };
        let error = ConnectError::new(
            ErrorCode::PermissionDenied,
            "artifact reference is outside its authorized immutable binding",
        )
        .with_detail(ErrorDetail::from_message(FailureDetail::FULL_NAME, &detail));
        let raw = serde_json::to_vec(&error).unwrap();
        let unary =
            super::super::decode_unary_response::<serde_json::Value>(false, &raw).unwrap_err();
        let terminal = serde_json::to_vec(&serde_json::json!({"error":error})).unwrap();
        let mut stream = vec![2];
        stream.extend_from_slice(&(terminal.len() as u32).to_be_bytes());
        stream.extend_from_slice(&terminal);
        let streamed = super::super::decode_stream::<serde_json::Value>(&stream).unwrap_err();
        for sanitized in [unary, streamed] {
            assert_eq!(sanitized.code, ErrorCode::PermissionDenied);
            assert_eq!(sanitized.message.as_deref(), error.message.as_deref());
            let clean = decode_detail(&sanitized).unwrap();
            assert_eq!(clean.reason, "AUTHORIZATION_MISMATCH");
            assert_eq!(clean.usage.as_option(), Some(&usage));
            assert!(clean.diagnostics.is_empty());
            assert!(!clean.retry_same_plan);
            assert!(
                !serde_json::to_string(&sanitized)
                    .unwrap()
                    .contains("secret")
            );
        }
    }

    #[test]
    fn arbitrary_text_and_ambiguous_or_debug_only_details_remain_redacted() {
        let secret = "Bearer private-source-secret";
        let detail = ErrorDetail::from_message(
            FailureDetail::FULL_NAME,
            &FailureDetail {
                reason: secret.into(),
                usage: Usage {
                    invocation_id: secret.into(),
                    ..Default::default()
                }
                .into(),
                ..Default::default()
            },
        );
        let debug_only = ErrorDetail {
            type_url: FailureDetail::FULL_NAME.into(),
            value: None,
            debug: Some(serde_json::json!({"reason":"ARTIFACT_IO","message":secret})),
        };
        for details in [
            vec![detail.clone()],
            vec![detail.clone(), detail],
            vec![debug_only],
        ] {
            let mut error = ConnectError::new(ErrorCode::Unavailable, secret);
            error.details = details;
            let raw = serde_json::to_vec(&error).unwrap();
            let clean =
                super::super::decode_unary_response::<serde_json::Value>(false, &raw).unwrap_err();
            assert_eq!(clean.code, ErrorCode::Unavailable);
            assert!(clean.details.is_empty());
            assert!(!serde_json::to_string(&clean).unwrap().contains("secret"));
        }
    }
}
