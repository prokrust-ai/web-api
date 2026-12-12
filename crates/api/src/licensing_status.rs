//! Secret-free customer licensing projections. This report is informational;
//! its eligibility/freshness flags never change actual admission decisions.
//!
//! A namespace report contains only that namespace's usage/workloads, plus the
//! shared signed allowance. It must not claim installation-wide availability.
//! An installation report requires a separate explicit system-namespace grant.
use crate::common::dns_label;
use std::collections::BTreeSet;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const LICENSE_USAGE_REPORT_SCHEMA_VERSION: u32 = 1;
pub const LICENSE_USAGE_REPORT_KEY: &str = "report.json";
pub const LICENSE_NAMESPACE_USAGE_CONFIGMAP: &str = "prokrust-license-usage";
pub const LICENSE_INSTALLATION_USAGE_CONFIGMAP: &str = "prokrust-license-installation-usage";
pub const MAX_LICENSE_USAGE_REPORT_BYTES: usize = 768 * 1024;
pub const MAX_LICENSE_WORKLOADS: usize = 1_024;
pub const LICENSE_REPORT_STALE_AFTER_SECONDS: u64 = 90;
pub const LICENSE_REPORT_MAX_FUTURE_SECONDS: u64 = 30;

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum LicenseReportScope {
    Namespace,
    Installation,
}
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum LicenseReportState {
    Pending,
    Active,
    Expired,
    Unavailable,
}
#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
pub enum LicenseWorkloadClass {
    Training,
    Prediction,
    Serving,
}
#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
pub enum LicenseReportConditionKind {
    Activation,
    Renewal,
    Collection,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LicenseReportCondition {
    pub kind: LicenseReportConditionKind,
    pub status: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LicenseCapacity {
    #[serde(with = "decimal_u64")]
    #[schemars(with = "String")]
    pub cpu_millis: u64,
    pub gpus: u32,
}
impl LicenseCapacity {
    pub fn checked_add(self, other: Self) -> Option<Self> {
        Some(Self {
            cpu_millis: self.cpu_millis.checked_add(other.cpu_millis)?,
            gpus: self.gpus.checked_add(other.gpus)?,
        })
    }
    pub fn fits_within(self, maximum: Self) -> bool {
        self.cpu_millis <= maximum.cpu_millis && self.gpus <= maximum.gpus
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LicenseAllowance {
    pub capacity: LicenseCapacity,
    #[serde(with = "decimal_u64")]
    #[schemars(with = "String")]
    pub expires_at_unix_seconds: u64,
    pub installation_shared: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LicenseUsageTotals {
    pub reserved: LicenseCapacity,
    pub allocated: LicenseCapacity,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LicenseWorkloadUsage {
    pub namespace: String,
    pub kind: String,
    pub name: String,
    pub uid: String,
    pub class: LicenseWorkloadClass,
    /// Durable owner envelope; retained while closing/unresolved.
    pub reserved: LicenseCapacity,
    /// Live UID-matched observed/enabled nonterminal Pod limits, including
    /// Pending and deleting Pods until termination, with licensing gate removed.
    pub allocated: LicenseCapacity,
    pub admitted_workers: u32,
    pub allocated_workers: u32,
    pub running_workers: u32,
    pub gated_workers: u32,
    pub unresolved_workers: u32,
    pub closing: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LicenseUsageReport {
    pub schema_version: u32,
    pub scope: LicenseReportScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    /// Random UUID per complete frame. Collection failure preserves the last
    /// good frame, including this ID/timestamp/data, and marks success false.
    pub snapshot_id: String,
    #[serde(with = "decimal_u64")]
    #[schemars(with = "String")]
    pub generated_at_unix_seconds: u64,
    pub state: LicenseReportState,
    pub collection_success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowance: Option<LicenseAllowance>,
    pub renewal_failed: bool,
    /// Last-known signed grant eligibility, not a claim of current eligibility
    /// after collection failure/staleness. Never drives actual admission.
    pub admission_allowed: bool,
    #[serde(default)]
    pub conditions: Vec<LicenseReportCondition>,
    pub usage: LicenseUsageTotals,
    pub workloads: Vec<LicenseWorkloadUsage>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LicenseReportError {
    TooLarge,
    InvalidJson,
    UnsupportedSchema,
    InvalidScope,
    InvalidSnapshot,
    InvalidTimestamp,
    InvalidAllowance,
    InvalidCondition,
    TooManyWorkloads,
    InvalidWorkload,
    DuplicateWorkload,
    NamespaceMismatch,
    InvalidWorkerCounts,
    CapacityOverflow,
    CapacityMismatch,
}
impl fmt::Display for LicenseReportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "public licensing report exceeds hard byte bound",
            Self::InvalidJson => "invalid public licensing report JSON",
            Self::UnsupportedSchema => "unsupported public licensing report schema",
            Self::InvalidScope => "invalid public licensing report scope",
            Self::InvalidSnapshot => "invalid public licensing snapshot identity",
            Self::InvalidTimestamp => "public licensing report requires a complete frame timestamp",
            Self::InvalidAllowance => "invalid shared signed allowance projection",
            Self::InvalidCondition => "invalid or repeated public licensing condition",
            Self::TooManyWorkloads => "public licensing workload count exceeds hard bound",
            Self::InvalidWorkload => "invalid public licensing workload identity or class",
            Self::DuplicateWorkload => "repeated public licensing workload identity",
            Self::NamespaceMismatch => "public licensing workload outside namespace scope",
            Self::InvalidWorkerCounts => "inconsistent public licensing worker counts",
            Self::CapacityOverflow => "public licensing capacity sum overflows",
            Self::CapacityMismatch => {
                "public licensing capacities do not match complete workload rows"
            }
        })
    }
}
impl std::error::Error for LicenseReportError {}

impl LicenseUsageReport {
    pub fn validate(&self) -> Result<(), LicenseReportError> {
        use LicenseReportError as E;
        if self.schema_version != LICENSE_USAGE_REPORT_SCHEMA_VERSION {
            return Err(E::UnsupportedSchema);
        }
        match (&self.scope, &self.namespace) {
            (LicenseReportScope::Namespace, Some(ns)) if dns_label(ns) => {}
            (LicenseReportScope::Installation, None) => {}
            _ => return Err(E::InvalidScope),
        }
        if !uuid(&self.snapshot_id) {
            return Err(E::InvalidSnapshot);
        }
        if self.generated_at_unix_seconds == 0 {
            return Err(E::InvalidTimestamp);
        }
        if let Some(allowance) = self.allowance
            && (!allowance.installation_shared || allowance.expires_at_unix_seconds == 0)
        {
            return Err(E::InvalidAllowance);
        }
        if self.admission_allowed
            && (self.allowance.is_none() || self.state != LicenseReportState::Active)
        {
            return Err(E::InvalidAllowance);
        }
        let mut conditions = BTreeSet::new();
        for condition in &self.conditions {
            if !conditions.insert(condition.kind) {
                return Err(E::InvalidCondition);
            }
        }
        if self.workloads.len() > MAX_LICENSE_WORKLOADS {
            return Err(E::TooManyWorkloads);
        }
        let mut identities = BTreeSet::new();
        let mut reserved = LicenseCapacity::default();
        let mut allocated = LicenseCapacity::default();
        for row in &self.workloads {
            if !dns_label(&row.namespace)
                || !dns_subdomain(&row.name)
                || row.uid.is_empty()
                || row.uid.len() > 128
                || !row
                    .uid
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                || !matches!(
                    (row.class, row.kind.as_str()),
                    (LicenseWorkloadClass::Training, "TrainingRun")
                        | (LicenseWorkloadClass::Prediction, "PredictionRun")
                        | (LicenseWorkloadClass::Serving, "InferenceEndpoint")
                )
            {
                return Err(E::InvalidWorkload);
            }
            if self.scope == LicenseReportScope::Namespace
                && self.namespace.as_deref() != Some(row.namespace.as_str())
            {
                return Err(E::NamespaceMismatch);
            }
            if !identities.insert(&row.uid) {
                return Err(E::DuplicateWorkload);
            }
            if row.running_workers > row.allocated_workers
                || row.allocated_workers > row.admitted_workers
                || row.gated_workers > row.admitted_workers
                || row.unresolved_workers > row.admitted_workers
            {
                return Err(E::InvalidWorkerCounts);
            }
            if !row.allocated.fits_within(row.reserved) {
                return Err(E::CapacityMismatch);
            }
            reserved = reserved
                .checked_add(row.reserved)
                .ok_or(E::CapacityOverflow)?;
            allocated = allocated
                .checked_add(row.allocated)
                .ok_or(E::CapacityOverflow)?;
        }
        if reserved != self.usage.reserved || allocated != self.usage.allocated {
            return Err(E::CapacityMismatch);
        }
        Ok(())
    }

    pub fn is_stale(&self, now_unix_seconds: u64) -> bool {
        !self.collection_success
            || now_unix_seconds.saturating_sub(self.generated_at_unix_seconds)
                > LICENSE_REPORT_STALE_AFTER_SECONDS
            || self
                .generated_at_unix_seconds
                .saturating_sub(now_unix_seconds)
                > LICENSE_REPORT_MAX_FUTURE_SECONDS
    }
}

/// Encodes a complete public frame, rejecting oversized reports instead of
/// truncating workload rows. The publisher must preserve the previous good
/// frame on collection errors; no initial failed zero frame may be synthesized.
pub fn encode_license_usage_report(
    report: &LicenseUsageReport,
) -> Result<String, LicenseReportError> {
    report.validate()?;
    let value = serde_json::to_string(report).map_err(|_| LicenseReportError::InvalidJson)?;
    if value.len() > MAX_LICENSE_USAGE_REPORT_BYTES {
        return Err(LicenseReportError::TooLarge);
    }
    Ok(value)
}

pub fn decode_license_usage_report(value: &str) -> Result<LicenseUsageReport, LicenseReportError> {
    if value.len() > MAX_LICENSE_USAGE_REPORT_BYTES {
        return Err(LicenseReportError::TooLarge);
    }
    let report: LicenseUsageReport =
        serde_json::from_str(value).map_err(|_| LicenseReportError::InvalidJson)?;
    report.validate()?;
    Ok(report)
}

fn dns_subdomain(value: &str) -> bool {
    value.len() <= 253
        && value.split('.').all(|part| {
            !part.is_empty()
                && part.as_bytes()[0].is_ascii_alphanumeric()
                && part.as_bytes()[part.len() - 1].is_ascii_alphanumeric()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
}
fn uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_digit() || (b'a'..=b'f').contains(&c)
            }
        })
}
mod decimal_u64 {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value.is_empty()
            || (value.len() > 1 && value.starts_with('0'))
            || !value.bytes().all(|c| c.is_ascii_digit())
        {
            return Err(D::Error::custom("expected canonical uint64 decimal string"));
        }
        value
            .parse()
            .map_err(|_| D::Error::custom("uint64 decimal string exceeds bound"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn report() -> LicenseUsageReport {
        let reserved = LicenseCapacity {
            cpu_millis: 2_000,
            gpus: 1,
        };
        let allocated = LicenseCapacity {
            cpu_millis: 500,
            gpus: 0,
        };
        LicenseUsageReport {
            schema_version: 1,
            scope: LicenseReportScope::Namespace,
            namespace: Some("tenant-a".into()),
            snapshot_id: "00000000-0000-4000-8000-000000000001".into(),
            generated_at_unix_seconds: 1_000,
            state: LicenseReportState::Active,
            collection_success: true,
            allowance: Some(LicenseAllowance {
                capacity: reserved,
                expires_at_unix_seconds: 2_000,
                installation_shared: true,
            }),
            renewal_failed: false,
            admission_allowed: true,
            conditions: vec![LicenseReportCondition {
                kind: LicenseReportConditionKind::Activation,
                status: true,
            }],
            usage: LicenseUsageTotals {
                reserved,
                allocated,
            },
            workloads: vec![LicenseWorkloadUsage {
                namespace: "tenant-a".into(),
                kind: "TrainingRun".into(),
                name: "example".into(),
                uid: "owner-uid".into(),
                class: LicenseWorkloadClass::Training,
                reserved,
                allocated,
                admitted_workers: 3,
                allocated_workers: 1,
                running_workers: 1,
                gated_workers: 2,
                unresolved_workers: 1,
                closing: false,
            }],
        }
    }

    #[test]
    fn exact_uint64_round_trip_and_fixed_public_shape() {
        let mut r = report();
        r.workloads[0].reserved.cpu_millis = u64::MAX;
        r.usage.reserved.cpu_millis = u64::MAX;
        r.allowance.as_mut().unwrap().capacity.cpu_millis = u64::MAX;
        r.generated_at_unix_seconds = u64::MAX;
        let encoded = encode_license_usage_report(&r).unwrap();
        let value: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(
            value["usage"]["reserved"]["cpuMillis"],
            "18446744073709551615"
        );
        assert_eq!(value["generatedAtUnixSeconds"], "18446744073709551615");
        assert_eq!(decode_license_usage_report(&encoded).unwrap(), r);
        for forbidden in [
            "entitlementJwt",
            "permitJwt",
            "authorization",
            "licenseId",
            "installationId",
            "customerId",
            "domain",
            "sourceLedgerUID",
            "sourceLedgerResourceVersion",
            "digest",
            "key",
        ] {
            assert!(!value.as_object().unwrap().contains_key(forbidden));
            let mut invalid = value.clone();
            invalid
                .as_object_mut()
                .unwrap()
                .insert(forbidden.into(), json!("private"));
            assert_eq!(
                decode_license_usage_report(&invalid.to_string()),
                Err(LicenseReportError::InvalidJson)
            );
        }
    }

    #[test]
    fn decimal_cpu_cannot_be_float_number_or_noncanonical_string() {
        let value: Value =
            serde_json::from_str(&encode_license_usage_report(&report()).unwrap()).unwrap();
        for invalid in [
            json!(9007199254740993_u64),
            json!(1.5),
            json!("+1"),
            json!("01"),
            json!("-1"),
            json!("18446744073709551616"),
            json!(""),
        ] {
            let mut candidate = value.clone();
            candidate["usage"]["reserved"]["cpuMillis"] = invalid;
            assert_eq!(
                decode_license_usage_report(&candidate.to_string()),
                Err(LicenseReportError::InvalidJson)
            );
        }
        let mut candidate = value.clone();
        candidate["usage"]["reserved"]["gpus"] = json!(4294967296_u64);
        assert_eq!(
            decode_license_usage_report(&candidate.to_string()),
            Err(LicenseReportError::InvalidJson)
        );
    }

    #[test]
    fn namespace_cannot_leak_other_workloads_or_global_fields() {
        let mut r = report();
        r.workloads[0].namespace = "tenant-b".into();
        assert_eq!(r.validate(), Err(LicenseReportError::NamespaceMismatch));
        r.scope = LicenseReportScope::Installation;
        assert_eq!(r.validate(), Err(LicenseReportError::InvalidScope));
        r.namespace = None;
        assert!(r.validate().is_ok());
        let encoded = encode_license_usage_report(&r).unwrap();
        assert!(!encoded.contains("\"namespace\":null"));
        let mut v: Value = serde_json::from_str(&encoded).unwrap();
        v["usage"]["installationAvailable"] = json!({"cpuMillis":"1","gpus":0});
        assert_eq!(
            decode_license_usage_report(&v.to_string()),
            Err(LicenseReportError::InvalidJson)
        );
    }

    #[test]
    fn allocation_sums_cannot_hide_debit_and_same_name_uid_replacements_remain_distinct() {
        let mut r = report();
        r.usage.reserved.cpu_millis -= 1;
        assert_eq!(r.validate(), Err(LicenseReportError::CapacityMismatch));
        let mut r = report();
        let mut old = r.workloads[0].clone();
        old.uid = "previous-owner-uid".into();
        old.closing = true;
        r.usage.reserved = r.usage.reserved.checked_add(old.reserved).unwrap();
        r.usage.allocated = r.usage.allocated.checked_add(old.allocated).unwrap();
        r.workloads.push(old);
        assert!(r.validate().is_ok());
        r.workloads[1].uid = r.workloads[0].uid.clone();
        assert_eq!(r.validate(), Err(LicenseReportError::DuplicateWorkload));
    }

    #[test]
    fn sum_overflow_and_worker_bounds_fail_without_rounding_or_clamping() {
        let mut r = report();
        let mut second = r.workloads[0].clone();
        second.uid = "another-owner".into();
        r.workloads[0].reserved.cpu_millis = u64::MAX;
        r.workloads.push(second);
        assert_eq!(r.validate(), Err(LicenseReportError::CapacityOverflow));
        let mut r = report();
        r.workloads[0].reserved.gpus = u32::MAX;
        let mut second = r.workloads[0].clone();
        second.uid = "another-owner".into();
        r.workloads.push(second);
        assert_eq!(r.validate(), Err(LicenseReportError::CapacityOverflow));
        for (admitted, allocated, running, gated, unresolved) in [
            (0, 1, 0, 0, 0),
            (1, 1, 2, 0, 0),
            (1, 0, 0, 2, 0),
            (1, 0, 0, 0, 2),
        ] {
            let mut r = report();
            let row = &mut r.workloads[0];
            row.admitted_workers = admitted;
            row.allocated_workers = allocated;
            row.running_workers = running;
            row.gated_workers = gated;
            row.unresolved_workers = unresolved;
            assert_eq!(r.validate(), Err(LicenseReportError::InvalidWorkerCounts));
        }
        let mut r = report();
        r.workloads[0].allocated.cpu_millis = 2_001;
        assert_eq!(r.validate(), Err(LicenseReportError::CapacityMismatch));
    }

    #[test]
    fn expiry_retains_running_allocations_and_unknown_allowance_is_omitted() {
        let mut r = report();
        r.state = LicenseReportState::Expired;
        r.admission_allowed = false;
        assert!(r.validate().is_ok());
        assert_eq!(
            decode_license_usage_report(&encode_license_usage_report(&r).unwrap())
                .unwrap()
                .usage
                .allocated
                .cpu_millis,
            500
        );
        r.state = LicenseReportState::Unavailable;
        r.allowance = None;
        let encoded = encode_license_usage_report(&r).unwrap();
        assert!(!encoded.contains("\"allowance\""));
        assert!(r.validate().is_ok());
        r.admission_allowed = true;
        assert_eq!(r.validate(), Err(LicenseReportError::InvalidAllowance));
    }

    #[test]
    fn stale_frames_preserve_last_good_data_and_last_known_admission() {
        let mut r = report();
        assert!(!r.is_stale(1_090));
        assert!(r.is_stale(1_091));
        assert!(!r.is_stale(970));
        assert!(r.is_stale(969));
        let snapshot = r.snapshot_id.clone();
        let usage = r.usage;
        r.collection_success = false;
        assert!(r.validate().is_ok());
        assert!(r.admission_allowed);
        assert!(r.is_stale(1_000));
        assert_eq!(r.snapshot_id, snapshot);
        assert_eq!(r.usage, usage);
        r.workloads.clear();
        r.usage = LicenseUsageTotals::default();
        // A previously complete zero frame also survives a later collection
        // failure. Publishers must never invent this frame on initial failure.
        assert!(r.validate().is_ok());
    }

    #[test]
    fn encoding_fails_at_byte_bound_without_truncating_valid_rows() {
        let mut r = report();
        r.scope = LicenseReportScope::Installation;
        r.namespace = None;
        let mut row = r.workloads[0].clone();
        row.namespace = "a".repeat(63);
        row.name = "a".repeat(253);
        row.kind = "InferenceEndpoint".into();
        row.class = LicenseWorkloadClass::Serving;
        row.reserved = LicenseCapacity {
            cpu_millis: u64::MAX / MAX_LICENSE_WORKLOADS as u64,
            gpus: 0,
        };
        row.allocated = LicenseCapacity::default();
        row.admitted_workers = u32::MAX;
        row.allocated_workers = u32::MAX;
        row.running_workers = u32::MAX;
        row.gated_workers = u32::MAX;
        row.unresolved_workers = u32::MAX;
        r.workloads = (0..MAX_LICENSE_WORKLOADS)
            .map(|i| {
                let mut row = row.clone();
                row.uid = format!("{}{:04}", "a".repeat(124), i);
                row
            })
            .collect();
        r.usage = LicenseUsageTotals {
            reserved: LicenseCapacity {
                cpu_millis: row.reserved.cpu_millis * MAX_LICENSE_WORKLOADS as u64,
                gpus: 0,
            },
            allocated: LicenseCapacity::default(),
        };
        assert!(r.validate().is_ok());
        assert!(serde_json::to_string(&r).unwrap().len() > MAX_LICENSE_USAGE_REPORT_BYTES);
        assert_eq!(
            encode_license_usage_report(&r),
            Err(LicenseReportError::TooLarge)
        );
        assert_eq!(r.workloads.len(), MAX_LICENSE_WORKLOADS);
    }

    #[test]
    fn renewed_smaller_allowance_does_not_erase_grandfathered_debit() {
        let mut r = report();
        r.allowance.as_mut().unwrap().capacity = LicenseCapacity {
            cpu_millis: 100,
            gpus: 0,
        };
        assert!(r.validate().is_ok());
        let decoded =
            decode_license_usage_report(&encode_license_usage_report(&r).unwrap()).unwrap();
        assert_eq!(decoded.usage.reserved.cpu_millis, 2_000);
        assert_eq!(decoded.usage.allocated.cpu_millis, 500);
    }

    #[test]
    fn malformed_version_conditions_names_and_large_reports_fail_closed() {
        let mut r = report();
        r.schema_version = 2;
        assert_eq!(r.validate(), Err(LicenseReportError::UnsupportedSchema));
        let mut r = report();
        r.conditions.push(r.conditions[0]);
        assert_eq!(r.validate(), Err(LicenseReportError::InvalidCondition));
        let mut r = report();
        r.snapshot_id = "ledger-uid".into();
        assert_eq!(r.validate(), Err(LicenseReportError::InvalidSnapshot));
        let mut r = report();
        r.workloads[0].kind = "TableSnapshot".into();
        assert_eq!(r.validate(), Err(LicenseReportError::InvalidWorkload));
        let mut r = report();
        r.workloads[0].name = "a".repeat(253);
        assert!(r.validate().is_ok());
        r.workloads[0].name.push('a');
        assert_eq!(r.validate(), Err(LicenseReportError::InvalidWorkload));
        let mut r = report();
        r.workloads = vec![r.workloads[0].clone(); MAX_LICENSE_WORKLOADS + 1];
        assert_eq!(r.validate(), Err(LicenseReportError::TooManyWorkloads));
        let encoded = encode_license_usage_report(&report()).unwrap();
        let oversized = " ".repeat(MAX_LICENSE_USAGE_REPORT_BYTES) + &encoded;
        assert_eq!(
            decode_license_usage_report(&oversized),
            Err(LicenseReportError::TooLarge)
        );
    }
}
