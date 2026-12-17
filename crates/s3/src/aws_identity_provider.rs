use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use aws_config::ecs::EcsCredentialsProvider;
use aws_credential_types::Credentials;
use aws_credential_types::provider::{
    ProvideCredentials, SharedCredentialsProvider, error::CredentialsError, future,
};
use aws_sdk_sts::config::{BehaviorVersion, Region};
use tokio::sync::Mutex;

use crate::aws_diagnostic::AwsCredentialDiagnostic;
use crate::aws_identity::{AwsIdentityProvider, AwsRoleArn};
use crate::{S3Error, invalid};

const SYSTEM_TOKEN_FILE: &str = "/var/run/prokrust/aws/token";
const REFRESH_WINDOW: Duration = Duration::from_secs(300);

#[derive(Clone, Debug)]
struct InjectedIdentity {
    provider: AwsIdentityProvider,
    role_arn: String,
    token_file: PathBuf,
    container_uri: Option<String>,
    system: bool,
}

impl InjectedIdentity {
    fn reject_ambient(get: &impl Fn(&str) -> Option<String>) -> Result<(), S3Error> {
        for key in [
            "AWS_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_SESSION_TOKEN",
            "AWS_ENDPOINT_URL",
            "AWS_ENDPOINT_URL_STS",
            "AWS_ENDPOINT_URL_S3",
            "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
            "AWS_CONTAINER_AUTHORIZATION_TOKEN",
        ] {
            if get(key).is_some() {
                return Err(invalid(format!(
                    "{key} is forbidden for AWS workload identity"
                )));
            }
        }
        Ok(())
    }

    fn system(
        role_arn: &str,
        token_file: &str,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, S3Error> {
        AwsRoleArn::parse(role_arn)?;
        Self::reject_ambient(&get)?;
        if get("RP_ARTIFACT_AUTH_MODE").as_deref() != Some("workspace-irsa")
            || get("RP_ARTIFACT_WEB_IDENTITY_TOKEN_FILE").as_deref() != Some(token_file)
        {
            return Err(invalid(
                "System IRSA requires the dedicated STS token projection",
            ));
        }
        for key in [
            "AWS_ROLE_ARN",
            "AWS_WEB_IDENTITY_TOKEN_FILE",
            "AWS_CONTAINER_CREDENTIALS_FULL_URI",
            "AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE",
            "AWS_PROFILE",
            "AWS_SHARED_CREDENTIALS_FILE",
            "AWS_CONFIG_FILE",
            "RP_ARTIFACT_AWS_ROLE_ARN",
            "RP_ARTIFACT_AWS_IDENTITY_PROVIDER",
            "RP_ARTIFACT_ACCESS_KEY_ID_FILE",
            "RP_ARTIFACT_SECRET_ACCESS_KEY_FILE",
            "RP_ARTIFACT_SESSION_TOKEN_FILE",
        ] {
            if get(key).is_some() {
                return Err(invalid(format!("{key} conflicts with System IRSA")));
            }
        }
        Ok(Self {
            provider: AwsIdentityProvider::Irsa,
            role_arn: role_arn.into(),
            token_file: token_file.into(),
            container_uri: None,
            system: true,
        })
    }

    fn read(
        provider: AwsIdentityProvider,
        role_arn: &str,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, S3Error> {
        AwsRoleArn::parse(role_arn)?;
        Self::reject_ambient(&get)?;
        let required = |name: &str| {
            get(name).filter(|value| !value.is_empty()).ok_or_else(|| {
                invalid(format!(
                    "{name} is required for the selected AWS workload identity"
                ))
            })
        };
        let (token_file, container_uri) = match provider {
            AwsIdentityProvider::Irsa => {
                if required("AWS_ROLE_ARN")? != role_arn {
                    return Err(invalid(
                        "injected IRSA role does not match the admitted AWS role",
                    ));
                }
                if get("AWS_CONTAINER_CREDENTIALS_FULL_URI").is_some()
                    || get("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE").is_some()
                {
                    return Err(invalid(
                        "IRSA forbids container credential provider configuration",
                    ));
                }
                (required("AWS_WEB_IDENTITY_TOKEN_FILE")?, None)
            }
            AwsIdentityProvider::EksPodIdentity => {
                if get("AWS_ROLE_ARN").is_some() || get("AWS_WEB_IDENTITY_TOKEN_FILE").is_some() {
                    return Err(invalid("EKS Pod Identity forbids IRSA configuration"));
                }
                let uri = required("AWS_CONTAINER_CREDENTIALS_FULL_URI")?;
                if !matches!(
                    uri.as_str(),
                    "http://169.254.170.23/v1/credentials" | "http://[fd00:ec2::23]/v1/credentials"
                ) {
                    return Err(invalid(
                        "EKS Pod Identity requires the exact local EKS agent endpoint",
                    ));
                }
                let token = required("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE")?;
                if token
                    != "/var/run/secrets/pods.eks.amazonaws.com/serviceaccount/eks-pod-identity-token"
                {
                    return Err(invalid(
                        "EKS Pod Identity requires its projected authorization token file",
                    ));
                }
                (token, Some(uri))
            }
        };
        if !Path::new(&token_file).is_absolute()
            || Path::new(&token_file).components().any(|part| {
                matches!(
                    part,
                    std::path::Component::ParentDir | std::path::Component::CurDir
                )
            })
        {
            return Err(invalid(
                "AWS identity token file must be an absolute canonical path",
            ));
        }
        Ok(Self {
            provider,
            role_arn: role_arn.into(),
            token_file: token_file.into(),
            container_uri,
            system: false,
        })
    }

    fn from_environment(provider: AwsIdentityProvider, role_arn: &str) -> Result<Self, S3Error> {
        Self::read(provider, role_arn, environment)
    }

    fn verify_unchanged(&self) -> Result<(), S3Error> {
        let live = if self.system {
            Self::system(
                &self.role_arn,
                self.token_file
                    .to_str()
                    .ok_or_else(|| invalid("Invalid System token path"))?,
                environment,
            )?
        } else {
            Self::from_environment(self.provider, &self.role_arn)?
        };
        if self.token_file != live.token_file || self.container_uri != live.container_uri {
            return Err(invalid(
                "AWS identity injection changed after provider initialization",
            ));
        }
        if !self.token_file.is_file() {
            return Err(invalid("AWS projected identity token file is missing"));
        }
        Ok(())
    }
}

fn environment(name: &str) -> Option<String> {
    std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
}

#[derive(Debug)]
struct CallerIdentity {
    account: String,
    arn: String,
    user_id: String,
}

#[async_trait]
trait IdentityExchange: std::fmt::Debug + Send + Sync {
    async fn exchange(&self) -> Result<(Credentials, CallerIdentity), CredentialsError>;
}

#[derive(Debug)]
struct AwsExchange {
    injection: InjectedIdentity,
    region: String,
    sts_endpoint: String,
    container: Option<EcsCredentialsProvider>,
    session_policy: Option<String>,
}

impl AwsExchange {
    fn sts_config(&self) -> aws_sdk_sts::config::Builder {
        aws_sdk_sts::config::Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(self.region.clone()))
            .endpoint_url(&self.sts_endpoint)
            .timeout_config(
                aws_sdk_sts::config::timeout::TimeoutConfig::builder()
                    .operation_timeout(Duration::from_secs(30))
                    .build(),
            )
    }
}

#[async_trait]
impl IdentityExchange for AwsExchange {
    async fn exchange(&self) -> Result<(Credentials, CallerIdentity), CredentialsError> {
        self.injection.verify_unchanged().map_err(|_| {
            CredentialsError::invalid_configuration(AwsCredentialDiagnostic::new(
                "Selected",
                "InjectionValidation",
                "Configuration",
                false,
            ))
        })?;
        let started = Instant::now();
        let provider = if self.container.is_some() {
            "EksPodIdentity"
        } else {
            "IRSA"
        };
        let credentials = match &self.container {
            Some(container) => container.provide_credentials().await.map_err(|_| {
                CredentialsError::provider_error(AwsCredentialDiagnostic::new(
                    provider,
                    "ProviderExchange",
                    "Unknown",
                    true,
                ))
            })?,
            None => {
                // Read on every refresh, never retain or log the projected JWT.
                let token = std::fs::read_to_string(&self.injection.token_file).map_err(|_| {
                    CredentialsError::provider_error(AwsCredentialDiagnostic::new(
                        provider,
                        "TokenRead",
                        "Unreadable",
                        false,
                    ))
                })?;
                if token.trim().is_empty() {
                    return Err(CredentialsError::provider_error(
                        AwsCredentialDiagnostic::new(provider, "TokenRead", "Empty", true),
                    ));
                }
                let client = aws_sdk_sts::Client::from_conf(self.sts_config().build());
                let output = client
                    .assume_role_with_web_identity()
                    .role_arn(&self.injection.role_arn)
                    .role_session_name("prokrust-runtime")
                    .web_identity_token(token)
                    .set_policy(self.session_policy.clone())
                    .send()
                    .await
                    .map_err(|error| {
                        CredentialsError::provider_error(AwsCredentialDiagnostic::sdk(
                            provider,
                            "ProviderExchange",
                            started,
                            &error,
                        ))
                    })?;
                let value = output.credentials.ok_or_else(|| {
                    CredentialsError::provider_error(AwsCredentialDiagnostic::new(
                        provider,
                        "CredentialFreshness",
                        "MissingCredentials",
                        false,
                    ))
                })?;
                let expiration = SystemTime::try_from(value.expiration).map_err(|_| {
                    CredentialsError::provider_error(AwsCredentialDiagnostic::new(
                        provider,
                        "CredentialFreshness",
                        "InvalidExpiration",
                        false,
                    ))
                })?;
                Credentials::new(
                    value.access_key_id,
                    value.secret_access_key,
                    Some(value.session_token),
                    Some(expiration),
                    "prokrust-irsa",
                )
            }
        };
        // Explicit static credentials from this exchange only. No SDK default
        // chain, profile, node metadata, or environment endpoint resolution.
        let client = aws_sdk_sts::Client::from_conf(
            self.sts_config()
                .credentials_provider(credentials.clone())
                .build(),
        );
        let started = Instant::now();
        let output = client.get_caller_identity().send().await.map_err(|error| {
            CredentialsError::provider_error(AwsCredentialDiagnostic::sdk(
                provider,
                "CallerVerification",
                started,
                &error,
            ))
        })?;
        let caller = CallerIdentity {
            account: output.account.unwrap_or_default(),
            arn: output.arn.unwrap_or_default(),
            user_id: output.user_id.unwrap_or_default(),
        };
        Ok((credentials, caller))
    }
}

#[derive(Debug)]
struct VerifiedCredentials {
    role: AwsRoleArn,
    exchange: Arc<dyn IdentityExchange>,
    cached: Mutex<Option<Credentials>>,
}

impl VerifiedCredentials {
    async fn credentials(&self) -> Result<Credentials, CredentialsError> {
        let mut cache = self.cached.lock().await;
        if let Some(credentials) = &*cache
            && credentials.expiry().is_some_and(|expiry| {
                expiry
                    .duration_since(SystemTime::now())
                    .is_ok_and(|left| left > REFRESH_WINDOW)
            })
        {
            return Ok(credentials.clone());
        }
        let acquisition = if cache.is_some() { "Refresh" } else { "First" };
        let started = Instant::now();
        let (credentials, caller) = self.exchange.exchange().await.map_err(|error| {
            let mut safe = AwsCredentialDiagnostic::find(&error).unwrap_or_else(|| {
                AwsCredentialDiagnostic::new("Selected", "ProviderExchange", "Unknown", true)
            });
            safe.acquisition = acquisition;
            safe.elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
            CredentialsError::provider_error(safe)
        })?;
        if !self
            .role
            .matches_caller(&caller.account, &caller.arn, &caller.user_id)
        {
            return Err(CredentialsError::provider_error(
                AwsCredentialDiagnostic::new(
                    "Selected",
                    "CallerVerification",
                    "RoleMismatch",
                    false,
                ),
            ));
        }
        if credentials
            .expiry()
            .is_none_or(|expiry| expiry <= SystemTime::now())
            || credentials.session_token().is_none_or(str::is_empty)
        {
            return Err(CredentialsError::provider_error(
                AwsCredentialDiagnostic::new(
                    "Selected",
                    "CredentialFreshness",
                    "InvalidTemporaryCredentials",
                    false,
                ),
            ));
        }
        *cache = Some(credentials.clone());
        Ok(credentials)
    }
}

impl ProvideCredentials for VerifiedCredentials {
    fn provide_credentials<'a>(&'a self) -> future::ProvideCredentials<'a>
    where
        Self: 'a,
    {
        future::ProvideCredentials::new(self.credentials())
    }
}

/// Select exactly one injected workload provider against an admitted role.
/// Refresh and STS caller verification are shared by SDK and object_store users.
/// Failure never falls back to environment keys, profiles, or node credentials.
pub fn workload_identity_credentials(
    provider: AwsIdentityProvider,
    role_arn: &str,
    region: &str,
) -> Result<SharedCredentialsProvider, S3Error> {
    let injection = InjectedIdentity::from_environment(provider, role_arn)?;
    verified_provider(injection, region, SystemIrsaScope::Writer)
}

/// Session permissions for an installation using its own projected service account token.
/// The caller must authorize the workspace, exact role and storage root before construction.
#[derive(Clone, Copy, Debug)]
pub enum SystemIrsaScope<'a> {
    /// Use the workspace writer's IAM grants for publication and verification.
    Writer,
    /// Read objects below an approved storage root, including S3-managed KMS decryption.
    ReadOnly { bucket: &'a str, prefix: &'a str },
    /// List and delete only at the four frozen profile cleanup prefixes.
    Cleanup {
        bucket: &'a str,
        prefixes: &'a [String; 4],
    },
}

fn bucket_arn(partition: &str, bucket: &str) -> Result<String, S3Error> {
    let uri = crate::S3Uri::parse(&format!("s3://{bucket}/"))?;
    if uri.bucket != bucket {
        return Err(invalid("Invalid session bucket"));
    }
    Ok(format!("arn:{partition}:s3:::{bucket}"))
}

fn policy_prefix(prefix: &str) -> Result<String, S3Error> {
    // IAM wildcards and policy variables must never come from a storage key.
    if !prefix.is_ascii()
        || prefix.chars().any(char::is_control)
        || prefix.contains(['*', '?', '\\'])
        || prefix.contains("${")
        || prefix.starts_with('/')
        || prefix.ends_with("//")
    {
        return Err(invalid("Invalid session prefix"));
    }
    crate::canonical_prefix(prefix)
}

impl SystemIrsaScope<'_> {
    fn policy(self, role: &AwsRoleArn, region: &str) -> Result<Option<String>, S3Error> {
        use serde_json::json;
        let statements = match self {
            Self::Writer => return Ok(None),
            Self::ReadOnly { bucket, prefix } => {
                let arn = bucket_arn(&role.partition, bucket)?;
                let root = policy_prefix(prefix)?;
                json!([
                    {"Effect":"Deny","NotAction":["s3:GetObject","s3:GetObjectVersion","kms:Decrypt","sts:GetCallerIdentity"],"Resource":"*"},
                    {"Effect":"Allow","Action":["s3:GetObject","s3:GetObjectVersion"],"Resource":format!("{arn}/{root}*")},
                    {"Effect":"Allow","Action":"kms:Decrypt","Resource":"*",
                     "Condition":{"StringEquals":{"kms:ViaService":format!("s3.{region}.amazonaws.com")}}}
                ])
            }
            Self::Cleanup { bucket, prefixes } => {
                let arn = bucket_arn(&role.partition, bucket)?;
                let mut objects = Vec::new();
                for prefix in prefixes {
                    if prefix.is_empty() || policy_prefix(prefix)? != *prefix {
                        return Err(invalid("Cleanup requires canonical nonempty prefixes"));
                    }
                    objects.push(format!("{arn}/{prefix}*"));
                }
                json!([
                    {"Effect":"Allow","Action":"s3:ListBucket","Resource":arn,
                     "Condition":{"StringEquals":{"s3:prefix":prefixes}}},
                    {"Effect":"Allow","Action":"s3:DeleteObject","Resource":objects}
                ])
            }
        };
        let policy = json!({"Version":"2012-10-17","Statement":statements}).to_string();
        if policy.len() > 2048 {
            return Err(invalid("System IRSA session policy exceeds the STS limit"));
        }
        Ok(Some(policy))
    }
}

/// Exchange the installation's dedicated STS projection for one authorized IRSA role.
/// Each provider has its own refresh cache. Never pass a role from an artifact URI or API request.
pub fn system_irsa_credentials(
    role_arn: &str,
    region: &str,
    scope: SystemIrsaScope<'_>,
) -> Result<SharedCredentialsProvider, S3Error> {
    let injection = InjectedIdentity::system(role_arn, SYSTEM_TOKEN_FILE, environment)?;
    verified_provider(injection, region, scope)
}

/// Build an object_store provider restricted to reads under the authorized S3 root.
pub fn system_irsa_read_only_object_store_credentials(
    role_arn: &str,
    region: &str,
    bucket: &str,
    prefix: &str,
) -> Result<object_store::aws::AwsCredentialProvider, S3Error> {
    Ok(Arc::new(ObjectStoreAwsCredentials(
        system_irsa_credentials(
            role_arn,
            region,
            SystemIrsaScope::ReadOnly { bucket, prefix },
        )?,
    )))
}

fn verified_provider(
    injection: InjectedIdentity,
    region: &str,
    scope: SystemIrsaScope<'_>,
) -> Result<SharedCredentialsProvider, S3Error> {
    let role = AwsRoleArn::parse(&injection.role_arn)?;
    role.endpoint_suffix(region)?;
    let sts_suffix = if role.partition == "aws-cn" {
        "api.amazonwebservices.com.cn"
    } else {
        "api.aws"
    };
    injection.verify_unchanged()?;
    let provider = injection.provider;
    let exchange = AwsExchange {
        injection,
        session_policy: scope.policy(&role, region)?,
        region: region.into(),
        sts_endpoint: format!("https://sts.{region}.{sts_suffix}"),
        container: (provider == AwsIdentityProvider::EksPodIdentity)
            .then(|| EcsCredentialsProvider::builder().build()),
    };
    Ok(SharedCredentialsProvider::new(VerifiedCredentials {
        role,
        exchange: Arc::new(exchange),
        cached: Mutex::new(None),
    }))
}

/// object_store uses the same refreshing and verified credential source as the SDK.
pub fn workload_identity_object_store_credentials(
    provider: AwsIdentityProvider,
    role_arn: &str,
    region: &str,
) -> Result<object_store::aws::AwsCredentialProvider, S3Error> {
    Ok(Arc::new(ObjectStoreAwsCredentials(
        workload_identity_credentials(provider, role_arn, region)?,
    )))
}

#[derive(Debug)]
struct ObjectStoreAwsCredentials(SharedCredentialsProvider);

#[async_trait]
impl object_store::CredentialProvider for ObjectStoreAwsCredentials {
    type Credential = object_store::aws::AwsCredential;

    async fn get_credential(&self) -> object_store::Result<Arc<Self::Credential>> {
        let credentials =
            self.0
                .provide_credentials()
                .await
                .map_err(|error| object_store::Error::Generic {
                    store: "S3",
                    source: Box::new(AwsCredentialDiagnostic::find(&error).unwrap_or_else(|| {
                        AwsCredentialDiagnostic::new(
                            "Selected",
                            "ProviderExchange",
                            "Unknown",
                            true,
                        )
                    })),
                })?;
        Ok(Arc::new(object_store::aws::AwsCredential {
            key_id: credentials.access_key_id().to_owned(),
            secret_key: credentials.secret_access_key().to_owned(),
            token: credentials.session_token().map(str::to_owned),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const ROLE: &str = "arn:aws:iam::123456789012:role/path/reader";

    #[derive(Debug)]
    struct UnsafeProvider;
    impl ProvideCredentials for UnsafeProvider {
        fn provide_credentials<'a>(&'a self) -> future::ProvideCredentials<'a>
        where
            Self: 'a,
        {
            future::ProvideCredentials::new(async {
                Err(CredentialsError::provider_error(
                    "Authorization: SECRET_ACCESS_KEY token=private",
                ))
            })
        }
    }

    #[tokio::test]
    async fn object_store_adapter_preserves_safe_type_and_discards_raw_provider_cause() {
        use object_store::CredentialProvider;
        let adapter = ObjectStoreAwsCredentials(SharedCredentialsProvider::new(UnsafeProvider));
        let error = adapter.get_credential().await.unwrap_err();
        let safe = AwsCredentialDiagnostic::find(&error).unwrap();
        assert_eq!(safe.category, "Unknown");
        assert!(safe.retryable);
        assert!(!format!("{error:?} {error}").contains("SECRET_ACCESS_KEY"));
    }

    #[test]
    fn injected_provider_configuration_is_exact_and_rejects_ambient_conflicts() {
        let irsa = BTreeMap::from([
            ("AWS_ROLE_ARN", ROLE),
            ("AWS_WEB_IDENTITY_TOKEN_FILE", "/var/run/projected/token"),
        ]);
        let read = |vars: &BTreeMap<&str, &str>, provider| {
            InjectedIdentity::read(provider, ROLE, |name| vars.get(name).map(|s| s.to_string()))
        };
        read(&irsa, AwsIdentityProvider::Irsa).unwrap();
        for (name, value) in [
            ("AWS_ACCESS_KEY_ID", "fake"),
            ("AWS_SESSION_TOKEN", "fake"),
            ("AWS_ENDPOINT_URL_STS", "https://evil"),
            ("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI", "/foo"),
            (
                "AWS_CONTAINER_CREDENTIALS_FULL_URI",
                "http://169.254.170.23/v1/credentials",
            ),
            ("AWS_ROLE_ARN", "arn:aws:iam::123456789012:role/other"),
        ] {
            let mut vars = irsa.clone();
            vars.insert(name, value);
            assert!(read(&vars, AwsIdentityProvider::Irsa).is_err(), "{name}");
        }
        let mut pod = BTreeMap::from([
            (
                "AWS_CONTAINER_CREDENTIALS_FULL_URI",
                "http://169.254.170.23/v1/credentials",
            ),
            (
                "AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE",
                "/var/run/secrets/pods.eks.amazonaws.com/serviceaccount/eks-pod-identity-token",
            ),
        ]);
        read(&pod, AwsIdentityProvider::EksPodIdentity).unwrap();
        pod.insert(
            "AWS_CONTAINER_CREDENTIALS_FULL_URI",
            "http://[fd00:ec2::23]/v1/credentials",
        );
        read(&pod, AwsIdentityProvider::EksPodIdentity).unwrap();
        for uri in [
            "https://evil.example/creds",
            "http://127.0.0.1/v1/credentials",
            "http://169.254.170.2/v1/credentials",
            "http://169.254.170.23/v1/credentials?role=other",
        ] {
            pod.insert("AWS_CONTAINER_CREDENTIALS_FULL_URI", uri);
            assert!(read(&pod, AwsIdentityProvider::EksPodIdentity).is_err());
        }
        assert!(read(&BTreeMap::new(), AwsIdentityProvider::Irsa).is_err());
        assert!(read(&irsa, AwsIdentityProvider::EksPodIdentity).is_err());
    }

    #[test]
    fn system_projection_requires_opt_in_and_rejects_ambient_providers() {
        let config = BTreeMap::from([
            ("RP_ARTIFACT_AUTH_MODE", "workspace-irsa"),
            ("RP_ARTIFACT_WEB_IDENTITY_TOKEN_FILE", SYSTEM_TOKEN_FILE),
        ]);
        let read = |vars: &BTreeMap<&str, &str>| {
            InjectedIdentity::system(ROLE, SYSTEM_TOKEN_FILE, |key| {
                vars.get(key).map(|s| s.to_string())
            })
        };
        let projected = read(&config).unwrap();
        assert!(projected.system);
        assert_eq!(projected.token_file, Path::new(SYSTEM_TOKEN_FILE));
        for key in config.keys() {
            let mut missing = config.clone();
            missing.remove(key);
            assert!(read(&missing).is_err());
        }
        for key in [
            "RP_ARTIFACT_WEB_IDENTITY_TOKEN_FILE",
            "RP_ARTIFACT_AUTH_MODE",
            "RP_ARTIFACT_AWS_ROLE_ARN",
            "RP_ARTIFACT_AWS_IDENTITY_PROVIDER",
            "RP_ARTIFACT_SECRET_ACCESS_KEY_FILE",
            "AWS_ACCESS_KEY_ID",
            "AWS_ROLE_ARN",
            "AWS_WEB_IDENTITY_TOKEN_FILE",
            "AWS_ENDPOINT_URL_STS",
            "AWS_ENDPOINT_URL_S3",
            "AWS_CONTAINER_CREDENTIALS_FULL_URI",
            "AWS_PROFILE",
            "AWS_CONFIG_FILE",
        ] {
            let mut mixed = config.clone();
            mixed.insert(key, "conflict");
            assert!(read(&mixed).is_err(), "{key}");
        }
        assert!(InjectedIdentity::system("bogus", SYSTEM_TOKEN_FILE, |_| None).is_err());
    }

    #[test]
    fn sessions_are_bound_to_literal_object_roots_and_operation() {
        use serde_json::{Value, json};
        let role = AwsRoleArn::parse(ROLE).unwrap();
        let policy = |scope: SystemIrsaScope<'_>| scope.policy(&role, "us-east-1");
        assert_eq!(policy(SystemIrsaScope::Writer).unwrap(), None);
        let read = |bucket, prefix| policy(SystemIrsaScope::ReadOnly { bucket, prefix });
        let api: Value = serde_json::from_str(&read("store", "team").unwrap().unwrap()).unwrap();
        let statements = &api["Statement"];
        assert_eq!(statements[0]["Effect"], "Deny");
        assert_eq!(
            statements[0]["NotAction"],
            json!([
                "s3:GetObject",
                "s3:GetObjectVersion",
                "kms:Decrypt",
                "sts:GetCallerIdentity"
            ])
        );
        assert_eq!(statements[1]["Resource"], "arn:aws:s3:::store/team/*");
        assert_eq!(
            statements[1]["Action"],
            json!(["s3:GetObject", "s3:GetObjectVersion"])
        );
        assert_eq!(
            statements[2]["Condition"]["StringEquals"]["kms:ViaService"],
            "s3.us-east-1.amazonaws.com"
        );
        for prefix in [
            "*",
            "team?",
            "${aws:username}",
            "a/../b",
            "/x",
            "x//",
            "x//y",
            "x\\y",
            "x\ny",
        ] {
            assert!(read("store", prefix).is_err(), "{prefix}");
        }
        for bucket in ["*", "store/*", "bucket/other", "bucket/", ""] {
            assert!(read(bucket, "team").is_err(), "{bucket}");
        }
        let mut prefixes = [
            "a/profiles/id/",
            "b/profiles/id/",
            "b/runs/id/",
            "c/runs/id/",
        ]
        .map(String::from);
        let cleanup = |prefixes: &[String; 4]| {
            policy(SystemIrsaScope::Cleanup {
                bucket: "store",
                prefixes,
            })
        };
        let gc: Value = serde_json::from_str(&cleanup(&prefixes).unwrap().unwrap()).unwrap();
        let statements = &gc["Statement"];
        assert_eq!(statements[0]["Action"], "s3:ListBucket");
        assert_eq!(
            statements[0]["Condition"]["StringEquals"]["s3:prefix"],
            json!(prefixes)
        );
        assert_eq!(statements[1]["Action"], "s3:DeleteObject");
        assert_eq!(
            statements[1]["Resource"],
            json!(prefixes.clone().map(|p| format!("arn:aws:s3:::store/{p}*")))
        );
        for invalid in [
            "",
            "a/id",
            "a/*/",
            "a/../",
            &format!("{}/", "a".repeat(1024)),
        ] {
            prefixes[0] = invalid.into();
            assert!(cleanup(&prefixes).is_err());
        }
    }

    #[derive(Debug)]
    struct FakeExchange {
        calls: AtomicUsize,
    }
    #[async_trait]
    impl IdentityExchange for FakeExchange {
        async fn exchange(&self) -> Result<(Credentials, CallerIdentity), CredentialsError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            let role = if n < 2 { "reader" } else { "other" };
            Ok((
                Credentials::new(
                    format!("FAKE{n}"),
                    "fake",
                    Some("synthetic-token".into()),
                    Some(SystemTime::now() + Duration::from_secs(3600)),
                    "fake",
                ),
                CallerIdentity {
                    account: "123456789012".into(),
                    arn: format!("arn:aws:sts::123456789012:assumed-role/{role}/session"),
                    user_id: "AROA:session".into(),
                },
            ))
        }
    }

    #[tokio::test]
    async fn refresh_is_cached_and_rechecks_identity_before_replacing_credentials() {
        let exchange = Arc::new(FakeExchange {
            calls: AtomicUsize::new(0),
        });
        let provider = VerifiedCredentials {
            role: AwsRoleArn::parse(ROLE).unwrap(),
            exchange: exchange.clone(),
            cached: Mutex::new(None),
        };
        assert_eq!(
            provider.credentials().await.unwrap().access_key_id(),
            "FAKE0"
        );
        assert_eq!(
            provider.credentials().await.unwrap().access_key_id(),
            "FAKE0"
        );
        assert_eq!(exchange.calls.load(Ordering::SeqCst), 1);
        *provider.cached.lock().await = None;
        assert_eq!(
            provider.credentials().await.unwrap().access_key_id(),
            "FAKE1"
        );
        *provider.cached.lock().await = None;
        assert!(matches!(
            provider.credentials().await.unwrap_err(),
            CredentialsError::ProviderError { .. }
        ));
        assert!(provider.cached.lock().await.is_none());
    }
    #[test]
    fn irsa_refresh_rereads_rotated_token_and_object_store_shares_verification() {
        const CHILD: &str = "PROKRUST_SYNTHETIC_IRSA_REFRESH_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async {
                let injection =
                    InjectedIdentity::from_environment(AwsIdentityProvider::Irsa, ROLE).unwrap();
                let token_path = injection.token_file.clone();
                let exchange = Arc::new(AwsExchange {
                    injection,
                    region: "us-east-1".into(),
                    // Only this private test constructor accepts a loopback STS fixture.
                    sts_endpoint: std::env::var("PROKRUST_SYNTHETIC_STS_ENDPOINT").unwrap(),
                    container: None,
                    session_policy: None,
                });
                let provider = Arc::new(VerifiedCredentials {
                    role: AwsRoleArn::parse(ROLE).unwrap(),
                    exchange,
                    cached: Mutex::new(None),
                });
                assert_eq!(
                    provider.credentials().await.unwrap().access_key_id(),
                    "ASIASYNTHETICreader0"
                );
                std::fs::write(&token_path, "synthetic-rotated-token").unwrap();
                *provider.cached.lock().await = None;
                // Exercise object_store's adapter on the second refresh, rather
                // than merely checking that SDK credentials were copied once.
                use object_store::CredentialProvider;
                #[derive(Debug)]
                struct SharedTestProvider(Arc<VerifiedCredentials>);
                impl ProvideCredentials for SharedTestProvider {
                    fn provide_credentials<'a>(&'a self) -> future::ProvideCredentials<'a>
                    where
                        Self: 'a,
                    {
                        future::ProvideCredentials::new(self.0.credentials())
                    }
                }
                let adapter = ObjectStoreAwsCredentials(SharedCredentialsProvider::new(
                    SharedTestProvider(provider),
                ));
                assert_eq!(
                    adapter.get_credential().await.unwrap().key_id,
                    "ASIASYNTHETICreader1"
                );
            });
            return;
        }
        let directory = std::env::temp_dir().join(format!(
            "prokrust-synthetic-irsa-refresh-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let token_path = directory.join("token");
        std::fs::write(&token_path, "synthetic-initial-token").unwrap();
        let (endpoint, server) = sts_fixture("reader", false);
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "aws_identity_provider::tests::irsa_refresh_rereads_rotated_token_and_object_store_shares_verification", "--nocapture"])
            .env_clear().env(CHILD,"1")
            .env("AWS_ROLE_ARN",ROLE).env("AWS_WEB_IDENTITY_TOKEN_FILE",&token_path)
            .env("PROKRUST_SYNTHETIC_STS_ENDPOINT",endpoint)
            .output().unwrap();
        // Synthetic fixture output contains no customer tokens or credentials.
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        server.join().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn system_roles_use_independent_verified_sessions_and_refresh_tokens() {
        const CHILD: &str = "PROKRUST_SYNTHETIC_SYSTEM_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let token = environment("RP_ARTIFACT_WEB_IDENTITY_TOKEN_FILE").unwrap();
            let make = |name: &str, scope: SystemIrsaScope<'_>| {
                let arn = format!("arn:aws:iam::123456789012:role/path/{name}");
                let role = AwsRoleArn::parse(&arn).unwrap();
                let exchange = AwsExchange {
                    injection: InjectedIdentity::system(&arn, &token, environment).unwrap(),
                    region: "us-east-1".into(),
                    sts_endpoint: environment(name).unwrap(),
                    container: None,
                    session_policy: scope.policy(&role, "us-east-1").unwrap(),
                };
                VerifiedCredentials {
                    role,
                    exchange: Arc::new(exchange),
                    cached: Mutex::new(None),
                }
            };
            let alpha = make(
                "alpha",
                SystemIrsaScope::ReadOnly {
                    bucket: "alpha-store",
                    prefix: "team/",
                },
            );
            let beta = make("beta", SystemIrsaScope::Writer);
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let (a, b) = tokio::join!(alpha.credentials(), beta.credentials());
                assert_eq!(a.unwrap().access_key_id(), "ASIASYNTHETICalpha0");
                assert_eq!(b.unwrap().access_key_id(), "ASIASYNTHETICbeta0");
                std::fs::write(&token, "synthetic-rotated-token").unwrap();
                *alpha.cached.lock().await = None;
                assert_eq!(
                    alpha.credentials().await.unwrap().access_key_id(),
                    "ASIASYNTHETICalpha1"
                );
                assert_eq!(
                    beta.credentials().await.unwrap().access_key_id(),
                    "ASIASYNTHETICbeta0"
                );
                *beta.cached.lock().await = None;
                assert_eq!(
                    beta.credentials().await.unwrap().access_key_id(),
                    "ASIASYNTHETICbeta1"
                );
                std::fs::remove_file(&token).unwrap();
                *alpha.cached.lock().await = None;
                assert!(alpha.credentials().await.is_err());
                assert!(alpha.cached.lock().await.is_none());
                assert_eq!(
                    beta.credentials().await.unwrap().access_key_id(),
                    "ASIASYNTHETICbeta1"
                );
            });
            return;
        }
        let directory =
            std::env::temp_dir().join(format!("prokrust-system-irsa-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let token = directory.join("token");
        std::fs::write(&token, "synthetic-initial-token").unwrap();
        let (alpha, a) = sts_fixture("alpha", true);
        let (beta, b) = sts_fixture("beta", false);
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "aws_identity_provider::tests::system_roles_use_independent_verified_sessions_and_refresh_tokens", "--nocapture"])
            .env_clear().env(CHILD,"1")
            .env("RP_ARTIFACT_AUTH_MODE", "workspace-irsa")
            .env("RP_ARTIFACT_WEB_IDENTITY_TOKEN_FILE", token)
            .env("alpha",alpha).env("beta",beta)
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        a.join().unwrap();
        b.join().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn sts_fixture(role: &'static str, read_only: bool) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for index in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let count = stream.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buffer[..count]);
                    if let Some(header_end) =
                        bytes.windows(4).position(|value| value == b"\r\n\r\n")
                    {
                        let headers = String::from_utf8_lossy(&bytes[..header_end]);
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|value| value.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= header_end + 4 + length {
                            break;
                        }
                    }
                }
                let request = String::from_utf8(bytes).unwrap();
                let body = if index % 2 == 0 {
                    let token = if index == 0 {
                        "synthetic-initial-token"
                    } else {
                        "synthetic-rotated-token"
                    };
                    assert!(request.contains("Action=AssumeRoleWithWebIdentity"));
                    assert!(request.contains(token));
                    assert!(request.contains(&format!("%2F{role}")));
                    assert_eq!(request.contains("Policy="), read_only);
                    if read_only {
                        assert!(request.contains("GetObject") && request.contains("alpha-store"));
                        assert!(!request.contains("PutObject"));
                    }
                    format!(
                        "<AssumeRoleWithWebIdentityResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\"><AssumeRoleWithWebIdentityResult><Credentials><AccessKeyId>ASIASYNTHETIC{role}{}</AccessKeyId><SecretAccessKey>synthetic-secret</SecretAccessKey><SessionToken>synthetic-session</SessionToken><Expiration>2099-01-01T00:00:00Z</Expiration></Credentials></AssumeRoleWithWebIdentityResult><ResponseMetadata><RequestId>synthetic</RequestId></ResponseMetadata></AssumeRoleWithWebIdentityResponse>",
                        index / 2
                    )
                } else {
                    assert!(request.contains("Action=GetCallerIdentity"));
                    assert!(request.contains(&format!("ASIASYNTHETIC{role}{}", index / 2)));
                    format!(
                        "<GetCallerIdentityResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\"><GetCallerIdentityResult><Arn>arn:aws:sts::123456789012:assumed-role/{role}/prokrust-runtime</Arn><UserId>AROA:prokrust-runtime</UserId><Account>123456789012</Account></GetCallerIdentityResult><ResponseMetadata><RequestId>synthetic</RequestId></ResponseMetadata></GetCallerIdentityResponse>"
                    )
                };
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        (endpoint, server)
    }
}
