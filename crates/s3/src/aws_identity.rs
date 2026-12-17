//! Exact AWS workload identity contracts, independent of ambient SDK chains.

pub use crate::aws_identity_provider::{
    SystemIrsaScope, system_irsa_credentials, system_irsa_read_only_object_store_credentials,
    workload_identity_credentials, workload_identity_object_store_credentials,
};

use crate::{S3Error, invalid};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AwsIdentityProvider {
    Irsa,
    EksPodIdentity,
}

impl AwsIdentityProvider {
    pub fn parse(value: &str) -> Result<Self, S3Error> {
        match value {
            "irsa" => Ok(Self::Irsa),
            "eks-pod-identity" => Ok(Self::EksPodIdentity),
            _ => Err(invalid(
                "AWS identity provider must be irsa or eks-pod-identity",
            )),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AwsRoleArn {
    pub partition: String,
    pub account: String,
    pub role_name: String,
}

impl AwsRoleArn {
    pub fn parse(value: &str) -> Result<Self, S3Error> {
        let fields: Vec<_> = value.splitn(6, ':').collect();
        if fields.len() != 6
            || fields[0] != "arn"
            || !matches!(fields[1], "aws" | "aws-us-gov" | "aws-cn")
            || fields[2] != "iam"
            || !fields[3].is_empty()
            || fields[4].len() != 12
            || !fields[4].bytes().all(|b| b.is_ascii_digit())
            || value.len() > 2048
        {
            return Err(invalid(
                "workload identity requires an exact supported IAM role ARN",
            ));
        }
        let path = fields[5]
            .strip_prefix("role/")
            .ok_or_else(|| invalid("AWS identity must select an IAM role"))?;
        if path.split('/').any(|s| {
            s.is_empty()
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+=,.@_-".contains(&b))
        }) {
            return Err(invalid("invalid IAM role path"));
        }
        let role_name = path.rsplit('/').next().unwrap_or_default();
        if role_name.is_empty() || role_name.len() > 64 {
            return Err(invalid("invalid IAM role name"));
        }
        Ok(Self {
            partition: fields[1].into(),
            account: fields[4].into(),
            role_name: role_name.into(),
        })
    }

    /// STS removes an IAM role's path from the assumed-role ARN. Role names are
    /// unique in an account, so compare partition, account, and full role name.
    pub fn matches_caller(&self, account: &str, arn: &str, user_id: &str) -> bool {
        let prefix = format!(
            "arn:{}:sts::{}:assumed-role/{}/",
            self.partition, self.account, self.role_name
        );
        let Some(session) = arn.strip_prefix(&prefix) else {
            return false;
        };
        account == self.account
            && !session.is_empty()
            && !session.contains('/')
            && user_id
                .split_once(':')
                .is_some_and(|(id, user_session)| !id.is_empty() && user_session == session)
    }

    pub fn endpoint_suffix(&self, region: &str) -> Result<&'static str, S3Error> {
        if region.is_empty()
            || region.len() > 64
            || !region
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(invalid("invalid AWS workload identity region"));
        }
        match self.partition.as_str() {
            "aws-cn" if region.starts_with("cn-") => Ok("amazonaws.com.cn"),
            "aws-us-gov" if region.starts_with("us-gov-") => Ok("amazonaws.com"),
            "aws" if !region.starts_with("cn-") && !region.starts_with("us-gov-") => {
                Ok("amazonaws.com")
            }
            _ => Err(invalid(
                "AWS identity partition does not match the configured region",
            )),
        }
    }

    pub fn validate_s3_endpoint(
        &self,
        region: &str,
        endpoint: Option<&str>,
    ) -> Result<(), S3Error> {
        let suffix = self.endpoint_suffix(region)?;
        if let Some(endpoint) = endpoint
            && endpoint != format!("https://s3.{region}.{suffix}")
            && endpoint != format!("https://s3.dualstack.{region}.{suffix}")
        {
            return Err(invalid(
                "AWS workload identity requires the regional AWS S3 HTTPS endpoint",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caller_identity_is_bound_to_exact_account_partition_and_role() {
        let role = AwsRoleArn::parse("arn:aws:iam::123456789012:role/team/reader").unwrap();
        assert!(role.matches_caller(
            "123456789012",
            "arn:aws:sts::123456789012:assumed-role/reader/session",
            "AROA123:session"
        ));
        for (account, arn, id) in [
            (
                "999999999999",
                "arn:aws:sts::123456789012:assumed-role/reader/session",
                "AROA:session",
            ),
            (
                "123456789012",
                "arn:aws-cn:sts::123456789012:assumed-role/reader/session",
                "AROA:session",
            ),
            (
                "123456789012",
                "arn:aws:sts::123456789012:assumed-role/reader-other/session",
                "AROA:session",
            ),
            (
                "123456789012",
                "arn:aws:iam::123456789012:role/reader",
                "AROA:session",
            ),
            (
                "123456789012",
                "arn:aws:sts::123456789012:assumed-role/reader/session",
                "AROA:other",
            ),
        ] {
            assert!(!role.matches_caller(account, arn, id));
        }
    }

    #[test]
    fn identity_endpoints_cannot_escape_to_compatible_storage_or_other_partitions() {
        let role = AwsRoleArn::parse("arn:aws:iam::123456789012:role/reader").unwrap();
        for endpoint in [
            None,
            Some("https://s3.us-east-1.amazonaws.com"),
            Some("https://s3.dualstack.us-east-1.amazonaws.com"),
        ] {
            role.validate_s3_endpoint("us-east-1", endpoint).unwrap();
        }
        for endpoint in [
            "http://s3.us-east-1.amazonaws.com",
            "https://s3.us-east-1.amazonaws.com.evil",
            "https://localhost",
            "https://s3.us-east-1.amazonaws.com/path",
            "https://s3.us-west-2.amazonaws.com",
            "https://s3.us-east-1.amazonaws.com.cn",
        ] {
            assert!(
                role.validate_s3_endpoint("us-east-1", Some(endpoint))
                    .is_err()
            );
        }
        assert!(role.validate_s3_endpoint("cn-north-1", None).is_err());
        assert!(role.validate_s3_endpoint("us-east-1.evil", None).is_err());
        for bad in [
            "arn:aws:iam::123:role/reader",
            "arn:aws:iam::123456789012:user/reader",
            "arn:aws:iam::123456789012:role/a//b",
            "arn:aws:iam::123456789012:role/a/invalid role",
        ] {
            assert!(AwsRoleArn::parse(bad).is_err());
        }
    }
}
