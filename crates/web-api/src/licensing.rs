//! Read-only, caller-authorized views of the Operator's secret-free projections.
use std::{sync::Arc, time::Duration};

use connectrpc::{
    ConnectError, ErrorCode, RequestContext, Response, ServiceRequest, ServiceResult,
};
use k8s_openapi::api::core::v1::ConfigMap;
use kube::{Api, Client, core::DynamicObject};
use prokrust_api::licensing_status as report;
use serde::{Deserialize, Serialize};

use crate::{
    connect::prokrust::api::v1alpha1::LicensingService,
    kubernetes::{Kubernetes, validate_identity},
    proto::prokrust::api::v1alpha1 as rpc,
};

const MAX_PAGE_SIZE: u32 = 500;
const MAX_PAGE_TOKEN_BYTES: usize = 2048;

pub(crate) struct Licensing {
    pub(crate) state: Arc<Kubernetes>,
    pub(crate) system_namespace: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    scope: report::LicenseReportScope,
    namespace: String,
    name: &'static str,
}

impl Licensing {
    fn target(
        &self,
        ctx: &RequestContext,
        scope: buffa::EnumValue<rpc::LicenseReportScope>,
        namespace: &str,
    ) -> Result<Target, ConnectError> {
        if ctx
            .extensions()
            .get::<crate::auth::installation::LicenseRead>()
            .is_some()
            && (scope.as_known() != Some(rpc::LicenseReportScope::Installation)
                || !namespace.is_empty())
        {
            return Err(error(
                ErrorCode::PermissionDenied,
                "Installation access requires installation scope and an empty namespace",
            ));
        }
        match scope.as_known() {
            Some(rpc::LicenseReportScope::Namespace) => {
                validate_identity(namespace, report::LICENSE_NAMESPACE_USAGE_CONFIGMAP)?;
                Ok(Target {
                    scope: report::LicenseReportScope::Namespace,
                    namespace: namespace.to_owned(),
                    name: report::LICENSE_NAMESPACE_USAGE_CONFIGMAP,
                })
            }
            Some(rpc::LicenseReportScope::Installation) if namespace.is_empty() => {
                validate_identity(
                    &self.system_namespace,
                    report::LICENSE_INSTALLATION_USAGE_CONFIGMAP,
                )?;
                Ok(Target {
                    scope: report::LicenseReportScope::Installation,
                    namespace: self.system_namespace.clone(),
                    name: report::LICENSE_INSTALLATION_USAGE_CONFIGMAP,
                })
            }
            _ => Err(error(
                ErrorCode::InvalidArgument,
                "Choose namespace scope with a namespace, or installation scope without a namespace",
            )),
        }
    }

    async fn read(
        &self,
        client: Client,
        target: &Target,
    ) -> Result<(report::LicenseUsageReport, String), ConnectError> {
        // Exact named GET only. No privileged fallback, discovery, list, Secret,
        // activation or private ledger reads; Kubernetes enforces the caller's RBAC.
        let cm = tokio::time::timeout(
            Duration::from_secs(15),
            Api::<ConfigMap>::namespaced(client, &target.namespace).get(target.name),
        )
        .await
        .map_err(|_| error(ErrorCode::Unavailable, "License report read timed out"))?
        .map_err(report_read_error)?;
        if cm.metadata.name.as_deref() != Some(target.name)
            || cm.metadata.namespace.as_deref() != Some(&target.namespace)
        {
            return Err(error(
                ErrorCode::DataLoss,
                "License report identity is invalid",
            ));
        }
        let resource_version = cm
            .metadata
            .resource_version
            .filter(|v| !v.is_empty() && v.len() <= 128)
            .ok_or_else(|| error(ErrorCode::DataLoss, "License report version is missing"))?;
        let json = cm
            .data
            .as_ref()
            .and_then(|data| data.get(report::LICENSE_USAGE_REPORT_KEY))
            .ok_or_else(|| {
                error(
                    ErrorCode::Unavailable,
                    "License report is not available yet",
                )
            })?;
        let projection = report::decode_license_usage_report(json).map_err(|_| {
            error(
                ErrorCode::DataLoss,
                "License report is invalid; contact the installation administrator",
            )
        })?;
        if projection.scope != target.scope
            || match target.scope {
                report::LicenseReportScope::Namespace => {
                    projection.namespace.as_deref() != Some(&target.namespace)
                }
                report::LicenseReportScope::Installation => projection.namespace.is_some(),
            }
        {
            return Err(error(
                ErrorCode::DataLoss,
                "License report scope is invalid",
            ));
        }
        Ok((projection, resource_version))
    }
}

#[allow(refining_impl_trait)]
impl LicensingService for Licensing {
    async fn get_license_activation(
        &self,
        ctx: RequestContext,
        _req: ServiceRequest<'_, rpc::GetLicenseActivationRequest>,
    ) -> ServiceResult<rpc::GetLicenseActivationResponse> {
        let client = self.state.client(&ctx)?;
        // Use the caller identity. Report access does not grant this separate
        // installation administrator resource permission.
        let resource = crate::kubernetes::core_resource("LicenseActivation", "licenseactivations");
        let activation = tokio::time::timeout(
            Duration::from_secs(15),
            Api::<DynamicObject>::namespaced_with(client, &self.system_namespace, &resource).get("default"),
        ).await
            .map_err(|_| error(ErrorCode::Unavailable, "License activation read timed out"))?
            .map_err(|err| match err {
                kube::Error::Api(status) if status.code == 401 =>
                    error(ErrorCode::Unauthenticated, "Kubernetes bearer token is invalid or expired"),
                kube::Error::Api(status) if status.code == 403 =>
                    error(ErrorCode::PermissionDenied, "Installation administrator read permission for LicenseActivation/default is required"),
                kube::Error::Api(status) if status.code == 404 =>
                    error(ErrorCode::NotFound, "Installation license activation is not configured"),
                kube::Error::Api(status) if status.code == 429 =>
                    error(ErrorCode::ResourceExhausted, "Kubernetes request limit reached"),
                _ => error(ErrorCode::Unavailable, "License activation read failed"),
            })?;
        Response::ok(activation_status(&activation, &self.system_namespace)?)
    }

    async fn get_license_status(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, rpc::GetLicenseStatusRequest>,
    ) -> ServiceResult<rpc::GetLicenseStatusResponse> {
        let client = self.state.client(&ctx)?;
        let req = req.to_owned_message();
        let target = self.target(&ctx, req.scope, &req.namespace)?;
        let (projection, _) = self.read(client, &target).await?;
        Response::ok(rpc::GetLicenseStatusResponse {
            status: status(&projection, now()).into(),
            ..Default::default()
        })
    }

    async fn list_license_workloads(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, rpc::ListLicenseWorkloadsRequest>,
    ) -> ServiceResult<rpc::ListLicenseWorkloadsResponse> {
        let client = self.state.client(&ctx)?;
        let req = req.to_owned_message();
        let target = self.target(&ctx, req.scope, &req.namespace)?;
        if req.page_size > MAX_PAGE_SIZE || req.expected_snapshot_id.len() > 128 {
            return Err(error(
                ErrorCode::InvalidArgument,
                "License workload page size must be 0..500 and snapshot ID must be valid",
            ));
        }
        let (projection, resource_version) = self.read(client, &target).await?;
        let (start, end, next_page_token) = page(
            &projection,
            &resource_version,
            &target,
            req.page_size,
            &req.page_token,
            &req.expected_snapshot_id,
        )?;
        Response::ok(rpc::ListLicenseWorkloadsResponse {
            workloads: projection.workloads[start..end]
                .iter()
                .map(workload)
                .collect(),
            next_page_token,
            snapshot_id: projection.snapshot_id.clone(),
            generated_at_unix_seconds: projection.generated_at_unix_seconds,
            collection_success: projection.collection_success,
            stale: stale(&projection, now()),
            scope: scope(projection.scope).into(),
            namespace: projection.namespace.clone().unwrap_or_default(),
            ..Default::default()
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    snapshot_id: String,
    resource_version: String,
    scope: String,
    namespace: String,
    offset: usize,
}

fn page(
    projection: &report::LicenseUsageReport,
    resource_version: &str,
    target: &Target,
    size: u32,
    token: &str,
    expected: &str,
) -> Result<(usize, usize, String), ConnectError> {
    if !expected.is_empty() && expected != projection.snapshot_id {
        return Err(error(
            ErrorCode::Aborted,
            "License report changed; refresh status and restart workload pagination",
        ));
    }
    let scope = match target.scope {
        report::LicenseReportScope::Namespace => "namespace",
        report::LicenseReportScope::Installation => "installation",
    };
    let start = if token.is_empty() {
        0
    } else {
        let cursor: Cursor = decode_cursor(token)?;
        if cursor.scope != scope || cursor.namespace != target.namespace {
            return Err(error(
                ErrorCode::InvalidArgument,
                "License page token belongs to another scope",
            ));
        }
        if cursor.snapshot_id != projection.snapshot_id
            || cursor.resource_version != resource_version
        {
            return Err(error(
                ErrorCode::Aborted,
                "License report changed; restart workload pagination",
            ));
        }
        if cursor.offset == 0 || cursor.offset >= projection.workloads.len() {
            return Err(error(
                ErrorCode::InvalidArgument,
                "License page token offset is invalid",
            ));
        }
        cursor.offset
    };
    let end = start
        .saturating_add(if size == 0 { 100 } else { size as usize })
        .min(projection.workloads.len());
    let next = if end < projection.workloads.len() {
        encode_cursor(&Cursor {
            snapshot_id: projection.snapshot_id.clone(),
            resource_version: resource_version.to_owned(),
            scope: scope.to_owned(),
            namespace: target.namespace.clone(),
            offset: end,
        })?
    } else {
        String::new()
    };
    Ok((start, end, next))
}

fn encode_cursor(cursor: &Cursor) -> Result<String, ConnectError> {
    let bytes = serde_json::to_vec(cursor)
        .map_err(|_| error(ErrorCode::Internal, "License page token encoding failed"))?;
    let mut token = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        write!(&mut token, "{byte:02x}")
            .map_err(|_| error(ErrorCode::Internal, "License page token encoding failed"))?;
    }
    Ok(token)
}

fn decode_cursor(token: &str) -> Result<Cursor, ConnectError> {
    let invalid = || error(ErrorCode::InvalidArgument, "License page token is invalid");
    if token.len() > MAX_PAGE_TOKEN_BYTES
        || !token.len().is_multiple_of(2)
        || !token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid());
    }
    let bytes = token
        .as_bytes()
        .chunks_exact(2)
        .map(|chunk| {
            let digit = |b: u8| if b <= b'9' { b - b'0' } else { b - b'a' + 10 };
            digit(chunk[0]) * 16 + digit(chunk[1])
        })
        .collect::<Vec<_>>();
    serde_json::from_slice(&bytes).map_err(|_| invalid())
}

fn now() -> u64 {
    chrono::Utc::now().timestamp().max(0) as u64
}
fn stale(r: &report::LicenseUsageReport, now: u64) -> bool {
    r.is_stale(now)
}

fn capacity(c: &report::LicenseCapacity) -> rpc::LicenseCapacity {
    rpc::LicenseCapacity {
        cpu_millis: c.cpu_millis,
        gpus: c.gpus,
        ..Default::default()
    }
}
fn scope(s: report::LicenseReportScope) -> rpc::LicenseReportScope {
    match s {
        report::LicenseReportScope::Namespace => rpc::LicenseReportScope::Namespace,
        report::LicenseReportScope::Installation => rpc::LicenseReportScope::Installation,
    }
}
fn effective_state(r: &report::LicenseUsageReport, now: u64) -> report::LicenseReportState {
    if r.state == report::LicenseReportState::Active
        && r.allowance
            .is_some_and(|a| now >= a.expires_at_unix_seconds)
    {
        report::LicenseReportState::Expired
    } else {
        r.state
    }
}
fn status(r: &report::LicenseUsageReport, now: u64) -> rpc::LicenseStatus {
    rpc::LicenseStatus {
        schema_version: r.schema_version,
        scope: scope(r.scope).into(),
        namespace: r.namespace.clone().unwrap_or_default(),
        snapshot_id: r.snapshot_id.clone(),
        generated_at_unix_seconds: r.generated_at_unix_seconds,
        state: match effective_state(r, now) {
            report::LicenseReportState::Pending => rpc::LicenseReportState::Pending,
            report::LicenseReportState::Active => rpc::LicenseReportState::Active,
            report::LicenseReportState::Expired => rpc::LicenseReportState::Expired,
            report::LicenseReportState::Unavailable => rpc::LicenseReportState::Unavailable,
        }
        .into(),
        collection_success: r.collection_success,
        stale: stale(r, now),
        allowance: r
            .allowance
            .as_ref()
            .map(|a| rpc::LicenseAllowance {
                capacity: capacity(&a.capacity).into(),
                expires_at_unix_seconds: a.expires_at_unix_seconds,
                installation_shared: a.installation_shared,
                ..Default::default()
            })
            .into(),
        usage: rpc::LicenseUsageTotals {
            reserved: capacity(&r.usage.reserved).into(),
            allocated: capacity(&r.usage.allocated).into(),
            ..Default::default()
        }
        .into(),
        renewal_failed: r.renewal_failed,
        admission_allowed: r.admission_allowed
            && effective_state(r, now) == report::LicenseReportState::Active,
        conditions: r
            .conditions
            .iter()
            .map(|c| rpc::LicenseReportCondition {
                kind: match c.kind {
                    report::LicenseReportConditionKind::Activation => {
                        rpc::LicenseReportConditionKind::Activation
                    }
                    report::LicenseReportConditionKind::Renewal => {
                        rpc::LicenseReportConditionKind::Renewal
                    }
                    report::LicenseReportConditionKind::Collection => {
                        rpc::LicenseReportConditionKind::Collection
                    }
                }
                .into(),
                status: c.status,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}
fn workload(w: &report::LicenseWorkloadUsage) -> rpc::LicenseWorkloadUsage {
    rpc::LicenseWorkloadUsage {
        namespace: w.namespace.clone(),
        kind: w.kind.clone(),
        name: w.name.clone(),
        uid: w.uid.clone(),
        class: match w.class {
            report::LicenseWorkloadClass::Training => rpc::LicenseWorkloadClass::Training,
            report::LicenseWorkloadClass::Prediction => rpc::LicenseWorkloadClass::Prediction,
            report::LicenseWorkloadClass::Serving => rpc::LicenseWorkloadClass::Serving,
        }
        .into(),
        reserved: capacity(&w.reserved).into(),
        allocated: capacity(&w.allocated).into(),
        admitted_workers: w.admitted_workers,
        allocated_workers: w.allocated_workers,
        running_workers: w.running_workers,
        gated_workers: w.gated_workers,
        unresolved_workers: w.unresolved_workers,
        closing: w.closing,
        ..Default::default()
    }
}
fn activation_status(
    activation: &DynamicObject,
    system_namespace: &str,
) -> Result<rpc::GetLicenseActivationResponse, ConnectError> {
    if activation.metadata.name.as_deref() != Some("default")
        || activation.metadata.namespace.as_deref() != Some(system_namespace)
    {
        return Err(error(
            ErrorCode::DataLoss,
            "License activation identity is invalid",
        ));
    }
    let uid = activation
        .metadata
        .uid
        .clone()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| error(ErrorCode::DataLoss, "License activation UID is missing"))?;
    let resource_version = activation
        .metadata
        .resource_version
        .clone()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| error(ErrorCode::DataLoss, "License activation version is missing"))?;
    let status: prokrust_api::LicenseActivationStatus = serde_json::from_value(
        activation
            .data
            .get("status")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({})),
    )
    .map_err(|_| error(ErrorCode::DataLoss, "License activation status is invalid"))?;
    let ready_condition = status.conditions.iter().find(|c| {
        c.type_ == "Ready" && Some(c.observed_generation) == activation.metadata.generation
    });
    let ready = ready_condition.is_some_and(|c| c.status == prokrust_api::ConditionState::True);
    let message = ready_condition
        .map(|c| c.message.clone())
        .unwrap_or_else(|| "Waiting for the installation controller".into());
    let (dns_name, dns_value) = if ready || ready_condition.is_none() {
        (String::new(), String::new())
    } else {
        (
            status.dns_name.unwrap_or_default(),
            status.dns_value.unwrap_or_default(),
        )
    };
    if uid.len() > 256
        || resource_version.len() > 256
        || dns_name.len() > 512
        || dns_value.len() > 4096
        || message.len() > 4096
        || dns_name.chars().any(char::is_control)
        || dns_value.chars().any(char::is_control)
    {
        return Err(error(
            ErrorCode::DataLoss,
            "License activation status exceeds public response limits",
        ));
    }
    // Only explicitly public challenge/status fields leave this method. Never
    // serialize the CRD spec or private identity/credential Secret references.
    Ok(rpc::GetLicenseActivationResponse {
        uid,
        resource_version,
        ready,
        dns_name,
        dns_value,
        message,
        retry_interval_seconds: 15,
        ..Default::default()
    })
}

fn report_read_error(err: kube::Error) -> ConnectError {
    let (code, message) = match err {
        kube::Error::Api(status) => match status.code {
            401 => (
                ErrorCode::Unauthenticated,
                "Kubernetes bearer token is invalid or expired",
            ),
            403 => (
                ErrorCode::PermissionDenied,
                "Read permission for this license report is required",
            ),
            404 => (ErrorCode::NotFound, "License report is not available yet"),
            429 => (
                ErrorCode::ResourceExhausted,
                "Kubernetes request limit reached",
            ),
            _ => (ErrorCode::Unavailable, "License report read failed"),
        },
        _ => (ErrorCode::Unavailable, "License report read failed"),
    };
    error(code, message)
}
fn error(code: ErrorCode, message: &str) -> ConnectError {
    ConnectError::new(code, message)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::{Path, State},
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::get,
    };
    use serde_json::{Value, json};
    use std::{
        io::{Read, Write},
        net::{SocketAddr, TcpStream},
        sync::Mutex,
    };

    #[test]
    fn activation_projection_keeps_public_dns_and_rejects_wrong_identity() {
        let wire = json!({"apiVersion":"platform.prokrust.ai/v1beta1","kind":"LicenseActivation",
            "metadata":{"name":"default","namespace":"system","uid":"activation-uid","resourceVersion":"42","generation":2},
            "spec":{"serverUrl":"https://license.prokrust.ai", "credentialSecretRef":{"name":"credential"},
                "identitySecretRef":{"name":"identity"},"entitlementSecretRef":{"name":"entitlement"}},
            "status":{"dnsName":"_prokrust-license-550e8400-e29b-41d4-a716-446655440000.example.com","dnsValue":"public-challenge","conditions":[{"type":"Ready","status":"False","reason":"ActivationPending","observedGeneration":2,"lastTransitionTime":"2026-10-19T00:00:00Z","message":"DNS verification pending"}]}});
        let mut activation: DynamicObject = serde_json::from_value(wire).unwrap();
        let projected = activation_status(&activation, "system").unwrap();
        assert_eq!(
            projected.dns_name,
            "_prokrust-license-550e8400-e29b-41d4-a716-446655440000.example.com"
        );
        assert_eq!(projected.dns_value, "public-challenge");
        assert_eq!(projected.retry_interval_seconds, 15);
        assert!(!projected.ready);
        activation.metadata.generation = Some(3);
        let stale = activation_status(&activation, "system").unwrap();
        assert!(stale.dns_name.is_empty());
        assert!(stale.dns_value.is_empty());
        assert!(!stale.ready);
        activation.metadata.generation = Some(2);
        let json = serde_json::to_string(&projected).unwrap();
        assert!(!json.contains("SecretRef"));
        assert!(!json.contains("serverUrl"));
        activation.metadata.name = Some("other".into());
        assert!(activation_status(&activation, "system").is_err());
        activation.metadata.name = Some("default".into());
        activation.metadata.namespace = Some("tenant".into());
        assert!(activation_status(&activation, "system").is_err());
    }

    #[tokio::test]
    async fn activation_read_uses_caller_fixed_resource_and_never_fallback_or_secrets() {
        let reads = Arc::new(Mutex::new(Vec::<String>::new()));
        let observed = reads.clone();
        let mock=Router::new().route("/apis/platform.prokrust.ai/v1beta1/namespaces/system/licenseactivations/default",get(move |headers:HeaderMap| {
            let observed=observed.clone();
            async move {
                let bearer=headers.get("authorization").and_then(|v|v.to_str().ok()).unwrap_or("").to_owned();
                observed.lock().unwrap().push(bearer.clone());
                if bearer!="Bearer admin" {
                    return (StatusCode::FORBIDDEN,Json(json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","message":"private-canary","code":403}))).into_response();
                }
                Json(json!({"apiVersion":"platform.prokrust.ai/v1beta1","kind":"LicenseActivation",
                    "metadata":{"name":"default","namespace":"system","uid":"uid","resourceVersion":"1","generation":1},
                    "spec":{"serverUrl":"https://license.prokrust.ai", "credentialSecretRef":{"name":"credential-canary"},
                        "identitySecretRef":{"name":"identity"},"entitlementSecretRef":{"name":"entitlement"}},
                    "status":{"dnsName":"_prokrust-license-550e8400-e29b-41d4-a716-446655440000.example.com","dnsValue":"public-challenge","conditions":[{"type":"Ready","status":"False","reason":"ActivationPending","observedGeneration":1,"lastTransitionTime":"2026-10-19T00:00:00Z","message":"DNS verification pending"}]}})).into_response()
            }
        }));
        let kube_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = kube::Config::new(
            format!("http://{}", kube_listener.local_addr().unwrap())
                .parse()
                .unwrap(),
        );
        config.auth_info.token = Some("privileged-fallback-canary".into());
        config.default_namespace = "system".into();
        let kube_server =
            tokio::spawn(async move { axum::serve(kube_listener, mock).await.unwrap() });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, crate::router(Arc::new(config)))
                .await
                .unwrap()
        });
        for (bearer, code) in [(None, 401), (Some("reader"), 403), (Some("admin"), 200)] {
            let response = tokio::task::spawn_blocking(move || {
                request(addr, "GetLicenseActivation", json!({}), bearer)
            })
            .await
            .unwrap();
            assert!(
                response.starts_with(&format!("HTTP/1.1 {code}")),
                "{response}"
            );
            for private in [
                "private-canary",
                "privileged-fallback-canary",
                "credential-canary",
                "SecretRef",
                "serverUrl",
            ] {
                assert!(!response.contains(private), "{response}");
            }
            if code == 200 {
                assert!(response.contains("public-challenge"));
            }
        }
        assert_eq!(*reads.lock().unwrap(), ["Bearer reader", "Bearer admin"]);
        server.abort();
        kube_server.abort();
    }

    pub(crate) fn fixture(namespace: Option<&str>) -> report::LicenseUsageReport {
        let rows = vec![
            report::LicenseWorkloadUsage {
                namespace: namespace.unwrap_or("team-a").to_owned(),
                kind: "TrainingRun".into(),
                name: "same-name".into(),
                uid: "old-uid".into(),
                class: report::LicenseWorkloadClass::Training,
                reserved: report::LicenseCapacity {
                    cpu_millis: 9_007_199_254_740_991,
                    gpus: 0,
                },
                allocated: report::LicenseCapacity {
                    cpu_millis: 250,
                    gpus: 0,
                },
                admitted_workers: 1,
                allocated_workers: 1,
                running_workers: 0,
                gated_workers: 0,
                unresolved_workers: 0,
                closing: true,
            },
            report::LicenseWorkloadUsage {
                namespace: namespace.unwrap_or("team-a").to_owned(),
                kind: "TrainingRun".into(),
                name: "same-name".into(),
                uid: "new-uid".into(),
                class: report::LicenseWorkloadClass::Training,
                reserved: report::LicenseCapacity {
                    cpu_millis: 1000,
                    gpus: 0,
                },
                allocated: report::LicenseCapacity::default(),
                admitted_workers: 1,
                allocated_workers: 0,
                running_workers: 0,
                gated_workers: 1,
                unresolved_workers: 0,
                closing: false,
            },
        ];
        report::LicenseUsageReport {
            schema_version: 1,
            scope: if namespace.is_some() {
                report::LicenseReportScope::Namespace
            } else {
                report::LicenseReportScope::Installation
            },
            namespace: namespace.map(str::to_owned),
            snapshot_id: "12345678-1234-1234-1234-123456789012".into(),
            generated_at_unix_seconds: now(),
            state: report::LicenseReportState::Active,
            collection_success: true,
            allowance: Some(report::LicenseAllowance {
                capacity: report::LicenseCapacity {
                    cpu_millis: 9_007_199_254_740_991,
                    gpus: 0,
                },
                expires_at_unix_seconds: now() + 3600,
                installation_shared: true,
            }),
            renewal_failed: false,
            admission_allowed: true,
            conditions: vec![],
            usage: report::LicenseUsageTotals {
                reserved: report::LicenseCapacity {
                    cpu_millis: 9_007_199_254_741_991,
                    gpus: 0,
                },
                allocated: report::LicenseCapacity {
                    cpu_millis: 250,
                    gpus: 0,
                },
            },
            workloads: rows,
        }
    }
    fn target(ns: &str) -> Target {
        Target {
            scope: report::LicenseReportScope::Namespace,
            namespace: ns.into(),
            name: report::LICENSE_NAMESPACE_USAGE_CONFIGMAP,
        }
    }

    #[test]
    fn pagination_binds_frame_version_scope_and_offset() {
        let r = fixture(Some("team-a"));
        let (_, end, token) = page(&r, "2", &target("team-a"), 1, "", &r.snapshot_id).unwrap();
        assert_eq!(end, 1);
        let (start, end, next) =
            page(&r, "2", &target("team-a"), 1, &token, &r.snapshot_id).unwrap();
        assert_eq!((start, end, next.as_str()), (1, 2, ""));
        assert_eq!(
            page(&r, "3", &target("team-a"), 1, &token, "")
                .unwrap_err()
                .code,
            ErrorCode::Aborted
        );
        assert_eq!(
            page(&r, "2", &target("team-b"), 1, &token, "")
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            page(&r, "2", &target("team-a"), 1, "", "another-frame")
                .unwrap_err()
                .code,
            ErrorCode::Aborted
        );
        for invalid in ["x", "abc", "00", "7b7d"] {
            assert!(decode_cursor(invalid).is_err());
        }
    }

    #[test]
    fn stale_and_failed_frames_keep_exact_last_known_values() {
        let mut r = fixture(Some("team-a"));
        r.generated_at_unix_seconds = 1000;
        assert!(!stale(&r, 1090));
        assert!(stale(&r, 1091));
        assert!(stale(&r, 969));
        r.collection_success = false;
        let mapped = status(&r, 1001);
        assert!(mapped.stale);
        assert!(!mapped.collection_success);
        assert_eq!(mapped.usage.reserved.cpu_millis, 9_007_199_254_741_991);
        assert_eq!(mapped.allowance.capacity.cpu_millis, 9_007_199_254_740_991);
        assert_eq!(mapped.usage.allocated.cpu_millis, 250);
        let encoded = serde_json::to_value(mapped).unwrap();
        assert_eq!(
            encoded["usage"]["reserved"]["cpuMillis"],
            "9007199254741991"
        );
        r.collection_success = true;
        r.allowance.as_mut().unwrap().expires_at_unix_seconds = 1001;
        let expired = status(&r, 1001);
        assert_eq!(
            expired.state.as_known(),
            Some(rpc::LicenseReportState::Expired)
        );
        assert!(!expired.admission_allowed);
        assert_eq!(expired.usage.reserved.cpu_millis, 9_007_199_254_741_991);
        r.allowance = None;
        r.state = report::LicenseReportState::Unavailable;
        r.admission_allowed = false;
        assert!(!status(&r, 1001).allowance.is_set());
    }

    fn request(addr: SocketAddr, method: &str, body: Value, bearer: Option<&str>) -> String {
        let body = serde_json::to_string(&body).unwrap();
        let auth = bearer
            .map(|token| format!("Authorization: Bearer {token}\r\n"))
            .unwrap_or_default();
        let wire = format!(
            "POST /prokrust.api.v1alpha1.LicensingService/{method} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nConnection: close\r\n{auth}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut socket = TcpStream::connect(addr).unwrap();
        socket.write_all(wire.as_bytes()).unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        response
    }
    #[derive(Clone)]
    struct KubeMock {
        reads: Arc<Mutex<Vec<(String, String, String)>>>,
        mode: Arc<Mutex<&'static str>>,
    }
    async fn report_get(
        State(state): State<KubeMock>,
        Path((namespace, name)): Path<(String, String)>,
        headers: HeaderMap,
    ) -> axum::response::Response {
        let bearer = headers
            .get("authorization")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("")
            .to_owned();
        state
            .reads
            .lock()
            .unwrap()
            .push((namespace.clone(), name.clone(), bearer.clone()));
        let permitted = (bearer == "Bearer reader"
            && namespace == "team-a"
            && name == report::LICENSE_NAMESPACE_USAGE_CONFIGMAP)
            || (bearer == "Bearer admin"
                && namespace == "system"
                && name == report::LICENSE_INSTALLATION_USAGE_CONFIGMAP);
        if !permitted {
            return (StatusCode::FORBIDDEN,Json(json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","message":"sensitive-canary","code":403}))).into_response();
        }
        let mut r = fixture(if name == report::LICENSE_NAMESPACE_USAGE_CONFIGMAP {
            Some(&namespace)
        } else {
            None
        });
        let mode = *state.mode.lock().unwrap();
        if mode == "cross-tenant" {
            r.workloads[0].namespace = "team-b".into();
        }
        if mode == "failed" {
            r.collection_success = false;
            r.generated_at_unix_seconds = now() - 200;
        }
        let mut payload = serde_json::to_value(r).unwrap();
        if mode == "malformed" {
            payload["privateJwt"] = json!("sensitive-canary");
        }
        Json(json!({"kind":"ConfigMap","apiVersion":"v1","metadata":{"namespace":namespace,"name":name,"resourceVersion":"2"},"data":{(report::LICENSE_USAGE_REPORT_KEY):payload.to_string()}})).into_response()
    }
    #[tokio::test]
    async fn caller_rbac_exact_reads_scope_validation_and_redaction() {
        let state = KubeMock {
            reads: Arc::new(Mutex::new(vec![])),
            mode: Arc::new(Mutex::new("good")),
        };
        let kube_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = kube::Config::new(
            format!("http://{}", kube_listener.local_addr().unwrap())
                .parse()
                .unwrap(),
        );
        config.default_namespace = "system".into();
        config.auth_info.token = Some("privileged-fallback-canary".into());
        config.default_namespace = "system".into();
        let kube = Router::new()
            .route(
                "/api/v1/namespaces/{namespace}/configmaps/{name}",
                get(report_get),
            )
            .with_state(state.clone());
        let kube_server =
            tokio::spawn(async move { axum::serve(kube_listener, kube).await.unwrap() });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let api_server = tokio::spawn(async move {
            axum::serve(listener, crate::router(Arc::new(config)))
                .await
                .unwrap()
        });
        let own = json!({"scope":"LICENSE_REPORT_SCOPE_NAMESPACE","namespace":"team-a"});
        let response = tokio::task::spawn_blocking({
            let own = own.clone();
            move || request(addr, "GetLicenseStatus", own, None)
        })
        .await
        .unwrap();
        assert!(response.starts_with("HTTP/1.1 401"), "{response}");
        assert!(state.reads.lock().unwrap().is_empty());
        for (body, bearer, code) in [
            (own.clone(), "reader", 200),
            (
                json!({"scope":"LICENSE_REPORT_SCOPE_NAMESPACE","namespace":"team-b"}),
                "reader",
                403,
            ),
            (
                json!({"scope":"LICENSE_REPORT_SCOPE_INSTALLATION"}),
                "reader",
                403,
            ),
            (
                json!({"scope":"LICENSE_REPORT_SCOPE_INSTALLATION"}),
                "admin",
                200,
            ),
            (
                json!({"scope":"LICENSE_REPORT_SCOPE_INSTALLATION","namespace":"team-a"}),
                "admin",
                400,
            ),
            (json!({"scope":99,"namespace":"team-a"}), "reader", 400),
        ] {
            let response = tokio::task::spawn_blocking(move || {
                request(addr, "GetLicenseStatus", body, Some(bearer))
            })
            .await
            .unwrap();
            assert!(
                response.starts_with(&format!("HTTP/1.1 {code}")),
                "{response}"
            );
            assert!(
                !response.contains("sensitive-canary")
                    && !response.contains("privileged-fallback-canary"),
                "{response}"
            );
        }
        let response = tokio::task::spawn_blocking(move || {
            request(
                addr,
                "ListLicenseWorkloads",
                json!({"scope":"LICENSE_REPORT_SCOPE_NAMESPACE","namespace":"team-a","pageSize":1}),
                Some("reader"),
            )
        })
        .await
        .unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(
            response.contains("old-uid") && !response.contains("new-uid"),
            "{response}"
        );
        assert!(response.contains("nextPageToken"), "{response}");
        for (body, bearer, code) in [
            (
                json!({"scope":"LICENSE_REPORT_SCOPE_NAMESPACE","namespace":"team-b"}),
                "reader",
                403,
            ),
            (
                json!({"scope":"LICENSE_REPORT_SCOPE_NAMESPACE","namespace":"team-a","pageSize":501}),
                "reader",
                400,
            ),
            (
                json!({"scope":"LICENSE_REPORT_SCOPE_NAMESPACE","namespace":"team-a","expectedSnapshotId":"changed-frame"}),
                "reader",
                409,
            ),
        ] {
            let response = tokio::task::spawn_blocking(move || {
                request(addr, "ListLicenseWorkloads", body, Some(bearer))
            })
            .await
            .unwrap();
            assert!(
                response.starts_with(&format!("HTTP/1.1 {code}")),
                "{response}"
            );
        }
        for mode in ["malformed", "cross-tenant"] {
            *state.mode.lock().unwrap() = mode;
            let response = tokio::task::spawn_blocking({
                let own = own.clone();
                move || request(addr, "GetLicenseStatus", own, Some("reader"))
            })
            .await
            .unwrap();
            assert!(response.starts_with("HTTP/1.1 500"), "{response}");
            assert!(!response.contains("sensitive-canary"));
        }
        *state.mode.lock().unwrap() = "failed";
        let response = tokio::task::spawn_blocking(move || {
            request(addr, "GetLicenseStatus", own, Some("reader"))
        })
        .await
        .unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.contains("\"stale\":true") && response.contains("9007199254741991"));
        for (_, name, bearer) in state.reads.lock().unwrap().iter() {
            assert!(
                name == report::LICENSE_NAMESPACE_USAGE_CONFIGMAP
                    || name == report::LICENSE_INSTALLATION_USAGE_CONFIGMAP
            );
            assert!(bearer == "Bearer reader" || bearer == "Bearer admin");
        }
        api_server.abort();
        kube_server.abort();
    }
}
