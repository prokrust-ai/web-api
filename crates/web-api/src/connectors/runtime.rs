//! Bounded discovery through the shared attested runtime transport.
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use connectrpc::{ConnectError, ErrorCode};
use k8s_openapi::api::core::v1::Secret;
use kube::{Api, core::DynamicObject};
use prokrust_connector_control::runtime::{PinnedRuntime, Rpc, RuntimePurpose, resolve_endpoint};
use prokrust_connector_proto::prokrust::connector::v1::{
    BrowseSourcesRequest, BrowseSourcesResponse, Budget, InspectSourceRequest,
    InspectSourceResponse, ProbeConnectionRequest, ProbeConnectionResponse, Selector, SourceEntry,
    Usage, UsageCertainty,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;

use super::{
    Kubernetes, READ_DEADLINE, Workspace, broker, invalid,
    registry::{Provider, canonical},
    unavailable,
};

const DISCOVERY_BYTES: u64 = 4 * 1024 * 1024;
const DISCOVERY_REQUESTS: u64 = 32;
const DISCOVERY_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

// The published protocol crate predates SourceEntry.can_browse_children. Keep the
// optional ProtoJSON field when decoding replies alongside the pinned message types.
#[derive(Deserialize, Serialize)]
struct BrowsePage {
    #[serde(
        default,
        deserialize_with = "buffa::json_helpers::null_as_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    entries: Vec<BrowseEntry>,
    #[serde(flatten)]
    page: BrowseSourcesResponse,
}

#[derive(Deserialize, Serialize)]
struct BrowseEntry {
    #[serde(
        default,
        rename = "canBrowseChildren",
        alias = "can_browse_children",
        skip_serializing_if = "Option::is_none"
    )]
    can_browse_children: Option<bool>,
    #[serde(flatten)]
    source: SourceEntry,
}

impl BrowseEntry {
    fn resolve_navigation(&mut self, provider: &str) {
        if self.can_browse_children.is_some() {
            return;
        }
        let category = self.source.category.as_str();
        self.can_browse_children = match provider {
            // BigQuery returns "dataset" at the root and the upstream table type
            // (including nonselectable views) for every child.
            "prokrust.ai/bigquery" => Some(category == "dataset"),
            "prokrust.ai/s3" | "prokrust.ai/gcs" => match category {
                "prefix" => Some(true),
                "object" => Some(false),
                _ => None,
            },
            "prokrust.ai/iceberg" if category == "namespace" => Some(true),
            "prokrust.ai/paimon" if category == "database" => Some(true),
            "prokrust.ai/iceberg" | "prokrust.ai/paimon" if category == "table" => Some(false),
            "prokrust.ai/synthetic" if category == "fixture" => Some(false),
            _ => None,
        };
    }
}

pub(super) enum Discovery {
    Probe,
    Browse {
        parent: Option<Value>,
        page_size: u32,
        token: Vec<u8>,
    },
    Inspect {
        selector: Value,
    },
}

impl Discovery {
    fn action(&self) -> &'static str {
        match self {
            Self::Probe => "probe",
            Self::Browse { .. } => "browse",
            Self::Inspect { .. } => "inspect",
        }
    }

    fn schema_version(&self) -> Option<&str> {
        match self {
            Self::Browse {
                parent: Some(value),
                ..
            }
            | Self::Inspect { selector: value } => value["schemaVersion"].as_str(),
            _ => None,
        }
    }

    fn timeout(&self) -> Duration {
        match self {
            Self::Browse { .. } => Duration::from_secs(15),
            _ => READ_DEADLINE,
        }
    }
}

fn verified_usage(usage: Option<&Usage>) -> Result<(), ConnectError> {
    let usage = usage.ok_or_else(|| unavailable("Connector omitted final discovery usage"))?;
    let exact_within = |counter: Option<
        &prokrust_connector_proto::prokrust::connector::v1::UsageCounter,
    >,
                        limit| {
        counter.is_some_and(|counter| {
            counter.certainty.as_known() == Some(UsageCertainty::Exact) && counter.value <= limit
        })
    };
    if !usage.r#final
        || !exact_within(usage.source_bytes.as_option(), DISCOVERY_BYTES)
        || !exact_within(usage.staged_bytes.as_option(), 0)
        || !exact_within(usage.source_requests.as_option(), DISCOVERY_REQUESTS)
    {
        return Err(unavailable(
            "Connector returned invalid discovery accounting",
        ));
    }
    Ok(())
}

fn serialize(value: impl Serialize) -> Result<Vec<u8>, ConnectError> {
    let value = serde_json::to_value(value)
        .map_err(|_| unavailable("Connector response cannot be encoded"))?;
    let bytes = canonical(&value)?;
    if bytes.len() > DISCOVERY_OUTPUT_BYTES {
        return Err(ConnectError::new(
            ErrorCode::ResourceExhausted,
            "Connector discovery response exceeds 2 MiB",
        ));
    }
    Ok(bytes)
}

async fn discover(
    state: &Kubernetes,
    provider: &Provider,
    workspace: &Workspace,
    object: &DynamicObject,
    discovery: Discovery,
    deadline: Instant,
    absolute: DateTime<Utc>,
) -> Result<Vec<u8>, ConnectError> {
    let pinned = PinnedRuntime::read(
        provider,
        &workspace.name,
        &workspace.uid,
        &workspace.installation_uid,
        object,
        RuntimePurpose::NewWork,
    )?;
    let releases = pinned
        .releases
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let action = discovery.action();
    let schema = discovery.schema_version();
    if !provider.supports(&releases, action, schema) {
        return Err(ConnectError::new(
            ErrorCode::Unimplemented,
            "Connector pool does not support the requested action and selector",
        ));
    }
    let (endpoint, image) = resolve_endpoint(broker(state)?, &pinned).await?;
    let rpc = if std::env::var_os("PROKRUST_CONNECTOR_TLS_DIR").is_some() {
        Rpc::new(provider, &pinned.identity, endpoint)?
    } else {
        let secret = Api::<Secret>::namespaced(broker(state)?, &workspace.name)
            .get("prokrust-connector-planner-tls")
            .await
            .map_err(|_| unavailable("Workspace connector TLS identity is unavailable"))?;
        let labels = secret.metadata.labels.as_ref();
        if secret.metadata.deletion_timestamp.is_some()
            || labels.and_then(|labels| labels.get("prokrust.ai/connector-workspace-uid"))
                != Some(&workspace.uid)
            || labels.and_then(|labels| labels.get("prokrust.ai/connector-installation-uid"))
                != Some(&workspace.installation_uid)
        {
            return Err(unavailable("Workspace connector TLS identity is stale"));
        }
        let data = secret
            .data
            .as_ref()
            .ok_or_else(|| unavailable("Workspace connector TLS identity is incomplete"))?;
        let bytes = |name| {
            data.get(name)
                .map(|bytes| bytes.0.as_slice())
                .ok_or_else(|| unavailable("Workspace connector TLS identity is incomplete"))
        };
        Rpc::from_pem(
            &pinned.identity,
            endpoint,
            bytes("ca.crt")?,
            bytes("tls.crt")?,
            bytes("tls.key")?,
        )?
    };
    rpc.verify(
        provider,
        &pinned,
        object.metadata.generation,
        &image,
        Some(action),
        schema,
        deadline.saturating_duration_since(Instant::now()),
        RuntimePurpose::NewWork,
    )
    .await?;
    let timeout = deadline.saturating_duration_since(Instant::now());
    let budget: Budget = serde_json::from_value(serde_json::json!({
        "deadline": absolute.to_rfc3339_opts(SecondsFormat::Nanos, true),
        "maxSourceBytes": DISCOVERY_BYTES.to_string(),
        "maxStagedBytes": "0",
        "maxSourceRequests": DISCOVERY_REQUESTS.to_string(),
    }))
    .map_err(|_| invalid("Invalid discovery budget"))?;
    let expected = pinned.identity.into();
    let budget = budget.into();
    match discovery {
        Discovery::Probe => {
            let response: ProbeConnectionResponse = rpc
                .unary(
                    "ProbeConnection",
                    &ProbeConnectionRequest {
                        expected,
                        budget,
                        ..Default::default()
                    },
                    timeout,
                )
                .await?;
            verified_usage(response.usage.as_option())?;
            serialize(response)
        }
        Discovery::Browse {
            parent,
            page_size,
            token,
        } => {
            let parent = parent
                .map(serde_json::from_value::<Selector>)
                .transpose()
                .map_err(|_| invalid("Invalid browse selector"))?
                .into();
            let mut response: BrowsePage = rpc
                .unary(
                    "BrowseSources",
                    &BrowseSourcesRequest {
                        expected,
                        budget,
                        parent,
                        page_size,
                        page_token: token,
                        ..Default::default()
                    },
                    timeout,
                )
                .await?;
            verified_usage(response.page.usage.as_option())?;
            if response.entries.len() > page_size as usize
                || response.page.next_page_token.len() > super::registry::SELECTOR_LIMIT
                || response.entries.iter().any(|entry| {
                    entry.source.selector.as_option().is_some_and(|selector| {
                        provider
                            .selector(&selector.schema_version, &selector.canonical_json)
                            .is_err()
                    })
                })
            {
                return Err(unavailable("Connector returned an invalid source page"));
            }
            for entry in &mut response.entries {
                entry.resolve_navigation(&provider.id);
            }
            serialize(response)
        }
        Discovery::Inspect { selector } => {
            let selector = serde_json::from_value::<Selector>(selector)
                .map_err(|_| invalid("Invalid inspect selector"))?;
            let response: InspectSourceResponse = rpc
                .unary(
                    "InspectSource",
                    &InspectSourceRequest {
                        expected,
                        budget,
                        selector: selector.into(),
                        ..Default::default()
                    },
                    timeout,
                )
                .await?;
            verified_usage(response.usage.as_option())?;
            if !response.collected_at.is_set() {
                return Err(unavailable("Connector omitted metadata collection time"));
            }
            serialize(response)
        }
    }
}

pub(super) async fn call(
    state: &Kubernetes,
    provider: &Provider,
    workspace: &Workspace,
    object: &DynamicObject,
    discovery: Discovery,
) -> Result<Vec<u8>, ConnectError> {
    let _slot = state.artifact_slots.try_acquire().map_err(|_| {
        ConnectError::new(
            ErrorCode::ResourceExhausted,
            "Connector discovery concurrency limit exceeded",
        )
    })?;
    let timeout = discovery.timeout();
    let deadline = Instant::now() + timeout;
    let absolute = Utc::now()
        + chrono::Duration::from_std(timeout).map_err(|_| invalid("Invalid discovery deadline"))?;
    tokio::time::timeout_at(
        deadline,
        discover(
            state, provider, workspace, object, discovery, deadline, absolute,
        ),
    )
    .await
    .map_err(|_| {
        ConnectError::new(
            ErrorCode::DeadlineExceeded,
            "Connector request deadline exceeded",
        )
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn browse_page_preserves_explicit_navigation_and_legacy_action_semantics() {
        for (provider, category, selectable, supplied, expected) in [
            ("prokrust.ai/bigquery", "dataset", false, None, Some(true)),
            ("prokrust.ai/bigquery", "VIEW", false, None, Some(false)),
            ("prokrust.ai/s3", "prefix", true, None, Some(true)),
            ("prokrust.ai/s3", "prefix", true, Some(false), Some(false)),
            ("prokrust.ai/gcs", "object", false, None, Some(false)),
            ("prokrust.ai/iceberg", "namespace", false, None, Some(true)),
            ("prokrust.ai/iceberg", "table", true, None, Some(false)),
            ("prokrust.ai/paimon", "database", false, None, Some(true)),
            ("prokrust.ai/synthetic", "fixture", true, None, Some(false)),
            ("example/custom", "prefix", true, None, None),
            ("example/custom", "anything", true, Some(true), Some(true)),
        ] {
            let mut source =
                json!({"displayName":"entry","category":category,"selectable":selectable});
            if let Some(value) = supplied {
                source["canBrowseChildren"] = json!(value);
            }
            let mut page: BrowsePage = serde_json::from_value(json!({
                "entries":[source], "nextPageToken":"YQ==", "usage":{"final":true}
            }))
            .unwrap();
            page.entries[0].resolve_navigation(provider);
            let parsed: Value = serde_json::from_slice(&serialize(page).unwrap()).unwrap();
            let entry = &parsed["entries"][0];
            assert_eq!(
                entry.get("canBrowseChildren").map(|v| v.as_bool().unwrap()),
                expected
            );
            assert_eq!(entry["selectable"].as_bool().unwrap_or(false), selectable);
            assert_eq!(entry["category"], category);
            assert_eq!(parsed["usage"]["final"], true);
            assert_eq!(parsed["nextPageToken"], "YQ==");
        }
    }
}
