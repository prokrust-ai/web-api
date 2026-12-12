//! Installation placement configuration accepted by the Web API.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WorkloadPlacementProfile {
    #[default]
    Standard,
    Arm64,
}

impl WorkloadPlacementProfile {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "standard" => Ok(Self::Standard),
            "arm64" => Ok(Self::Arm64),
            _ => Err("workload placement profile must be standard or arm64".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_only_fixed_profiles_parse() {
        assert_eq!(
            WorkloadPlacementProfile::default(),
            WorkloadPlacementProfile::Standard
        );
        assert_eq!(
            WorkloadPlacementProfile::parse("standard").unwrap(),
            WorkloadPlacementProfile::Standard
        );
        assert_eq!(
            WorkloadPlacementProfile::parse("arm64").unwrap(),
            WorkloadPlacementProfile::Arm64
        );
        for value in ["", "ARM64", "amd64", "gkeOptimizeUtilization", "arbitrary"] {
            assert!(WorkloadPlacementProfile::parse(value).is_err());
        }
    }
}
