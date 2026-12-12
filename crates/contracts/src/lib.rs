//! Shared, strict wire contracts for Prokrust runtime artifacts.

use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use serde::de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};

mod diagnostics;
mod gcp_federation;
mod groups;
mod ingestion;
mod kernel;
mod ranking;
mod snapshot;

pub use diagnostics::*;
pub use gcp_federation::validate_projected_gcp_federation;
pub use groups::*;
pub use ingestion::*;
pub use kernel::*;
pub use ranking::*;
pub use snapshot::*;

pub const RUNTIME_API_VERSION: &str = "runtime.prokrust.ai/v1";
pub const ARTIFACTS_API_VERSION: &str = "artifacts.prokrust.ai/v1";
pub const SOURCES_API_VERSION: &str = "sources.prokrust.ai/v1";
pub const SOURCES_V2_API_VERSION: &str = "sources.prokrust.ai/v2";
pub const SOURCE_RESOLUTION_CONTRACT: &str = "artifacts.prokrust.ai/v1#SourceResolution";
pub const BALLISTA_ATTEMPT_KIND: &str = "BallistaAttemptRecord";
pub const PUBLICATION_CANDIDATE_KIND: &str = "PublicationCandidate";
pub const BALLISTA_ATTEMPT_CONTRACT: &str = "runtime.prokrust.ai/v1#BallistaAttemptRecord";
pub const PUBLICATION_CANDIDATE_CONTRACT: &str = "artifacts.prokrust.ai/v1#PublicationCandidate";
pub const BALLISTA_ATTEMPT_MEDIA_TYPE: &str = "application/vnd.prokrust.ballista-attempt.v1+json";
pub const MAX_SAFE_JSON_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractError {
    InvalidField {
        field: &'static str,
        reason: &'static str,
    },
    Duplicate {
        field: &'static str,
    },
    Json(String),
    UnsupportedNumber,
}

impl fmt::Display for ContractError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidField { field, reason } => write!(formatter, "invalid {field}: {reason}"),
            Self::Duplicate { field } => write!(formatter, "duplicate {field}"),
            Self::Json(message) => write!(formatter, "invalid JSON: {message}"),
            Self::UnsupportedNumber => {
                formatter.write_str("canonical JSON integers must be in the binary64 safe range")
            }
        }
    }
}

impl std::error::Error for ContractError {}

pub trait Validate {
    fn validate(&self) -> Result<(), ContractError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactReference {
    pub uri: String,
    pub digest: String,
    pub media_type: String,
    pub size_bytes: u64,
}

impl Validate for ArtifactReference {
    fn validate(&self) -> Result<(), ContractError> {
        validate_object_storage_uri(&self.uri, "artifact.uri")?;
        validate_sha256_digest(&self.digest, "artifact.digest")?;
        validate_media_type(&self.media_type)?;
        if self.size_bytes > MAX_SAFE_JSON_INTEGER {
            return invalid("artifact.sizeBytes", "must be at most 2^53-1");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Retryability {
    None,
    Retryable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BallistaDisposition {
    Clean,
    Ambiguous,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProbeEvidence {
    pub endpoint_origin: String,
    pub list: bool,
    pub head: bool,
    pub get: bool,
    pub put: bool,
    pub delete: bool,
    pub checked_at: String,
}

impl Validate for ProbeEvidence {
    fn validate(&self) -> Result<(), ContractError> {
        if self.endpoint_origin.chars().count() > 512
            || !self.endpoint_origin.starts_with("https://")
            || self.endpoint_origin.len() == "https://".len()
            || self.endpoint_origin["https://".len()..]
                .chars()
                .any(|character| matches!(character, '/' | '?' | '#'))
        {
            return invalid(
                "probe.endpointOrigin",
                "must be an HTTPS origin without a path, query, or fragment",
            );
        }
        validate_utc_timestamp(&self.checked_at, "probe.checkedAt")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BallistaEvidence {
    pub disposition: BallistaDisposition,
    #[serde(rename = "clusterUID")]
    pub cluster_uid: String,
    #[serde(rename = "queryAttemptIDs")]
    pub query_attempt_ids: Vec<String>,
}

impl Validate for BallistaEvidence {
    fn validate(&self) -> Result<(), ContractError> {
        validate_bounded_string(&self.cluster_uid, 1, 128, "ballista.clusterUID")?;
        validate_unique_bounded_strings(&self.query_attempt_ids, 0, 64, "ballista.queryAttemptIDs")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StepResult {
    pub api_version: String,
    pub outcome: Outcome,
    pub retryability: Retryability,
    pub error_code: Option<String>,
    pub artifact: Option<ArtifactReference>,
    pub probe: Option<ProbeEvidence>,
    pub ballista: Option<BallistaEvidence>,
}

impl Validate for StepResult {
    fn validate(&self) -> Result<(), ContractError> {
        validate_constant(
            &self.api_version,
            RUNTIME_API_VERSION,
            "stepResult.apiVersion",
        )?;
        if let Some(error_code) = &self.error_code {
            validate_error_code(error_code)?;
        }
        if let Some(artifact) = &self.artifact {
            artifact.validate()?;
        }
        if let Some(probe) = &self.probe {
            probe.validate()?;
        }
        if let Some(ballista) = &self.ballista {
            ballista.validate()?;
        }
        if self.outcome == Outcome::Succeeded {
            if self.retryability != Retryability::None {
                return invalid(
                    "stepResult.retryability",
                    "successful result must not be retryable",
                );
            }
            if self.error_code.is_some() {
                return invalid(
                    "stepResult.errorCode",
                    "successful result must not have an error code",
                );
            }
            if self
                .ballista
                .as_ref()
                .is_some_and(|evidence| evidence.disposition != BallistaDisposition::Clean)
            {
                return invalid(
                    "stepResult.ballista.disposition",
                    "successful result cannot contain ambiguous Ballista evidence",
                );
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CleanDisposition {
    Clean,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BallistaAttemptRecord {
    pub api_version: String,
    pub kind: String,
    #[serde(rename = "ownerUID")]
    pub owner_uid: String,
    #[serde(rename = "workflowUID")]
    pub workflow_uid: String,
    pub recovery_ordinal: u8,
    pub producer_step: String,
    pub retry_ordinal: u32,
    #[serde(rename = "podUID")]
    pub pod_uid: String,
    pub action_ordinal: u8,
    #[serde(rename = "queryAttemptID")]
    pub query_attempt_id: String,
    #[serde(rename = "clusterUID")]
    pub cluster_uid: String,
    pub output_prefix: String,
    #[serde(rename = "upstreamJobIDs")]
    pub upstream_job_ids: Vec<String>,
    pub disposition: CleanDisposition,
}

impl Validate for BallistaAttemptRecord {
    fn validate(&self) -> Result<(), ContractError> {
        validate_constant(
            &self.api_version,
            RUNTIME_API_VERSION,
            "ballistaAttempt.apiVersion",
        )?;
        validate_constant(&self.kind, BALLISTA_ATTEMPT_KIND, "ballistaAttempt.kind")?;
        validate_bounded_string(&self.owner_uid, 1, 128, "ballistaAttempt.ownerUID")?;
        validate_bounded_string(&self.workflow_uid, 1, 128, "ballistaAttempt.workflowUID")?;
        if self.recovery_ordinal > 10 {
            return invalid(
                "ballistaAttempt.recoveryOrdinal",
                "must be between 0 and 10",
            );
        }
        validate_dns_label(&self.producer_step, "ballistaAttempt.producerStep")?;
        if self.retry_ordinal > 2_147_483_647 {
            return invalid("ballistaAttempt.retryOrdinal", "must be at most 2147483647");
        }
        validate_bounded_string(&self.pod_uid, 1, 128, "ballistaAttempt.podUID")?;
        if self.action_ordinal > 63 {
            return invalid("ballistaAttempt.actionOrdinal", "must be between 0 and 63");
        }
        validate_bounded_string(
            &self.query_attempt_id,
            1,
            128,
            "ballistaAttempt.queryAttemptID",
        )?;
        validate_bounded_string(&self.cluster_uid, 1, 128, "ballistaAttempt.clusterUID")?;
        validate_ballista_output_prefix(&self.output_prefix, &self.query_attempt_id)?;
        validate_unique_bounded_strings(
            &self.upstream_job_ids,
            1,
            64,
            "ballistaAttempt.upstreamJobIDs",
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OwnerKind {
    SnapshotBuild,
    TableSnapshot,
    GraphSnapshot,
    TrainingRun,
    PredictionRun,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationOwner {
    pub api_version: String,
    pub kind: OwnerKind,
    pub namespace: String,
    pub name: String,
    pub uid: String,
    pub generation: u64,
}

impl OwnerKind {
    pub const fn api_version(self) -> &'static str {
        match self {
            Self::SnapshotBuild | Self::TableSnapshot | Self::GraphSnapshot => DATA_API_VERSION,
            Self::TrainingRun | Self::PredictionRun => ML_API_VERSION,
        }
    }
}

impl Validate for PublicationOwner {
    fn validate(&self) -> Result<(), ContractError> {
        validate_constant(
            &self.api_version,
            self.kind.api_version(),
            "owner.apiVersion",
        )?;
        validate_bounded_string(&self.namespace, 1, 63, "owner.namespace")?;
        validate_bounded_string(&self.name, 1, 253, "owner.name")?;
        validate_bounded_string(&self.uid, 1, 128, "owner.uid")?;
        validate_safe_positive_integer(self.generation, "owner.generation")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseLockReference {
    pub uri: String,
    pub digest: String,
}

impl Validate for ReleaseLockReference {
    fn validate(&self) -> Result<(), ContractError> {
        validate_oci_digest_uri(&self.uri)?;
        validate_sha256_digest(&self.digest, "policy.releaseLock.digest")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationPolicy {
    pub name: String,
    pub uid: String,
    pub generation: u64,
    pub digest: String,
    pub release_lock: ReleaseLockReference,
}

impl Validate for PublicationPolicy {
    fn validate(&self) -> Result<(), ContractError> {
        validate_constant(&self.name, "default", "policy.name")?;
        validate_bounded_string(&self.uid, 1, 128, "policy.uid")?;
        validate_safe_positive_integer(self.generation, "policy.generation")?;
        validate_sha256_digest(&self.digest, "policy.digest")?;
        self.release_lock.validate()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationWorkflow {
    pub name: String,
    pub uid: String,
    pub recovery_ordinal: u8,
}

impl Validate for PublicationWorkflow {
    fn validate(&self) -> Result<(), ContractError> {
        validate_bounded_string(&self.name, 1, 253, "workflow.name")?;
        validate_bounded_string(&self.uid, 1, 128, "workflow.uid")?;
        if self.recovery_ordinal > 10 {
            return invalid("workflow.recoveryOrdinal", "must be between 0 and 10");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationAttempt {
    pub producer_step: String,
    pub retry_ordinal: u32,
    #[serde(rename = "podUID")]
    pub pod_uid: String,
}

impl Validate for PublicationAttempt {
    fn validate(&self) -> Result<(), ContractError> {
        validate_dns_label(&self.producer_step, "attempt.producerStep")?;
        if self.retry_ordinal > 2_147_483_647 {
            return invalid("attempt.retryOrdinal", "must be at most 2147483647");
        }
        validate_bounded_string(&self.pod_uid, 1, 128, "attempt.podUID")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationBallistaEvidence {
    pub disposition: CleanDisposition,
    #[serde(rename = "clusterUID")]
    pub cluster_uid: String,
    pub attempt_records: Vec<ArtifactReference>,
}

impl Validate for PublicationBallistaEvidence {
    fn validate(&self) -> Result<(), ContractError> {
        validate_bounded_string(&self.cluster_uid, 1, 128, "ballista.clusterUID")?;
        if !(1..=64).contains(&self.attempt_records.len()) {
            return invalid(
                "ballista.attemptRecords",
                "must contain between 1 and 64 references",
            );
        }
        let mut unique = HashSet::with_capacity(self.attempt_records.len());
        for record in &self.attempt_records {
            record.validate()?;
            if record.media_type != BALLISTA_ATTEMPT_MEDIA_TYPE {
                return invalid(
                    "ballista.attemptRecords.mediaType",
                    "must identify a Ballista attempt record",
                );
            }
            if !unique.insert(record) {
                return Err(ContractError::Duplicate {
                    field: "ballista.attemptRecords",
                });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ManifestRole {
    TableSnapshot,
    GraphSnapshot,
    ModelBundle,
    PredictionDataset,
    OwnerResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestProposal {
    pub role: ManifestRole,
    pub body: ArtifactReference,
    pub canonical_uri: String,
}

impl Validate for ManifestProposal {
    fn validate(&self) -> Result<(), ContractError> {
        self.body.validate()?;
        validate_object_storage_uri(&self.canonical_uri, "manifests.canonicalUri")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationCandidate {
    pub api_version: String,
    pub kind: String,
    pub owner: PublicationOwner,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SnapshotPublicationTarget>,
    pub execution_digest: String,
    pub policy: PublicationPolicy,
    pub workflow: PublicationWorkflow,
    pub attempt: PublicationAttempt,
    pub ballista: PublicationBallistaEvidence,
    pub manifests: Vec<ManifestProposal>,
    pub verified_objects_digest: String,
    pub candidate_created_at: String,
}

impl Validate for PublicationCandidate {
    fn validate(&self) -> Result<(), ContractError> {
        validate_constant(
            &self.api_version,
            ARTIFACTS_API_VERSION,
            "publicationCandidate.apiVersion",
        )?;
        validate_constant(
            &self.kind,
            PUBLICATION_CANDIDATE_KIND,
            "publicationCandidate.kind",
        )?;
        self.owner.validate()?;
        match (&self.owner.kind, &self.snapshot) {
            (OwnerKind::SnapshotBuild, Some(target)) => {
                target.validate()?;
                if target.snapshot.namespace != self.owner.namespace {
                    return invalid("candidate.snapshot", "target must share build namespace");
                }
            }
            (OwnerKind::SnapshotBuild, None) => {
                return invalid(
                    "candidate.snapshot",
                    "SnapshotBuild requires exact durable target",
                );
            }
            (_, Some(_)) => {
                return invalid(
                    "candidate.snapshot",
                    "only SnapshotBuild can publish a snapshot target",
                );
            }
            (_, None) => {}
        }
        validate_sha256_digest(&self.execution_digest, "executionDigest")?;
        self.policy.validate()?;
        self.workflow.validate()?;
        self.attempt.validate()?;
        self.ballista.validate()?;
        validate_manifests(&self.manifests)?;
        validate_sha256_digest(&self.verified_objects_digest, "verifiedObjectsDigest")?;
        validate_utc_timestamp(&self.candidate_created_at, "candidateCreatedAt")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sha256Digest([u8; 32]);

impl Sha256Digest {
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn digest(bytes: &[u8]) -> Self {
        let mut output = [0_u8; 32];
        output.copy_from_slice(&Sha256::digest(bytes));
        Self(output)
    }
}

impl fmt::Debug for Sha256Digest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Sha256Digest")
            .field(&self.to_string())
            .finish()
    }
}

impl fmt::Display for Sha256Digest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("sha256:")?;
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for Sha256Digest {
    type Err = ContractError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        validate_sha256_digest(value, "digest")?;
        let mut bytes = [0_u8; 32];
        for (index, pair) in value.as_bytes()["sha256:".len()..]
            .chunks_exact(2)
            .enumerate()
        {
            bytes[index] = (decode_hex(pair[0]) << 4) | decode_hex(pair[1]);
        }
        Ok(Self(bytes))
    }
}

impl Serialize for Sha256Digest {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Sha256Digest {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalJson(Vec<u8>);

impl CanonicalJson {
    pub fn from_value(value: &Value) -> Result<Self, ContractError> {
        validate_canonical_numbers(value)?;
        serde_json_canonicalizer::to_vec(value)
            .map(Self)
            .map_err(|error| ContractError::Json(error.to_string()))
    }

    pub fn from_slice(input: &[u8]) -> Result<Self, ContractError> {
        let mut deserializer = serde_json::Deserializer::from_slice(input);
        let value = UniqueValue
            .deserialize(&mut deserializer)
            .map_err(|error| ContractError::Json(error.to_string()))?;
        deserializer
            .end()
            .map_err(|error| ContractError::Json(error.to_string()))?;
        Self::from_value(&value)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }

    pub fn digest(&self) -> Sha256Digest {
        Sha256Digest::digest(&self.0)
    }
}

pub fn canonical_json(value: &Value) -> Result<Vec<u8>, ContractError> {
    CanonicalJson::from_value(value).map(CanonicalJson::into_bytes)
}

pub fn canonical_json_from_slice(input: &[u8]) -> Result<Vec<u8>, ContractError> {
    CanonicalJson::from_slice(input).map(CanonicalJson::into_bytes)
}

pub fn canonical_sha256(value: &Value) -> Result<String, ContractError> {
    Ok(CanonicalJson::from_value(value)?.digest().to_string())
}

pub fn validate_sha256_digest(value: &str, field: &'static str) -> Result<(), ContractError> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return invalid(field, "must start with sha256:");
    };
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return invalid(field, "must contain 64 lowercase hexadecimal digits");
    }
    Ok(())
}

fn decode_hex(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        _ => unreachable!("digest validation admits lowercase hexadecimal only"),
    }
}

pub fn validate_s3_uri(value: &str, field: &'static str) -> Result<(), ContractError> {
    if value.chars().count() > 2048 {
        return invalid(field, "must contain at most 2048 characters");
    }
    let Some(rest) = value.strip_prefix("s3://") else {
        return invalid(field, "must use s3://");
    };
    let Some((bucket, key)) = rest.split_once('/') else {
        return invalid(field, "must contain a bucket and key");
    };
    validate_bucket(bucket, field)?;
    validate_s3_key(key, field)
}

/// Canonical object-storage URI. GCS generations are opaque version identities,
/// never encoded into URI query strings.
pub fn validate_object_storage_uri(value: &str, field: &'static str) -> Result<(), ContractError> {
    if value.starts_with("s3://") {
        return validate_s3_uri(value, field);
    }
    let Some(rest) = value.strip_prefix("gs://") else {
        return invalid(field, "must use s3:// or gs://");
    };
    if value.chars().count() > 2048 {
        return invalid(field, "must contain at most 2048 characters");
    }
    let Some((bucket, key)) = rest.split_once('/') else {
        return invalid(field, "must contain a bucket and key");
    };
    // GCS supports dot-separated bucket names longer than S3's 63-character limit.
    if !(3..=222).contains(&bucket.len())
        || bucket
            .split('.')
            .any(|label| label.is_empty() || label.len() > 63)
        || !bucket.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
        || !bucket
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !bucket
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
    {
        return invalid(field, "contains an invalid GCS bucket name");
    }
    validate_s3_key(key, field)
}

fn invalid<T>(field: &'static str, reason: &'static str) -> Result<T, ContractError> {
    Err(ContractError::InvalidField { field, reason })
}

fn validate_constant(
    value: &str,
    expected: &str,
    field: &'static str,
) -> Result<(), ContractError> {
    if value == expected {
        Ok(())
    } else {
        invalid(field, "has an unsupported constant value")
    }
}

fn validate_bounded_string(
    value: &str,
    minimum: usize,
    maximum: usize,
    field: &'static str,
) -> Result<(), ContractError> {
    if (minimum..=maximum).contains(&value.chars().count()) {
        Ok(())
    } else {
        invalid(field, "has an invalid character count")
    }
}

fn validate_safe_positive_integer(value: u64, field: &'static str) -> Result<(), ContractError> {
    if (1..=MAX_SAFE_JSON_INTEGER).contains(&value) {
        Ok(())
    } else {
        invalid(field, "must be between 1 and 2^53-1")
    }
}

fn validate_unique_bounded_strings(
    values: &[String],
    minimum_items: usize,
    maximum_items: usize,
    field: &'static str,
) -> Result<(), ContractError> {
    if !(minimum_items..=maximum_items).contains(&values.len()) {
        return invalid(field, "has an invalid item count");
    }
    let mut unique = HashSet::with_capacity(values.len());
    for value in values {
        validate_bounded_string(value, 1, 128, field)?;
        if !unique.insert(value) {
            return Err(ContractError::Duplicate { field });
        }
    }
    Ok(())
}

fn validate_error_code(value: &str) -> Result<(), ContractError> {
    if !(1..=128).contains(&value.len())
        || !value.as_bytes()[0].is_ascii_uppercase()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return invalid(
            "stepResult.errorCode",
            "must be an uppercase stable error code",
        );
    }
    Ok(())
}

fn validate_media_type(value: &str) -> Result<(), ContractError> {
    if value.chars().count() > 255 {
        return invalid("artifact.mediaType", "must contain at most 255 characters");
    }
    let Some((top_level, rest)) = value.split_once('/') else {
        return invalid("artifact.mediaType", "must contain type/subtype");
    };
    let (subtype, parameter) = rest
        .split_once(';')
        .map_or((rest, None), |(subtype, parameter)| {
            (subtype, Some(parameter))
        });
    if !is_media_token(top_level) || !is_media_token(subtype) {
        return invalid("artifact.mediaType", "contains an invalid media-type token");
    }
    if parameter.is_some_and(|text| {
        text.is_empty() || !text.bytes().all(|byte| (b' '..=b'~').contains(&byte))
    }) {
        return invalid(
            "artifact.mediaType",
            "parameters must contain printable ASCII characters",
        );
    }
    Ok(())
}

fn is_media_token(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(
                    byte,
                    b'!' | b'#' | b'$' | b'&' | b'^' | b'_' | b'.' | b'+' | b'-'
                )
        })
}

fn validate_bucket(bucket: &str, field: &'static str) -> Result<(), ContractError> {
    if !(3..=63).contains(&bucket.len())
        || !bucket.as_bytes()[0].is_ascii_lowercase() && !bucket.as_bytes()[0].is_ascii_digit()
        || !bucket.as_bytes()[bucket.len() - 1].is_ascii_lowercase()
            && !bucket.as_bytes()[bucket.len() - 1].is_ascii_digit()
        || !bucket.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'-')
        })
    {
        return invalid(field, "contains an invalid S3 bucket name");
    }
    Ok(())
}

fn validate_s3_key(key: &str, field: &'static str) -> Result<(), ContractError> {
    if key.is_empty()
        || key.starts_with('/')
        || key.contains("//")
        || key
            .chars()
            .any(|character| character == '?' || character == '#' || character.is_control())
        || key.split('/').any(|segment| matches!(segment, "." | ".."))
    {
        return invalid(field, "contains an invalid S3 object key");
    }
    Ok(())
}

fn validate_dns_label(value: &str, field: &'static str) -> Result<(), ContractError> {
    let bytes = value.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 63
        || !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit()
        || !bytes[bytes.len() - 1].is_ascii_lowercase() && !bytes[bytes.len() - 1].is_ascii_digit()
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
    {
        return invalid(field, "must be a lowercase DNS label");
    }
    Ok(())
}

fn validate_ballista_output_prefix(
    value: &str,
    query_attempt_id: &str,
) -> Result<(), ContractError> {
    if value.chars().count() > 2048 {
        return invalid(
            "ballistaAttempt.outputPrefix",
            "must contain at most 2048 characters",
        );
    }
    let Some(rest) = value
        .strip_prefix("s3://")
        .or_else(|| value.strip_prefix("gs://"))
    else {
        return invalid("ballistaAttempt.outputPrefix", "must use s3:// or gs://");
    };
    let Some((bucket, key)) = rest.split_once('/') else {
        return invalid(
            "ballistaAttempt.outputPrefix",
            "must contain a bucket and key",
        );
    };
    validate_object_storage_uri(&format!("{}object", value), "ballistaAttempt.outputPrefix")?;
    let _ = bucket;
    let Some((base, query_tail)) = key.rsplit_once("/queries/") else {
        return invalid(
            "ballistaAttempt.outputPrefix",
            "must end in a query-attempt prefix",
        );
    };
    validate_s3_key(base, "ballistaAttempt.outputPrefix")?;
    let Some(query) = query_tail.strip_suffix('/') else {
        return invalid("ballistaAttempt.outputPrefix", "must end in a slash");
    };
    if query.is_empty()
        || query.contains('/')
        || query
            .chars()
            .any(|character| character == '?' || character == '#' || character.is_control())
        || query != query_attempt_id
    {
        return invalid(
            "ballistaAttempt.outputPrefix",
            "must contain the record queryAttemptID as its final segment",
        );
    }
    Ok(())
}

fn validate_oci_digest_uri(value: &str) -> Result<(), ContractError> {
    if value.chars().count() > 2048 {
        return invalid(
            "policy.releaseLock.uri",
            "must contain at most 2048 characters",
        );
    }
    let Some(rest) = value.strip_prefix("oci://") else {
        return invalid("policy.releaseLock.uri", "must use oci://");
    };
    let Some((repository, digest_hex)) = rest.rsplit_once("@sha256:") else {
        return invalid("policy.releaseLock.uri", "must end in a SHA-256 OCI digest");
    };
    if repository.is_empty()
        || repository
            .chars()
            .any(|character| matches!(character, '?' | '#'))
        || digest_hex.len() != 64
        || !digest_hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return invalid(
            "policy.releaseLock.uri",
            "is not a canonical OCI digest URI",
        );
    }
    Ok(())
}

fn validate_utc_timestamp(value: &str, field: &'static str) -> Result<(), ContractError> {
    let bytes = value.as_bytes();
    let invalid_shape = bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes.last() != Some(&b'Z')
        || !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
        || !bytes[11..13].iter().all(u8::is_ascii_digit)
        || !bytes[14..16].iter().all(u8::is_ascii_digit)
        || !bytes[17..19].iter().all(u8::is_ascii_digit)
        || (bytes.len() > 20
            && (bytes[19] != b'.'
                || bytes[20..bytes.len() - 1].is_empty()
                || !bytes[20..bytes.len() - 1].iter().all(u8::is_ascii_digit)));
    if invalid_shape {
        return invalid(field, "must be an RFC 3339 UTC timestamp");
    }
    let year = parse_decimal(&bytes[..4]);
    let month = parse_decimal(&bytes[5..7]);
    let day = parse_decimal(&bytes[8..10]);
    let hour = parse_decimal(&bytes[11..13]);
    let minute = parse_decimal(&bytes[14..16]);
    let second = parse_decimal(&bytes[17..19]);
    let leap_year =
        year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let maximum_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap_year => 29,
        2 => 28,
        _ => 0,
    };
    if day == 0 || day > maximum_day || hour > 23 || minute > 59 || second > 59 {
        return invalid(field, "contains an invalid UTC date or time");
    }
    Ok(())
}

fn parse_decimal(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0, |value, byte| value * 10 + u32::from(byte - b'0'))
}

fn validate_manifests(manifests: &[ManifestProposal]) -> Result<(), ContractError> {
    if !(1..=16).contains(&manifests.len()) {
        return invalid("manifests", "must contain between 1 and 16 proposals");
    }
    let mut canonical_uris = HashSet::with_capacity(manifests.len());
    let mut previous_non_result_uri: Option<&str> = None;
    let mut owner_results = 0;
    for (index, manifest) in manifests.iter().enumerate() {
        manifest.validate()?;
        if !canonical_uris.insert(&manifest.canonical_uri) {
            return Err(ContractError::Duplicate {
                field: "manifests.canonicalUri",
            });
        }
        if manifest.role == ManifestRole::OwnerResult {
            owner_results += 1;
            if index + 1 != manifests.len() {
                return invalid("manifests", "OwnerResult must be the final proposal");
            }
        } else {
            if let Some(previous) = previous_non_result_uri
                && previous.as_bytes() > manifest.canonical_uri.as_bytes()
            {
                return invalid(
                    "manifests",
                    "non-OwnerResult proposals must sort by canonicalUri bytes",
                );
            }
            previous_non_result_uri = Some(&manifest.canonical_uri);
        }
    }
    if owner_results != 1 {
        return invalid("manifests", "must contain exactly one OwnerResult");
    }
    Ok(())
}

fn validate_canonical_numbers(value: &Value) -> Result<(), ContractError> {
    match value {
        Value::Number(number) => validate_canonical_number(number)?,
        Value::Array(values) => values.iter().try_for_each(validate_canonical_numbers)?,
        Value::Object(values) => values.values().try_for_each(validate_canonical_numbers)?,
        Value::Null | Value::Bool(_) | Value::String(_) => {}
    }
    Ok(())
}

fn validate_canonical_number(value: &Number) -> Result<(), ContractError> {
    if let Some(integer) = value.as_i64() {
        let minimum = -(MAX_SAFE_JSON_INTEGER as i64);
        if integer < minimum || integer > MAX_SAFE_JSON_INTEGER as i64 {
            return Err(ContractError::UnsupportedNumber);
        }
        return Ok(());
    }
    if let Some(integer) = value.as_u64()
        && integer <= MAX_SAFE_JSON_INTEGER
    {
        return Ok(());
    }
    if value.as_f64().is_some() {
        return Ok(());
    }
    Err(ContractError::UnsupportedNumber)
}

struct UniqueValue;

impl<'de> DeserializeSeed<'de> for UniqueValue {
    type Value = Value;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(UniqueValueVisitor)
    }
}

struct UniqueValueVisitor;

impl<'de> Visitor<'de> for UniqueValueVisitor {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value without duplicate object keys")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
        Ok(Value::Number(Number::from(value)))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
        Ok(Value::Number(Number::from(value)))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| E::custom("non-finite JSON number"))
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
        Ok(Value::String(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
        Ok(Value::String(value))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(Value::Null)
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut values = Vec::new();
        while let Some(value) = sequence.next_element_seed(UniqueValue)? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A>(self, mut object: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut values = Map::new();
        while let Some(key) = object.next_key::<String>()? {
            if values.contains_key(&key) {
                return Err(A::Error::custom(format!("duplicate object key `{key}`")));
            }
            values.insert(key, object.next_value_seed(UniqueValue)?);
        }
        Ok(Value::Object(values))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const DIGEST: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn artifact(uri: &str, media_type: &str) -> ArtifactReference {
        ArtifactReference {
            uri: uri.to_owned(),
            digest: DIGEST.to_owned(),
            media_type: media_type.to_owned(),
            size_bytes: 42,
        }
    }

    fn ballista_attempt_artifact(uri: &str) -> ArtifactReference {
        artifact(uri, BALLISTA_ATTEMPT_MEDIA_TYPE)
    }

    fn valid_candidate() -> PublicationCandidate {
        PublicationCandidate {
            api_version: ARTIFACTS_API_VERSION.to_owned(),
            kind: PUBLICATION_CANDIDATE_KIND.to_owned(),
            snapshot: None,
            owner: PublicationOwner {
                api_version: ML_API_VERSION.to_owned(),
                kind: OwnerKind::TrainingRun,
                namespace: "acme".to_owned(),
                name: "training-run".to_owned(),
                uid: "owner-uid".to_owned(),
                generation: 1,
            },
            execution_digest: DIGEST.to_owned(),
            policy: PublicationPolicy {
                name: "default".to_owned(),
                uid: "policy-uid".to_owned(),
                generation: 1,
                digest: DIGEST.to_owned(),
                release_lock: ReleaseLockReference {
                    uri: format!("oci://registry.example/release-lock@{DIGEST}"),
                    digest: DIGEST.to_owned(),
                },
            },
            workflow: PublicationWorkflow {
                name: "training-workflow".to_owned(),
                uid: "workflow-uid".to_owned(),
                recovery_ordinal: 0,
            },
            attempt: PublicationAttempt {
                producer_step: "verify-and-propose".to_owned(),
                retry_ordinal: 0,
                pod_uid: "pod-uid".to_owned(),
            },
            ballista: PublicationBallistaEvidence {
                disposition: CleanDisposition::Clean,
                cluster_uid: "cluster-uid".to_owned(),
                attempt_records: vec![ballista_attempt_artifact(
                    "s3://artifacts/attempts/workflow/queries/query-1/ballista-attempt.json",
                )],
            },
            manifests: vec![
                ManifestProposal {
                    role: ManifestRole::ModelBundle,
                    body: artifact(
                        "s3://artifacts/attempts/workflow/model.json",
                        "application/vnd.prokrust.model.v1+json",
                    ),
                    canonical_uri: "s3://artifacts/models/owner/digest/manifest.json".to_owned(),
                },
                ManifestProposal {
                    role: ManifestRole::OwnerResult,
                    body: artifact(
                        "s3://artifacts/attempts/workflow/result.json",
                        "application/vnd.prokrust.training-result.v1+json",
                    ),
                    canonical_uri: "s3://artifacts/runs/training/owner/result.json".to_owned(),
                },
            ],
            verified_objects_digest: DIGEST.to_owned(),
            candidate_created_at: "2026-07-26T12:00:00Z".to_owned(),
        }
    }

    #[test]
    fn snapshot_root_survives_execution_gc_but_rejects_substituted_provenance() {
        let mut candidate = valid_candidate();
        candidate.owner.kind = OwnerKind::SnapshotBuild;
        candidate.owner.api_version = DATA_API_VERSION.into();
        candidate.manifests[0].role = ManifestRole::TableSnapshot;
        candidate.manifests[0].body.media_type = TABLE_SNAPSHOT_MEDIA_TYPE.into();
        candidate.manifests[0].body.uri = "s3://artifacts/attempts/workflow/table.json".into();
        candidate.manifests[0].canonical_uri =
            "s3://artifacts/tables/snapshot/manifest.json".into();
        candidate.manifests[1].canonical_uri = "s3://artifacts/tables/snapshot/result.json".into();
        candidate.manifests[1].body.media_type =
            "application/vnd.prokrust.table-snapshot-result.v1+json".into();
        let target = SnapshotPublicationTarget {
            snapshot: PublicationOwner {
                kind: OwnerKind::TableSnapshot,
                uid: "snapshot-uid".into(),
                ..candidate.owner.clone()
            },
            data_request_digest: DIGEST.into(),
            data_identity: DIGEST.into(),
            source_resolution: Some(artifact(
                "s3://artifacts/snapshot/source-resolution.json",
                "application/json",
            )),
            staged_inputs: None,
        };
        candidate.snapshot = Some(target.clone());
        let result_manifest = &candidate.manifests[1];
        let mut result = result_manifest.body.clone();
        result.uri = result_manifest.canonical_uri.clone();
        let root = SnapshotPublicationRoot {
            api_version: ARTIFACTS_API_VERSION.into(),
            kind: SNAPSHOT_PUBLICATION_KIND.into(),
            target,
            build: candidate.owner.clone(),
            execution_digest: candidate.execution_digest.clone(),
            policy: candidate.policy.clone(),
            workflow: candidate.workflow.clone(),
            artifact_digest: result.digest.clone(),
            result,
            provenance: artifact(
                "s3://artifacts/attempts/workflow/candidate.json",
                "application/json",
            ),
            committed_at: "2026-07-26T12:00:00Z".into(),
        };
        root.verify_candidate(&candidate).unwrap();

        // OwnerResult schema versions bind the snapshot manifest version. Keep
        // both table generations and the existing graph generation readable.
        for (kind, role, result_media, manifest_media) in [
            (
                OwnerKind::TableSnapshot,
                ManifestRole::TableSnapshot,
                "application/vnd.prokrust.table-snapshot-result.v1+json",
                TABLE_SNAPSHOT_MEDIA_TYPE,
            ),
            (
                OwnerKind::TableSnapshot,
                ManifestRole::TableSnapshot,
                "application/vnd.prokrust.table-snapshot-result.v2+json",
                TABLE_SNAPSHOT_V2_MEDIA_TYPE,
            ),
            (
                OwnerKind::GraphSnapshot,
                ManifestRole::GraphSnapshot,
                "application/vnd.prokrust.graph-snapshot-result.v1+json",
                GRAPH_SNAPSHOT_MEDIA_TYPE,
            ),
        ] {
            let mut accepted = root.clone();
            accepted.target.snapshot.kind = kind;
            if accepted.target.snapshot.kind == OwnerKind::GraphSnapshot {
                accepted.target.data_identity = accepted.target.data_request_digest.clone();
                accepted.target.source_resolution = None;
            }
            accepted.result.media_type = result_media.into();
            let mut matching = candidate.clone();
            matching.snapshot = Some(accepted.target.clone());
            matching.manifests[0].role = role;
            matching.manifests[0].body.media_type = manifest_media.into();
            matching.manifests[1].body.media_type = result_media.into();
            let encoded = canonical_json(&serde_json::to_value(&accepted).unwrap()).unwrap();
            let decoded: SnapshotPublicationRoot = serde_json::from_slice(&encoded).unwrap();
            decoded.validate().unwrap();
            decoded.verify_candidate(&matching).unwrap();

            let mut wrong_manifest = matching.clone();
            wrong_manifest.manifests[0].body.media_type = match manifest_media {
                TABLE_SNAPSHOT_MEDIA_TYPE => TABLE_SNAPSHOT_V2_MEDIA_TYPE,
                _ => TABLE_SNAPSHOT_MEDIA_TYPE,
            }
            .into();
            assert!(decoded.verify_candidate(&wrong_manifest).is_err());
            let mut wrong_role = matching.clone();
            wrong_role.manifests[0].role = match role {
                ManifestRole::TableSnapshot => ManifestRole::GraphSnapshot,
                _ => ManifestRole::TableSnapshot,
            };
            assert!(decoded.verify_candidate(&wrong_role).is_err());
            let mut wrong_result = matching.clone();
            wrong_result.manifests[1].body.media_type = "application/json".into();
            assert!(decoded.verify_candidate(&wrong_result).is_err());
            let mut wrong_digest = matching.clone();
            wrong_digest.manifests[1].body.digest = format!("sha256:{}", "b".repeat(64));
            assert!(decoded.verify_candidate(&wrong_digest).is_err());
            let mut extra_snapshot = matching.clone();
            let mut duplicate = extra_snapshot.manifests[0].clone();
            duplicate.canonical_uri.push_str("-duplicate");
            extra_snapshot.manifests.insert(1, duplicate);
            assert!(decoded.verify_candidate(&extra_snapshot).is_err());
        }
        for result_media in [
            "application/vnd.prokrust.table-snapshot-result.v3+json",
            "application/vnd.prokrust.graph-snapshot-result.v1+json",
            "application/json",
        ] {
            let mut rejected = root.clone();
            rejected.result.media_type = result_media.into();
            assert!(rejected.validate().is_err());
        }
        let mut graph = root.clone();
        graph.target.snapshot.kind = OwnerKind::GraphSnapshot;
        graph.target.data_identity = graph.target.data_request_digest.clone();
        graph.target.source_resolution = None;
        for result_media in [
            "application/vnd.prokrust.table-snapshot-result.v2+json",
            "application/vnd.prokrust.graph-snapshot-result.v2+json",
        ] {
            graph.result.media_type = result_media.into();
            assert!(graph.validate().is_err());
        }
        for field in ["snapshot", "build", "workflow", "policy", "result"] {
            let mut changed = candidate.clone();
            match field {
                "snapshot" => {
                    changed.snapshot.as_mut().unwrap().snapshot.uid = "different-snapshot".into()
                }
                "build" => changed.owner.uid = "different-build".into(),
                "workflow" => changed.workflow.uid = "different-workflow".into(),
                "policy" => changed.policy.uid = "different-policy".into(),
                _ => changed.manifests[1].body.size_bytes += 1,
            }
            assert!(
                root.verify_candidate(&changed).is_err(),
                "accepted substituted {field}"
            );
        }
        let mut missing = candidate.clone();
        missing.snapshot = None;
        assert!(missing.validate().is_err());
        let mut cross_namespace = candidate;
        cross_namespace
            .snapshot
            .as_mut()
            .unwrap()
            .snapshot
            .namespace = "other".into();
        assert!(cross_namespace.validate().is_err());
    }

    #[test]
    fn artifact_reference_validates_wire_constraints() {
        artifact(
            "s3://valid-bucket/path/to/manifest.json",
            "application/json; charset=utf-8",
        )
        .validate()
        .unwrap();

        for uri in [
            "https://valid-bucket/path",
            "s3://ab/path",
            "s3://Valid-bucket/path",
            "s3://valid-bucket//path",
            "s3://valid-bucket/../path",
            "s3://valid-bucket/path?query",
        ] {
            assert!(
                artifact(uri, "application/json").validate().is_err(),
                "{uri}"
            );
        }
        let mut reference = artifact("s3://valid-bucket/path", "application/json");
        reference.digest = format!("sha256:{}", "A".repeat(64));
        assert!(reference.validate().is_err());
        reference.digest = DIGEST.to_owned();
        reference.size_bytes = MAX_SAFE_JSON_INTEGER + 1;
        assert!(reference.validate().is_err());
    }

    #[test]
    fn canonical_json_sorts_utf16_and_preserves_strings() {
        let value = json!({"\u{e000}": 1, "\u{1f600}": 2, "a": [null, true, "é"]});
        assert_eq!(
            canonical_json(&value).unwrap(),
            "{\"a\":[null,true,\"é\"],\"😀\":2,\"\":1}".as_bytes()
        );
    }

    #[test]
    fn canonical_json_rejects_duplicate_keys_and_unsafe_integers() {
        assert!(canonical_json_from_slice(br#"{"a":1,"a":2}"#).is_err());
        assert_eq!(
            canonical_json(&json!(9_007_199_254_740_992_u64)).unwrap_err(),
            ContractError::UnsupportedNumber
        );
        assert_eq!(
            canonical_json(&json!(-9_007_199_254_740_992_i64)).unwrap_err(),
            ContractError::UnsupportedNumber
        );
    }

    #[test]
    fn canonical_json_uses_rfc_8785_number_serialization() {
        assert_eq!(
            canonical_json_from_slice(b"[333333333.33333329,1E30,4.50,2e-3,1e-27]").unwrap(),
            b"[333333333.3333333,1e+30,4.5,0.002,1e-27]"
        );
    }

    #[test]
    fn canonical_digest_has_contract_prefix() {
        assert_eq!(
            canonical_sha256(&json!({})).unwrap(),
            "sha256:44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"
        );
    }

    #[test]
    fn canonical_json_and_digest_wrappers_are_strict_and_round_trip() {
        let canonical = CanonicalJson::from_slice(r#"{"z":0,"a":"é"}"#.as_bytes()).unwrap();
        assert_eq!(canonical.as_bytes(), r#"{"a":"é","z":0}"#.as_bytes());
        assert_eq!(
            canonical.digest().to_string(),
            "sha256:00a8f7276186277fe8c5732bb29fa49bb271d59c2aeac7f9cd52ec2b3f6f5506"
        );

        let serialized = serde_json::to_string(&canonical.digest()).unwrap();
        assert_eq!(
            serialized,
            "\"sha256:00a8f7276186277fe8c5732bb29fa49bb271d59c2aeac7f9cd52ec2b3f6f5506\""
        );
        let round_trip: Sha256Digest = serde_json::from_str(&serialized).unwrap();
        assert_eq!(round_trip, canonical.digest());
        assert_eq!(round_trip.as_bytes().len(), 32);

        assert!(
            "sha256:00A8F7276186277FE8C5732BB29FA49BB271D59C2AEAC7F9CD52EC2B3F6F5506"
                .parse::<Sha256Digest>()
                .is_err()
        );
        assert!(CanonicalJson::from_slice(br#"{"a":1,"a":2}"#).is_err());
    }

    #[test]
    fn candidate_rejects_duplicate_attempt_records_and_manifests() {
        let mut candidate = valid_candidate();
        candidate.validate().unwrap();

        candidate
            .ballista
            .attempt_records
            .push(candidate.ballista.attempt_records[0].clone());
        assert!(matches!(
            candidate.validate(),
            Err(ContractError::Duplicate {
                field: "ballista.attemptRecords"
            })
        ));

        candidate.ballista.attempt_records.pop();
        candidate
            .manifests
            .insert(1, candidate.manifests[0].clone());
        assert!(matches!(
            candidate.validate(),
            Err(ContractError::Duplicate {
                field: "manifests.canonicalUri"
            })
        ));
    }

    #[test]
    fn utc_timestamp_rejects_invalid_calendar_values() {
        for value in [
            "2026-02-29T12:00:00Z",
            "2026-01-01T24:00:00Z",
            "2026-01-01T12:60:00Z",
            "2026-01-01T12:00:00+00:00",
        ] {
            assert!(
                validate_utc_timestamp(value, "timestamp").is_err(),
                "{value}"
            );
        }
        validate_utc_timestamp("2024-02-29T23:59:59.123Z", "timestamp").unwrap();
    }
}
