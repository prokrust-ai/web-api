//! Durable, caller-scoped admission into the platform profile reconciler.
use std::{collections::BTreeSet, sync::Arc, time::Duration};

use buffa_types::google::protobuf::Timestamp;
use chrono::{DateTime, SecondsFormat, Utc};
use connectrpc::{
    ConnectError, ErrorCode, ErrorDetail, RequestContext, Response, ServiceRequest, ServiceResult,
};
use k8s_openapi::api::core::v1::ConfigMap;
use kube::{
    Api, Client,
    api::{ListParams, Patch, PatchParams, PostParams},
    core::DynamicObject,
};
use prokrust_connector_control::runtime::{PinnedRuntime, RuntimePurpose};
use prokrust_connector_proto::{
    canonical_payload, decode_artifact,
    prokrust::{
        connector::v1::{ConnectionIdentity, FailureDetail, Selector},
        profile::v1::{
            CancelTableProfileRequest, CancelTableProfileResponse, GetTableProfileRequest,
            GetTableProfileResponse, MetricKind, ProfileDefinition, ProfileMode, ProfileResult,
            ProfileState, SampleSpec, StartTableProfileRequest, StartTableProfileResponse,
            TableProfileService,
        },
    },
};
use serde_json::{Value, json};

use crate::kubernetes::{Kind, api, check_uid, validate_identity};

use super::{
    Kubernetes, Workspace, authorized_connection, broker, disabled, invalid, kube_error, principal,
    registry::{SELECTOR_LIMIT, canonical, digest, object},
    unavailable,
};

const API_VERSION: &str = prokrust_api::DATA_API_VERSION;
const KEY_LIFETIME: i64 = 30 * 24 * 60 * 60;
const CLOCK_GRACE: i64 = 300;
const MAX_DEADLINE_SECONDS: i64 = 600;
const MAX_SAMPLE_ROWS: u64 = 10_000;
const MAX_SAMPLE_PARTITIONS: u32 = 16;
const MAX_PROFILE_BYTES: usize = 1024 * 1024;
const MAX_PROFILE_LIST_PAGES: usize = 128;
const SCOPE_LABEL: &str = "prokrust.ai/profile-scope";
const CANCEL: &str = "ml.prokrust.ai/cancel";

pub(crate) struct Profiles {
    pub(crate) state: Arc<Kubernetes>,
}

#[derive(Debug)]
struct IdempotencyKey {
    issued: i64,
    expires: i64,
}

impl IdempotencyKey {
    fn parse(key: &str) -> Result<Self, ConnectError> {
        let mut parts = key.split(':');
        let invalid_key =
            || invalid("Expected v1:<Unix seconds>:<lowercase UUIDv4> idempotency key");
        if parts.next() != Some("v1") {
            return Err(invalid_key());
        }
        let issued = parts.next().ok_or_else(invalid_key)?;
        let uuid = parts.next().ok_or_else(invalid_key)?;
        if parts.next().is_some()
            || !uuid_form(uuid, true)
            || !issued.bytes().all(|b| b.is_ascii_digit())
            || (issued.starts_with('0') && issued.len() != 1)
        {
            return Err(invalid_key());
        }
        let issued = issued.parse::<i64>().map_err(|_| invalid_key())?;
        let expires = issued
            .checked_add(KEY_LIFETIME)
            .filter(|value| DateTime::from_timestamp(*value, 0).is_some())
            .ok_or_else(invalid_key)?;
        Ok(Self { issued, expires })
    }

    fn validate_new(&self, now: i64) -> Result<(), ConnectError> {
        if self.issued > now.saturating_add(CLOCK_GRACE) {
            return Err(invalid("Idempotency key was issued too far in the future"));
        }
        if self.expires <= now {
            return Err(failure(
                ErrorCode::FailedPrecondition,
                "IDEMPOTENCY_KEY_EXPIRED",
                "Start a new profile with a fresh idempotency key",
            ));
        }
        Ok(())
    }
}

fn uuid_form(uuid: &str, v4: bool) -> bool {
    uuid.len() == 36
        && uuid.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            14 if v4 => byte == b'4',
            19 if v4 => matches!(byte, b'8' | b'9' | b'a' | b'b'),
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte),
        })
}

fn failure(code: ErrorCode, reason: &'static str, message: &'static str) -> ConnectError {
    ConnectError::new(code, message).with_detail(ErrorDetail::from_message(
        "prokrust.connector.v1.FailureDetail",
        &FailureDetail {
            reason: reason.into(),
            ..Default::default()
        },
    ))
}

fn api_for(client: Client, namespace: &str) -> Api<DynamicObject> {
    Api::namespaced_with(
        client,
        namespace,
        &crate::kubernetes::core_resource("TableProfile", "tableprofiles"),
    )
}

struct Scope {
    workspace: Workspace,
    digest: String,
    api: Api<DynamicObject>,
}

impl Scope {
    async fn authorize(
        state: &Kubernetes,
        ctx: &RequestContext,
        caller: Client,
        namespace: &str,
    ) -> Result<Self, ConnectError> {
        // Retried accepted operations and retained profiles remain addressable during drain.
        let workspace = Workspace::get(state, namespace, false).await?;
        let caller = principal(ctx, caller, &workspace).await?;
        let digest = digest(&canonical(&json!([
            "StartTableProfile",
            workspace.uid,
            caller
        ]))?);
        let api = api_for(broker(state)?, namespace);
        Ok(Self {
            workspace,
            digest,
            api,
        })
    }

    fn label(&self) -> &str {
        &self.digest["sha256:".len()..][..52]
    }

    fn contains(&self, object: &DynamicObject) -> bool {
        object.data["spec"]["scopeDigest"] == self.digest
            && object.data["spec"]["workspaceUid"] == self.workspace.uid
            && object.metadata.namespace.as_deref() == Some(self.workspace.name.as_str())
    }

    async fn lookup(&self, uid: &str) -> Result<DynamicObject, ConnectError> {
        if !uuid_form(uid, false) {
            return Err(invalid("Invalid profile UID"));
        }
        let label = format!("{SCOPE_LABEL}={}", self.label());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut params = ListParams::default().labels(&label).limit(100);
        for _ in 0..MAX_PROFILE_LIST_PAGES {
            let page = tokio::time::timeout_at(deadline, self.api.list(&params))
                .await
                .map_err(|_| {
                    ConnectError::new(
                        ErrorCode::DeadlineExceeded,
                        "Profile history lookup timed out",
                    )
                })?
                .map_err(kube_error)?;
            if let Some(object) = page
                .items
                .into_iter()
                .find(|object| object.metadata.uid.as_deref() == Some(uid) && self.contains(object))
            {
                return Ok(object);
            }
            let Some(token) = page.metadata.continue_.filter(|token| !token.is_empty()) else {
                return Err(ConnectError::new(
                    ErrorCode::NotFound,
                    "Profile was not found in the current access scope",
                ));
            };
            params = params.continue_token(&token);
        }
        Err(ConnectError::new(
            ErrorCode::ResourceExhausted,
            "Profile history lookup exceeds its inventory bound",
        ))
    }
}

async fn trusted_now(state: &Kubernetes) -> Result<DateTime<Utc>, ConnectError> {
    let clock =
        Api::<ConfigMap>::namespaced(broker(state)?, &state.broker_config.default_namespace)
            .get_opt("prokrust-profile-clock")
            .await
            .map_err(kube_error)?;
    let now = Utc::now();
    match clock {
        None => Ok(now),
        Some(clock) => clock
            .data
            .and_then(|data| data.get("floor").cloned())
            .and_then(|value| value.parse::<DateTime<Utc>>().ok())
            .map(|floor| floor.max(now))
            .ok_or_else(|| unavailable("Profile clock floor is invalid")),
    }
}

fn expiry(seconds: i64) -> Timestamp {
    Timestamp {
        seconds,
        nanos: 0,
        ..Default::default()
    }
}

fn retained(
    scope: &Scope,
    object: &DynamicObject,
    body_digest: &str,
    key: &IdempotencyKey,
) -> Result<StartTableProfileResponse, ConnectError> {
    if !scope.contains(object) || object.data["spec"]["bodyDigest"] != body_digest {
        return Err(failure(
            ErrorCode::AlreadyExists,
            "PROFILE_IDEMPOTENCY_CONFLICT",
            "Idempotency key was already used for a different profile request",
        ));
    }
    if object.data["status"]["historyExpired"] == true {
        return Err(failure(
            ErrorCode::FailedPrecondition,
            "PROFILE_RESULT_EXPIRED",
            "The retained profile result has expired",
        ));
    }
    let profile_uid = object
        .metadata
        .uid
        .clone()
        .ok_or_else(|| unavailable("Durable profile UID unavailable"))?;
    Ok(StartTableProfileResponse {
        profile_uid,
        idempotency_expires_at: expiry(key.expires).into(),
        ..Default::default()
    })
}

fn recipe_from_table(spec: &Value) -> Result<Value, ConnectError> {
    let table: prokrust_api::TableSpec = serde_json::from_value(spec.clone())
        .map_err(|_| invalid("Table has an invalid definition"))?;
    prokrust_api::table_recipe(&table).map_err(|_| invalid("Invalid frozen Table recipe"))
}

fn validate_budget(
    req: &mut StartTableProfileRequest,
    now: DateTime<Utc>,
) -> Result<ProfileMode, ConnectError> {
    let mode = req
        .mode
        .as_known()
        .ok_or_else(|| invalid("Unsupported profile mode"))?;
    let budget = req
        .budget
        .as_option()
        .ok_or_else(|| invalid("Profile requires explicit byte and deadline bounds"))?;
    let deadline = budget
        .deadline
        .as_option()
        .and_then(|value| DateTime::from_timestamp(value.seconds, u32::try_from(value.nanos).ok()?))
        .ok_or_else(|| invalid("Profile requires an absolute deadline"))?;
    if deadline <= now
        || deadline.signed_duration_since(now) > chrono::Duration::seconds(MAX_DEADLINE_SECONDS)
        || budget.max_source_bytes.is_none_or(|n| n == 0)
        || budget.max_staged_bytes.is_none()
        || budget.max_source_requests == Some(0)
        || budget.max_source_rows == Some(0)
        || budget.max_billed_bytes == Some(0)
    {
        return Err(invalid(
            "Profile budget requires positive source bytes, explicit staged bytes and a deadline within ten minutes",
        ));
    }
    if mode != ProfileMode::Metadata && budget.max_staged_bytes == Some(0) {
        return Err(invalid(
            "Sample and FullScan require a positive staged byte budget",
        ));
    }
    match mode {
        ProfileMode::Metadata => {
            if req.sample.is_set()
                || req.preview_rows != 0
                || req.allow_full_scan
                || !req.metrics.is_empty()
                || req.buckets.is_set()
            {
                return Err(invalid("Metadata accepts inspection only"));
            }
        }
        ProfileMode::Sample => {
            if req.allow_full_scan || req.preview_rows > 100 {
                return Err(invalid("Sample preview supports up to 100 converted rows"));
            }
            let mut sample = req.sample.as_option().cloned().unwrap_or_default();
            if sample.max_rows == 0 {
                sample.max_rows = MAX_SAMPLE_ROWS;
            }
            if sample.max_partitions == 0 {
                sample.max_partitions = MAX_SAMPLE_PARTITIONS;
            }
            if sample.max_rows > MAX_SAMPLE_ROWS
                || sample.max_partitions > MAX_SAMPLE_PARTITIONS
                || u64::from(req.preview_rows) > sample.max_rows
            {
                return Err(invalid(
                    "Sample bounds exceed row, partition or preview policy",
                ));
            }
            req.sample = SampleSpec {
                max_rows: sample.max_rows,
                max_partitions: sample.max_partitions,
                ..Default::default()
            }
            .into();
        }
        ProfileMode::FullScan => {
            if !req.allow_full_scan || req.sample.is_set() || req.preview_rows != 0 {
                return Err(invalid(
                    "FullScan requires explicit consent and cannot include sampling or preview",
                ));
            }
        }
        _ => return Err(invalid("Unsupported profile mode")),
    }
    Ok(mode)
}

fn validate_metrics(req: &StartTableProfileRequest, recipe: &Value) -> Result<(), ConnectError> {
    let definition = &req.definition;
    let columns = recipe["columns"]
        .as_array()
        .ok_or_else(|| invalid("Table recipe requires columns"))?;
    let names: BTreeSet<_> = columns.iter().filter_map(|c| c["name"].as_str()).collect();
    if req.metrics.len() > 256 || names.len() != columns.len() {
        return Err(invalid("Profile metric or recipe column bounds exceeded"));
    }
    let event_time = recipe["eventTime"].as_str();
    if definition.event_time_column.as_deref() != event_time {
        return Err(invalid(
            "Profile event-time column differs from the Table recipe",
        ));
    }
    let mut seen = BTreeSet::new();
    let mut time_buckets = false;
    for metric in &req.metrics {
        let kind = metric
            .kind
            .as_known()
            .ok_or_else(|| invalid("Unsupported profile metric"))?;
        if !seen.insert((metric.kind.to_i32(), metric.column.as_str())) {
            return Err(invalid("Duplicate profile metric"));
        }
        let valid = match kind {
            MetricKind::RowCount => metric.column.is_empty(),
            MetricKind::NullCount | MetricKind::InvalidCount | MetricKind::MinMax => {
                names.contains(metric.column.as_str())
            }
            MetricKind::FutureCount | MetricKind::TimeBuckets => {
                time_buckets |= kind == MetricKind::TimeBuckets;
                event_time == Some(metric.column.as_str())
            }
            _ => false,
        };
        if !valid {
            return Err(invalid("Profile metric references an invalid column"));
        }
    }
    match req.buckets.as_option() {
        None if !time_buckets => Ok(()),
        Some(buckets) if time_buckets => {
            let range = buckets
                .start_inclusive
                .as_option()
                .zip(buckets.end_exclusive.as_option());
            let width = i64::try_from(buckets.width_seconds).ok().filter(|n| *n > 0);
            if let Some(((start, end), width)) = range.zip(width)
                && let Some(duration) = end.seconds.checked_sub(start.seconds)
                && start.nanos == 0
                && end.nanos == 0
                && start.seconds.rem_euclid(width) == 0
                && duration % width == 0
                && (1..=512).contains(&(duration / width))
            {
                return Ok(());
            }
            Err(invalid(
                "Time buckets must be aligned UTC intervals with 1–512 positive-width buckets",
            ))
        }
        _ => Err(invalid(
            "Time bucket boundaries are required exactly when TimeBuckets is requested",
        )),
    }
}

fn validate_recipe(table: &prokrust_api::TableSpec) -> Result<(), ConnectError> {
    use prokrust_api::{FeatureTimePolicy, PhysicalType, SemanticType};
    let key_count = table
        .columns
        .iter()
        .filter(|c| c.name == table.primary_key && c.semantic_type == SemanticType::Id)
        .count();
    let time_ok = match table.feature_time_policy {
        FeatureTimePolicy::Static => table.event_time.is_none(),
        FeatureTimePolicy::RowEventTime => table.event_time.as_ref().is_some_and(|time| {
            table
                .columns
                .iter()
                .filter(|c| c.name == *time && c.semantic_type == SemanticType::Timestamp)
                .count()
                == 1
        }),
    };
    let columns_ok = table
        .columns
        .iter()
        .all(|column| match column.semantic_type {
            SemanticType::Id => matches!(
                column.physical_type,
                PhysicalType::Int64 | PhysicalType::Utf8
            ),
            SemanticType::Timestamp => column.physical_type == PhysicalType::TimestampNanosecondUtc,
            SemanticType::Numerical => matches!(
                column.physical_type,
                PhysicalType::Int64 | PhysicalType::Float64
            ),
            SemanticType::Categorical => matches!(
                column.physical_type,
                PhysicalType::Boolean
                    | PhysicalType::Int64
                    | PhysicalType::Float64
                    | PhysicalType::Utf8
            ),
            SemanticType::Text => column.physical_type == PhysicalType::Utf8,
            SemanticType::Multicategorical => matches!(
                column.physical_type,
                PhysicalType::ListBoolean | PhysicalType::ListInt64 | PhysicalType::ListUtf8
            ),
            SemanticType::Ignored => true,
        });
    let delimiters_ok = table.columns.iter().all(|column| {
        column
            .multicategorical_delimiter
            .as_ref()
            .is_none_or(|delimiter| {
                !delimiter.is_empty()
                    && delimiter.chars().count() <= 64
                    && column.semantic_type == SemanticType::Multicategorical
                    && column.physical_type == PhysicalType::ListUtf8
            })
    });
    let candidate_end_ok = table.candidate_end_time.as_ref().is_none_or(|name| {
        table
            .columns
            .iter()
            .filter(|column| {
                column.name == *name
                    && column.semantic_type == SemanticType::Timestamp
                    && column.physical_type == PhysicalType::TimestampNanosecondUtc
            })
            .count()
            == 1
    });
    let features_ok = table.columns.iter().all(|column| {
        !column.feature
            || (matches!(
                column.semantic_type,
                SemanticType::Numerical | SemanticType::Categorical
            ) && !(column.semantic_type == SemanticType::Categorical
                && column.physical_type == PhysicalType::Float64))
    });
    let mut names = BTreeSet::new();
    let valid_names = table.columns.iter().all(|column| {
        let bytes = column.name.as_bytes();
        bytes.len() <= 255
            && bytes
                .first()
                .is_some_and(|first| first.is_ascii_alphabetic() || *first == b'_')
            && bytes
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
            && names.insert(column.name.as_str())
    });
    if key_count != 1
        || !time_ok
        || !columns_ok
        || !delimiters_ok
        || !candidate_end_ok
        || !features_ok
        || !valid_names
        || table.columns.len() > 256
    {
        return Err(invalid(
            "Table recipe contains invalid keys, event time or column types",
        ));
    }
    if let Some(ingestion) = table.ingestion.as_ref() {
        // Ingestion and control consume separate pinned API package releases.
        // Validate the same serialized recipe in the converter's type universe.
        let invalid = |_| super::invalid("Invalid Table ingestion recipe");
        let columns = serde_json::from_value::<Vec<_>>(
            serde_json::to_value(&table.columns).map_err(invalid)?,
        )
        .map_err(invalid)?;
        let ingestion = serde_json::from_value(serde_json::to_value(ingestion).map_err(invalid)?)
            .map_err(invalid)?;
        prokrust_ingestion_validation::validate_ingestion(&columns, &ingestion)
            .map_err(|_| super::invalid("Invalid Table ingestion mapping or limits"))?;
    }
    Ok(())
}

async fn saved_table(
    caller: Client,
    workspace: &Workspace,
    definition: &ProfileDefinition,
    canonical_selector: &[u8],
    recipe: &Value,
) -> Result<(), ConnectError> {
    let Some(saved) = definition.saved_table.as_option() else {
        return Ok(());
    };
    if saved.api_version != API_VERSION
        || saved.kind != "Table"
        || saved.namespace != workspace.name
        || saved.uid.is_empty()
    {
        return Err(invalid(
            "Saved Table reference requires its exact workspace and identity",
        ));
    }
    validate_identity(&workspace.name, &saved.name)?;
    let table = api(caller, &workspace.name, Kind::Table)
        .get(&saved.name)
        .await
        .map_err(kube_error)?;
    check_uid(&table, &saved.uid)?;
    let spec = &table.data["spec"];
    let source = &spec["source"];
    let reference = &definition.connection;
    let selector = &source["selector"];
    if table.metadata.deletion_timestamp.is_some()
        || source["connectionRef"]
            != json!({"apiVersion": reference.api_version, "kind": reference.kind, "name": reference.name})
        || selector["schemaVersion"] != definition.selector.schema_version
        || canonical(&selector["config"])? != canonical_selector
        || canonical(&recipe_from_table(spec)?)? != canonical(recipe)?
    {
        return Err(ConnectError::new(
            ErrorCode::FailedPrecondition,
            "Submitted source and recipe do not match the saved Table definition",
        ));
    }
    Ok(())
}

async fn pin(
    state: &Kubernetes,
    caller: Client,
    workspace: &Workspace,
    req: &StartTableProfileRequest,
    mode: ProfileMode,
) -> Result<Value, ConnectError> {
    let definition = req
        .definition
        .as_option()
        .ok_or_else(|| invalid("Profile definition is required"))?;
    let connection = definition
        .connection
        .as_option()
        .ok_or_else(|| invalid("Profile connection is required"))?;
    let selector = definition
        .selector
        .as_option()
        .ok_or_else(|| invalid("Profile selector is required"))?;
    if connection.namespace != workspace.name || connection.uid.is_empty() {
        return Err(invalid(
            "Profile requires the current connection UID in its workspace",
        ));
    }
    let registry = state.connectors.current()?;
    let (provider, kind) = registry.lookup(&connection.api_version, &connection.kind)?;
    if !provider.enabled {
        return Err(disabled());
    }
    let connection_object = authorized_connection(
        state,
        caller.clone(),
        workspace,
        kind,
        &connection.name,
        Some(&connection.uid),
    )
    .await?;
    let runtime = PinnedRuntime::read(
        provider,
        &workspace.name,
        &workspace.uid,
        &workspace.installation_uid,
        &connection_object,
        RuntimePurpose::NewWork,
    )?;
    let releases = runtime
        .releases
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let supports =
        |capability| provider.supports(&releases, capability, Some(&selector.schema_version));
    if (mode == ProfileMode::Metadata && !supports("inspect"))
        || (mode != ProfileMode::Metadata
            && !supports("original-files")
            && !supports("logical-rows"))
        || (req.budget.max_billed_bytes.is_some() && !supports("strict-billed-byte-budget"))
        || (req.budget.max_source_rows.is_some() && !supports("source-row-budget"))
        || (req.budget.max_source_requests.is_some() && !supports("source-request-budget"))
    {
        return Err(ConnectError::new(
            ErrorCode::Unimplemented,
            "Connector pool cannot fulfill this profile mode or budget",
        ));
    }
    let canonical_selector =
        provider.selector(&selector.schema_version, &selector.canonical_json)?;
    let config = object(&canonical_selector, SELECTOR_LIMIT)?;
    let mut submitted_recipe = object(&definition.canonical_recipe_json, SELECTOR_LIMIT)?;
    if submitted_recipe.get("source").is_some() {
        return Err(invalid("Table recipe must omit source configuration"));
    }
    submitted_recipe["source"] = json!({
        "connectionRef": {"apiVersion": connection.api_version, "kind": connection.kind, "name": connection.name},
        "selector": {"schemaVersion": selector.schema_version, "config": config},
    });
    let table: prokrust_api::TableSpec = serde_json::from_value(submitted_recipe)
        .map_err(|_| invalid("Invalid Table conversion recipe"))?;
    validate_recipe(&table)?;
    let recipe =
        prokrust_api::table_recipe(&table).map_err(|_| invalid("Invalid frozen Table recipe"))?;
    validate_metrics(req, &recipe)?;
    saved_table(caller, workspace, definition, &canonical_selector, &recipe).await?;
    let identity = serde_json::to_value(runtime.identity)
        .map_err(|_| invalid("Invalid frozen connection identity"))?;
    let conversion_semantics_digest = prokrust_api::conversion_semantics_digest();
    let definition_digest =
        prokrust_api::connector_definition_digest(&identity, &table.source.selector, &recipe)
            .map_err(|_| invalid("Invalid frozen Table definition"))?;
    let selector = Selector {
        schema_version: selector.schema_version.clone(),
        canonical_json: canonical_selector,
        ..Default::default()
    };
    Ok(json!({
        "identity": identity,
        "selector": selector,
        "definitionDigest": definition_digest,
        "conversionSemanticsDigest": conversion_semantics_digest,
        "recipe": recipe,
        "descriptorDigest": runtime.descriptor_digest,
        "admissionEpoch": runtime.admission_epoch,
    }))
}

fn status_state(object: &DynamicObject) -> Result<ProfileState, ConnectError> {
    let name = object.data["status"]["state"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("Queued");
    match name {
        "Queued" => Ok(ProfileState::Queued),
        "Planning" => Ok(ProfileState::Planning),
        "Reading" => Ok(ProfileState::Reading),
        "Aggregating" => Ok(ProfileState::Aggregating),
        "Succeeded" => Ok(ProfileState::Succeeded),
        "Failed" => Ok(ProfileState::Failed),
        "CancelRequested" => Ok(ProfileState::CancelRequested),
        "Cancelled" => Ok(ProfileState::Cancelled),
        _ => Err(unavailable("Profile has an invalid execution state")),
    }
}

fn cancelled(object: &DynamicObject) -> bool {
    object
        .metadata
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.get(CANCEL))
        .is_some_and(|value| value == "true")
}

fn state_with_cancellation(object: &DynamicObject) -> Result<ProfileState, ConnectError> {
    let state = status_state(object)?;
    if matches!(
        state,
        ProfileState::Queued
            | ProfileState::Planning
            | ProfileState::Reading
            | ProfileState::Aggregating
    ) && cancelled(object)
    {
        return Ok(ProfileState::CancelRequested);
    }
    Ok(state)
}

#[allow(refining_impl_trait)]
impl TableProfileService for Profiles {
    async fn start_table_profile(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, StartTableProfileRequest>,
    ) -> ServiceResult<StartTableProfileResponse> {
        let caller = self.state.client(&ctx)?;
        let mut req = req.to_owned_message();
        let key = IdempotencyKey::parse(&req.idempotency_key)?;
        let scope = Scope::authorize(&self.state, &ctx, caller.clone(), &req.workspace).await?;
        let name = format!(
            "profile-{}",
            prokrust_connector_proto::sha256_hex(&canonical(&json!([
                scope.digest,
                req.idempotency_key
            ]))?)
        );
        req.idempotency_key.clear();
        let body = canonical_payload("prokrust.profile.v1.StartTableProfileRequest", &req)
            .map_err(|_| invalid("Profile request cannot be canonicalized"))?;
        let body_digest = digest(&canonical(&json!([
            scope.digest,
            super::registry::object(&body, MAX_PROFILE_BYTES)?
        ]))?);
        if let Some(object) = scope.api.get_opt(&name).await.map_err(kube_error)? {
            return Response::ok(retained(&scope, &object, &body_digest, &key)?);
        }
        let now = trusted_now(&self.state).await?;
        key.validate_new(now.timestamp())?;
        let workspace = Workspace::get(&self.state, &req.workspace, true).await?;
        if workspace.uid != scope.workspace.uid
            || workspace.installation_uid != scope.workspace.installation_uid
        {
            return Err(ConnectError::new(
                ErrorCode::FailedPrecondition,
                "Workspace enrollment changed during profile admission",
            ));
        }
        let mode = validate_budget(&mut req, now)?;
        let execution = pin(&self.state, caller, &workspace, &req, mode).await?;
        let resource = crate::kubernetes::core_resource("TableProfile", "tableprofiles");
        let mut profile = DynamicObject::new(&name, &resource).within(&req.workspace)
            .data(json!({"spec": {
                "scopeDigest": scope.digest,
                "bodyDigest": body_digest,
                "workspaceUid": workspace.uid,
                "idempotencyExpiresAt": DateTime::from_timestamp(key.expires, 0).expect("validated expiry").to_rfc3339_opts(SecondsFormat::Secs, true),
                "referenceTime": now.to_rfc3339_opts(SecondsFormat::Nanos, true),
                "request": req,
                "execution": execution,
            }}));
        profile.metadata.labels = Some([(SCOPE_LABEL.into(), scope.label().into())].into());
        let object = match scope.api.create(&PostParams::default(), &profile).await {
            Ok(object) => object,
            Err(kube::Error::Api(error)) if error.code == 409 => {
                scope.api.get(&name).await.map_err(kube_error)?
            }
            Err(error) => return Err(kube_error(error)),
        };
        Response::ok(retained(&scope, &object, &body_digest, &key)?)
    }

    async fn get_table_profile(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, GetTableProfileRequest>,
    ) -> ServiceResult<GetTableProfileResponse> {
        let caller = self.state.client(&ctx)?;
        let req = req.to_owned_message();
        let scope = Scope::authorize(&self.state, &ctx, caller.clone(), &req.workspace).await?;
        let object = scope.lookup(&req.profile_uid).await?;
        let status = &object.data["status"];
        if status["historyExpired"] == true {
            return Err(failure(
                ErrorCode::FailedPrecondition,
                "PROFILE_RESULT_EXPIRED",
                "The retained profile result has expired",
            ));
        }
        let state = state_with_cancellation(&object)?;
        let mut response: GetTableProfileResponse = serde_json::from_value(json!({
            "state": buffa::EnumValue::from(state),
            "accounting": status["accounting"],
            "result": status["result"],
            "failure": status["failure"],
        }))
        .map_err(|_| unavailable("Invalid retained profile status"))?;
        if state == ProfileState::Succeeded {
            let reference = response
                .result
                .as_option()
                .ok_or_else(|| unavailable("Profile result reference is missing"))?;
            let slots = self.state.artifact_slots.clone();
            let read = async {
                let _permit = slots
                    .acquire()
                    .await
                    .map_err(|_| unavailable("Profile artifact reader unavailable"))?;
                let bytes = crate::artifacts::read_profile_artifact(
                    &self.state,
                    caller.clone(),
                    &scope.workspace,
                    &req.profile_uid,
                    "result.json",
                    reference,
                )
                .await?;
                let result: ProfileResult =
                    decode_artifact("prokrust.profile.v1.ProfileResult", &bytes)
                        .map_err(|_| unavailable("Retained profile artifact is invalid"))?;
                let execution = &object.data["spec"]["execution"];
                let identity: ConnectionIdentity =
                    serde_json::from_value(execution["identity"].clone())
                        .map_err(|_| unavailable("Profile connection pin is invalid"))?;
                let mode: buffa::EnumValue<ProfileMode> =
                    serde_json::from_value(object.data["spec"]["request"]["mode"].clone())
                        .map_err(|_| unavailable("Profile mode pin is invalid"))?;
                if result.profile_uid != req.profile_uid
                    || result.format_version != 1
                    || result.connection.as_option() != Some(&identity)
                    || result.mode != mode
                    || result.definition_digest != execution["definitionDigest"]
                    || result.conversion_semantics_digest != execution["conversionSemanticsDigest"]
                    || (result.mode.as_known() == Some(ProfileMode::Metadata)
                        && !result.metadata.is_set())
                {
                    return Err(unavailable("Retained profile identity is invalid"));
                }
                let preview = if let Some(preview) = result.preview.as_option() {
                    let bytes = crate::artifacts::read_profile_artifact(
                        &self.state,
                        caller,
                        &scope.workspace,
                        &req.profile_uid,
                        "preview.json",
                        preview,
                    )
                    .await?;
                    validate_preview(&bytes)?;
                    bytes.to_vec()
                } else {
                    Vec::new()
                };
                Ok::<_, ConnectError>((result, preview))
            };
            let (result, preview) = tokio::time::timeout(Duration::from_secs(30), read)
                .await
                .map_err(|_| {
                    ConnectError::new(ErrorCode::DeadlineExceeded, "Profile result read timed out")
                })??;
            response.profile = result.into();
            response.preview_json = preview;
        }
        Response::ok(response)
    }

    async fn cancel_table_profile(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, CancelTableProfileRequest>,
    ) -> ServiceResult<CancelTableProfileResponse> {
        let caller = self.state.client(&ctx)?;
        let req = req.to_owned_message();
        let scope = Scope::authorize(&self.state, &ctx, caller, &req.workspace).await?;
        let mut profile = scope.lookup(&req.profile_uid).await?;
        for _ in 0..4 {
            let state = state_with_cancellation(&profile)?;
            if matches!(
                state,
                ProfileState::Succeeded
                    | ProfileState::Failed
                    | ProfileState::Cancelled
                    | ProfileState::CancelRequested
            ) {
                return Response::ok(CancelTableProfileResponse {
                    state: state.into(),
                    ..Default::default()
                });
            }
            let name = profile
                .metadata
                .name
                .as_deref()
                .ok_or_else(|| unavailable("Profile name unavailable"))?;
            let resource_version = profile
                .metadata
                .resource_version
                .as_deref()
                .ok_or_else(|| unavailable("Profile revision unavailable"))?;
            let patch = json!({"metadata": {"uid": req.profile_uid, "resourceVersion": resource_version,
                "annotations": {CANCEL: "true"}}});
            match scope
                .api
                .patch(name, &PatchParams::default(), &Patch::Merge(&patch))
                .await
            {
                Ok(object) => {
                    return Response::ok(CancelTableProfileResponse {
                        state: state_with_cancellation(&object)?.into(),
                        ..Default::default()
                    });
                }
                Err(kube::Error::Api(error)) if error.code == 409 => {
                    profile = scope.api.get(name).await.map_err(kube_error)?;
                    check_uid(&profile, &req.profile_uid)?;
                    if !scope.contains(&profile) {
                        return Err(ConnectError::new(
                            ErrorCode::NotFound,
                            "Profile identity changed",
                        ));
                    }
                }
                Err(error) => return Err(kube_error(error)),
            }
        }
        Err(ConnectError::new(
            ErrorCode::Aborted,
            "Profile changed concurrently; retry cancellation",
        ))
    }
}

fn validate_preview(bytes: &[u8]) -> Result<(), ConnectError> {
    let preview = object(bytes, MAX_PROFILE_BYTES)?;
    let columns = preview["columns"]
        .as_array()
        .ok_or_else(|| unavailable("Invalid profile preview columns"))?;
    let rows = preview["rows"]
        .as_array()
        .ok_or_else(|| unavailable("Invalid profile preview rows"))?;
    if preview["schemaVersion"] != "1"
        || columns.len() > 256
        || rows.len() > 100
        || columns
            .iter()
            .any(|column| column["name"].as_str().is_none() || column["type"].as_str().is_none())
        || rows.iter().any(|row| {
            row.as_array().is_none_or(|values| {
                values.len() != columns.len()
                    || values.iter().any(|v| v.is_object() || v.is_array())
            })
        })
    {
        return Err(unavailable(
            "Retained profile preview exceeds its schema bounds",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn retained_key_matches_body_before_checking_expiry() {
        let workspace = Workspace {
            name: "team".into(),
            uid: "workspace-uid".into(),
            installation_uid: "system-uid".into(),
            phase: prokrust_api::EnrollmentPhase::Ready,
            artifact_irsa: None,
        };
        let client = crate::kubernetes::client_from_config(kube::Config::new(
            "http://127.0.0.1:1".parse().unwrap(),
        ))
        .unwrap();
        let scope = Scope {
            api: api_for(client, &workspace.name),
            workspace,
            digest: format!("sha256:{}", "a".repeat(64)),
        };
        let mut record: DynamicObject = serde_json::from_value(json!({
            "apiVersion":API_VERSION,"kind":"TableProfile","metadata":{"namespace":"team","name":"profile-1","uid":"uid-1"},
            "spec":{"scopeDigest":scope.digest,"workspaceUid":scope.workspace.uid,"bodyDigest":"request-a"},
            "status":{"state":"Succeeded"}
        })).unwrap();
        let key = IdempotencyKey::parse("v1:123:abcdef01-0000-4000-8000-000000000001").unwrap();
        assert_eq!(
            retained(&scope, &record, "request-a", &key)
                .unwrap()
                .profile_uid,
            "uid-1"
        );
        assert_eq!(
            retained(&scope, &record, "request-b", &key)
                .unwrap_err()
                .code,
            ErrorCode::AlreadyExists
        );
        record.data["status"]["historyExpired"] = json!(true);
        assert_eq!(
            retained(&scope, &record, "request-a", &key)
                .unwrap_err()
                .code,
            ErrorCode::FailedPrecondition
        );
    }

    #[test]
    fn full_scan_requires_consent_and_sample_has_hard_limits() {
        let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let mut request: StartTableProfileRequest = serde_json::from_value(json!({
            "mode":"PROFILE_MODE_FULL_SCAN",
            "budget":{"deadline":(now + chrono::Duration::seconds(30)).to_rfc3339(),
                "maxSourceBytes":"1024", "maxStagedBytes":"1024"}
        }))
        .unwrap();
        assert!(validate_budget(&mut request, now).is_err());
        request.allow_full_scan = true;
        assert_eq!(
            validate_budget(&mut request, now).unwrap(),
            ProfileMode::FullScan
        );
        request.mode = ProfileMode::Sample.into();
        request.allow_full_scan = false;
        request.preview_rows = 101;
        assert!(validate_budget(&mut request, now).is_err());
        request.preview_rows = 100;
        assert_eq!(
            validate_budget(&mut request, now).unwrap(),
            ProfileMode::Sample
        );
        assert_eq!(request.sample.max_rows, MAX_SAMPLE_ROWS);
        assert_eq!(request.sample.max_partitions, MAX_SAMPLE_PARTITIONS);
    }

    #[test]
    fn preview_rejects_unsafe_numeric_coercion_and_requires_tabular_rows() {
        let valid = br#"{"schemaVersion":"1","columns":[{"name":"id","type":"Int64"}],"rows":[["9007199254740992"]]}"#;
        let unsafe_integer = br#"{"schemaVersion":"1","columns":[{"name":"id","type":"Int64"}],"rows":[[9007199254740992]]}"#;
        let invalid_shape =
            br#"{"schemaVersion":"1","columns":[{"name":"id","type":"Int64"}],"rows":[[]]}"#;
        assert!(validate_preview(valid).is_ok());
        assert!(validate_preview(unsafe_integer).is_err());
        assert!(validate_preview(invalid_shape).is_err());
    }

    #[test]
    fn expiration_never_turns_an_old_key_into_new_work() {
        let key = IdempotencyKey::parse("v1:123:abcdef01-0000-4000-8000-000000000001").unwrap();
        assert!(key.validate_new(key.issued - CLOCK_GRACE).is_ok());
        assert!(key.validate_new(key.issued - CLOCK_GRACE - 1).is_err());
        assert!(key.validate_new(key.expires - 1).is_ok());
        assert!(key.validate_new(key.expires).is_err());
        for key in [
            "v1:0123:abcdef01-0000-4000-8000-000000000001",
            "v1:-123:abcdef01-0000-4000-8000-000000000001",
            "v1:123:abcdef01-0000-1000-8000-000000000001",
            "v1:123:ABCDEF01-0000-4000-8000-000000000001",
        ] {
            assert!(IdempotencyKey::parse(key).is_err(), "{key}");
        }
    }
}
