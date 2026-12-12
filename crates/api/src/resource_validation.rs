//! Pure resource validation shared by licensed workload preflight callers.
//!
//! These checks establish a finite CPU budget. They do not authorize a license,
//! account for GPUs, or replace admission policy and Kubernetes quota checks.

use crate::ResourceRequirements;
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LicensedCpuBudget {
    pub limit_millis: u64,
    pub request_millis: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuBudgetError {
    MissingLimit,
    InvalidLimit,
    InvalidRequest,
    RequestExceedsLimit,
}

impl CpuBudgetError {
    /// Relative to the workload's resources object, including Study templates.
    pub const fn field(self) -> &'static str {
        match self {
            Self::MissingLimit | Self::InvalidLimit => "limits.cpu",
            Self::InvalidRequest | Self::RequestExceedsLimit => "requests.cpu",
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::MissingLimit => "LicensedCpuLimitRequired",
            Self::InvalidLimit => "InvalidCpuLimit",
            Self::InvalidRequest => "InvalidCpuRequest",
            Self::RequestExceedsLimit => "CpuRequestExceedsLimit",
        }
    }
}

impl fmt::Display for CpuBudgetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MissingLimit => "licensed compute requires a finite CPU limit",
            Self::InvalidLimit => "CPU limit must be positive and have at most millicpu precision",
            Self::InvalidRequest => {
                "CPU request must be nonnegative and have at most millicpu precision"
            }
            Self::RequestExceedsLimit => "CPU request must not exceed the CPU limit",
        })
    }
}

impl std::error::Error for CpuBudgetError {}

/// Parse the integer, millicpu and decimal forms supported by licensed execution.
/// Zero is valid for a request; callers imposing a limit must require positivity.
/// Precision and overflow are checked without floating point or rounding.
pub fn cpu_quantity_millis(value: &str) -> Option<u64> {
    if let Some(millis) = value.strip_suffix('m') {
        return millis.parse().ok();
    }
    let mut pieces = value.split('.');
    let whole = pieces.next()?;
    if whole.is_empty() || !whole.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let fractional = pieces.next().unwrap_or("");
    if pieces.next().is_some()
        || fractional.len() > 3
        || !fractional.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let base = whole.parse::<u64>().ok()?.checked_mul(1_000)?;
    let decimal = if fractional.is_empty() {
        0
    } else {
        fractional.parse::<u64>().ok()? * 10_u64.pow(3 - fractional.len() as u32)
    };
    base.checked_add(decimal)
}

/// Validate the CPU part of a licensed workload's resource budget.
/// Generic unlicensed ResourceRequirements may still omit limits entirely.
pub fn validate_licensed_cpu(
    resources: &ResourceRequirements,
) -> Result<LicensedCpuBudget, CpuBudgetError> {
    let limit = resources
        .limits
        .as_ref()
        .and_then(|limits| limits.get("cpu"))
        .ok_or(CpuBudgetError::MissingLimit)?;
    let limit_millis = cpu_quantity_millis(limit)
        .filter(|value| *value > 0)
        .ok_or(CpuBudgetError::InvalidLimit)?;
    let request_millis = resources
        .requests
        .get("cpu")
        .map(|request| cpu_quantity_millis(request).ok_or(CpuBudgetError::InvalidRequest))
        .transpose()?;
    if request_millis.is_some_and(|request| request > limit_millis) {
        return Err(CpuBudgetError::RequestExceedsLimit);
    }
    Ok(LicensedCpuBudget {
        limit_millis,
        request_millis,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn budget(request: Option<&str>, limit: Option<&str>) -> ResourceRequirements {
        ResourceRequirements {
            requests: request
                .map(|value| BTreeMap::from([("cpu".into(), value.into())]))
                .unwrap_or_default(),
            limits: limit.map(|value| BTreeMap::from([("cpu".into(), value.into())])),
        }
    }

    #[test]
    fn equivalent_cpu_forms_compare_exactly_without_rounding() {
        for limit in ["1", "1.000", "1000m"] {
            assert_eq!(
                validate_licensed_cpu(&budget(Some("0.125"), Some(limit))),
                Ok(LicensedCpuBudget {
                    limit_millis: 1_000,
                    request_millis: Some(125),
                })
            );
            assert!(validate_licensed_cpu(&budget(Some("1000m"), Some(limit))).is_ok());
            assert_eq!(
                validate_licensed_cpu(&budget(Some("1001m"), Some(limit))),
                Err(CpuBudgetError::RequestExceedsLimit)
            );
        }
    }

    #[test]
    fn licensed_limit_is_required_but_generic_resources_remain_optional() {
        let mut resources = budget(Some("1"), None);
        assert_eq!(
            validate_licensed_cpu(&resources),
            Err(CpuBudgetError::MissingLimit)
        );
        resources.limits = Some(BTreeMap::from([("memory".into(), "8Gi".into())]));
        assert_eq!(
            validate_licensed_cpu(&resources),
            Err(CpuBudgetError::MissingLimit)
        );
        assert!(serde_json::to_value(resources).is_ok());
        assert_eq!(CpuBudgetError::MissingLimit.field(), "limits.cpu");
        assert_eq!(
            CpuBudgetError::MissingLimit.code(),
            "LicensedCpuLimitRequired"
        );
    }

    #[test]
    fn invalid_or_overflowed_quantities_never_reserve_a_rounded_budget() {
        for invalid in [
            "",
            "NaN",
            "inf",
            "-1",
            "-1m",
            "0.0001",
            "1e3",
            "1Gi",
            "1.2.3",
            "18446744073709552",
            "18446744073709551616m",
        ] {
            assert_eq!(
                validate_licensed_cpu(&budget(None, Some(invalid))),
                Err(CpuBudgetError::InvalidLimit),
                "{invalid}"
            );
            assert_eq!(
                validate_licensed_cpu(&budget(Some(invalid), Some("1"))),
                Err(CpuBudgetError::InvalidRequest),
                "{invalid}"
            );
        }
        for zero in ["0", "0m", "0.000"] {
            assert_eq!(
                validate_licensed_cpu(&budget(None, Some(zero))),
                Err(CpuBudgetError::InvalidLimit)
            );
            assert_eq!(
                validate_licensed_cpu(&budget(Some(zero), Some("1")))
                    .unwrap()
                    .request_millis,
                Some(0)
            );
        }
        assert_eq!(
            validate_licensed_cpu(&budget(None, Some("1")))
                .unwrap()
                .request_millis,
            None
        );
        assert_eq!(cpu_quantity_millis("18446744073709551615m"), Some(u64::MAX));
        assert_eq!(cpu_quantity_millis("18446744073709551.616"), None);
    }
}
