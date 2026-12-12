use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};

use crate::{
    ARTIFACTS_API_VERSION, ArtifactReference, ContractError, MAX_SAFE_JSON_INTEGER,
    SOURCES_API_VERSION, Sha256Digest, Validate, validate_sha256_digest,
};

pub const PHYSICAL_SCHEMA_FORMAT_VERSION: &str = "prokrust.physical-schema/v1";
pub const PHYSICAL_SCHEMA_V2_FORMAT_VERSION: &str = "prokrust.physical-schema/v2";
pub const PHYSICAL_SCHEMA_V2_MEDIA_TYPE: &str = "application/vnd.prokrust.physical-schema.v2+json";
pub const TABLE_SNAPSHOT_MEDIA_TYPE: &str = "application/vnd.prokrust.table-snapshot.v1+json";
pub const TABLE_V2_FORMAT_VERSION: &str = "prokrust.table/v2";
pub const TABLE_SNAPSHOT_V2_MEDIA_TYPE: &str = "application/vnd.prokrust.table-snapshot.v2+json";
pub const GRAPH_SNAPSHOT_MEDIA_TYPE: &str = "application/vnd.prokrust.graph-snapshot.v2+json";
pub const MAX_CONDITIONS: usize = 8;
pub const MAX_DIAGNOSTICS: usize = 32;

fn invalid<T>(field: &'static str, reason: &'static str) -> Result<T, ContractError> {
    Err(ContractError::InvalidField { field, reason })
}

fn bounded(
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

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Int64Decimal(i64);

impl Int64Decimal {
    pub const fn new(value: i64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> i64 {
        self.0
    }
}

impl fmt::Display for Int64Decimal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl FromStr for Int64Decimal {
    type Err = ContractError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if !is_canonical_signed_decimal(value) {
            return invalid("int64-decimal", "must be a canonical signed decimal string");
        }
        value
            .parse::<i64>()
            .map(Self)
            .map_err(|_| ContractError::InvalidField {
                field: "int64-decimal",
                reason: "must fit signed 64-bit range",
            })
    }
}

impl Serialize for Int64Decimal {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Int64Decimal {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Uint64Decimal(u64);

impl Uint64Decimal {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for Uint64Decimal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl FromStr for Uint64Decimal {
    type Err = ContractError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if !is_canonical_unsigned_decimal(value) {
            return invalid(
                "uint64-decimal",
                "must be a canonical unsigned decimal string",
            );
        }
        value
            .parse::<u64>()
            .map(Self)
            .map_err(|_| ContractError::InvalidField {
                field: "uint64-decimal",
                reason: "must fit unsigned 64-bit range",
            })
    }
}

impl Serialize for Uint64Decimal {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Uint64Decimal {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

fn is_canonical_signed_decimal(value: &str) -> bool {
    value == "0"
        || value
            .strip_prefix('-')
            .is_some_and(is_canonical_positive_decimal)
        || is_canonical_positive_decimal(value)
}

fn is_canonical_unsigned_decimal(value: &str) -> bool {
    value == "0" || is_canonical_positive_decimal(value)
}

fn is_canonical_positive_decimal(value: &str) -> bool {
    !value.is_empty()
        && value.as_bytes()[0].is_ascii_digit()
        && value.as_bytes()[0] != b'0'
        && value.bytes().all(|byte| byte.is_ascii_digit())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FiniteFloat64(f64);

impl FiniteFloat64 {
    pub fn new(value: f64) -> Result<Self, ContractError> {
        if value.is_finite() {
            Ok(Self(value))
        } else {
            invalid("Float64", "must be finite")
        }
    }

    pub const fn get(self) -> f64 {
        self.0
    }

    pub const fn bits(self) -> u64 {
        self.0.to_bits()
    }
}

impl Serialize for FiniteFloat64 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&format!("{:016x}", self.bits()))
    }
}

impl<'de> Deserialize<'de> for FiniteFloat64 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        if value.len() != 16
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(serde::de::Error::custom(
                "Float64 must be 16 lowercase hexadecimal digits",
            ));
        }
        let bits = u64::from_str_radix(&value, 16).map_err(serde::de::Error::custom)?;
        Self::new(f64::from_bits(bits)).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum PhysicalType {
    Boolean,
    Int64,
    Float64,
    Utf8,
    TimestampNanosecondUtc,
    ListBoolean,
    ListInt64,
    ListUtf8,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "physicalType", content = "value", deny_unknown_fields)]
pub enum PhysicalScalar {
    Boolean(bool),
    Int64(Int64Decimal),
    Float64(FiniteFloat64),
    Utf8(String),
    TimestampNanosecondUtc(Int64Decimal),
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(tag = "physicalType", content = "value", deny_unknown_fields)]
pub enum IdentityKey {
    Int64(Int64Decimal),
    Utf8(String),
}

pub fn compare_raw_utf8(left: &str, right: &str) -> Ordering {
    left.as_bytes().cmp(right.as_bytes())
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct UtcNanoseconds(i64);

impl UtcNanoseconds {
    pub const fn new(value: i64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> i64 {
        self.0
    }

    pub fn from_rfc3339(value: &str) -> Result<Self, ContractError> {
        let bytes = value.as_bytes();
        if bytes.len() < 20
            || bytes[4] != b'-'
            || bytes[7] != b'-'
            || bytes[10] != b'T'
            || bytes[13] != b':'
            || bytes[16] != b':'
            || bytes.last() != Some(&b'Z')
        {
            return invalid("timestamp", "must be an RFC 3339 UTC timestamp");
        }
        let year = parse_digits(&bytes[..4])? as i64;
        let month = parse_digits(&bytes[5..7])? as i64;
        let day = parse_digits(&bytes[8..10])? as i64;
        let hour = parse_digits(&bytes[11..13])? as i64;
        let minute = parse_digits(&bytes[14..16])? as i64;
        let second = parse_digits(&bytes[17..19])? as i64;
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let max_day = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => 0,
        };
        if !(1..=max_day).contains(&day) || hour > 23 || minute > 59 || second > 59 {
            return invalid("timestamp", "contains an invalid UTC date or time");
        }
        let fraction = match bytes.len() {
            20 => 0,
            21..=30 if bytes[19] == b'.' => {
                let digits = &bytes[20..bytes.len() - 1];
                if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
                    return invalid("timestamp", "contains an invalid fractional second");
                }
                let value = parse_digits(digits)? as i64;
                value * 10_i64.pow((9 - digits.len()) as u32)
            }
            _ => return invalid("timestamp", "fraction must contain at most nine digits"),
        };
        let days = days_from_civil(year, month, day);
        let seconds = days
            .checked_mul(86_400)
            .and_then(|value| value.checked_add(hour * 3_600 + minute * 60 + second))
            .ok_or(ContractError::InvalidField {
                field: "timestamp",
                reason: "is outside signed Unix-nanosecond range",
            })?;
        seconds
            .checked_mul(1_000_000_000)
            .and_then(|value| value.checked_add(fraction))
            .map(Self)
            .ok_or(ContractError::InvalidField {
                field: "timestamp",
                reason: "is outside signed Unix-nanosecond range",
            })
    }
}

fn parse_digits(bytes: &[u8]) -> Result<u32, ContractError> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return invalid("timestamp", "contains non-decimal date components");
    }
    Ok(bytes
        .iter()
        .fold(0_u32, |value, byte| value * 10 + u32::from(byte - b'0')))
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct UtcTimestamp {
    text: String,
    unix_nanoseconds: UtcNanoseconds,
}

impl UtcTimestamp {
    pub fn parse(value: &str) -> Result<Self, ContractError> {
        Ok(Self {
            text: value.to_owned(),
            unix_nanoseconds: UtcNanoseconds::from_rfc3339(value)?,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub const fn unix_nanoseconds(&self) -> UtcNanoseconds {
        self.unix_nanoseconds
    }
}

impl Serialize for UtcTimestamp {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.text)
    }
}

impl<'de> Deserialize<'de> for UtcTimestamp {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MediaType(String);

impl MediaType {
    pub fn parse(value: &str) -> Result<Self, ContractError> {
        crate::validate_media_type(value)?;
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for MediaType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for MediaType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ErrorCode(String);

impl ErrorCode {
    pub fn parse(value: &str) -> Result<Self, ContractError> {
        crate::validate_error_code(value)?;
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for ErrorCode {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ErrorCode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ProcessExitCode {
    Success = 0,
    InvalidInput = 20,
    Unsupported = 21,
    Incompatible = 22,
    Corrupt = 23,
    Transient = 30,
    Capacity = 31,
    BallistaAmbiguous = 32,
    Cancelled = 33,
    Internal = 70,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExitCodeDescriptor {
    pub exit_code: ProcessExitCode,
    pub code: &'static str,
    pub meaning: &'static str,
    pub retryable: bool,
}

pub const PROCESS_EXIT_CATALOG: [ExitCodeDescriptor; 10] = [
    ExitCodeDescriptor {
        exit_code: ProcessExitCode::Success,
        code: "SUCCESS",
        meaning: "operation succeeded",
        retryable: false,
    },
    ExitCodeDescriptor {
        exit_code: ProcessExitCode::InvalidInput,
        code: "INVALID_INPUT",
        meaning: "invalid immutable input or spec",
        retryable: false,
    },
    ExitCodeDescriptor {
        exit_code: ProcessExitCode::Unsupported,
        code: "UNSUPPORTED",
        meaning: "unsupported contract, feature, or size",
        retryable: false,
    },
    ExitCodeDescriptor {
        exit_code: ProcessExitCode::Incompatible,
        code: "INCOMPATIBLE",
        meaning: "version or identity incompatibility",
        retryable: false,
    },
    ExitCodeDescriptor {
        exit_code: ProcessExitCode::Corrupt,
        code: "CORRUPT",
        meaning: "corrupt artifact or invariant failure",
        retryable: false,
    },
    ExitCodeDescriptor {
        exit_code: ProcessExitCode::Transient,
        code: "TRANSIENT",
        meaning: "transient dependency failure before uncertain work",
        retryable: true,
    },
    ExitCodeDescriptor {
        exit_code: ProcessExitCode::Capacity,
        code: "CAPACITY",
        meaning: "temporary admitted-capacity exhaustion",
        retryable: true,
    },
    ExitCodeDescriptor {
        exit_code: ProcessExitCode::BallistaAmbiguous,
        code: "BALLISTA_AMBIGUOUS",
        meaning: "Ballista completion is ambiguous",
        retryable: false,
    },
    ExitCodeDescriptor {
        exit_code: ProcessExitCode::Cancelled,
        code: "CANCELLED",
        meaning: "cancellation observed",
        retryable: false,
    },
    ExitCodeDescriptor {
        exit_code: ProcessExitCode::Internal,
        code: "INTERNAL",
        meaning: "internal defect or uncategorized failure",
        retryable: false,
    },
];

impl TryFrom<u8> for ProcessExitCode {
    type Error = ContractError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Success),
            20 => Ok(Self::InvalidInput),
            21 => Ok(Self::Unsupported),
            22 => Ok(Self::Incompatible),
            23 => Ok(Self::Corrupt),
            30 => Ok(Self::Transient),
            31 => Ok(Self::Capacity),
            32 => Ok(Self::BallistaAmbiguous),
            33 => Ok(Self::Cancelled),
            70 => Ok(Self::Internal),
            _ => invalid("exitCode", "is not assigned by the runtime ABI"),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContractDiagnostic {
    pub severity: DiagnosticSeverity,
    pub code: ErrorCode,
    pub message: String,
    pub field: Option<String>,
}

impl Validate for ContractDiagnostic {
    fn validate(&self) -> Result<(), ContractError> {
        bounded(&self.message, 1, 2048, "diagnostic.message")?;
        if let Some(field) = &self.field {
            bounded(field, 1, 512, "diagnostic.field")?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ConditionStatus {
    #[serde(rename = "True")]
    True,
    #[serde(rename = "False")]
    False,
    #[serde(rename = "Unknown")]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContractCondition {
    #[serde(rename = "type")]
    pub type_: String,
    pub status: ConditionStatus,
    pub reason: String,
    pub observed_generation: u64,
    pub last_transition_time: UtcTimestamp,
    pub message: String,
}

impl Validate for ContractCondition {
    fn validate(&self) -> Result<(), ContractError> {
        bounded(&self.type_, 1, 64, "condition.type")?;
        bounded(&self.reason, 1, 128, "condition.reason")?;
        if self.observed_generation > MAX_SAFE_JSON_INTEGER {
            return invalid("condition.observedGeneration", "must be at most 2^53-1");
        }
        bounded(&self.message, 0, 2048, "condition.message")
    }
}

pub fn validate_bounded_conditions(conditions: &[ContractCondition]) -> Result<(), ContractError> {
    if conditions.len() > MAX_CONDITIONS {
        return invalid("conditions", "must contain at most eight entries");
    }
    let mut types = HashSet::with_capacity(conditions.len());
    for condition in conditions {
        condition.validate()?;
        if !types.insert(&condition.type_) {
            return Err(ContractError::Duplicate {
                field: "conditions.type",
            });
        }
    }
    Ok(())
}

pub fn digest_prefix(digest: Sha256Digest, length: usize) -> Result<String, ContractError> {
    if !(8..=64).contains(&length) {
        return invalid("digestPrefix", "length must be between 8 and 64");
    }
    Ok(digest.to_string()["sha256:".len()..][..length].to_owned())
}

pub fn deterministic_digest_name(
    prefix: &str,
    digest: Sha256Digest,
    digest_length: usize,
) -> Result<String, ContractError> {
    if prefix.is_empty()
        || prefix.len() > 54
        || !prefix
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        || prefix.starts_with('-')
        || prefix.ends_with('-')
    {
        return invalid("namePrefix", "must be a lowercase DNS-label prefix");
    }
    let name = format!("{prefix}-{}", digest_prefix(digest, digest_length)?);
    if name.len() > 63 {
        return invalid("name", "must fit a Kubernetes DNS label");
    }
    Ok(name)
}

pub fn semantic_resource_digest(resource: &Value) -> Result<Sha256Digest, ContractError> {
    let object = resource.as_object().ok_or(ContractError::InvalidField {
        field: "resource",
        reason: "must be a JSON object",
    })?;
    let metadata =
        object
            .get("metadata")
            .and_then(Value::as_object)
            .ok_or(ContractError::InvalidField {
                field: "resource.metadata",
                reason: "must be a JSON object",
            })?;
    let semantic = json!({
        "apiVersion": object.get("apiVersion").ok_or(ContractError::InvalidField {
            field: "resource.apiVersion",
            reason: "is required",
        })?,
        "kind": object.get("kind").ok_or(ContractError::InvalidField {
            field: "resource.kind",
            reason: "is required",
        })?,
        "namespace": metadata.get("namespace").ok_or(ContractError::InvalidField {
            field: "resource.metadata.namespace",
            reason: "is required",
        })?,
        "spec": object.get("spec").ok_or(ContractError::InvalidField {
            field: "resource.spec",
            reason: "is required",
        })?,
    });
    Ok(crate::CanonicalJson::from_value(&semantic)?.digest())
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PinnedResourceIdentity {
    pub api_version: String,
    pub kind: String,
    pub namespace: String,
    pub name: String,
    pub uid: String,
    pub generation: u64,
    pub semantic_digest: Sha256Digest,
}

impl Validate for PinnedResourceIdentity {
    fn validate(&self) -> Result<(), ContractError> {
        if Some(self.api_version.as_str()) != crate::resource_api_version(&self.kind) {
            return invalid("identity.apiVersion", "has an unsupported version");
        }
        self.validate_fields()
    }
}

impl PinnedResourceIdentity {
    fn validate_fields(&self) -> Result<(), ContractError> {
        bounded(&self.kind, 1, 63, "identity.kind")?;
        bounded(&self.namespace, 1, 63, "identity.namespace")?;
        bounded(&self.name, 1, 253, "identity.name")?;
        bounded(&self.uid, 1, 128, "identity.uid")?;
        if !(1..=MAX_SAFE_JSON_INTEGER).contains(&self.generation) {
            return invalid("identity.generation", "must be between 1 and 2^53-1");
        }
        Ok(())
    }

    /// Only provider connection pins may use an external registered GVK. The
    /// execution grant supplies the exact expected identity; this checks syntax.
    fn validate_connector(&self) -> Result<(), ContractError> {
        let Some((group, version)) = self.api_version.split_once('/') else {
            return invalid(
                "identity.apiVersion",
                "requires explicit provider group/version",
            );
        };
        if matches!(
            group,
            crate::DATA_API_GROUP | crate::ML_API_GROUP | crate::PLATFORM_API_GROUP
        ) || group.len() > 253
            || version.is_empty()
            || version.len() > 63
            || !group.split('.').all(|part| {
                !part.is_empty()
                    && part.len() <= 63
                    && part.as_bytes()[0].is_ascii_alphanumeric()
                    && part.as_bytes()[part.len() - 1].is_ascii_alphanumeric()
                    && part
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            })
            || !version
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return invalid("identity.apiVersion", "invalid provider group/version");
        }
        self.validate_fields()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ManifestKind {
    TableSnapshot,
    GraphSnapshot,
    QueryDefinition,
    TrainingInput,
    TrainingResult,
    Model,
    PredictionInput,
    PredictionResult,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeDependencies {
    pub ballista: Option<String>,
    pub datafusion: Option<String>,
    pub arrow: Option<String>,
    pub parquet: Option<String>,
    pub object_store: Option<String>,
    pub burn: Option<String>,
    pub ballista_upstream_commit: Option<String>,
    pub ballista_configuration_digest: Option<Sha256Digest>,
    pub scheduler_image_digest: Option<Sha256Digest>,
    pub executor_image_digest: Option<Sha256Digest>,
}

impl Validate for RuntimeDependencies {
    fn validate(&self) -> Result<(), ContractError> {
        for version in [
            &self.ballista,
            &self.datafusion,
            &self.arrow,
            &self.parquet,
            &self.object_store,
            &self.burn,
        ]
        .into_iter()
        .flatten()
        {
            let mut components = version.split('.');
            if components.clone().count() != 3
                || components.any(|component| {
                    component.is_empty() || !component.bytes().all(|byte| byte.is_ascii_digit())
                })
            {
                return invalid(
                    "manifest.producer.runtimeDependencies",
                    "crate versions must use numeric major.minor.patch form",
                );
            }
        }
        if self
            .ballista_upstream_commit
            .as_ref()
            .is_some_and(|commit| {
                !(7..=40).contains(&commit.len())
                    || !commit
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
            })
        {
            return invalid(
                "manifest.producer.runtimeDependencies.ballistaUpstreamCommit",
                "must be a 7-40 character lowercase hexadecimal commit",
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestProducer {
    pub component: String,
    pub image_digest: Sha256Digest,
    pub version: String,
    pub release_lock_digest: Sha256Digest,
    pub runtime_dependencies: RuntimeDependencies,
}

impl Validate for ManifestProducer {
    fn validate(&self) -> Result<(), ContractError> {
        if !(1..=128).contains(&self.component.len())
            || !self.component.starts_with("prokrust-")
            || self.component.len() == "prokrust-".len()
            || !self
                .component
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return invalid(
                "manifest.producer.component",
                "must identify a prokrust component",
            );
        }
        if self.version.len() > 128 || semver::Version::parse(&self.version).is_err() {
            return invalid(
                "manifest.producer.version",
                "must be a semantic version of at most 128 characters",
            );
        }
        self.runtime_dependencies.validate()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestArtifactStore {
    pub store: PinnedResourceIdentity,
    pub connection: PinnedResourceIdentity,
    pub bucket: String,
    pub prefix: String,
    pub endpoint_policy_id: Option<String>,
}

impl Validate for ManifestArtifactStore {
    fn validate(&self) -> Result<(), ContractError> {
        self.store.validate()?;
        self.connection.validate()?;
        if self.connection.kind != "ArtifactStore" {
            return invalid(
                "manifest.artifactStore.connection.kind",
                "must be ArtifactStore",
            );
        }
        crate::validate_bucket(&self.bucket, "manifest.artifactStore.bucket")?;
        bounded(&self.prefix, 1, 1024, "manifest.artifactStore.prefix")?;
        crate::validate_s3_key(&self.prefix, "manifest.artifactStore.prefix")?;
        if !self.prefix.ends_with('/') {
            return invalid("manifest.artifactStore.prefix", "must end with a slash");
        }
        if let Some(endpoint_policy_id) = &self.endpoint_policy_id {
            bounded(
                endpoint_policy_id,
                0,
                128,
                "manifest.artifactStore.endpointPolicyId",
            )?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestObject {
    pub relative_path: String,
    pub uri: String,
    pub size_bytes: u64,
    pub sha256: Sha256Digest,
    pub media_type: MediaType,
    pub row_count: Option<u64>,
    pub schema_digest: Option<Sha256Digest>,
}

impl Validate for ManifestObject {
    fn validate(&self) -> Result<(), ContractError> {
        bounded(&self.relative_path, 1, 1024, "manifest.object.relativePath")?;
        crate::validate_s3_key(&self.relative_path, "manifest.object.relativePath")?;
        crate::validate_object_storage_uri(&self.uri, "manifest.object.uri")?;
        if self.size_bytes > MAX_SAFE_JSON_INTEGER
            || self
                .row_count
                .is_some_and(|row_count| row_count > MAX_SAFE_JSON_INTEGER)
        {
            return invalid(
                "manifest.object",
                "sizeBytes and rowCount must be safe nonnegative JSON integers",
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestEnvelope<C, S> {
    pub api_version: String,
    pub kind: ManifestKind,
    pub created_at: UtcTimestamp,
    pub producer: ManifestProducer,
    pub artifact_store: ManifestArtifactStore,
    pub inputs: Vec<ArtifactReference>,
    pub objects: Vec<ManifestObject>,
    pub contract: C,
    pub summary: S,
}

impl<C, S> Validate for ManifestEnvelope<C, S>
where
    C: Validate,
    S: Validate,
{
    fn validate(&self) -> Result<(), ContractError> {
        if self.api_version != ARTIFACTS_API_VERSION {
            return invalid("manifest.apiVersion", "has an unsupported version");
        }
        if self.inputs.len() > 1024 || self.objects.len() > 1_000_000 {
            return invalid("manifest", "contains too many inputs or objects");
        }
        self.producer.validate()?;
        self.artifact_store.validate()?;
        self.inputs.iter().try_for_each(Validate::validate)?;
        let mut previous: Option<&str> = None;
        for object in &self.objects {
            object.validate()?;
            if previous.is_some_and(|value| value.as_bytes() >= object.relative_path.as_bytes()) {
                return invalid(
                    "manifest.objects",
                    "must sort unique relativePath values by raw UTF-8 bytes",
                );
            }
            previous = Some(&object.relative_path);
        }
        self.contract.validate()?;
        self.summary.validate()
    }
}

pub type FrozenInput<C, S> = ManifestEnvelope<C, S>;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceChecksums {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crc32: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crc32c: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum_type: Option<ChecksumType>,
}

impl Validate for SourceChecksums {
    fn validate(&self) -> Result<(), ContractError> {
        for value in [&self.crc32, &self.crc32c, &self.sha1, &self.sha256]
            .into_iter()
            .flatten()
        {
            bounded(value, 0, 128, "sourceObject.checksum")?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ChecksumType {
    #[serde(rename = "COMPOSITE")]
    Composite,
    #[serde(rename = "FULL_OBJECT")]
    FullObject,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceObject {
    pub key: String,
    pub version_id: Option<String>,
    pub size_bytes: u64,
    pub etag: String,
    pub last_modified: UtcTimestamp,
    pub checksums: SourceChecksums,
}

impl Validate for SourceObject {
    fn validate(&self) -> Result<(), ContractError> {
        bounded(&self.key, 1, 1024, "sourceObject.key")?;
        crate::validate_s3_key(&self.key, "sourceObject.key")?;
        if let Some(version_id) = &self.version_id {
            bounded(version_id, 1, 1024, "sourceObject.versionId")?;
            if version_id == "null" {
                return invalid(
                    "sourceObject.versionId",
                    "mutable null version must use conditional object identity",
                );
            }
        }
        if self.size_bytes > MAX_SAFE_JSON_INTEGER {
            return invalid("sourceObject.sizeBytes", "must be at most 2^53-1");
        }
        bounded(&self.etag, 1, 256, "sourceObject.etag")?;
        self.checksums.validate()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExternalS3Object {
    pub key: String,
    pub version_id: Option<String>,
    pub etag: Option<String>,
    pub size_bytes: u64,
    pub sha256: Sha256Digest,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExternalSourceManifest {
    pub api_version: String,
    pub kind: String,
    pub table_semantic_digest: Sha256Digest,
    pub connection_semantic_digest: Sha256Digest,
    pub objects: Vec<ExternalS3Object>,
}

impl Validate for ExternalSourceManifest {
    fn validate(&self) -> Result<(), ContractError> {
        if !matches!(
            self.api_version.as_str(),
            SOURCES_API_VERSION | crate::SOURCES_V2_API_VERSION
        ) || self.kind != "S3ObjectManifest"
        {
            return invalid(
                "externalSourceManifest",
                "has an unsupported version or kind",
            );
        }
        if !(1..=10_000_000).contains(&self.objects.len()) {
            return invalid(
                "externalSourceManifest.objects",
                "has an invalid item count",
            );
        }
        let mut previous: Option<&str> = None;
        for object in &self.objects {
            if object.version_id.is_none() && object.etag.is_none() {
                return invalid(
                    "externalSourceManifest.objects",
                    "requires versionId or etag",
                );
            }
            bounded(&object.key, 1, 1024, "externalSourceManifest.objects.key")?;
            crate::validate_s3_key(&object.key, "externalSourceManifest.objects.key")?;
            if self.api_version == SOURCES_API_VERSION && !object.key.ends_with(".parquet") {
                return invalid(
                    "externalSourceManifest.objects.key",
                    "must identify a Parquet object",
                );
            }
            if let Some(version_id) = &object.version_id {
                bounded(
                    version_id,
                    1,
                    1024,
                    "externalSourceManifest.objects.versionId",
                )?;
            }
            if let Some(etag) = &object.etag {
                bounded(etag, 1, 256, "externalSourceManifest.objects.etag")?;
            }
            if object.size_bytes == 0
                || object.size_bytes > MAX_SAFE_JSON_INTEGER
                || previous.is_some_and(|value| value.as_bytes() >= object.key.as_bytes())
            {
                return invalid(
                    "externalSourceManifest.objects",
                    "must contain positive-size objects sorted by unique raw UTF-8 keys",
                );
            }
            previous = Some(&object.key);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TimeCoverage {
    pub complete_from: Option<UtcTimestamp>,
    pub complete_through: Option<UtcTimestamp>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceResolution {
    /// Immutable provider-neutral scan adoption and provenance closure.
    pub connector: ArtifactReference,
    pub api_version: String,
    pub kind: String,
    pub table_snapshot: PinnedResourceIdentity,
    pub request_digest: Sha256Digest,
    pub table: PinnedResourceIdentity,
    pub connection: PinnedResourceIdentity,
    pub source_selector_digest: Sha256Digest,
    pub coverage: TimeCoverage,
    pub objects: Vec<SourceObject>,
}

impl Validate for SourceResolution {
    fn validate(&self) -> Result<(), ContractError> {
        if self.api_version != ARTIFACTS_API_VERSION || self.kind != "SourceResolution" {
            return invalid("sourceResolution", "has an unsupported version or kind");
        }
        self.table_snapshot.validate()?;
        self.table.validate()?;
        self.connection.validate_connector()?;
        self.connector.validate()?;
        if self.objects.len() > 10_000_000 {
            return invalid("sourceResolution.objects", "has an invalid item count");
        }
        let mut previous: Option<&str> = None;
        for object in &self.objects {
            object.validate()?;
            if previous.is_some_and(|value| value.as_bytes() >= object.key.as_bytes()) {
                return invalid(
                    "sourceResolution.objects",
                    "must contain safe-size objects sorted by unique raw UTF-8 keys",
                );
            }
            previous = Some(&object.key);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TableSnapshotOwnerResult {
    pub api_version: String,
    pub kind: String,
    pub table_snapshot: PinnedResourceIdentity,
    pub execution_digest: Sha256Digest,
    pub manifest: ArtifactReference,
    pub created_at: UtcTimestamp,
}

impl Validate for TableSnapshotOwnerResult {
    fn validate(&self) -> Result<(), ContractError> {
        if self.api_version != ARTIFACTS_API_VERSION || self.kind != "TableSnapshotResult" {
            return invalid("ownerResult", "has an unsupported version or kind");
        }
        self.table_snapshot.validate()?;
        if self.table_snapshot.kind != "TableSnapshot" {
            return invalid("ownerResult.tableSnapshot.kind", "must be TableSnapshot");
        }
        self.manifest.validate()?;
        if !matches!(
            self.manifest.media_type.as_str(),
            TABLE_SNAPSHOT_MEDIA_TYPE | TABLE_SNAPSHOT_V2_MEDIA_TYPE
        ) {
            return invalid(
                "ownerResult.manifest.mediaType",
                "must identify a table snapshot manifest",
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GraphSnapshotOwnerResult {
    pub api_version: String,
    pub kind: String,
    pub graph_snapshot: PinnedResourceIdentity,
    pub execution_digest: Sha256Digest,
    pub manifest: ArtifactReference,
    pub created_at: UtcTimestamp,
}

impl Validate for GraphSnapshotOwnerResult {
    fn validate(&self) -> Result<(), ContractError> {
        if self.api_version != ARTIFACTS_API_VERSION || self.kind != "GraphSnapshotResult" {
            return invalid("ownerResult", "has an unsupported version or kind");
        }
        self.graph_snapshot.validate()?;
        if self.graph_snapshot.kind != "GraphSnapshot" {
            return invalid("ownerResult.graphSnapshot.kind", "must be GraphSnapshot");
        }
        self.manifest.validate()?;
        if self.manifest.media_type != GRAPH_SNAPSHOT_MEDIA_TYPE {
            return invalid(
                "ownerResult.manifest.mediaType",
                "must identify a graph snapshot manifest",
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhysicalField {
    pub name: String,
    pub physical_type: PhysicalType,
    pub nullable: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhysicalSchema {
    pub api_version: String,
    pub kind: String,
    pub format_version: String,
    pub fields: Vec<PhysicalField>,
}

impl Validate for PhysicalSchema {
    fn validate(&self) -> Result<(), ContractError> {
        if self.api_version != ARTIFACTS_API_VERSION
            || self.kind != "PhysicalSchema"
            || !matches!(
                self.format_version.as_str(),
                PHYSICAL_SCHEMA_FORMAT_VERSION | PHYSICAL_SCHEMA_V2_FORMAT_VERSION
            )
        {
            return invalid("physicalSchema", "has an unsupported version or kind");
        }
        if !(1..=1024).contains(&self.fields.len()) {
            return invalid("physicalSchema.fields", "has an invalid item count");
        }
        let mut names = HashSet::with_capacity(self.fields.len());
        for field in &self.fields {
            if self.format_version == PHYSICAL_SCHEMA_FORMAT_VERSION
                && matches!(
                    field.physical_type,
                    PhysicalType::ListBoolean | PhysicalType::ListInt64 | PhysicalType::ListUtf8
                )
            {
                return invalid(
                    "physicalSchema.fields.physicalType",
                    "list columns require physical schema v2",
                );
            }
            bounded(&field.name, 1, 255, "physicalSchema.fields.name")?;
            if !names.insert(&field.name) {
                return Err(ContractError::Duplicate {
                    field: "physicalSchema.fields.name",
                });
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum TableSemanticTypeV2 {
    Id,
    Numerical,
    Categorical,
    Text,
    Multicategorical,
    Timestamp,
    Ignored,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TableColumnContractV2 {
    pub name: String,
    pub physical_type: PhysicalType,
    pub semantic_type: TableSemanticTypeV2,
    pub feature: bool,
    pub nullable: bool,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TableCoverageV2 {
    pub complete_from: Option<UtcTimestamp>,
    pub complete_through: Option<UtcTimestamp>,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TableNormalizationV2 {
    pub timestamp_zone: String,
    pub timestamp_unit: String,
    pub dictionary_encoding: String,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TableContractV2 {
    pub format_version: String,
    pub table: PinnedResourceIdentity,
    pub table_snapshot: PinnedResourceIdentity,
    pub source_resolution: ArtifactReference,
    pub physical_schema: ArtifactReference,
    pub columns: Vec<TableColumnContractV2>,
    pub primary_key: String,
    pub event_time: Option<String>,
    pub candidate_end_time: Option<String>,
    pub feature_time_policy: String,
    pub coverage: TableCoverageV2,
    pub normalization: TableNormalizationV2,
}
impl Validate for TableContractV2 {
    fn validate(&self) -> Result<(), ContractError> {
        if self.format_version != TABLE_V2_FORMAT_VERSION {
            return invalid("table.formatVersion", "unsupported table contract version");
        }
        self.table.validate()?;
        self.table_snapshot.validate()?;
        if self.table.kind != "Table" || self.table_snapshot.kind != "TableSnapshot" {
            return invalid(
                "table.identity",
                "expected Table and TableSnapshot identities",
            );
        }
        self.source_resolution.validate()?;
        self.physical_schema.validate()?;
        if self.physical_schema.media_type != PHYSICAL_SCHEMA_V2_MEDIA_TYPE {
            return invalid("table.physicalSchema", "requires physical schema v2");
        }
        if !(1..=1024).contains(&self.columns.len()) {
            return invalid("table.columns", "requires 1 through 1024 columns");
        }
        let mut names = HashSet::new();
        for c in &self.columns {
            bounded(&c.name, 1, 255, "table.columns.name")?;
            if !names.insert(&c.name) {
                return Err(ContractError::Duplicate {
                    field: "table.columns.name",
                });
            }
            let valid = match c.semantic_type {
                TableSemanticTypeV2::Id => {
                    matches!(c.physical_type, PhysicalType::Int64 | PhysicalType::Utf8)
                }
                TableSemanticTypeV2::Timestamp => {
                    c.physical_type == PhysicalType::TimestampNanosecondUtc
                }
                TableSemanticTypeV2::Numerical => {
                    matches!(c.physical_type, PhysicalType::Int64 | PhysicalType::Float64)
                }
                TableSemanticTypeV2::Categorical => {
                    matches!(
                        c.physical_type,
                        PhysicalType::Boolean
                            | PhysicalType::Int64
                            | PhysicalType::Float64
                            | PhysicalType::Utf8
                    ) && !(c.feature && c.physical_type == PhysicalType::Float64)
                }
                TableSemanticTypeV2::Text => c.physical_type == PhysicalType::Utf8,
                TableSemanticTypeV2::Multicategorical => matches!(
                    c.physical_type,
                    PhysicalType::ListBoolean | PhysicalType::ListInt64 | PhysicalType::ListUtf8
                ),
                TableSemanticTypeV2::Ignored => true,
            };
            if !valid {
                return invalid(
                    "table.columns",
                    "semantic and physical type or feature policy do not match",
                );
            }
        }
        if !self
            .columns
            .iter()
            .any(|c| c.name == self.primary_key && c.semantic_type == TableSemanticTypeV2::Id)
        {
            return invalid("table.primaryKey", "must name an Id column");
        }
        for name in [&self.event_time, &self.candidate_end_time]
            .into_iter()
            .flatten()
        {
            if !self
                .columns
                .iter()
                .any(|c| c.name == *name && c.semantic_type == TableSemanticTypeV2::Timestamp)
            {
                return invalid("table.timeColumn", "must name a Timestamp column");
            }
        }
        if !matches!(
            (self.feature_time_policy.as_str(), self.event_time.is_some()),
            ("Static", false) | ("RowEventTime", true)
        ) {
            return invalid(
                "table.featureTimePolicy",
                "must match presence of event time",
            );
        }
        if self
            .coverage
            .complete_from
            .as_ref()
            .zip(self.coverage.complete_through.as_ref())
            .is_some_and(|(from, through)| from.unix_nanoseconds() > through.unix_nanoseconds())
        {
            return invalid(
                "table.coverage",
                "completeFrom must not follow completeThrough",
            );
        }
        if self.normalization.timestamp_zone != "UTC"
            || !matches!(
                self.normalization.timestamp_unit.as_str(),
                "Millisecond" | "Microsecond" | "Nanosecond"
            )
            || self.normalization.dictionary_encoding != "DisabledForCanonicalColumns"
        {
            return invalid("table.normalization", "unsupported normalization");
        }
        Ok(())
    }
}

pub fn validate_digest_string(value: &str) -> Result<(), ContractError> {
    validate_sha256_digest(value, "digest")
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use serde_json::json;

    use super::*;

    #[test]
    fn producer_uses_release_version_and_rejects_private_build_fields() {
        let base = json!({
            "component": "prokrust-data-job",
            "version": "0.18.0-rc.1",
            "imageDigest": format!("sha256:{}", "a".repeat(64)),
            "releaseLockDigest": format!("sha256:{}", "b".repeat(64)),
            "runtimeDependencies": {}
        });
        for version in ["0.18.0", "0.18.0-rc.1", "1.2.3+build.4"] {
            let mut value = base.clone();
            value["version"] = json!(version);
            let producer: ManifestProducer = serde_json::from_value(value).unwrap();
            assert!(producer.validate().is_ok(), "{version}");
        }
        for version in ["", "v0.18.0", "01.2.3", "1.2", "1.2.3-01", "1.2.3-"] {
            let mut value = base.clone();
            value["version"] = json!(version);
            let producer: ManifestProducer = serde_json::from_value(value).unwrap();
            assert!(producer.validate().is_err(), "{version}");
        }
        for field in ["sourceCommit", "cargoLockDigest"] {
            let mut value = base.clone();
            value[field] = json!("private-build-identity");
            assert!(serde_json::from_value::<ManifestProducer>(value).is_err());
        }
    }

    #[test]
    fn physical_schema_v2_adds_lists_without_reinterpreting_v1_scalars() {
        let mut schema = PhysicalSchema {
            api_version: ARTIFACTS_API_VERSION.into(),
            kind: "PhysicalSchema".into(),
            format_version: PHYSICAL_SCHEMA_FORMAT_VERSION.into(),
            fields: vec![PhysicalField {
                name: "tags".into(),
                physical_type: PhysicalType::ListUtf8,
                nullable: true,
            }],
        };
        assert!(schema.validate().is_err());
        schema.format_version = PHYSICAL_SCHEMA_V2_FORMAT_VERSION.into();
        assert!(schema.validate().is_ok());
        assert!(
            serde_json::from_value::<PhysicalScalar>(
                json!({"physicalType":"ListUtf8","value":["a"]})
            )
            .is_err()
        );
    }

    #[test]
    fn decimal_and_float_scalar_encodings_are_closed() {
        for valid in ["0", "-1", "9223372036854775807", "-9223372036854775808"] {
            assert!(valid.parse::<Int64Decimal>().is_ok(), "{valid}");
        }
        for invalid in ["", "-0", "+1", "01", "9223372036854775808"] {
            assert!(invalid.parse::<Int64Decimal>().is_err(), "{invalid}");
        }
        for valid in ["0", "1", "18446744073709551615"] {
            assert!(valid.parse::<Uint64Decimal>().is_ok(), "{valid}");
        }
        for invalid in ["", "-1", "+1", "01", "18446744073709551616"] {
            assert!(invalid.parse::<Uint64Decimal>().is_err(), "{invalid}");
        }

        let negative_zero = FiniteFloat64::new(-0.0).unwrap();
        assert_eq!(
            serde_json::to_value(negative_zero).unwrap(),
            "8000000000000000"
        );
        assert!(FiniteFloat64::new(f64::NAN).is_err());
        assert!(serde_json::from_value::<FiniteFloat64>(json!("7ff0000000000000")).is_err());
        assert!(
            serde_json::from_value::<PhysicalScalar>(json!({
                "physicalType": "Decimal128",
                "value": "0"
            }))
            .is_err()
        );
    }

    #[test]
    fn timestamps_use_checked_signed_unix_nanoseconds() {
        assert_eq!(
            UtcNanoseconds::from_rfc3339("1970-01-01T00:00:00Z")
                .unwrap()
                .get(),
            0
        );
        assert_eq!(
            UtcNanoseconds::from_rfc3339("1970-01-01T00:00:00.000000001Z")
                .unwrap()
                .get(),
            1
        );
        assert!(UtcNanoseconds::from_rfc3339("2262-04-11T23:47:16.854775807Z").is_ok());
        assert!(UtcNanoseconds::from_rfc3339("2262-04-11T23:47:16.854775808Z").is_err());
        assert!(UtcNanoseconds::from_rfc3339("2026-01-01T00:00:00+00:00").is_err());
    }

    #[test]
    fn identity_keys_use_signed_or_raw_utf8_order_only() {
        assert_eq!(compare_raw_utf8("e\u{301}", "é"), Ordering::Less);
        assert!(
            serde_json::from_value::<IdentityKey>(json!({
                "physicalType": "Float64",
                "value": "0000000000000000"
            }))
            .is_err()
        );
    }

    #[test]
    fn manifest_object_uses_safe_json_integer_wire_types() {
        let object: ManifestObject = serde_json::from_value(json!({
            "relativePath": "part-000.parquet",
            "uri": "s3://bucket/path/part-000.parquet",
            "sizeBytes": 42,
            "sha256": format!("sha256:{}", "0".repeat(64)),
            "mediaType": "application/vnd.apache.parquet",
            "rowCount": 7,
            "schemaDigest": null
        }))
        .unwrap();
        object.validate().unwrap();
        assert!(
            serde_json::from_value::<ManifestObject>(json!({
                "relativePath": "part-000.parquet",
                "uri": "s3://bucket/path/part-000.parquet",
                "sizeBytes": "42",
                "sha256": format!("sha256:{}", "0".repeat(64)),
                "mediaType": "application/vnd.apache.parquet",
                "rowCount": null,
                "schemaDigest": null
            }))
            .is_err()
        );
    }

    #[test]
    fn semantic_digest_ignores_metadata_but_changes_for_each_spec_field() {
        let baseline = json!({
            "apiVersion": crate::DATA_API_VERSION,
            "kind": "Table",
            "metadata": {
                "namespace": "tenant-a",
                "name": "orders",
                "labels": {"observability": "one"},
                "annotations": {"note": "one"}
            },
            "spec": {
                "path": "orders/",
                "format": "Parquet",
                "featureTimePolicy": "Static",
                "partitioning": {
                    "columns": ["region", "day"],
                    "required": true
                },
                "retentionDays": 30
            },
            "status": {"phase": "Ready"}
        });
        let expected = semantic_resource_digest(&baseline).unwrap();
        let mut metadata_changed = baseline.clone();
        metadata_changed["metadata"]["name"] = json!("renamed");
        metadata_changed["metadata"]["labels"]["observability"] = json!("two");
        metadata_changed["status"]["phase"] = json!("Degraded");
        assert_eq!(
            semantic_resource_digest(&metadata_changed).unwrap(),
            expected
        );

        fn mutate_each_leaf(
            baseline: &Value,
            value: &Value,
            path: &mut Vec<String>,
            mutations: &mut Vec<Value>,
        ) {
            match value {
                Value::Object(object) => {
                    for (key, child) in object {
                        path.push(key.clone());
                        mutate_each_leaf(baseline, child, path, mutations);
                        path.pop();
                    }
                }
                Value::Array(array) => {
                    for (index, child) in array.iter().enumerate() {
                        path.push(index.to_string());
                        mutate_each_leaf(baseline, child, path, mutations);
                        path.pop();
                    }
                }
                leaf => {
                    let replacement = match leaf {
                        Value::Null => json!("changed"),
                        Value::Bool(value) => json!(!value),
                        Value::Number(value) => json!(value.as_i64().unwrap_or_default() + 1),
                        Value::String(value) => json!(format!("changed-{value}")),
                        Value::Array(_) | Value::Object(_) => unreachable!(),
                    };
                    let mut changed = baseline.clone();
                    let mut target = &mut changed["spec"];
                    for segment in path.iter() {
                        target = if let Ok(index) = segment.parse::<usize>() {
                            &mut target[index]
                        } else {
                            &mut target[segment.as_str()]
                        };
                    }
                    *target = replacement;
                    mutations.push(changed);
                }
            }
        }

        let mut mutations = Vec::new();
        mutate_each_leaf(
            &baseline,
            &baseline["spec"],
            &mut Vec::new(),
            &mut mutations,
        );
        assert_eq!(mutations.len(), 7);
        for (index, changed) in mutations.iter().enumerate() {
            assert_ne!(
                semantic_resource_digest(changed).unwrap(),
                expected,
                "semantic leaf mutation {index}"
            );
        }
    }

    #[test]
    fn pinned_identity_and_conditions_reject_unknown_or_unbounded_data() {
        let identity = json!({
            "apiVersion": crate::DATA_API_VERSION,
            "kind": "Table",
            "namespace": "tenant-a",
            "name": "orders",
            "uid": "uid-1",
            "generation": 1,
            "semanticDigest": format!("sha256:{}", "0".repeat(64)),
            "credentialValue": "forbidden"
        });
        assert!(serde_json::from_value::<PinnedResourceIdentity>(identity).is_err());
        assert!(validate_bounded_conditions(&[]).is_ok());
    }
}
