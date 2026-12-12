//! Object storage URI validation and refreshable GCS artifact credentials.

use google_cloud_auth::credentials::{self, AccessTokenCredentials};
use object_store::{
    ObjectStore,
    gcp::{GcpCredential, GoogleCloudStorageBuilder},
};
use prokrust_contracts::validate_object_storage_uri;
use serde::{Deserialize, Serialize};
use std::{env, fs, sync::Arc, time::Duration};
type StorageResult<T> = Result<T, String>;
fn invalid(msg: impl Into<String>) -> String {
    msg.into()
}
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoreBackend {
    #[default]
    S3,
    #[serde(rename = "GCS")]
    Gcs,
}

impl StoreBackend {
    pub fn is_s3(&self) -> bool {
        *self == Self::S3
    }
    pub fn scheme(self) -> &'static str {
        match self {
            Self::S3 => "s3",
            Self::Gcs => "gs",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoreConfig {
    #[serde(default, skip_serializing_if = "StoreBackend::is_s3")]
    pub backend: StoreBackend,
    pub endpoint: Option<String>,
    #[serde(default)]
    pub region: String,
    pub bucket: String,
    pub prefix: String,
    #[serde(default)]
    pub force_path_style: bool,
}

impl StoreConfig {
    pub fn validate(&self, name: &str) -> StorageResult<()> {
        if let Some(endpoint) = &self.endpoint
            && (!(endpoint.starts_with("https://") || endpoint.starts_with("http://"))
                || endpoint.contains(['?', '#'])
                || endpoint.ends_with('/'))
        {
            return Err(invalid(format!(
                "{name}.endpoint must be an HTTP(S) origin without trailing slash, query, or fragment"
            )));
        }
        if self.backend == StoreBackend::S3 && (self.region.is_empty() || self.region.len() > 64) {
            return Err(invalid(format!("invalid {name}.region")));
        }
        if self.backend == StoreBackend::Gcs
            && (self.endpoint.is_some() || self.force_path_style || !self.region.is_empty())
        {
            return Err(invalid(format!(
                "{name}: GCS does not accept S3 endpoint, region, or path-style settings"
            )));
        }
        self.uri("_bucket_check")?;
        validate_prefix(&self.prefix, &format!("{name}.prefix"))?;
        Ok(())
    }

    pub fn uri(&self, key: impl Into<String>) -> StorageResult<S3Uri> {
        S3Uri::from_backend_parts(self.backend, &self.bucket, key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3Uri {
    pub backend: StoreBackend,
    pub bucket: String,
    pub key: String,
}

impl S3Uri {
    pub fn parse(value: &str) -> StorageResult<Self> {
        validate_object_storage_uri(value, "objectStorageUri")
            .map_err(|error| invalid(error.to_string()))?;
        let (backend, rest) = if let Some(rest) = value.strip_prefix("s3://") {
            (StoreBackend::S3, rest)
        } else {
            (
                StoreBackend::Gcs,
                value
                    .strip_prefix("gs://")
                    .expect("contract validation checked scheme"),
            )
        };
        let (bucket, key) = rest
            .split_once('/')
            .expect("contract validation checked bucket/key");
        Ok(Self {
            backend,
            bucket: bucket.to_owned(),
            key: key.to_owned(),
        })
    }
    pub fn from_backend_parts(
        backend: StoreBackend,
        bucket: &str,
        key: impl Into<String>,
    ) -> StorageResult<Self> {
        Self::parse(&format!("{}://{bucket}/{}", backend.scheme(), key.into()))
    }
}
#[derive(Debug, Clone, Copy)]
pub enum CredentialRole {
    Artifact,
}
impl CredentialRole {
    pub fn name(self) -> &'static str {
        match self {
            Self::Artifact => "ARTIFACT",
        }
    }

    pub fn variable(self, suffix: &str) -> String {
        format!("RP_{}_{suffix}_FILE", self.name())
    }
}
fn validate_mounted_federation(value: &serde_json::Value) -> StorageResult<()> {
    prokrust_contracts::validate_projected_gcp_federation(value)
        .map_err(|error| invalid(error.to_string()))
}

/// Loads refreshable credentials without mutating the process-wide ADC environment.
/// Role-specific files permit source, working storage, and export configurations to coexist.
pub fn gcp_credentials(role: CredentialRole) -> StorageResult<AccessTokenCredentials> {
    let variable = role.variable("GOOGLE_APPLICATION_CREDENTIALS");
    let Some(path) = env::var_os(&variable) else {
        return credentials::Builder::default()
            .with_scopes(["https://www.googleapis.com/auth/cloud-platform"])
            .build_access_token_credentials()
            .map_err(|error| invalid(format!("GCP ADC configuration: {error}")));
    };
    let contents = fs::read(&path).map_err(|_| invalid(format!("cannot read {variable}")))?;
    let mut value: serde_json::Value = serde_json::from_slice(&contents)
        .map_err(|_| invalid(format!("invalid credential JSON in {variable}")))?;
    let credential_type = value
        .get("type")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| invalid(format!("{variable} requires credential type")))?
        .to_owned();
    if credential_type == "external_account" {
        validate_mounted_federation(&value)?;
        // The immutable user config retains its canonical logical token path.
        // Rewrite only the validated source in memory for an exact role mount;
        // separate role projections cannot read another connector's token.
        let role_directory = format!("/var/run/prokrust/gcp/{}", role.name().to_ascii_lowercase());
        if std::path::Path::new(&path)
            == std::path::Path::new(&format!("{role_directory}/config.json"))
        {
            value["credential_source"]["file"] =
                serde_json::Value::String(format!("{role_directory}/token"));
        }
    }
    let scopes = ["https://www.googleapis.com/auth/cloud-platform"];
    let result = match credential_type.as_str() {
        "external_account" => credentials::external_account::Builder::new(value)
            .with_scopes(scopes)
            .build_access_token_credentials(),
        "authorized_user" => credentials::user_account::Builder::new(value)
            .with_scopes(scopes)
            .build_access_token_credentials(),
        "service_account" => credentials::service_account::Builder::new(value)
            .with_access_specifier(credentials::service_account::AccessSpecifier::from_scopes(
                scopes,
            ))
            .build_access_token_credentials(),
        "impersonated_service_account" => credentials::impersonated::Builder::new(value)
            .with_scopes(scopes)
            .build_access_token_credentials(),
        _ => {
            return Err(invalid(format!(
                "unsupported GCP credential type in {variable}"
            )));
        }
    };
    result.map_err(|_| invalid(format!("invalid GCP credentials in {variable}")))
}

#[derive(Debug)]
pub(crate) struct GcpCredentials {
    pub(crate) credentials: AccessTokenCredentials,
}

#[async_trait::async_trait]
impl object_store::CredentialProvider for GcpCredentials {
    type Credential = GcpCredential;
    async fn get_credential(&self) -> object_store::Result<Arc<GcpCredential>> {
        let token = self.credentials.access_token().await.map_err(|error| {
            object_store::Error::Generic {
                store: "GCP authentication",
                source: Box::new(error),
            }
        })?;
        Ok(Arc::new(GcpCredential {
            bearer: token.token,
        }))
    }
}
pub fn validate_relative_key(value: &str, name: &str) -> StorageResult<()> {
    if value.is_empty()
        || value.starts_with('/')
        || value.contains("//")
        || value.contains(['?', '#', '\0'])
        || value.chars().any(char::is_control)
        || value
            .split('/')
            .any(|segment| matches!(segment, "." | ".."))
    {
        return Err(invalid(format!("invalid {name}")));
    }
    Ok(())
}

pub fn validate_prefix(value: &str, name: &str) -> StorageResult<()> {
    if value.is_empty() {
        return Ok(());
    }
    if !value.ends_with('/') {
        return Err(invalid(format!("{name} must end with /")));
    }
    validate_relative_key(value, name)
}

/// Build a read client for GCS using the mounted, refreshable artifact credentials.
pub fn gcs_client(config: &StoreConfig) -> StorageResult<Arc<dyn ObjectStore>> {
    config.validate("store")?;
    if config.backend != StoreBackend::Gcs {
        return Err(invalid("expected a GCS store"));
    }
    let client = GoogleCloudStorageBuilder::new()
        .with_bucket_name(&config.bucket)
        .with_credentials(Arc::new(GcpCredentials {
            credentials: gcp_credentials(CredentialRole::Artifact)?,
        }))
        .with_client_options(object_store::ClientOptions::new().with_timeout(REQUEST_TIMEOUT))
        .build()
        .map_err(|error| invalid(format!("GCS client configuration: {error}")))?;
    Ok(Arc::new(client))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_uris_preserve_backend_and_reject_path_confusion() {
        for (scheme, backend) in [("gs", StoreBackend::Gcs), ("s3", StoreBackend::S3)] {
            let uri = S3Uri::parse(&format!("{scheme}://test-bucket/team/record")).unwrap();
            assert_eq!(uri.backend, backend);
            assert_eq!(uri.bucket, "test-bucket");
            assert_eq!(uri.key, "team/record");
            for key in ["/file", "../other", "a/./b", "a//b", "a?token", "a#b"] {
                assert!(S3Uri::from_backend_parts(backend, "test-bucket", key).is_err());
            }
        }
    }

    #[test]
    fn gcs_configuration_rejects_s3_options_and_unsafe_roots() {
        let store = StoreConfig {
            backend: StoreBackend::Gcs,
            endpoint: None,
            region: String::new(),
            bucket: "test-bucket".to_owned(),
            prefix: "team/".to_owned(),
            force_path_style: false,
        };
        store.validate("store").unwrap();
        for invalid in [
            StoreConfig {
                region: "us-east-1".to_owned(),
                ..store.clone()
            },
            StoreConfig {
                endpoint: Some("https://other.example".to_owned()),
                ..store.clone()
            },
            StoreConfig {
                force_path_style: true,
                ..store.clone()
            },
            StoreConfig {
                prefix: "team".to_owned(),
                ..store.clone()
            },
            StoreConfig {
                prefix: "team/../other/".to_owned(),
                ..store
            },
        ] {
            assert!(invalid.validate("store").is_err());
        }
    }
}
