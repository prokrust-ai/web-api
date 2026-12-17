//! Bounded, verified reads of committed artifacts. Kubernetes remains the authority.
use std::{sync::Arc, time::Duration};

use arrow_array::{
    Array, BooleanArray, FixedSizeListArray, Float32Array, Float64Array, Int32Array, Int64Array,
    ListArray, StringArray, StructArray, TimestampNanosecondArray, UInt32Array, UInt64Array,
};
use arrow_schema::{DataType, Schema, TimeUnit};
use axum::body::Bytes;
use buffa::Message;
use connectrpc::{ConnectError, ErrorCode, ServiceStream};
use futures::StreamExt;
use k8s_openapi::api::core::v1::{Secret, ServiceAccount};
use kube::{Api, Client, core::DynamicObject};
use object_store::{ObjectStore, ObjectStoreExt, aws::AmazonS3Builder, path::Path};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use prokrust_api::{ArtifactStorage, ArtifactStoreSpec, S3AuthType, S3WorkloadIdentityProvider};
use prokrust_artifact_storage::{S3Uri, StoreBackend, StoreConfig, gcs_client};
use prokrust_contracts::{
    ArtifactReference, ManifestEnvelope, ManifestKind, ManifestObject, PhysicalField,
    PhysicalSchema, PhysicalType, PinnedResourceIdentity, Validate, canonical_json_from_slice,
    validate_sha256_digest,
};
use prokrust_s3::{EndpointOrigin, StorageRoot as S3StorageRoot, sha256};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::OwnedSemaphorePermit;

use crate::{
    kubernetes::{
        Kind, Kubernetes, Workspace, api, check_uid, kube_error, require_nonempty,
        validate_identity,
    },
    proto::prokrust::api::v1alpha1::*,
};

#[path = "training_diagnostics.rs"]
mod training_diagnostics;

const METADATA_LIMIT: usize = 1024 * 1024;
const FILE_LIMIT: usize = 16 * 1024 * 1024;
const DECODED_LIMIT: usize = 32 * 1024 * 1024;
const STREAM_LIFETIME: Duration = Duration::from_secs(5 * 60);
const PARQUET_MEDIA: &str = "application/vnd.apache.parquet";

fn err(code: ErrorCode, message: &str) -> ConnectError {
    ConnectError::new(code, message)
}
fn corrupt() -> ConnectError {
    err(
        ErrorCode::DataLoss,
        "Published artifact failed integrity or contract validation",
    )
}
fn oversized() -> ConnectError {
    err(
        ErrorCode::ResourceExhausted,
        "Artifact exceeds browser limit (1 MiB metadata, 16 MiB file, 32 MiB decoded Parquet)",
    )
}

// Shared envelope owns the wire shape. Kind-specific contract fields are checked below.
#[derive(Debug, Deserialize, Serialize)]
#[serde(transparent)]
struct JsonObject(Value);
impl Validate for JsonObject {
    fn validate(&self) -> Result<(), prokrust_contracts::ContractError> {
        if self.0.is_object() {
            Ok(())
        } else {
            Err(prokrust_contracts::ContractError::InvalidField {
                field: "manifest.contract",
                reason: "must be an object",
            })
        }
    }
}
type Manifest = ManifestEnvelope<JsonObject, JsonObject>;

/// Browser scoping keeps provider identity explicit without changing S3 wire types.
pub(crate) struct StorageRoot {
    pub endpoint: EndpointOrigin,
    pub bucket: String,
    pub prefix: String,
    pub backend: StoreBackend,
}
impl StorageRoot {
    fn s3(endpoint: &str, bucket: &str, prefix: &str) -> Result<Self, ConnectError> {
        let root = S3StorageRoot::new(endpoint, bucket, prefix).map_err(|_| corrupt())?;
        Ok(Self {
            endpoint: root.endpoint,
            bucket: root.bucket,
            prefix: root.prefix,
            backend: StoreBackend::S3,
        })
    }
    fn gcs(bucket: &str, prefix: &str) -> Result<Self, ConnectError> {
        let prefix = format!("{}/", prefix.trim_end_matches('/'));
        let config = StoreConfig {
            backend: StoreBackend::Gcs,
            endpoint: None,
            region: String::new(),
            bucket: bucket.into(),
            prefix: prefix.clone(),
            force_path_style: false,
        };
        config.validate("artifact").map_err(|_| corrupt())?;
        Ok(Self {
            endpoint: EndpointOrigin::parse("https://storage.googleapis.com")
                .map_err(|_| corrupt())?,
            bucket: bucket.into(),
            prefix,
            backend: StoreBackend::Gcs,
        })
    }
    fn require_contains(&self, uri: &S3Uri) -> Result<(), ConnectError> {
        if uri.backend != self.backend
            || uri.bucket != self.bucket
            || !uri.key.starts_with(&self.prefix)
        {
            return Err(corrupt());
        }
        Ok(())
    }
}

struct Reader {
    store: Arc<dyn ObjectStore>,
    root: StorageRoot,
    store_identity: PinnedResourceIdentity,
}

fn text<'a>(value: &'a Value, pointer: &str) -> Result<&'a str, ConnectError> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .ok_or_else(corrupt)
}
fn reference(value: &Value, pointer: &str) -> Result<ArtifactReference, ConnectError> {
    let value: ArtifactReference =
        serde_json::from_value(value.pointer(pointer).ok_or_else(corrupt)?.clone())
            .map_err(|_| corrupt())?;
    value.validate().map_err(|_| corrupt())?;
    Ok(value)
}

pub(crate) fn ready(object: &DynamicObject) -> Result<(), ConnectError> {
    let generation = object.metadata.generation.ok_or_else(corrupt)?;
    if object
        .data
        .pointer("/status/observedGeneration")
        .and_then(Value::as_i64)
        != Some(generation)
        || !object
            .data
            .pointer("/status/conditions")
            .and_then(Value::as_array)
            .is_some_and(|conditions| {
                conditions.iter().any(|c| {
                    c["type"] == "Ready"
                        && c["status"] == "True"
                        && c["observedGeneration"].as_i64() == Some(generation)
                })
            })
    {
        return Err(err(
            ErrorCode::FailedPrecondition,
            "Resource is not ready at its current generation",
        ));
    }
    Ok(())
}

fn pinned(
    object: &DynamicObject,
    kind: &str,
    digest: &str,
) -> Result<PinnedResourceIdentity, ConnectError> {
    let identity = PinnedResourceIdentity {
        api_version: prokrust_api::resource_api_version(kind)
            .ok_or_else(corrupt)?
            .into(),
        kind: kind.into(),
        namespace: object.metadata.namespace.clone().ok_or_else(corrupt)?,
        name: object.metadata.name.clone().ok_or_else(corrupt)?,
        uid: object.metadata.uid.clone().ok_or_else(corrupt)?,
        generation: object
            .metadata
            .generation
            .and_then(|v| u64::try_from(v).ok())
            .ok_or_else(corrupt)?,
        semantic_digest: digest.parse().map_err(|_| corrupt())?,
    };
    identity.validate().map_err(|_| corrupt())?;
    Ok(identity)
}

fn credentials(secret: &Secret, name: &str) -> Result<String, ConnectError> {
    let value = secret
        .data
        .as_ref()
        .and_then(|d| d.get(name))
        .ok_or_else(|| {
            err(
                ErrorCode::FailedPrecondition,
                "Artifact credential Secret is incomplete",
            )
        })?;
    let value = std::str::from_utf8(&value.0)
        .map_err(|_| {
            err(
                ErrorCode::FailedPrecondition,
                "Artifact credential Secret is invalid",
            )
        })?
        .trim_end_matches(['\r', '\n']);
    if value.is_empty() {
        return Err(err(
            ErrorCode::FailedPrecondition,
            "Artifact credential Secret is empty",
        ));
    }
    Ok(value.to_owned())
}

/// A workspace IRSA installation must never dispatch a mismatched store to
/// ADC, a credential Secret or the EKS Pod Identity agent.
fn checked_storage(spec: &Value, mode: Option<&str>) -> Result<ArtifactStorage, ConnectError> {
    let config: ArtifactStoreSpec = serde_json::from_value(spec.clone()).map_err(|_| corrupt())?;
    if mode == Some("workspace-irsa")
        && !matches!(&config.storage, ArtifactStorage::S3 { s3 }
            if s3.auth.type_ == S3AuthType::WorkloadIdentity
                && s3.auth.secret_ref.is_none()
                && s3.auth.workload_identity.as_ref().is_some_and(|w| w.provider == S3WorkloadIdentityProvider::Irsa))
    {
        return Err(err(
            ErrorCode::FailedPrecondition,
            "Workspace IRSA requires an S3 store with IRSA authentication",
        ));
    }
    Ok(config.storage)
}

async fn authorize_storage(
    state: &Kubernetes,
    retained: Option<&Workspace>,
    client: Client,
    namespace: &str,
    store: &DynamicObject,
) -> Result<(Arc<dyn ObjectStore>, StorageRoot), ConnectError> {
    let mode = std::env::var("RP_ARTIFACT_AUTH_MODE").ok();
    match checked_storage(&store.data["spec"], mode.as_deref())? {
        ArtifactStorage::Gcs { gcs } => {
            let root = StorageRoot::gcs(&gcs.bucket, &gcs.prefix)?;
            let config = StoreConfig {
                backend: StoreBackend::Gcs,
                endpoint: None,
                region: String::new(),
                bucket: root.bucket.clone(),
                prefix: root.prefix.clone(),
                force_path_style: false,
            };
            let store = gcs_client(&config).map_err(|_| {
                err(
                    ErrorCode::FailedPrecondition,
                    "GCS artifact authentication configuration is unavailable",
                )
            })?;
            return Ok((store, root));
        }
        ArtifactStorage::S3 { .. } => {}
    }
    let spec = &store.data["spec"]["storage"]["s3"];
    if spec.pointer("/auth/type").and_then(Value::as_str) == Some("WorkloadIdentity") {
        return authorize_workload_identity_storage(state, retained, client, namespace, store)
            .await;
    }
    if spec.pointer("/auth/type").and_then(Value::as_str) != Some("Secret")
        || spec
            .pointer("/tls/caBundleSecretRef")
            .is_some_and(|v| !v.is_null())
    {
        return Err(err(
            ErrorCode::FailedPrecondition,
            "Artifact reads require explicit Secret credentials and verified TLS with system roots",
        ));
    }
    let region = text(spec, "/region")?;
    let endpoint = spec
        .get("endpoint")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("https://s3.{region}.amazonaws.com"));
    let root = StorageRoot::s3(&endpoint, text(spec, "/bucket")?, text(spec, "/prefix")?)?;
    let verify_tls = spec
        .pointer("/tls/verify")
        .and_then(Value::as_bool)
        .ok_or_else(corrupt)?;
    if root.endpoint.as_str().starts_with("https://") && !verify_tls {
        return Err(err(
            ErrorCode::FailedPrecondition,
            "HTTPS artifact endpoints require TLS verification",
        ));
    }
    let secret_name = text(spec, "/auth/secretRef/name")?;
    validate_identity(namespace, secret_name)?;
    let secret: Secret = Api::namespaced(client, namespace)
        .get(secret_name)
        .await
        .map_err(kube_error)?;
    let mut builder = AmazonS3Builder::new()
        .with_bucket_name(&root.bucket)
        .with_region(region)
        .with_endpoint(root.endpoint.as_str())
        .with_virtual_hosted_style_request(
            !spec
                .get("forcePathStyle")
                .and_then(Value::as_bool)
                .ok_or_else(corrupt)?,
        )
        .with_access_key_id(credentials(
            &secret,
            text(spec, "/auth/secretRef/accessKeyIdKey")?,
        )?)
        .with_secret_access_key(credentials(
            &secret,
            text(spec, "/auth/secretRef/secretAccessKeyKey")?,
        )?)
        .with_client_options(
            object_store::ClientOptions::new()
                .with_allow_http(root.endpoint.as_str().starts_with("http://"))
                .with_timeout(Duration::from_secs(30))
                .with_connect_timeout(Duration::from_secs(10)),
        )
        .with_retry(object_store::RetryConfig {
            max_retries: 2,
            retry_timeout: Duration::from_secs(30),
            ..Default::default()
        });
    if let Some(key) = spec
        .pointer("/auth/secretRef/sessionTokenKey")
        .and_then(Value::as_str)
    {
        builder = builder.with_token(credentials(&secret, key)?);
    }
    let store = builder.build().map_err(|_| {
        err(
            ErrorCode::FailedPrecondition,
            "Artifact storage configuration is unsupported",
        )
    })?;
    Ok((Arc::new(store), root))
}

#[derive(Clone, Debug)]
struct ArtifactHostIdentity {
    namespace: String,
    account: String,
    provider: String,
    role: String,
    workspace_irsa: bool,
}

impl ArtifactHostIdentity {
    fn configured(
        spec: &Value,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ConnectError> {
        let required = |key| {
            get(key).filter(|s| !s.is_empty()).ok_or_else(|| {
                err(
                    ErrorCode::FailedPrecondition,
                    "API artifact workload identity must be explicitly configured by the installer",
                )
            })
        };
        let mode = required("RP_ARTIFACT_AUTH_MODE")?;
        let (provider, role) = match mode.as_str() {
            "workspace-irsa" => (
                "irsa".into(),
                text(spec, "/auth/workloadIdentity/roleArn")?.to_owned(),
            ),
            "workload-identity" => (
                required("RP_ARTIFACT_AWS_IDENTITY_PROVIDER")?,
                required("RP_ARTIFACT_AWS_ROLE_ARN")?,
            ),
            _ => {
                return Err(err(
                    ErrorCode::FailedPrecondition,
                    "API artifact authentication mode is incompatible with this store",
                ));
            }
        };
        let value = Self {
            namespace: required("PROKRUST_WEB_API_SERVICE_ACCOUNT_NAMESPACE")?,
            account: required("PROKRUST_WEB_API_SERVICE_ACCOUNT_NAME")?,
            provider,
            role,
            workspace_irsa: mode == "workspace-irsa",
        };
        validate_identity(&value.namespace, &value.account)?;
        if !matches!(value.provider.as_str(), "irsa" | "eks-pod-identity") {
            return Err(err(
                ErrorCode::FailedPrecondition,
                "Unsupported API artifact identity provider",
            ));
        }
        Ok(value)
    }
    fn admitted(
        &self,
        policy: &Value,
        store: &DynamicObject,
        namespace: &str,
    ) -> Result<(), ConnectError> {
        let spec = &store.data["spec"]["storage"]["s3"];
        let provider = if self.provider == "irsa" {
            "IRSA"
        } else {
            "EKSPodIdentity"
        };
        if spec
            .pointer("/auth/workloadIdentity/provider")
            .and_then(Value::as_str)
            != Some(provider)
            || spec
                .pointer("/auth/workloadIdentity/roleArn")
                .and_then(Value::as_str)
                != Some(self.role.as_str())
        {
            return Err(err(
                ErrorCode::FailedPrecondition,
                "API artifact identity does not match the admitted ArtifactStore",
            ));
        }
        let name = store.metadata.name.as_deref().ok_or_else(corrupt)?;
        let endpoint = crate::artifact_identity::s3_identity_endpoint(spec)?;
        let mut rules = policy
            .pointer("/spec/authorization/connections/rules")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|rule| rule["connectionName"] == name && rule["purpose"] == "Artifact");
        let admitted = rules.next().is_some_and(|r| {
            r["bucket"] == spec["bucket"]
                && r["forcePathStyle"] == spec["forcePathStyle"]
                && r.pointer("/endpoint/origin").and_then(Value::as_str) == Some(endpoint.as_str())
                && crate::artifact_identity::prefix_allowed(
                    spec["prefix"].as_str().unwrap_or(""),
                    &r["allowedPrefixes"],
                )
                && r.pointer("/auth/workloadIdentityBindings")
                    .and_then(Value::as_array)
                    .is_some_and(|bindings| {
                        let mut host = bindings.iter().filter(|b| {
                            b["serviceAccount"] == self.account
                                && b["namespace"].as_str().unwrap_or(namespace) == self.namespace
                        });
                        host.next()
                            .is_some_and(|b| b["provider"] == provider && b["roleArn"] == self.role)
                            && host.next().is_none()
                    })
        });
        if !admitted || rules.next().is_some() {
            return Err(err(
                ErrorCode::PermissionDenied,
                "Policy does not authorize the API host identity for this artifact root",
            ));
        }
        Ok(())
    }

    /// The installer controls the namespace label independently of workspace
    /// resources. A copied policy and store must not redirect this System.
    fn verify_assignment(
        &self,
        live: &Workspace,
        retained: Option<&Workspace>,
        spec: &Value,
    ) -> Result<(), ConnectError> {
        use prokrust_api::EnrollmentPhase;
        let fields = [
            self.namespace.as_str(),
            live.name.as_str(),
            self.role.as_str(),
            text(spec, "/region")?,
            text(spec, "/bucket")?,
            text(spec, "/prefix")?,
        ];
        if fields.iter().any(|field| field.contains(['\r', '\n'])) {
            return Err(corrupt());
        }
        let expected = prokrust_connector_proto::sha256_hex(fields.join("\n").as_bytes());
        let active = live.phase == EnrollmentPhase::Ready
            || (retained.is_some() && live.phase == EnrollmentPhase::Draining);
        if !active
            || retained.is_some_and(|previous| {
                previous.uid != live.uid
                    || previous.name != live.name
                    || previous.installation_uid != live.installation_uid
            })
            || live.artifact_irsa.as_deref() != Some(&expected[..52])
        {
            return Err(err(
                ErrorCode::PermissionDenied,
                "Workspace does not authorize this artifact role and root",
            ));
        }
        Ok(())
    }

    async fn authorize(
        &self,
        state: &Kubernetes,
        retained: Option<&Workspace>,
        client: Client,
        namespace: &str,
        store: &DynamicObject,
    ) -> Result<(), ConnectError> {
        let policy = api(client.clone(), namespace, Kind::ProkrustPolicy)
            .get("default")
            .await
            .map_err(kube_error)?;
        ready(&policy)?;
        if policy.metadata.namespace.as_deref() != Some(namespace)
            || policy.metadata.name.as_deref() != Some("default")
            || policy.metadata.deletion_timestamp.is_some()
            || store.metadata.deletion_timestamp.is_some()
        {
            return Err(err(
                ErrorCode::PermissionDenied,
                "Artifact policy or store is no longer current",
            ));
        }
        self.admitted(&policy.data, store, namespace)?;
        // Only the API's own fixed identity is available through the broker.
        // Workspace owners, policies and stores are always fetched as the caller.
        let host_client = if self.workspace_irsa {
            if self.namespace != state.broker_config.default_namespace
                || self.account != "prokrust-web-api"
            {
                return Err(err(
                    ErrorCode::FailedPrecondition,
                    "Invalid System API service account",
                ));
            }
            crate::kubernetes::client_from_config(state.broker_config.clone())
                .map_err(kube_error)?
        } else {
            client
        };
        let account = Api::<ServiceAccount>::namespaced(host_client, &self.namespace)
            .get(&self.account)
            .await
            .map_err(kube_error)?;
        if account.metadata.uid.as_deref().is_none_or(str::is_empty)
            || account.metadata.name.as_deref() != Some(&self.account)
            || account.metadata.namespace.as_deref() != Some(&self.namespace)
            || account.metadata.deletion_timestamp.is_some()
        {
            return Err(corrupt());
        }
        let spec = &store.data["spec"]["storage"]["s3"];
        if !self.workspace_irsa {
            return crate::artifact_identity::validate_s3_identity_account(spec, &account);
        }
        if !crate::artifact_identity::identity_annotations(&account).is_empty() {
            return Err(err(
                ErrorCode::FailedPrecondition,
                "Workspace IRSA requires the unbound System API service account",
            ));
        }
        let live = Workspace::get(state, namespace, retained.is_none()).await?;
        self.verify_assignment(&live, retained, spec)
    }
}

async fn authorize_workload_identity_storage(
    state: &Kubernetes,
    retained: Option<&Workspace>,
    client: Client,
    namespace: &str,
    store: &DynamicObject,
) -> Result<(Arc<dyn ObjectStore>, StorageRoot), ConnectError> {
    use prokrust_s3::aws_identity::{
        AwsIdentityProvider, AwsRoleArn, system_irsa_read_only_object_store_credentials,
        workload_identity_object_store_credentials,
    };
    let spec = &store.data["spec"]["storage"]["s3"];
    let host = ArtifactHostIdentity::configured(spec, |k| std::env::var(k).ok())?;
    host.authorize(state, retained, client, namespace, store)
        .await?;
    let region = text(spec, "/region")?;
    let role = AwsRoleArn::parse(&host.role).map_err(|_| corrupt())?;
    role.validate_s3_endpoint(region, spec["endpoint"].as_str())
        .map_err(|_| {
            err(
                ErrorCode::FailedPrecondition,
                "AWS artifact endpoint is outside the admitted provider",
            )
        })?;
    if spec.pointer("/tls/verify").and_then(Value::as_bool) != Some(true)
        || spec
            .pointer("/tls/caBundleSecretRef")
            .is_some_and(|v| !v.is_null())
        || spec
            .pointer("/auth/secretRef")
            .is_some_and(|v| !v.is_null())
    {
        return Err(err(
            ErrorCode::FailedPrecondition,
            "AWS workload identity requires verified TLS and no credential Secret",
        ));
    }
    let suffix = role.endpoint_suffix(region).map_err(|_| corrupt())?;
    let origin = spec["endpoint"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("https://s3.dualstack.{region}.{suffix}"));
    let root = StorageRoot::s3(&origin, text(spec, "/bucket")?, text(spec, "/prefix")?)?;
    let force = spec["forcePathStyle"].as_bool().ok_or_else(corrupt)?;
    let wire_origin = origin;
    let endpoint = if force {
        wire_origin
    } else {
        format!(
            "https://{}.{}",
            root.bucket,
            wire_origin.strip_prefix("https://").ok_or_else(corrupt)?
        )
    };
    let credentials = if host.workspace_irsa {
        if root.prefix.is_empty()
            || root.bucket != text(spec, "/bucket")?
            || text(spec, "/prefix")?.starts_with('/')
            || text(spec, "/prefix")?.ends_with("//")
        {
            return Err(corrupt());
        }
        system_irsa_read_only_object_store_credentials(
            &host.role,
            region,
            &root.bucket,
            &root.prefix,
        )
    } else {
        let provider = AwsIdentityProvider::parse(&host.provider).map_err(|_| corrupt())?;
        workload_identity_object_store_credentials(provider, &host.role, region)
    }
    .map_err(|_| {
        err(
            ErrorCode::FailedPrecondition,
            "API AWS identity injection is unavailable or incompatible",
        )
    })?;
    let store = AmazonS3Builder::new()
        .with_bucket_name(&root.bucket)
        .with_region(region)
        .with_endpoint(endpoint)
        .with_virtual_hosted_style_request(!force)
        .with_credentials(credentials)
        .with_client_options(
            object_store::ClientOptions::new()
                .with_timeout(Duration::from_secs(30))
                .with_connect_timeout(Duration::from_secs(10)),
        )
        .with_retry(object_store::RetryConfig {
            max_retries: 2,
            retry_timeout: Duration::from_secs(30),
            ..Default::default()
        })
        .build()
        .map_err(|_| {
            err(
                ErrorCode::FailedPrecondition,
                "AWS artifact store configuration is invalid",
            )
        })?;
    Ok((Arc::new(store), root))
}

impl Reader {
    async fn authorize(
        state: &Kubernetes,
        client: Client,
        namespace: &str,
        retained: Option<&Workspace>,
    ) -> Result<Self, ConnectError> {
        let store = api(client.clone(), namespace, Kind::ArtifactStore)
            .get("default")
            .await
            .map_err(kube_error)?;
        ready(&store)?;
        let store_identity = pinned(
            &store,
            "ArtifactStore",
            text(&store.data, "/status/semanticDigest")?,
        )?;
        if store_identity.namespace != namespace || store_identity.name != "default" {
            return Err(corrupt());
        }
        let (store, root) = authorize_storage(state, retained, client, namespace, &store).await?;
        if root.prefix.is_empty() {
            return Err(corrupt());
        }
        Ok(Self {
            store,
            root,
            store_identity,
        })
    }

    fn workspace_uri(&self, path: &str) -> String {
        let scheme = match self.root.backend {
            StoreBackend::S3 => "s3",
            StoreBackend::Gcs => "gs",
        };
        format!("{scheme}://{}/{}{path}", self.root.bucket, self.root.prefix)
    }

    fn location(&self, reference: &ArtifactReference) -> Result<Path, ConnectError> {
        reference.validate().map_err(|_| corrupt())?;
        let uri = S3Uri::parse(&reference.uri).map_err(|_| corrupt())?;
        self.root.require_contains(&uri).map_err(|_| corrupt())?;
        Path::parse(uri.key).map_err(|_| corrupt())
    }

    async fn read(
        &self,
        reference: &ArtifactReference,
        limit: usize,
    ) -> Result<Bytes, ConnectError> {
        let location = self.location(reference)?;
        if reference.size_bytes > limit as u64 {
            return Err(oversized());
        }
        let read = async {
            let result = self.store.get(&location).await.map_err(storage_error)?;
            if result.meta.size != reference.size_bytes {
                return Err(corrupt());
            }
            let mut stream = result.into_stream();
            let mut bytes = Vec::with_capacity(reference.size_bytes as usize);
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(storage_error)?;
                if bytes.len().saturating_add(chunk.len()) > reference.size_bytes as usize {
                    return Err(corrupt());
                }
                bytes.extend_from_slice(&chunk);
            }
            if bytes.len() as u64 != reference.size_bytes || sha256(&bytes) != reference.digest {
                return Err(corrupt());
            }
            Ok(Bytes::from(bytes))
        };
        tokio::time::timeout(Duration::from_secs(60), read)
            .await
            .map_err(|_| err(ErrorCode::DeadlineExceeded, "Artifact read timed out"))?
    }

    async fn json(&self, reference: &ArtifactReference) -> Result<Value, ConnectError> {
        self.json_limit(reference, METADATA_LIMIT).await
    }

    async fn json_limit(
        &self,
        reference: &ArtifactReference,
        limit: usize,
    ) -> Result<Value, ConnectError> {
        let bytes = self.read(reference, limit).await?;
        if canonical_json_from_slice(&bytes).map_err(|_| corrupt())? != bytes {
            return Err(corrupt());
        }
        serde_json::from_slice(&bytes).map_err(|_| corrupt())
    }

    async fn manifest(
        &self,
        reference: &ArtifactReference,
        kind: ManifestKind,
    ) -> Result<Manifest, ConnectError> {
        let manifest: Manifest =
            serde_json::from_value(self.json(reference).await?).map_err(|_| corrupt())?;
        manifest.validate().map_err(|_| corrupt())?;
        if manifest.kind != kind
            || manifest.artifact_store.store != self.store_identity
            || manifest.artifact_store.connection != self.store_identity
            || manifest.artifact_store.bucket != self.root.bucket
            || manifest.artifact_store.prefix != self.root.prefix
        {
            return Err(corrupt());
        }
        for object in &manifest.objects {
            self.location(&object_reference(object))?;
        }
        for input in &manifest.inputs {
            self.location(input)?;
        }
        Ok(manifest)
    }
}

/// Read only the platform publication at the exact profile-owned key and store UID.
pub(crate) async fn read_profile_artifact(
    state: &Kubernetes,
    caller: Client,
    workspace: &Workspace,
    uid: &str,
    file: &str,
    reference: &prokrust_connector_proto::prokrust::connector::v1::ArtifactRef,
) -> Result<Bytes, ConnectError> {
    let namespace = workspace.name.as_str();
    let reader = Reader::authorize(state, caller, namespace, Some(workspace)).await?;
    let store = reference.store.as_option().ok_or_else(corrupt)?;
    let expected_key = format!("{}profiles/{uid}/{file}", reader.root.prefix);
    if store.api_version != prokrust_api::PLATFORM_API_VERSION
        || store.kind != "ArtifactStore"
        || store.namespace != namespace
        || store.name != reader.store_identity.name
        || store.uid != reader.store_identity.uid
        || reference.key != expected_key
        || reference.size_bytes == 0
        || reference.size_bytes > METADATA_LIMIT as u64
        || reference.version.len() > 1024
        || reference.sha256.len() != 64
    {
        return Err(corrupt());
    }
    let version = (!reference.version.is_empty() && reference.version != "null")
        .then(|| reference.version.clone());
    let key = Path::parse(&expected_key).map_err(|_| corrupt())?;
    let result = reader
        .store
        .get_opts(
            &key,
            object_store::GetOptions {
                version: version.clone(),
                ..Default::default()
            },
        )
        .await
        .map_err(storage_error)?;
    if result.meta.size != reference.size_bytes
        || version.is_some_and(|version| result.meta.version.as_deref() != Some(version.as_str()))
    {
        return Err(corrupt());
    }
    let mut stream = result.into_stream();
    let mut bytes = Vec::with_capacity(reference.size_bytes as usize);
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(storage_error)?;
        if bytes.len().saturating_add(chunk.len()) > reference.size_bytes as usize {
            return Err(corrupt());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() as u64 != reference.size_bytes
        || prokrust_connector_proto::sha256_hex(&bytes) != reference.sha256
    {
        return Err(corrupt());
    }
    Ok(bytes.into())
}

fn storage_error(error: object_store::Error) -> ConnectError {
    // SDK diagnostics may contain signed URLs or credentials. Never forward them.
    match error {
        object_store::Error::PermissionDenied { .. }
        | object_store::Error::Unauthenticated { .. } => err(
            ErrorCode::PermissionDenied,
            "Artifact storage denied access",
        ),
        object_store::Error::NotFound { .. } => corrupt(),
        _ => err(ErrorCode::Unavailable, "Artifact storage read failed"),
    }
}

fn object_reference(object: &ManifestObject) -> ArtifactReference {
    ArtifactReference {
        uri: object.uri.clone(),
        digest: object.sha256.to_string(),
        size_bytes: object.size_bytes,
        media_type: object.media_type.as_str().to_owned(),
    }
}
fn file(object: &ManifestObject, index: usize) -> ArtifactFile {
    ArtifactFile {
        index: index as u32,
        filename: object.relative_path.clone(),
        media_type: object.media_type.as_str().to_owned(),
        size_bytes: object.size_bytes,
        digest: object.sha256.to_string(),
        ..Default::default()
    }
}

async fn owner(
    client: Client,
    kind: Kind,
    namespace: &str,
    name: &str,
    uid: &str,
) -> Result<DynamicObject, ConnectError> {
    validate_identity(namespace, name)?;
    require_nonempty(uid, "uid")?;
    let owner = api(client, namespace, kind)
        .get(name)
        .await
        .map_err(kube_error)?;
    check_uid(&owner, uid)?;
    if owner.metadata.namespace.as_deref() != Some(namespace)
        || owner.metadata.name.as_deref() != Some(name)
    {
        return Err(corrupt());
    }
    ready(&owner)?;
    Ok(owner)
}

async fn snapshot_publication(
    reader: &Reader,
    owner: &DynamicObject,
) -> Result<prokrust_contracts::SnapshotPublicationRoot, ConnectError> {
    ready(owner)?;
    let root_ref = reference(&owner.data, "/status/publication/root")?;
    if root_ref.media_type != prokrust_contracts::SNAPSHOT_PUBLICATION_MEDIA_TYPE {
        return Err(corrupt());
    }
    let root: prokrust_contracts::SnapshotPublicationRoot =
        validated(reader.json(&root_ref).await?)?;
    let candidate: prokrust_contracts::PublicationCandidate =
        validated(reader.json(&root.provenance).await?)?;
    root.verify_candidate(&candidate).map_err(|_| corrupt())?;
    let target = &root.target.snapshot;
    let expected_kind = owner.types.as_ref().ok_or_else(corrupt)?.kind.as_str();
    if serde_json::to_value(target.kind).map_err(|_| corrupt())? != expected_kind
        || owner.metadata.uid.as_deref() != Some(target.uid.as_str())
        || owner.metadata.name.as_deref() != Some(target.name.as_str())
        || owner.metadata.namespace.as_deref() != Some(target.namespace.as_str())
        || owner
            .metadata
            .generation
            .and_then(|v| u64::try_from(v).ok())
            != Some(target.generation)
        || root.target.data_request_digest
            != crate::snapshot_build::data_request_digest(owner).map_err(|_| corrupt())?
        || root.target.data_identity != text(&owner.data, "/status/dataIdentity")?
        || root.target.data_identity != text(&owner.data, "/status/publication/dataIdentity")?
        || root.result != reference(&owner.data, "/status/publication/result")?
        || root.provenance != reference(&owner.data, "/status/publication/provenance")?
        || root.artifact_digest != text(&owner.data, "/status/publication/artifactDigest")?
        || root.build.uid != text(&owner.data, "/status/publication/producerBuildUid")?
        || root.committed_at != text(&owner.data, "/status/publication/committedAt")?
    {
        return Err(corrupt());
    }
    let checkpoint = owner
        .data
        .pointer("/status/sourceResolution/resolution")
        .filter(|v| !v.is_null());
    let checkpoint = checkpoint
        .map(|v| serde_json::from_value::<ArtifactReference>(v.clone()).map_err(|_| corrupt()))
        .transpose()?;
    if root.target.source_resolution != checkpoint {
        return Err(corrupt());
    }
    let staged = owner
        .data
        .pointer("/status/sourceResolution/stagedInputs")
        .filter(|v| !v.is_null())
        .map(|v| serde_json::from_value::<ArtifactReference>(v.clone()).map_err(|_| corrupt()))
        .transpose()?;
    if root.target.staged_inputs != staged {
        return Err(corrupt());
    }
    Ok(root)
}

fn committed_result(owner: &DynamicObject) -> Result<ArtifactReference, ConnectError> {
    if owner.data.pointer("/status/phase").and_then(Value::as_str) != Some("Succeeded")
        || owner
            .data
            .pointer("/status/publication/phase")
            .and_then(Value::as_str)
            != Some("Committed")
    {
        return Err(err(
            ErrorCode::FailedPrecondition,
            "Owner has no succeeded committed publication",
        ));
    }
    let result = reference(&owner.data, "/status/result")?;
    if result != reference(&owner.data, "/status/publication/committed")? {
        return Err(corrupt());
    }
    Ok(result)
}

async fn owner_result(
    reader: &Reader,
    owner: &DynamicObject,
    kind: &str,
    field: &str,
) -> Result<Value, ConnectError> {
    let result = reader.json(&committed_result(owner)?).await?;
    let identity: PinnedResourceIdentity =
        serde_json::from_value(result.get(field).ok_or_else(corrupt)?.clone())
            .map_err(|_| corrupt())?;
    if text(&result, "/apiVersion")? != "artifacts.prokrust.ai/v1"
        || text(&result, "/kind")? != format!("{kind}Result")
        || identity != pinned(owner, kind, text(&owner.data, "/status/executionDigest")?)?
        || text(&result, "/executionDigest")? != text(&owner.data, "/status/executionDigest")?
    {
        return Err(corrupt());
    }
    Ok(result)
}

/// Verify controller-published source evidence through the existing caller-
/// authorized artifact reader. Preparation metadata/ownerReferences are not proof.
#[cfg(test)]
static SOURCE_RECEIPT_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
#[cfg(test)]
async fn snapshot_source_receipt(
    state: &Kubernetes,
    client: Client,
    namespace: &str,
    name: &str,
    uid: &str,
) -> Result<prokrust_contracts::SourceResolution, ConnectError> {
    let _slot = SOURCE_RECEIPT_SLOTS.acquire().await.map_err(|_| {
        err(
            ErrorCode::Unavailable,
            "Source receipt read capacity is unavailable",
        )
    })?;
    let owner = owner(client.clone(), Kind::TableSnapshot, namespace, name, uid).await?;
    let dataset = Dataset::load(state, client, Kind::TableSnapshot, namespace, name, uid).await?;
    let source = reference(&owner.data, "/status/sourceResolution/resolution")?;
    if source.media_type != "application/vnd.prokrust.source-resolution.v1+json"
        || reference(&dataset.manifest.contract.0, "/sourceResolution")? != source
        || dataset
            .manifest
            .inputs
            .iter()
            .filter(|input| input.media_type == source.media_type)
            .count()
            != 1
        || !dataset.manifest.inputs.iter().any(|input| input == &source)
    {
        return Err(corrupt());
    }
    let receipt: prokrust_contracts::SourceResolution =
        serde_json::from_value(dataset.reader.json(&source).await?).map_err(|_| corrupt())?;
    receipt.validate().map_err(|_| corrupt())?;
    let expected_owner = pinned(
        &owner,
        "TableSnapshot",
        &crate::snapshot_build::data_request_digest(&owner).map_err(|_| corrupt())?,
    )?;
    let table: PinnedResourceIdentity =
        serde_json::from_value(dataset.manifest.contract.0["table"].clone())
            .map_err(|_| corrupt())?;
    table.validate().map_err(|_| corrupt())?;
    let manifest_coverage: prokrust_contracts::TimeCoverage =
        serde_json::from_value(dataset.manifest.contract.0["coverage"].clone())
            .map_err(|_| corrupt())?;
    let owner_coverage: prokrust_contracts::TimeCoverage =
        serde_json::from_value(owner.data["spec"]["data"]["coverage"].clone())
            .map_err(|_| corrupt())?;
    let owner_matches = owner_coverage
        .complete_from
        .as_ref()
        .map(|t| t.unix_nanoseconds())
        == receipt
            .coverage
            .complete_from
            .as_ref()
            .map(|t| t.unix_nanoseconds())
        && owner_coverage
            .complete_through
            .as_ref()
            .map(|t| t.unix_nanoseconds())
            == receipt
                .coverage
                .complete_through
                .as_ref()
                .map(|t| t.unix_nanoseconds());
    let same_coverage = manifest_coverage
        .complete_from
        .as_ref()
        .map(|t| t.unix_nanoseconds())
        == receipt
            .coverage
            .complete_from
            .as_ref()
            .map(|t| t.unix_nanoseconds())
        && manifest_coverage
            .complete_through
            .as_ref()
            .map(|t| t.unix_nanoseconds())
            == receipt
                .coverage
                .complete_through
                .as_ref()
                .map(|t| t.unix_nanoseconds());
    if receipt.table_snapshot != expected_owner
        || receipt.request_digest != expected_owner.semantic_digest
        || receipt.table != table
        || receipt.table.kind != "Table"
        || receipt.table.namespace != namespace
        || receipt.connection.namespace != namespace
        || owner
            .data
            .pointer("/spec/data/tableRef/name")
            .and_then(Value::as_str)
            != Some(receipt.table.name.as_str())
        || owner
            .data
            .pointer("/spec/data/expectedTableDigest")
            .and_then(Value::as_str)
            != Some(receipt.table.semantic_digest.to_string().as_str())
        || !same_coverage
        || !owner_matches
    {
        return Err(corrupt());
    }
    Ok(receipt)
}

struct Dataset {
    reader: Reader,
    manifest: Manifest,
    reference: ArtifactReference,
    execution_digest: Option<String>,
    published_artifact_digest: Option<String>,
}
impl Dataset {
    async fn load(
        state: &Kubernetes,
        client: Client,
        kind: Kind,
        namespace: &str,
        name: &str,
        uid: &str,
    ) -> Result<Self, ConnectError> {
        let owner = owner(client.clone(), kind, namespace, name, uid).await?;
        let reader = Reader::authorize(state, client, namespace, None).await?;
        let (owner_kind, field, manifest_kind, version_path, version) = match kind {
            Kind::TableSnapshot => (
                "TableSnapshot",
                "tableSnapshot",
                ManifestKind::TableSnapshot,
                "/formatVersion",
                "prokrust.table/v1",
            ),
            Kind::PredictionRun => (
                "PredictionRun",
                "predictionRun",
                ManifestKind::PredictionResult,
                "/version",
                "prokrust.prediction/v1",
            ),
            _ => return Err(corrupt()),
        };
        let publication = if matches!(kind, Kind::TableSnapshot) {
            Some(snapshot_publication(&reader, &owner).await?)
        } else {
            None
        };
        let (reference, result) = if let Some(root) = &publication {
            let result = reader.json(&root.result).await?;
            let result_owner: PinnedResourceIdentity =
                serde_json::from_value(result["tableSnapshot"].clone()).map_err(|_| corrupt())?;
            if text(&result, "/apiVersion")? != "artifacts.prokrust.ai/v1"
                || text(&result, "/kind")? != "TableSnapshotResult"
                || result_owner
                    != pinned(&owner, "TableSnapshot", &root.target.data_request_digest)?
                || text(&result, "/executionDigest")? != root.execution_digest
            {
                return Err(corrupt());
            }
            (reference(&result, "/manifest")?, Some(result))
        } else {
            let result = owner_result(&reader, &owner, owner_kind, field).await?;
            (reference(&result, "/manifest")?, Some(result))
        };
        let manifest = reader.manifest(&reference, manifest_kind).await?;
        let actual_version = text(&manifest.contract.0, version_path)?;
        if actual_version != version
            && !((matches!(kind, Kind::PredictionRun)
                && actual_version == "prokrust.prediction/v2")
                || (matches!(kind, Kind::TableSnapshot) && actual_version == "prokrust.table/v2"))
        {
            return Err(corrupt());
        }
        if matches!(kind, Kind::TableSnapshot) {
            let pin: PinnedResourceIdentity =
                serde_json::from_value(manifest.contract.0["tableSnapshot"].clone())
                    .map_err(|_| corrupt())?;
            if pin
                != pinned(
                    &owner,
                    owner_kind,
                    &publication
                        .as_ref()
                        .ok_or_else(corrupt)?
                        .target
                        .data_request_digest,
                )?
            {
                return Err(corrupt());
            }
        } else if text(&manifest.contract.0, "/inputDigest")?
            != reference_digest(&owner.data, "/status/input")?
            || text(
                result.as_ref().ok_or_else(corrupt)?,
                "/predictionInputDigest",
            )? != reference_digest(&owner.data, "/status/input")?
        {
            return Err(corrupt());
        }
        if manifest
            .objects
            .iter()
            .any(|object| object.media_type.as_str() != PARQUET_MEDIA)
        {
            return Err(corrupt());
        }
        Ok(Self {
            reader,
            manifest,
            reference,
            published_artifact_digest: publication.as_ref().map(|p| p.artifact_digest.clone()),
            execution_digest: publication.map(|p| p.execution_digest),
        })
    }
    fn selected(&self, digest: &str, index: u32) -> Result<&ManifestObject, ConnectError> {
        validate_sha256_digest(digest, "manifest_digest").map_err(|_| {
            err(
                ErrorCode::InvalidArgument,
                "manifest_digest must come from List*Files",
            )
        })?;
        if digest != self.reference.digest {
            return Err(err(
                ErrorCode::FailedPrecondition,
                "Published manifest changed",
            ));
        }
        self.manifest.objects.get(index as usize).ok_or_else(|| {
            err(
                ErrorCode::OutOfRange,
                "File index is outside the published manifest",
            )
        })
    }
}
fn reference_digest<'a>(value: &'a Value, pointer: &str) -> Result<&'a str, ConnectError> {
    value
        .pointer(pointer)
        .and_then(|v| v.get("digest"))
        .and_then(Value::as_str)
        .ok_or_else(corrupt)
}

const REPORT_READ_LIMIT: usize = 8 * 1024 * 1024;

fn validated<T: serde::de::DeserializeOwned + Validate>(value: Value) -> Result<T, ConnectError> {
    let parsed: T = serde_json::from_value(value).map_err(|_| corrupt())?;
    parsed.validate().map_err(|_| corrupt())?;
    Ok(parsed)
}

fn report_response(
    mut value: Value,
    reference: &ArtifactReference,
    manifest_digest: String,
    total_reports: u32,
) -> Result<ConversionReportResponse, ConnectError> {
    let mut response = ConversionReportResponse {
        manifest_digest,
        report_digest: reference.digest.clone(),
        total_reports,
        ..Default::default()
    };
    loop {
        response.report_json = serde_json::to_string(&value).map_err(|_| corrupt())?;
        if response.encoded_len() as usize <= METADATA_LIMIT
            && serde_json::to_vec(&response).is_ok_and(|bytes| bytes.len() <= METADATA_LIMIT)
        {
            return Ok(response);
        }
        // Keep counters and diagnostics exact. Only shorten explicitly sampled
        // references/omissions, retaining the immutable original artifact digest.
        let key = ["unitReports", "unitReceipts", "omittedColumns"]
            .into_iter()
            .find(|key| {
                value
                    .get(*key)
                    .and_then(Value::as_array)
                    .is_some_and(|items| !items.is_empty())
            });
        let Some(key) = key else {
            return Err(oversized());
        };
        let items = value
            .get_mut(key)
            .and_then(Value::as_array_mut)
            .ok_or_else(corrupt)?;
        items.truncate(items.len() / 2);
        response.truncated = true;
    }
}

fn profile_timestamp(value: Option<&Value>) -> Result<Option<String>, ConnectError> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    if value["physicalType"] != "TimestampNanosecondUtc" {
        return Err(corrupt());
    }
    let nanos = value["value"]
        .as_str()
        .and_then(|v| v.parse::<i64>().ok())
        .ok_or_else(corrupt)?;
    Ok(Some(
        chrono::DateTime::<chrono::Utc>::from_timestamp_nanos(nanos)
            .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
    ))
}
fn profile_from_manifest(
    req: &GetTableSnapshotProfileRequest,
    manifest: &Manifest,
    digest: String,
) -> Result<GetTableSnapshotProfileResponse, ConnectError> {
    let event_time = manifest.contract.0["eventTime"]
        .as_str()
        .unwrap_or_default();
    let statistics = manifest.summary.0["statistics"]
        .as_array()
        .and_then(|values| values.iter().find(|s| s["column"] == event_time));
    let minimum_event_time = profile_timestamp(statistics.and_then(|s| s.get("minimum")))?;
    let maximum_event_time = profile_timestamp(statistics.and_then(|s| s.get("maximum")))?;
    let unavailable = if event_time.is_empty() {
        "No designated event-time column"
    } else if statistics.is_none() {
        "Snapshot does not contain event-time statistics"
    } else {
        ""
    };
    serde_json::from_value(serde_json::json!({"snapshotRef":{"namespace":req.namespace,"kind":"TableSnapshot","name":req.name,"uid":req.uid},"manifestDigest":digest,"rowCount":manifest.summary.0["rowCount"].as_u64().map(|v|v.to_string()),"eventTimeColumn":event_time,"minimumEventTime":minimum_event_time,"maximumEventTime":maximum_event_time,"nullCount":manifest.summary.0["nullCounts"][event_time].as_u64().map(|v|v.to_string()),"declaredCoverage":manifest.contract.0["coverage"],"scope":"FullSnapshot","unavailableReason":unavailable})).map_err(|_|corrupt())
}
impl Kubernetes {
    pub async fn snapshot_profile(
        &self,
        client: Client,
        req: GetTableSnapshotProfileRequest,
    ) -> Result<GetTableSnapshotProfileResponse, ConnectError> {
        let _permit = self
            .artifact_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| oversized())?;
        tokio::time::timeout(Duration::from_secs(30), async {
            let dataset = Dataset::load(
                self,
                client,
                Kind::TableSnapshot,
                &req.namespace,
                &req.name,
                &req.uid,
            )
            .await?;
            let mut profile =
                profile_from_manifest(&req, &dataset.manifest, dataset.reference.digest)?;
            profile.published_artifact_digest =
                dataset.published_artifact_digest.ok_or_else(corrupt)?;
            Ok(profile)
        })
        .await
        .map_err(|_| {
            err(
                ErrorCode::DeadlineExceeded,
                "Snapshot profile read timed out",
            )
        })?
    }
}

impl Kubernetes {
    pub async fn conversion_report(
        &self,
        client: Client,
        req: GetConversionReportRequest,
    ) -> Result<ConversionReportResponse, ConnectError> {
        use prokrust_contracts::{
            CONVERSION_FAILURE_INDEX_MEDIA_TYPE, CONVERSION_REPORT_MEDIA_TYPE,
            ConversionFailureIndex, ConversionReport, ConversionWork, FrozenConversionPlan,
            NORMALIZATION_REPORT_FORMAT_VERSION, NORMALIZATION_VALIDATION_REPORT_FORMAT_VERSION,
            NormalizationReport, NormalizationValidationReport,
        };
        validate_identity(&req.namespace, &req.name)?;
        require_nonempty(&req.uid, "uid")?;
        let _permit = self
            .artifact_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| oversized())?;
        let read = async {
            let (reader, reference, execution, manifest_digest, total_reports) = if req
                .manifest_digest
                .is_empty()
            {
                let owner = api(client.clone(), &req.namespace, Kind::TableSnapshot)
                    .get(&req.name)
                    .await
                    .map_err(kube_error)?;
                check_uid(&owner, &req.uid)?;
                let build_ref = owner.data.pointer("/status/lastBuildRef").ok_or_else(|| {
                    err(ErrorCode::NotFound, "Build failure history is unavailable")
                })?;
                let build = api(client.clone(), &req.namespace, Kind::SnapshotBuild)
                    .get(text(build_ref, "/name")?)
                    .await
                    .map_err(kube_error)?;
                check_uid(&build, text(build_ref, "/uid")?)?;
                crate::snapshot_build::authorize_target(client.clone(), &req.namespace, &build)
                    .await?;
                let owner = build;
                if owner.data.pointer("/status/phase").and_then(Value::as_str) != Some("Failed")
                    || owner
                        .data
                        .pointer("/status/observedGeneration")
                        .and_then(Value::as_i64)
                        != owner.metadata.generation
                {
                    return Err(err(
                        ErrorCode::FailedPrecondition,
                        "Snapshot has no current failed conversion report",
                    ));
                }
                let reader = Reader::authorize(self, client.clone(), &req.namespace, None).await?;
                let index_ref = reference(&owner.data, "/status/failure/details")?;
                if index_ref.media_type != CONVERSION_FAILURE_INDEX_MEDIA_TYPE {
                    return Err(err(
                        ErrorCode::NotFound,
                        "Snapshot has no conversion failure report",
                    ));
                }
                let index: ConversionFailureIndex = validated(reader.json(&index_ref).await?)?;
                if owner.metadata.uid.as_deref() != Some(index.owner_uid.as_str())
                    || index.execution_digest != text(&owner.data, "/status/executionDigest")?
                    || index.workflow_uid != text(&owner.data, "/status/workflowRef/uid")?
                {
                    return Err(corrupt());
                }
                let selected = index
                    .reports
                    .get(req.report_index as usize)
                    .cloned()
                    .ok_or_else(|| {
                        err(
                            ErrorCode::OutOfRange,
                            "Conversion report index is outside this snapshot",
                        )
                    })?;
                (
                    reader,
                    selected,
                    index.execution_digest,
                    String::new(),
                    index.reports.len() as u32,
                )
            } else {
                let dataset = Dataset::load(
                    self,
                    client.clone(),
                    Kind::TableSnapshot,
                    &req.namespace,
                    &req.name,
                    &req.uid,
                )
                .await?;
                validate_sha256_digest(&req.manifest_digest, "manifest_digest").map_err(|_| {
                    err(
                        ErrorCode::InvalidArgument,
                        "manifest_digest must come from ListTableSnapshotFiles",
                    )
                })?;
                if req.manifest_digest != dataset.reference.digest {
                    return Err(err(
                        ErrorCode::FailedPrecondition,
                        "Published manifest changed",
                    ));
                }
                let candidates: Vec<_> = dataset
                    .manifest
                    .inputs
                    .iter()
                    .filter(|input| input.media_type == CONVERSION_REPORT_MEDIA_TYPE)
                    .collect();
                if candidates.is_empty() {
                    return Err(err(
                        ErrorCode::NotFound,
                        "Legacy snapshot has no normalization report",
                    ));
                }
                if candidates.len() != 1 {
                    return Err(corrupt());
                }
                let aggregate_ref = candidates[0];
                let aggregate: NormalizationReport = validated(
                    dataset
                        .reader
                        .json_limit(aggregate_ref, REPORT_READ_LIMIT)
                        .await?,
                )?;
                let execution = dataset.execution_digest.clone().ok_or_else(corrupt)?;
                if aggregate.execution_digest != execution {
                    return Err(corrupt());
                }
                let selected = if req.report_index == 0 {
                    aggregate_ref.clone()
                } else {
                    aggregate
                        .unit_reports
                        .get(req.report_index as usize - 1)
                        .cloned()
                        .ok_or_else(|| {
                            err(
                                ErrorCode::OutOfRange,
                                "Conversion report index is outside this snapshot",
                            )
                        })?
                };
                (
                    dataset.reader,
                    selected,
                    execution,
                    dataset.reference.digest,
                    aggregate.work_units + 1,
                )
            };
            if reference.media_type != CONVERSION_REPORT_MEDIA_TYPE {
                return Err(corrupt());
            }
            let value = reader.json_limit(&reference, REPORT_READ_LIMIT).await?;
            match text(&value, "/contractVersion")? {
                NORMALIZATION_REPORT_FORMAT_VERSION => {
                    let report: NormalizationReport = validated(value.clone())?;
                    if report.execution_digest != execution {
                        return Err(corrupt());
                    }
                    let plan: FrozenConversionPlan =
                        validated(reader.json_limit(&report.plan, REPORT_READ_LIMIT).await?)?;
                    if plan.execution_digest != execution
                        || plan.units.len() != report.work_units as usize
                    {
                        return Err(corrupt());
                    }
                }
                NORMALIZATION_VALIDATION_REPORT_FORMAT_VERSION => {
                    let report: NormalizationValidationReport = validated(value.clone())?;
                    if report.execution_digest != execution {
                        return Err(corrupt());
                    }
                    let aggregate: NormalizationReport = validated(
                        reader
                            .json_limit(&report.normalization_report, REPORT_READ_LIMIT)
                            .await?,
                    )?;
                    if aggregate.execution_digest != execution {
                        return Err(corrupt());
                    }
                }
                _ => {
                    let report: ConversionReport = validated(value.clone())?;
                    let work: ConversionWork =
                        validated(reader.json_limit(&report.work, REPORT_READ_LIMIT).await?)?;
                    if work.execution_digest != execution {
                        return Err(corrupt());
                    }
                }
            }
            report_response(value, &reference, manifest_digest, total_reports)
        };
        tokio::time::timeout(Duration::from_secs(90), read)
            .await
            .map_err(|_| {
                err(
                    ErrorCode::DeadlineExceeded,
                    "Conversion report read timed out",
                )
            })?
    }
}

impl Kubernetes {
    fn artifact_permit(&self) -> Result<OwnedSemaphorePermit, ConnectError> {
        self.artifact_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                err(
                    ErrorCode::ResourceExhausted,
                    "Two artifact operations already active; retry later",
                )
            })
    }

    pub async fn artifact_files(
        &self,
        client: Client,
        kind: Kind,
        req: ListArtifactFilesRequest,
    ) -> Result<ListArtifactFilesResponse, ConnectError> {
        let _permit = self.artifact_permit()?;
        if req.page_size > 100 {
            return Err(err(ErrorCode::InvalidArgument, "page_size must be 0..100"));
        }
        let dataset =
            Dataset::load(self, client, kind, &req.namespace, &req.name, &req.uid).await?;
        let start = req.offset as usize;
        if start > dataset.manifest.objects.len() {
            return Err(err(
                ErrorCode::OutOfRange,
                "File offset is outside the published manifest",
            ));
        }
        let end = (start
            + if req.page_size == 0 {
                100
            } else {
                req.page_size as usize
            })
        .min(dataset.manifest.objects.len());
        Ok(ListArtifactFilesResponse {
            manifest_digest: dataset.reference.digest,
            files: dataset.manifest.objects[start..end]
                .iter()
                .enumerate()
                .map(|(i, o)| file(o, start + i))
                .collect(),
            has_more: end < dataset.manifest.objects.len(),
            next_offset: end as u32,
            ..Default::default()
        })
    }

    pub async fn preview_artifact(
        &self,
        client: Client,
        kind: Kind,
        req: PreviewArtifactRequest,
    ) -> Result<PreviewArtifactResponse, ConnectError> {
        let permit = self.artifact_permit()?;
        if req.row_limit > 100 || req.max_bytes > METADATA_LIMIT as u32 {
            return Err(err(
                ErrorCode::InvalidArgument,
                "row_limit must be 0..100; max_bytes must be 0..1048576",
            ));
        }
        let dataset =
            Dataset::load(self, client, kind, &req.namespace, &req.name, &req.uid).await?;
        let object = dataset.selected(&req.manifest_digest, req.file_index)?;
        let descriptor = file(object, req.file_index as usize);
        let row_count = object.row_count;
        let expected_schema = if matches!(kind, Kind::TableSnapshot) {
            let physical_ref = reference(&dataset.manifest.contract.0, "/physicalSchema")?;
            if !matches!(
                physical_ref.media_type.as_str(),
                "application/vnd.prokrust.physical-schema.v1+json"
                    | "application/vnd.prokrust.physical-schema.v2+json"
            ) || object
                .schema_digest
                .map(|digest| digest.to_string())
                .as_deref()
                != Some(&physical_ref.digest)
            {
                return Err(corrupt());
            }
            let physical: PhysicalSchema =
                serde_json::from_value(dataset.reader.json(&physical_ref).await?)
                    .map_err(|_| corrupt())?;
            physical.validate().map_err(|_| corrupt())?;
            if !matches!(
                (
                    physical.format_version.as_str(),
                    physical_ref.media_type.as_str()
                ),
                (
                    "prokrust.physical-schema/v1",
                    "application/vnd.prokrust.physical-schema.v1+json"
                ) | (
                    "prokrust.physical-schema/v2",
                    "application/vnd.prokrust.physical-schema.v2+json"
                )
            ) {
                return Err(corrupt());
            }
            ExpectedSchema::Table(physical)
        } else {
            let digest = text(&dataset.manifest.contract.0, "/schemaDigest")?;
            if object
                .schema_digest
                .map(|digest| digest.to_string())
                .as_deref()
                != Some(digest)
                || row_count.is_none()
            {
                return Err(corrupt());
            }
            ExpectedSchema::Prediction(digest.to_owned())
        };
        let bytes = dataset
            .reader
            .read(&object_reference(object), FILE_LIMIT)
            .await?;
        tokio::task::spawn_blocking(move || {
            // Keep the permit until decoding finishes even if the caller disconnects.
            let _permit = permit;
            preview(bytes, descriptor, row_count, &req, Some(&expected_schema))
        })
        .await
        .map_err(|_| corrupt())?
    }

    pub async fn download_artifact(
        &self,
        client: Client,
        kind: Kind,
        req: DownloadArtifactFileRequest,
    ) -> Result<ServiceStream<DownloadArtifactFileResponse>, ConnectError> {
        let permit = self.artifact_permit()?;
        let dataset =
            Dataset::load(self, client, kind, &req.namespace, &req.name, &req.uid).await?;
        let object = dataset.selected(&req.manifest_digest, req.file_index)?;
        let descriptor = file(object, req.file_index as usize);
        let bytes = dataset
            .reader
            .read(&object_reference(object), FILE_LIMIT)
            .await?;
        Ok(download_stream(
            bytes,
            descriptor,
            req.manifest_digest,
            permit,
        ))
    }

    pub async fn training_report(
        &self,
        client: Client,
        kind: Kind,
        req: GetArtifactRequest,
    ) -> Result<TrainingReportResponse, ConnectError> {
        let _permit = self.artifact_permit()?;
        let resource = owner(client.clone(), kind, &req.namespace, &req.name, &req.uid).await?;
        let model = matches!(kind, Kind::Model).then_some(resource.clone());
        let run = if let Some(model) = &model {
            originating_run(client.clone(), model).await?
        } else {
            Some(resource)
        };
        let reader = Reader::authorize(self, client, &req.namespace, None).await?;
        let Some(run) = run else {
            let model = model.as_ref().ok_or_else(corrupt)?;
            let (manifest_ref, manifest, input) = retained_model(&reader, model).await?;
            return verified_training_report(
                &reader,
                manifest_ref,
                &manifest,
                text(&input, "/owner/uid")?,
                input.pointer("/spec/evaluationMode"),
            )
            .await;
        };
        ready(&run)?;
        let result = owner_result(&reader, &run, "TrainingRun", "trainingRun").await?;
        let manifest_ref = reference(&result, "/modelArtifact")?;
        let manifest = reader.manifest(&manifest_ref, ManifestKind::Model).await?;
        let contract = &manifest.contract.0;
        if !matches!(
            text(contract, "/formatVersion")?,
            "prokrust.model/v1" | "prokrust.model/v2"
        ) || text(&result, "/trainingInputDigest")?
            != reference_digest(&run.data, "/status/input")?
            || text(contract, "/trainingInputDigest")? != text(&result, "/trainingInputDigest")?
            || text(contract, "/trainingResultDigest")? != text(&result, "/trainingResultDigest")?
        {
            return Err(corrupt());
        }
        if let Some(model) = model
            && (reference(&model.data, "/spec/artifact")? != manifest_ref
                || text(&model.data, "/spec/trainingInputDigest")?
                    != text(contract, "/trainingInputDigest")?
                || text(&model.data, "/spec/trainingResultDigest")?
                    != text(contract, "/trainingResultDigest")?
                || text(&model.data, "/spec/queryDigest")? != text(contract, "/queryDigest")?
                || text(&model.data, "/spec/graphSnapshotDigest")?
                    != text(contract, "/graphSnapshotDigest")?)
        {
            return Err(corrupt());
        }
        verified_training_report(
            &reader,
            manifest_ref,
            &manifest,
            run.metadata.uid.as_deref().ok_or_else(corrupt)?,
            run.data.pointer("/spec/evaluationMode"),
        )
        .await
    }
}

/// A denied producer read must stay denied. Only the absence of the exact
/// producer permits the retained Model provenance path.
async fn originating_run(
    client: Client,
    model: &DynamicObject,
) -> Result<Option<DynamicObject>, ConnectError> {
    let namespace = model.metadata.namespace.as_deref().ok_or_else(corrupt)?;
    let name = text(&model.data, "/spec/trainingRunRef/name")?;
    let uid = text(&model.data, "/spec/trainingRunRef/uid")?;
    validate_identity(namespace, name)?;
    require_nonempty(uid, "trainingRunUID")?;
    let run = api(client, namespace, Kind::TrainingRun)
        .get_opt(name)
        .await
        .map_err(kube_error)?;
    if let Some(run) = &run
        && (run.metadata.namespace.as_deref() != Some(namespace)
            || run.metadata.name.as_deref() != Some(name))
    {
        return Err(corrupt());
    }
    if let Some(run) = &run
        && model.data.pointer("/status/trainingQueryRef").is_none()
    {
        check_uid(run, uid)?;
    }
    Ok(run.filter(|run| run.metadata.uid.as_deref() == Some(uid)))
}

/// The controller verified this exact model publication and producing input.
/// The immutable input reestablishes workspace, run and query lineage even if
/// the original Kubernetes TrainingRun was removed or its name was reused.
async fn retained_model(
    reader: &Reader,
    model: &DynamicObject,
) -> Result<(ArtifactReference, Manifest, Value), ConnectError> {
    ready(model)?;
    let missing = || {
        err(
            ErrorCode::NotFound,
            "Model has no retained verified training provenance",
        )
    };
    let query_ref = model
        .data
        .pointer("/status/trainingQueryRef")
        .ok_or_else(missing)?;
    let producer = model
        .data
        .pointer("/status/producerRef")
        .ok_or_else(corrupt)?;
    let loaded = model
        .data
        .pointer("/status/loadedIdentity")
        .ok_or_else(corrupt)?;
    let namespace = model.metadata.namespace.as_deref().ok_or_else(corrupt)?;
    let run_uid = text(&model.data, "/spec/trainingRunRef/uid")?;
    let run_name = text(&model.data, "/spec/trainingRunRef/name")?;
    if !safe_artifact_segment(run_uid)
        || namespace != reader.store_identity.namespace
        || text(producer, "/uid")? != run_uid
        || text(producer, "/name")? != run_name
        || !model
            .data
            .pointer("/status/conditions")
            .and_then(Value::as_array)
            .is_some_and(|conditions| {
                conditions.iter().any(|condition| {
                    condition["type"] == "ArtifactVerified"
                        && condition["status"] == "True"
                        && condition["observedGeneration"].as_i64() == model.metadata.generation
                })
            })
    {
        return Err(corrupt());
    }
    let manifest_ref = reference(&model.data, "/spec/artifact")?;
    let manifest_hash = manifest_ref
        .digest
        .strip_prefix("sha256:")
        .ok_or_else(corrupt)?;
    if manifest_ref.uri
        != reader.workspace_uri(&format!("models/{run_uid}/{manifest_hash}/manifest.json"))
        || text(loaded, "/modelArtifactDigest")? != manifest_ref.digest
    {
        return Err(corrupt());
    }
    let manifest = reader.manifest(&manifest_ref, ManifestKind::Model).await?;
    let contract = &manifest.contract.0;
    if text(contract, "/formatVersion")? != text(&model.data, "/spec/formatVersion")? {
        return Err(corrupt());
    }
    for field in [
        "trainingInputDigest",
        "trainingResultDigest",
        "queryDigest",
        "graphSnapshotDigest",
    ] {
        let pointer = format!("/{field}");
        let digest = text(contract, &pointer)?;
        if digest != text(loaded, &pointer)?
            || digest != text(&model.data, &format!("/spec/{field}"))?
        {
            return Err(corrupt());
        }
    }
    let input_ref = reference(contract, "/trainingInput")?;
    if input_ref.digest != text(contract, "/trainingInputDigest")?
        || input_ref.uri != reader.workspace_uri(&format!("runs/training/{run_uid}/input.json"))
        || !manifest.inputs.contains(&input_ref)
    {
        return Err(corrupt());
    }
    let input = reader.json(&input_ref).await?;
    if text(&input, "/kind")? != "TrainingRunInput"
        || text(&input, "/owner/namespace")? != namespace
        || text(&input, "/owner/name")? != run_name
        || text(&input, "/owner/uid")? != run_uid
        || input.pointer("/owner/generation") != producer.get("generation")
        || prokrust_contracts::canonical_sha256(input.get("spec").ok_or_else(corrupt)?)
            .map_err(|_| corrupt())?
            != text(producer, "/semanticDigest")?
        || input.pointer("/query/name") != query_ref.get("name")
        || input.pointer("/query/uid") != query_ref.get("uid")
        || input.pointer("/query/generation") != query_ref.get("generation")
        || text(&input, "/query/digest")? != text(query_ref, "/semanticDigest")?
        || text(&input, "/query/digest")? != text(contract, "/queryDigest")?
        || text(&input, "/graphSnapshot/graphDigest")? != text(contract, "/graphSnapshotDigest")?
    {
        return Err(corrupt());
    }
    Ok((manifest_ref, manifest, input))
}

fn safe_artifact_segment(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

async fn verified_training_report(
    reader: &Reader,
    manifest_ref: ArtifactReference,
    manifest: &Manifest,
    run_uid: &str,
    evaluation_mode: Option<&Value>,
) -> Result<TrainingReportResponse, ConnectError> {
    let contract = &manifest.contract.0;
    let report_ref = reference(contract, "/trainingResult")?;
    if report_ref.digest != text(contract, "/trainingResultDigest")?
        || !manifest
            .objects
            .iter()
            .any(|o| o.relative_path == "training-result.json" && object_reference(o) == report_ref)
    {
        return Err(corrupt());
    }
    let bytes = reader.read(&report_ref, METADATA_LIMIT).await?;
    let report: Value = serde_json::from_slice(&bytes).map_err(|_| corrupt())?;
    if canonical_json_from_slice(&bytes).map_err(|_| corrupt())? != bytes {
        return Err(corrupt());
    }
    let mode = validate_report(&report, manifest, run_uid, evaluation_mode)?;
    Ok(TrainingReportResponse {
        manifest_digest: manifest_ref.digest,
        report_digest: report_ref.digest,
        training_run_uid: run_uid.into(),
        evaluation_mode: mode.into(),
        contract_version: text(&report, "/contractVersion")?.into(),
        report_json: String::from_utf8(bytes.to_vec()).map_err(|_| corrupt())?,
        ..Default::default()
    })
}

// Reports may outlive the training job. Check the aggregates as well as the
// serialized types before exposing counts or derived ratios in the UI.
fn valid_temporal_ranking(
    d: &prokrust_contracts::RankingDiagnosticsV2,
    t: &prokrust_contracts::TemporalRankingV2,
) -> bool {
    use prokrust_contracts::MAX_SAFE_JSON_INTEGER as MAX;
    let baseline = &t.personal_frequency;
    let groups = [
        &t.repeat,
        &t.discovery,
        &baseline.repeat,
        &baseline.discovery,
    ];
    baseline.version == 1
        && (0.0..=1.0).contains(&baseline.ndcg_at_k)
        && groups.iter().all(|g| {
            g.relevant <= MAX && g.recommended <= MAX && g.hits <= g.relevant.min(g.recommended)
        })
        && t.repeat.relevant == baseline.repeat.relevant
        && t.discovery.relevant == baseline.discovery.relevant
        && t.repeat.relevant + t.discovery.relevant >= d.nonempty_rows
        && t.repeat.hits + t.discovery.hits == d.hits
        && baseline.repeat.recommended + baseline.discovery.recommended
            <= d.rows.saturating_mul(d.k.into())
        && t.repeat.recommended + t.discovery.recommended <= d.rows.saturating_mul(d.k.into())
        && baseline.repeat.hits + baseline.discovery.hits
            <= d.nonempty_rows.saturating_mul(d.k.into())
}

fn valid_ranking_diagnostics(value: &Value) -> bool {
    use prokrust_contracts::MAX_SAFE_JSON_INTEGER as MAX;
    use prokrust_contracts::RankingDiagnosticsV2;
    let Ok(d) = RankingDiagnosticsV2::deserialize(value) else {
        return false;
    };
    let valid_counts = |rows: u64, nonempty: u64, hits: u64, recall: Option<f64>| {
        rows <= MAX
            && nonempty <= rows
            && hits <= MAX
            && hits <= nonempty.saturating_mul(u64::from(d.k))
            && match recall {
                None => nonempty == 0,
                Some(v) => nonempty > 0 && (0.0..=1.0).contains(&v),
            }
    };
    let cohorts = [
        &d.cohorts.training_positive,
        &d.cohorts.training_negative_only,
        &d.cohorts.new_source,
    ];
    d.k > 0
        && valid_counts(d.rows, d.nonempty_rows, d.hits, d.recall_at_k_nonempty)
        && d.seen_training_pairs <= d.distinct_positive_pairs
        && d.distinct_positive_pairs <= MAX
        && d.expected_random_hits.is_finite()
        && d.expected_random_hits >= 0.0
        && match d.lift_over_random {
            None => d.expected_random_hits == 0.0,
            Some(lift) => {
                d.expected_random_hits > 0.0
                    && lift.is_finite()
                    && lift >= 0.0
                    && (lift * d.expected_random_hits - d.hits as f64).abs()
                        <= 1e-9 * (d.hits as f64).max(1.0)
            }
        }
        && cohorts
            .iter()
            .all(|c| valid_counts(c.rows, c.nonempty_rows, c.hits, c.recall_at_k_nonempty))
        && cohorts.iter().map(|c| c.rows).sum::<u64>() == d.rows
        && cohorts.iter().map(|c| c.nonempty_rows).sum::<u64>() == d.nonempty_rows
        && cohorts.iter().map(|c| c.hits).sum::<u64>() == d.hits
        && d.temporal
            .as_ref()
            .is_none_or(|t| valid_temporal_ranking(&d, t))
}

fn valid_task_metrics(value: &Value) -> bool {
    let Some(fields) = value.as_object() else {
        return false;
    };
    fields.iter().all(|(key, value)| match key.as_str() {
        "mae" | "mse" => value.as_f64().is_some_and(|v| v.is_finite() && v >= 0.0),
        "microF1" | "precisionAtK" | "recallAtK" | "averagePrecisionAtK" | "ndcgAtK" => value
            .as_f64()
            .is_some_and(|v| v.is_finite() && (0.0..=1.0).contains(&v)),
        "rankingDiagnostics" => valid_ranking_diagnostics(value),
        "perHorizon" => value.as_array().is_some_and(|values| {
            let mut previous = None;
            values.len() <= 10_000
                && values.iter().all(|value| {
                    let Some(index) = value["horizonIndex"].as_u64().filter(|v| *v < 10_000) else {
                        return false;
                    };
                    if previous.is_some_and(|p| index <= p) {
                        return false;
                    }
                    previous = Some(index);
                    value.as_object().is_some_and(|v| v.len() == 4)
                        && value["count"].as_u64().is_some_and(|v| {
                            (1..=prokrust_contracts::MAX_SAFE_JSON_INTEGER).contains(&v)
                        })
                        && ["mae", "mse"].iter().all(|field| {
                            value[field]
                                .as_f64()
                                .is_some_and(|v| v.is_finite() && v >= 0.0)
                        })
                })
        }),
        _ => false,
    })
}

// Older manifests identify a checkpoint by epoch alone. A run with extra
// validation checks must agree on the exact optimizer step in every artifact.
fn selected_step(value: &Value) -> Result<Option<u64>, ConnectError> {
    value
        .get("selectedOptimizerStep")
        .map(|v| {
            v.as_u64()
                .filter(|n| (1..=prokrust_contracts::MAX_SAFE_JSON_INTEGER).contains(n))
                .ok_or_else(corrupt)
        })
        .transpose()
}

fn validate_report(
    report: &Value,
    manifest: &Manifest,
    run_uid: &str,
    evaluation_mode: Option<&Value>,
) -> Result<&'static str, ConnectError> {
    let version = text(report, "/contractVersion")?;
    let validation_only = match evaluation_mode {
        None => false,
        Some(Value::String(mode)) if mode == "Full" => false,
        Some(Value::String(mode)) if mode == "ValidationOnly" => true,
        _ => return Err(corrupt()),
    };
    let step = selected_step(report)?;
    if selected_step(&manifest.contract.0)? != step || selected_step(&manifest.summary.0)? != step {
        return Err(corrupt());
    }
    let selected_epoch = report
        .get("selectedEpoch")
        .and_then(Value::as_u64)
        .filter(|v| (1..=u32::MAX as u64).contains(v))
        .ok_or_else(corrupt)?;
    if manifest
        .contract
        .0
        .get("selectedEpoch")
        .and_then(Value::as_u64)
        != Some(selected_epoch)
        || manifest
            .summary
            .0
            .get("selectedEpoch")
            .and_then(Value::as_u64)
            != Some(selected_epoch)
    {
        return Err(corrupt());
    }
    for split in ["train", "validation"]
        .into_iter()
        .chain((!validation_only).then_some("test"))
    {
        let metrics = report
            .get(split)
            .and_then(Value::as_object)
            .ok_or_else(corrupt)?;
        let task_metrics = metrics.get("taskMetrics");
        if metrics.len() != 3 + usize::from(task_metrics.is_some())
            || task_metrics.is_some_and(|value| {
                version != "prokrust.training/v3" || !valid_task_metrics(value)
            })
            || !metrics
                .get("meanLoss")
                .and_then(Value::as_f64)
                .is_some_and(f64::is_finite)
            || !metrics
                .get("secondary")
                .and_then(Value::as_f64)
                .is_some_and(f64::is_finite)
            || !metrics
                .get("count")
                .and_then(Value::as_u64)
                .is_some_and(|v| v <= prokrust_contracts::MAX_SAFE_JSON_INTEGER)
        {
            return Err(corrupt());
        }
    }
    if text(report, "/kind")? != "TrainingResult"
        || text(report, "/trainingRunUID")? != run_uid
        || text(report, "/trainingInputDigest")?
            != text(&manifest.contract.0, "/trainingInputDigest")?
        || text(&manifest.contract.0, "/trainingVersion")? != version
        || report.get("selectedEpoch") != manifest.contract.0.get("selectedEpoch")
        || !report.get("train").is_some_and(Value::is_object)
        || !report.get("validation").is_some_and(Value::is_object)
        || manifest.summary.0.pointer("/metrics/testLoss").is_some() == validation_only
    {
        return Err(corrupt());
    }
    match (version, validation_only) {
        ("prokrust.training/v1", false)
            if report.get("test").is_some_and(Value::is_object)
                && report.get("evaluationMode").is_none_or(|v| v == "Full") =>
        {
            Ok("Full")
        }
        ("prokrust.training/v3", false)
            if manifest.contract.0["formatVersion"] == "prokrust.model/v2"
                && report.get("test").is_some_and(Value::is_object)
                && report.get("evaluationMode").is_some_and(|v| v == "Full") =>
        {
            Ok("Full")
        }
        ("prokrust.training/v3", true)
            if manifest.contract.0["formatVersion"] == "prokrust.model/v2"
                && report.get("test").is_none()
                && report
                    .get("evaluationMode")
                    .is_some_and(|v| v == "ValidationOnly") =>
        {
            Ok("ValidationOnly")
        }
        ("prokrust.training/v2", true)
            if report.get("test").is_none()
                && report
                    .get("evaluationMode")
                    .is_some_and(|v| v == "ValidationOnly") =>
        {
            Ok("ValidationOnly")
        }
        _ => Err(corrupt()),
    }
}

fn download_stream(
    bytes: Bytes,
    descriptor: ArtifactFile,
    digest: String,
    permit: OwnedSemaphorePermit,
) -> ServiceStream<DownloadArtifactFileResponse> {
    download_stream_with_lifetime(bytes, descriptor, digest, permit, STREAM_LIFETIME)
}

fn download_stream_with_lifetime(
    bytes: Bytes,
    descriptor: ArtifactFile,
    digest: String,
    permit: OwnedSemaphorePermit,
    lifetime: Duration,
) -> ServiceStream<DownloadArtifactFileResponse> {
    // Separate completion survives a full data channel; timeout must never look like EOF.
    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    let (completion, finished) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let _permit = permit;
        let send = async {
            for offset in (0..bytes.len().max(1)).step_by(64 * 1024) {
                let end = (offset + 64 * 1024).min(bytes.len());
                let response = DownloadArtifactFileResponse {
                    manifest_digest: digest.clone(),
                    file: descriptor.clone().into(),
                    offset: offset as u64,
                    data: bytes[offset..end].to_vec(),
                    ..Default::default()
                };
                if sender.send(response).await.is_err() {
                    break;
                }
            }
        };
        let timed_out = tokio::time::timeout(lifetime, send).await.is_err();
        drop(sender);
        let _ = completion.send(timed_out);
    });
    Box::pin(async_stream::try_stream! {
        while let Some(chunk) = receiver.recv().await { yield chunk; }
        if finished.await.unwrap_or(true) {
            Err(err(ErrorCode::DeadlineExceeded, "Artifact download timed out"))?;
        }
    })
}

// Prediction/v2 uses lists of scalar-field records. Struct values reuse PreviewValue.items
// in schema field order; field names are JSON-quoted in the column type.
fn preview_list_element(data_type: &DataType) -> bool {
    !data_type.is_nested()
        || matches!(data_type, DataType::Struct(fields) if fields.iter().all(|f| !f.data_type().is_nested()))
}

pub(crate) fn column_type(data_type: &DataType) -> Result<String, ConnectError> {
    Ok(match data_type {
        DataType::Boolean => "boolean".into(),
        DataType::Int32 => "int32".into(),
        DataType::Int64 => "int64".into(),
        DataType::UInt32 => "uint32".into(),
        DataType::UInt64 => "uint64".into(),
        DataType::Float32 => "float32".into(),
        DataType::Float64 => "float64".into(),
        DataType::Utf8 => "utf8".into(),
        DataType::Timestamp(TimeUnit::Nanosecond, Some(tz)) if tz.as_ref() == "UTC" => {
            "timestamp_ns_utc".into()
        }
        DataType::List(field) if preview_list_element(field.data_type()) => {
            format!("list<{}>", column_type(field.data_type())?)
        }
        DataType::FixedSizeList(field, size) if preview_list_element(field.data_type()) => {
            format!(
                "fixed_size_list<{},{}>",
                column_type(field.data_type())?,
                size
            )
        }
        DataType::Struct(fields) if fields.iter().all(|field| !field.data_type().is_nested()) => {
            let fields = fields
                .iter()
                .map(|field| {
                    Ok(format!(
                        "{}:{}",
                        serde_json::to_string(field.name()).map_err(|_| corrupt())?,
                        column_type(field.data_type())?
                    ))
                })
                .collect::<Result<Vec<_>, ConnectError>>()?;
            format!("struct<{}>", fields.join(","))
        }
        _ => {
            return Err(err(
                ErrorCode::Unimplemented,
                "Parquet type is unsupported by browser preview",
            ));
        }
    })
}

pub(crate) fn value(
    array: &dyn Array,
    index: usize,
    budget: &mut usize,
) -> Result<PreviewValue, ConnectError> {
    if *budget < 16 {
        return Err(oversized());
    }
    *budget -= 16;
    if array.is_null(index) {
        return Ok(PreviewValue {
            is_null: true,
            ..Default::default()
        });
    }
    macro_rules! scalar {
        ($ty:ty) => {
            array
                .as_any()
                .downcast_ref::<$ty>()
                .ok_or_else(corrupt)?
                .value(index)
                .to_string()
        };
    }
    macro_rules! float {
        ($ty:ty) => {{
            let number = array
                .as_any()
                .downcast_ref::<$ty>()
                .ok_or_else(corrupt)?
                .value(index);
            if !number.is_finite() {
                return Err(corrupt());
            }
            number.to_string()
        }};
    }
    let mut output = PreviewValue::default();
    output.text = match array.data_type() {
        DataType::Boolean => scalar!(BooleanArray),
        DataType::Int32 => scalar!(Int32Array),
        DataType::Int64 => scalar!(Int64Array),
        DataType::UInt32 => scalar!(UInt32Array),
        DataType::UInt64 => scalar!(UInt64Array),
        DataType::Float32 => float!(Float32Array),
        DataType::Float64 => float!(Float64Array),
        DataType::Timestamp(_, _) => scalar!(TimestampNanosecondArray),
        DataType::Utf8 => {
            let text = array
                .as_any()
                .downcast_ref::<StringArray>()
                .ok_or_else(corrupt)?
                .value(index);
            if text.len() > *budget {
                return Err(oversized());
            }
            text.to_owned()
        }
        DataType::Struct(fields) if fields.iter().all(|field| !field.data_type().is_nested()) => {
            let record = array
                .as_any()
                .downcast_ref::<StructArray>()
                .ok_or_else(corrupt)?;
            if record.num_columns() > *budget / 16 {
                return Err(oversized());
            }
            output.items = record
                .columns()
                .iter()
                .map(|column| value(column.as_ref(), index, budget))
                .collect::<Result<_, _>>()?;
            String::new()
        }
        DataType::List(_) | DataType::FixedSizeList(_, _) => {
            let items = if let Some(list) = array.as_any().downcast_ref::<ListArray>() {
                list.value(index)
            } else {
                array
                    .as_any()
                    .downcast_ref::<FixedSizeListArray>()
                    .ok_or_else(corrupt)?
                    .value(index)
            };
            if items.len() > *budget / 16 {
                return Err(oversized());
            }
            output.items = (0..items.len())
                .map(|i| value(items.as_ref(), i, budget))
                .collect::<Result<_, _>>()?;
            String::new()
        }
        _ => {
            return Err(err(
                ErrorCode::Unimplemented,
                "Parquet type is unsupported by browser preview",
            ));
        }
    };
    *budget = budget
        .checked_sub(output.text.len())
        .ok_or_else(oversized)?;
    Ok(output)
}

enum ExpectedSchema {
    Table(PhysicalSchema),
    Prediction(String),
}
impl ExpectedSchema {
    fn verify(&self, schema: &Schema) -> Result<(), ConnectError> {
        match self {
            Self::Table(expected) => {
                let fields = schema
                    .fields()
                    .iter()
                    .map(|field| {
                        let physical_type = match field.data_type() {
                            DataType::Boolean => PhysicalType::Boolean,
                            DataType::Int64 => PhysicalType::Int64,
                            DataType::Float64 => PhysicalType::Float64,
                            DataType::Utf8 => PhysicalType::Utf8,
                            DataType::List(element) if !element.is_nullable() => {
                                match element.data_type() {
                                    DataType::Boolean => PhysicalType::ListBoolean,
                                    DataType::Int64 => PhysicalType::ListInt64,
                                    DataType::Utf8 => PhysicalType::ListUtf8,
                                    _ => return Err(corrupt()),
                                }
                            }
                            DataType::Timestamp(TimeUnit::Nanosecond, Some(tz))
                                if tz.as_ref() == "UTC" =>
                            {
                                PhysicalType::TimestampNanosecondUtc
                            }
                            _ => return Err(corrupt()),
                        };
                        Ok(PhysicalField {
                            name: field.name().clone(),
                            physical_type,
                            nullable: field.is_nullable(),
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if fields != expected.fields {
                    return Err(corrupt());
                }
            }
            Self::Prediction(expected) if prediction_schema_digest(schema)? != *expected => {
                return Err(corrupt());
            }
            Self::Prediction(_) => {}
        }
        Ok(())
    }
}

fn prediction_schema_digest(schema: &Schema) -> Result<String, ConnectError> {
    // Same versioned projection as prediction_output::schema_digest; no row values enter JSON.
    let metadata = schema
        .metadata()
        .iter()
        .collect::<std::collections::BTreeMap<_, _>>();
    let value = serde_json::json!({"fields": schema.fields().iter().map(|field| serde_json::json!({"name":field.name(),"type":format!("{:?}",field.data_type()),"nullable":field.is_nullable()})).collect::<Vec<_>>(),"metadata":metadata});
    prokrust_contracts::canonical_sha256(&value).map_err(|_| corrupt())
}

fn preview(
    bytes: Bytes,
    descriptor: ArtifactFile,
    row_count: Option<u64>,
    req: &PreviewArtifactRequest,
    expected_schema: Option<&ExpectedSchema>,
) -> Result<PreviewArtifactResponse, ConnectError> {
    let builder = ParquetRecordBatchReaderBuilder::try_new(bytes).map_err(|_| corrupt())?;
    if let Some(expected) = expected_schema {
        expected.verify(builder.schema())?;
    }
    let metadata = builder.metadata();
    let total_rows = u64::try_from(metadata.file_metadata().num_rows()).map_err(|_| corrupt())?;
    if row_count.is_some_and(|count| count != total_rows) {
        return Err(corrupt());
    }
    if req.row_offset > total_rows {
        return Err(err(
            ErrorCode::OutOfRange,
            "Row offset is outside the selected file",
        ));
    }
    let decoded_bytes = metadata
        .row_groups()
        .iter()
        .flat_map(|g| g.columns())
        .try_fold(0usize, |sum, c| {
            sum.checked_add(usize::try_from(c.uncompressed_size()).map_err(|_| corrupt())?)
                .ok_or_else(oversized)
        })?;
    if decoded_bytes > DECODED_LIMIT || builder.schema().fields().len() > 1024 {
        return Err(oversized());
    }
    let columns = builder
        .schema()
        .fields()
        .iter()
        .map(|f| {
            Ok(PreviewColumn {
                name: f.name().clone(),
                data_type: column_type(f.data_type())?,
                nullable: f.is_nullable(),
                ..Default::default()
            })
        })
        .collect::<Result<_, ConnectError>>()?;
    let mut response = PreviewArtifactResponse {
        manifest_digest: req.manifest_digest.clone(),
        file: descriptor.into(),
        columns,
        total_rows,
        next_row_offset: req.row_offset,
        has_more: req.row_offset < total_rows,
        ..Default::default()
    };
    let limit = if req.row_limit == 0 {
        100
    } else {
        req.row_limit as usize
    };
    let max_bytes = if req.max_bytes == 0 {
        METADATA_LIMIT
    } else {
        req.max_bytes as usize
    };
    let fits = |response: &PreviewArtifactResponse| -> Result<bool, ConnectError> {
        Ok(response.encoded_len() as usize <= max_bytes
            && serde_json::to_vec(response).map_err(|_| corrupt())?.len() <= max_bytes)
    };
    if !fits(&response)? {
        return Err(oversized());
    }
    let reader = builder
        .with_batch_size(1)
        .with_offset(req.row_offset as usize)
        .with_limit(limit)
        .build()
        .map_err(|_| corrupt())?;
    for batch in reader {
        let batch = batch.map_err(|_| corrupt())?;
        if batch.get_array_memory_size() > DECODED_LIMIT {
            return Err(oversized());
        }
        for row in 0..batch.num_rows() {
            let mut budget = METADATA_LIMIT;
            let values = batch
                .columns()
                .iter()
                .map(|c| value(c.as_ref(), row, &mut budget))
                .collect::<Result<_, _>>()?;
            response.rows.push(PreviewRow {
                values,
                ..Default::default()
            });
            response.next_row_offset += 1;
            response.has_more = response.next_row_offset < total_rows;
            if !fits(&response)? {
                response.rows.pop();
                response.next_row_offset -= 1;
                response.has_more = true;
                if response.rows.is_empty() {
                    return Err(oversized());
                }
                return Ok(response);
            }
        }
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    #[test]
    fn gcs_scope_accepts_native_bucket_names_and_rejects_provider_aliases() {
        let bucket = format!("{}.{}", "a".repeat(63), "long_bucket");
        let root = StorageRoot::gcs(&bucket, "tenant/").unwrap();
        assert!(
            root.require_contains(
                &S3Uri::parse(&format!("gs://{bucket}/tenant/result.json")).unwrap()
            )
            .is_ok()
        );
        assert!(
            root.require_contains(&S3Uri::parse("gs://other_bucket/tenant/result.json").unwrap())
                .is_err()
        );
        let root = StorageRoot::gcs("artifacts", "tenant/").unwrap();
        assert!(
            root.require_contains(&S3Uri::parse("s3://artifacts/tenant/result.json").unwrap())
                .is_err()
        );
        assert!(
            root.require_contains(&S3Uri::parse("gs://artifacts/tenant2/result.json").unwrap())
                .is_err()
        );
    }

    use super::*;
    use arrow_array::RecordBatch;
    use arrow_schema::{Field, Schema};
    use axum::{
        Router,
        body::Body,
        extract::State,
        http::{HeaderMap, StatusCode, Uri},
        response::IntoResponse,
    };
    use parquet::{
        arrow::ArrowWriter,
        basic::{Compression, ZstdLevel},
        file::properties::WriterProperties,
    };
    use serde_json::json;
    use std::{collections::BTreeMap, sync::Mutex};

    fn parquet_file() -> Bytes {
        fixture_parquet(true)
    }
    fn table_parquet_file() -> Bytes {
        fixture_parquet(false)
    }
    fn fixture_parquet(with_probabilities: bool) -> Bytes {
        let list = FixedSizeListArray::from_iter_primitive::<arrow_array::types::Float32Type, _, _>(
            vec![Some(vec![Some(0.25), Some(0.75)]), None],
            2,
        );
        let mut fields = vec![
            Field::new("id", DataType::Int64, false),
            Field::new(
                "at",
                DataType::Timestamp(TimeUnit::Nanosecond, Some("UTC".into())),
                false,
            ),
            Field::new("label", DataType::Utf8, true),
        ];
        if with_probabilities {
            fields.push(Field::new("probabilities", list.data_type().clone(), true));
        }
        let schema = Arc::new(Schema::new(fields));
        let mut columns: Vec<Arc<dyn Array>> = vec![
            Arc::new(Int64Array::from(vec![i64::MAX, i64::MIN])),
            Arc::new(
                TimestampNanosecondArray::from(vec![1_700_000_000_000_000_001, -1])
                    .with_timezone("UTC"),
            ),
            Arc::new(StringArray::from(vec![Some("null"), None])),
        ];
        if with_probabilities {
            columns.push(Arc::new(list));
        }
        let batch = RecordBatch::try_new(schema.clone(), columns).unwrap();
        let mut bytes = Vec::new();
        let props = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::try_new(3).unwrap()))
            .set_dictionary_enabled(false)
            .build();
        let mut writer = ArrowWriter::try_new(&mut bytes, schema, Some(props)).unwrap();
        writer.write(&batch).unwrap();
        writer.close().unwrap();
        bytes.into()
    }

    fn digest() -> String {
        prokrust_contracts::canonical_sha256(&json!({})).unwrap()
    }
    fn table_data_fixture() -> Value {
        json!({"tableRef":{"name":"orders","uid":"table-1","generation":1,"semanticDigest":digest()},"expectedTableDigest":digest(),"source":{"mode":"ResolveCurrent"},"coverage":{"completeThrough":"2026-10-21T00:00:00.000000000Z"}})
    }
    fn pin(kind: &str, name: &str, uid: &str) -> Value {
        let semantic = if kind == "TableSnapshot" {
            let data: prokrust_api::TableSnapshotData =
                serde_json::from_value(table_data_fixture()).unwrap();
            prokrust_contracts::canonical_sha256(&serde_json::to_value(data).unwrap()).unwrap()
        } else {
            digest()
        };
        json!({"apiVersion":prokrust_api::resource_api_version(kind).unwrap(),"kind":kind,"namespace":"team-a","name":name,"uid":uid,"generation":1,"semanticDigest":semantic})
    }
    fn resource(kind: &str, name: &str, uid: &str, spec: Value) -> Value {
        json!({"apiVersion":prokrust_api::resource_api_version(kind).unwrap(),"kind":kind,"metadata":{"namespace":"team-a","name":name,"uid":uid,"generation":1,"resourceVersion":"1"},"spec":spec,"status":{"observedGeneration":1,"phase":"Ready","semanticDigest":digest(),"conditions":[{"type":"Ready","status":"True","observedGeneration":1}]}})
    }
    fn manifest(kind: &str, objects: Value, contract: Value, summary: Value) -> Value {
        json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":kind,"createdAt":"2026-10-02T00:00:00Z",
            "producer":{"component":"prokrust-test","imageDigest":digest(),"version":"1.0.0-rc.1","releaseLockDigest":digest(),"runtimeDependencies":{}},
            "artifactStore":{"store":pin("ArtifactStore","default","store-1"),"connection":pin("ArtifactStore","default","store-1"),"bucket":"artifacts","prefix":"team-a/","endpointPolicyId":null},
            "inputs":[],"objects":objects,"contract":contract,"summary":summary})
    }
    fn as_ref(path: &str, bytes: &[u8], media: &str) -> ArtifactReference {
        ArtifactReference {
            uri: format!("s3://artifacts/team-a/{path}"),
            digest: sha256(bytes),
            size_bytes: bytes.len() as u64,
            media_type: media.into(),
        }
    }
    fn manifest_object(path: &str, reference: &ArtifactReference, rows: Option<u64>) -> Value {
        json!({"relativePath":path,"uri":reference.uri,"sha256":reference.digest,"sizeBytes":reference.size_bytes,"mediaType":reference.media_type,"rowCount":rows,"schemaDigest":null})
    }
    fn with_schema(mut object: Value, digest: &str) -> Value {
        object["schemaDigest"] = json!(digest);
        object
    }
    fn canonical(value: &Value) -> Vec<u8> {
        prokrust_contracts::canonical_json(value).unwrap()
    }
    fn committed(mut resource: Value, result: &ArtifactReference) -> Value {
        resource["status"]["phase"] = json!("Succeeded");
        resource["status"]["executionDigest"] = json!(digest());
        resource["status"]["result"] = json!(result);
        resource["status"]["input"] = json!(as_ref("input.json", b"{}", "application/json"));
        resource["status"]["publication"] = json!({"phase":"Committed","committed":result});
        resource
    }

    #[derive(Default)]
    struct Mock {
        kube: Mutex<BTreeMap<String, Value>>,
        objects: Mutex<BTreeMap<String, Bytes>>,
        requests: Mutex<Vec<String>>,
        deny_secret: Mutex<bool>,
        deny_run: Mutex<bool>,
        deny_policy: Mutex<bool>,
        versioned: Mutex<bool>,
        change_marker_on_range: Mutex<bool>,
        marker_changed: Mutex<bool>,
        inspection_response: Mutex<Value>,
        inspection_inputs: Mutex<Vec<Value>>,
        inspection_jobs: Mutex<Vec<Value>>,
        invalid_inspection_receipt: Mutex<bool>,
    }
    impl Mock {
        fn set(&self, plural: &str, name: &str, mut value: Value) {
            // Test fixtures are authored as captured resources, then receive the
            // same independent publication envelope that the controller writes.
            if plural == "tablesnapshots" && value["status"]["publication"]["phase"] == "Committed"
            {
                if value["spec"].get("data").is_none() {
                    value["spec"] = json!({"data":value["spec"].clone()});
                }
                let mut result: ArtifactReference =
                    serde_json::from_value(value["status"]["result"].clone()).unwrap();
                let status_result = value["status"]["publication"]["committed"].clone();
                let changed_result = status_result != json!(result);
                if result.media_type == "application/vnd.prokrust.table-snapshot.v1+json" {
                    result=self.json("wrapped-result.json",&json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"TableSnapshotResult","tableSnapshot":pin("TableSnapshot",name,value["metadata"]["uid"].as_str().unwrap()),"executionDigest":digest(),"manifest":result}),"application/vnd.prokrust.table-snapshot-result.v1+json");
                }
                if value["spec"]["data"] == json!({}) {
                    value["spec"]["data"] = table_data_fixture();
                }
                // Publication uses the controller's typed projection even when
                // the API resource omits nullable coverage fields.
                let request_digest = crate::snapshot_build::data_request_digest(
                    &serde_json::from_value(value.clone()).unwrap(),
                )
                .unwrap();
                let snapshot = json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"TableSnapshot","namespace":"team-a","name":name,"uid":value["metadata"]["uid"],"generation":1});
                let build = json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"SnapshotBuild","namespace":"team-a","name":"build-fixture","uid":"build-fixture-uid","generation":1});
                let source = value["status"]
                    .get("sourceResolution")
                    .cloned()
                    .unwrap_or_else(|| {
                        json!(self.put(
                            "fixture-source.json",
                            b"{}",
                            "application/vnd.prokrust.source-resolution.v1+json"
                        ))
                    });
                let data_identity = source["digest"].clone();
                let target = json!({"snapshot":snapshot,"dataRequestDigest":request_digest,"dataIdentity":data_identity,"sourceResolution":source});
                value["status"]["sourceResolution"] = json!({"resolution":source});
                let policy = json!({"name":"default","uid":"policy-1","generation":1,"digest":digest(),"releaseLock":{"uri":format!("oci://registry.example.test/release@{}",digest()),"digest":digest()}});
                let workflow = json!({"name":"workflow-fixture","uid":"workflow-fixture-uid","recoveryOrdinal":0});
                let result_path = result.uri.strip_prefix("s3://").unwrap();
                let result_value: Value = serde_json::from_slice(
                    &self.objects.lock().unwrap()[&format!("/{result_path}")],
                )
                .unwrap();
                let snapshot_manifest = &result_value["manifest"];
                let candidate = json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"PublicationCandidate","owner":build,"snapshot":target,"executionDigest":digest(),"policy":policy,"workflow":workflow,"attempt":{"producerStep":"publish","retryOrdinal":0,"podUID":"pod-fixture"},"ballista":{"disposition":"Clean","clusterUID":"ballista-1","attemptRecords":[as_ref("ballista-attempt.json",b"{}",prokrust_contracts::BALLISTA_ATTEMPT_MEDIA_TYPE)]},"manifests":[{"role":"TableSnapshot","body":snapshot_manifest,"canonicalUri":snapshot_manifest["uri"]},{"role":"OwnerResult","body":result,"canonicalUri":result.uri}],"verifiedObjectsDigest":digest(),"candidateCreatedAt":"2026-10-02T00:00:00Z"});
                let provenance = self.json(
                    "publication-candidate.json",
                    &candidate,
                    "application/vnd.prokrust.publication-candidate.v1+json",
                );
                let root=self.json("snapshot-publication.json",&json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"SnapshotPublication","target":target,"build":build,"executionDigest":digest(),"policy":policy,"workflow":workflow,"result":result,"artifactDigest":result.digest,"provenance":provenance,"committedAt":"2026-10-02T00:00:00Z"}),prokrust_contracts::SNAPSHOT_PUBLICATION_MEDIA_TYPE);
                value["status"]["phase"] = json!("Ready");
                value["status"]["dataIdentity"] = data_identity.clone();
                value["status"]["publication"] = json!({"root":root,"result":if changed_result{status_result}else{json!(result)},"dataIdentity":data_identity,"artifactDigest":result.digest,"producerBuildUid":"build-fixture-uid","provenance":provenance,"committedAt":"2026-10-02T00:00:00Z"});
            }
            self.kube.lock().unwrap().insert(
                format!(
                    "/apis/{}/namespaces/team-a/{plural}/{name}",
                    value["apiVersion"].as_str().unwrap()
                ),
                value,
            );
        }
        fn put(&self, path: &str, bytes: &[u8], media: &str) -> ArtifactReference {
            let reference = as_ref(path, bytes, media);
            self.objects.lock().unwrap().insert(
                format!("/artifacts/team-a/{path}"),
                Bytes::copy_from_slice(bytes),
            );
            reference
        }
        fn json(&self, path: &str, value: &Value, media: &str) -> ArtifactReference {
            self.put(path, &canonical(value), media)
        }
        fn physical_schema(&self) -> ArtifactReference {
            self.json("physical-schema.json", &json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"PhysicalSchema","formatVersion":"prokrust.physical-schema/v1","fields":[{"name":"id","physicalType":"Int64","nullable":false},{"name":"at","physicalType":"TimestampNanosecondUtc","nullable":false},{"name":"label","physicalType":"Utf8","nullable":true}]}), "application/vnd.prokrust.physical-schema.v1+json")
        }
        fn table(&self) -> ArtifactReference {
            let schema = self.physical_schema();
            let part = self.put("part.parquet", &table_parquet_file(), PARQUET_MEDIA);
            let m = self.json("table-manifest.json", &manifest("TableSnapshot", json!([with_schema(manifest_object("part.parquet", &part, Some(2)), &schema.digest)]), json!({"formatVersion":"prokrust.table/v1","tableSnapshot":pin("TableSnapshot","snapshot","owner-1"),"physicalSchema":schema}), json!({})), "application/vnd.prokrust.table-snapshot.v1+json");
            let r = self.json("table-result.json", &json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"TableSnapshotResult","tableSnapshot":pin("TableSnapshot","snapshot","owner-1"),"executionDigest":digest(),"manifest":m,"createdAt":"2026-10-02T00:00:00Z"}), "application/vnd.prokrust.table-snapshot-result.v1+json");
            self.set(
                "tablesnapshots",
                "snapshot",
                committed(
                    resource("TableSnapshot", "snapshot", "owner-1", json!({})),
                    &r,
                ),
            );
            m
        }
        fn table_v2(&self) -> (ArtifactReference, Bytes) {
            let mut labels =
                arrow_array::builder::ListBuilder::new(arrow_array::builder::StringBuilder::new())
                    .with_field(Arc::new(Field::new("item", DataType::Utf8, false)));
            labels.values().append_value("alpha");
            labels.values().append_value("null");
            labels.append(true);
            labels.append(true);
            labels.append(false);
            let labels = labels.finish();
            let schema = Arc::new(Schema::new(vec![
                Field::new("id", DataType::Int64, false),
                Field::new("labels", labels.data_type().clone(), true),
            ]));
            let batch = RecordBatch::try_new(
                schema.clone(),
                vec![
                    Arc::new(Int64Array::from(vec![i64::MAX, i64::MIN, 0])),
                    Arc::new(labels),
                ],
            )
            .unwrap();
            let mut bytes = Vec::new();
            let mut writer = ArrowWriter::try_new(&mut bytes, schema, None).unwrap();
            writer.write(&batch).unwrap();
            writer.close().unwrap();
            let physical = self.json("physical-schema.json", &json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"PhysicalSchema","formatVersion":"prokrust.physical-schema/v2","fields":[{"name":"id","physicalType":"Int64","nullable":false},{"name":"labels","physicalType":"ListUtf8","nullable":true}]}), "application/vnd.prokrust.physical-schema.v2+json");
            let source = self.put(
                "fixture-source.json",
                b"{}",
                "application/vnd.prokrust.source-resolution.v1+json",
            );
            let contract = json!({
                "formatVersion":"prokrust.table/v2", "table":pin("Table","orders","table-1"),
                "tableSnapshot":pin("TableSnapshot","snapshot","owner-1"),
                "sourceResolution":source,"physicalSchema":physical,
                "columns":[
                    {"name":"id","semanticType":"Id","physicalType":"Int64","feature":false,"nullable":false},
                    {"name":"labels","semanticType":"Multicategorical","physicalType":"ListUtf8","feature":false,"nullable":true}
                ],
                "primaryKey":"id","eventTime":null,"candidateEndTime":null,"featureTimePolicy":"Static",
                "coverage":{"completeFrom":null,"completeThrough":"2026-10-21T00:00:00.000000000Z"},
                "normalization":{"timestampZone":"UTC","timestampUnit":"Nanosecond","dictionaryEncoding":"DisabledForCanonicalColumns"}
            });
            serde_json::from_value::<prokrust_contracts::TableContractV2>(contract.clone())
                .unwrap()
                .validate()
                .unwrap();
            let part = self.put("part.parquet", &bytes, PARQUET_MEDIA);
            let m = self.json(
                "table-manifest.json",
                &manifest(
                    "TableSnapshot",
                    json!([with_schema(
                        manifest_object("part.parquet", &part, Some(3)),
                        &physical.digest
                    )]),
                    contract,
                    json!({}),
                ),
                "application/vnd.prokrust.table-snapshot.v2+json",
            );
            let result = self.json("table-result.json", &json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"TableSnapshotResult","tableSnapshot":pin("TableSnapshot","snapshot","owner-1"),"executionDigest":digest(),"manifest":m,"createdAt":"2026-10-02T00:00:00Z"}), "application/vnd.prokrust.table-snapshot-result.v2+json");
            self.set(
                "tablesnapshots",
                "snapshot",
                committed(
                    resource("TableSnapshot", "snapshot", "owner-1", json!({})),
                    &result,
                ),
            );
            (m, bytes.into())
        }
        fn source_bound_table(&self) -> ArtifactReference {
            self.source_bound_table_with(|_| {})
        }
        fn source_bound_table_with(&self, modify: impl FnOnce(&mut Value)) -> ArtifactReference {
            let coverage =
                json!({"completeFrom":null,"completeThrough":"2026-10-21T00:00:00.000000000Z"});
            let spec = json!({"tableRef":{"name":"orders","uid":"table-1","generation":1,"semanticDigest":digest()},"expectedTableDigest":digest(),"source":{"mode":"ResolveCurrent"},"coverage":coverage});
            let request_digest = prokrust_contracts::canonical_sha256(&spec).unwrap();
            let mut snapshot_pin = pin("TableSnapshot", "snapshot", "owner-1");
            snapshot_pin["semanticDigest"] = json!(request_digest);
            let mut receipt_value = json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"SourceResolution","tableSnapshot":snapshot_pin,"requestDigest":request_digest,"table":pin("Table","orders","table-1"),"connection":{"apiVersion":"aws.sources.prokrust.ai/v1beta1","kind":"S3Connection","namespace":"team-a","name":"artifacts","uid":"connection-1","generation":1,"semanticDigest":digest()},"connector":{"uri":"s3://artifacts/team-a/source/checkpoint.json","digest":digest(),"sizeBytes":1,"mediaType":"application/vnd.prokrust.connector-checkpoint.v1+json"},"sourceSelectorDigest":digest(),"coverage":coverage,"objects":[{"key":"source/file.parquet","etag":"pinned-etag","versionId":null,"sizeBytes":1,"lastModified":"2026-10-20T00:00:00Z","checksums":{}}]});
            modify(&mut receipt_value);
            let receipt = self.json(
                "source-resolution.json",
                &receipt_value,
                "application/vnd.prokrust.source-resolution.v1+json",
            );
            let schema = self.physical_schema();
            let part = self.put("part.parquet", &table_parquet_file(), PARQUET_MEDIA);
            let mut value = manifest(
                "TableSnapshot",
                json!([with_schema(
                    manifest_object("part.parquet", &part, Some(2)),
                    &schema.digest
                )]),
                json!({"formatVersion":"prokrust.table/v1","table":receipt_value["table"],"tableSnapshot":snapshot_pin,"sourceResolution":receipt,"coverage":receipt_value["coverage"],"physicalSchema":schema}),
                json!({}),
            );
            value["inputs"] = json!([receipt]);
            let manifest = self.json(
                "table-manifest.json",
                &value,
                "application/vnd.prokrust.table-snapshot.v1+json",
            );
            let result=self.json("table-result.json",&json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"TableSnapshotResult","tableSnapshot":snapshot_pin,"executionDigest":digest(),"manifest":manifest,"createdAt":"2026-10-02T00:00:00Z"}),"application/vnd.prokrust.table-snapshot-result.v1+json");
            let mut snapshot = committed(
                resource("TableSnapshot", "snapshot", "owner-1", spec),
                &result,
            );
            snapshot["status"]["sourceResolution"] = json!(receipt);
            self.set("tablesnapshots", "snapshot", snapshot);
            receipt
        }
        fn training(&self, validation_only: bool) -> ArtifactReference {
            let input = as_ref("input.json", b"{}", "application/json");
            let mut report = json!({"kind":"TrainingResult","contractVersion":"prokrust.training/v1","trainingRunUID":"run-1","trainingInputDigest":input.digest,"selectedEpoch":3,"train":{"meanLoss":0.8,"secondary":0.7,"count":12},"validation":{"meanLoss":0.9,"secondary":0.6,"count":8},"test":{"meanLoss":1.0,"secondary":0.5,"count":8}});
            let mut summary = json!({"selectedEpoch":3,"metrics":{"testLoss":1.0}});
            if validation_only {
                report["contractVersion"] = json!("prokrust.training/v2");
                report["evaluationMode"] = json!("ValidationOnly");
                report.as_object_mut().unwrap().remove("test");
                summary["metrics"]
                    .as_object_mut()
                    .unwrap()
                    .remove("testLoss");
            }
            let report = self.json(
                "training-result.json",
                &report,
                "application/vnd.prokrust.training-result.v1+json",
            );
            let m = self.json("model-manifest.json", &manifest("Model", json!([manifest_object("training-result.json", &report, None)]), json!({"formatVersion":"prokrust.model/v1","trainingVersion":if validation_only {"prokrust.training/v2"} else {"prokrust.training/v1"},"trainingInputDigest":input.digest,"trainingResultDigest":report.digest,"trainingResult":report,"selectedEpoch":3,"queryDigest":digest(),"graphSnapshotDigest":digest()}), summary), "application/vnd.prokrust.model.v1+json");
            let r = self.json("run-result.json", &json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"TrainingRunResult","trainingRun":pin("TrainingRun","run","run-1"),"executionDigest":digest(),"trainingInputDigest":input.digest,"trainingResultDigest":report.digest,"modelArtifact":m,"createdAt":"2026-10-02T00:00:00Z"}), "application/vnd.prokrust.training-run-result.v1+json");
            self.set("trainingruns", "run", committed(resource("TrainingRun","run","run-1",json!({"evaluationMode":if validation_only {"ValidationOnly"} else {"Full"}})), &r));
            self.set("models", "model", resource("Model","model","model-1",json!({"trainingRunRef":{"name":"run","uid":"run-1"},"artifact":m,"trainingInputDigest":input.digest,"trainingResultDigest":report.digest,"queryDigest":digest(),"graphSnapshotDigest":digest()})));
            m
        }
    }

    async fn serve(
        State(mock): State<Arc<Mock>>,
        uri: Uri,
        headers: HeaderMap,
        method: axum::http::Method,
        body: Bytes,
    ) -> axum::response::Response {
        let path = uri.path();
        mock.requests.lock().unwrap().push(path.into());
        if path == "/artifacts" || path.starts_with("/artifacts/") {
            if !headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.contains("Credential=fixture-access/"))
            {
                return StatusCode::FORBIDDEN.into_response();
            }
            let objects = mock.objects.lock().unwrap();
            if path == "/artifacts" {
                let mut entries = objects
                    .iter()
                    .filter(|(p, _)| p.starts_with("/artifacts/team-a/rows/"))
                    .collect::<Vec<_>>();
                entries.sort_by_key(|(p, _)| *p);
                let entries = entries.iter().map(|(path,bytes)| format!("<Contents><Key>{}</Key><LastModified>2026-10-02T00:00:00Z</LastModified><ETag>\"fixture\"</ETag><Size>{}</Size></Contents>", path.trim_start_matches("/artifacts/"), bytes.len())).collect::<String>();
                return axum::http::Response::builder().header("content-type","application/xml").body(Body::from(format!("<ListBucketResult><Name>artifacts</Name><IsTruncated>false</IsTruncated>{entries}</ListBucketResult>"))).unwrap();
            }
            return match objects.get(path) {
                Some(bytes) => {
                    if headers.get("if-match").is_some_and(|h| h != "\"fixture\"") {
                        return StatusCode::PRECONDITION_FAILED.into_response();
                    }
                    let selected = headers
                        .get("range")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.strip_prefix("bytes="))
                        .and_then(|s| s.split_once('-'))
                        .map(|(a, b)| {
                            (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap() + 1)
                        });
                    let mut builder = axum::http::Response::builder()
                        .header("last-modified", "Fri, 02 Oct 2026 00:00:00 GMT")
                        .header(
                            "etag",
                            if path.ends_with("/_READY") && *mock.marker_changed.lock().unwrap() {
                                "\"changed\""
                            } else {
                                "\"fixture\""
                            },
                        );
                    if *mock.versioned.lock().unwrap() {
                        builder = builder.header("x-amz-version-id", "pinned-v1");
                        if selected.is_some()
                            && !uri
                                .query()
                                .unwrap_or_default()
                                .contains("versionId=pinned-v1")
                        {
                            return StatusCode::PRECONDITION_FAILED.into_response();
                        }
                    }
                    if let Some((a, b)) = selected {
                        if *mock.change_marker_on_range.lock().unwrap() {
                            *mock.marker_changed.lock().unwrap() = true;
                        }
                        builder = builder
                            .status(206)
                            .header(
                                "content-range",
                                format!("bytes {a}-{}/{}", b - 1, bytes.len()),
                            )
                            .header("content-length", b - a);
                        builder.body(Body::from(bytes.slice(a..b))).unwrap()
                    } else {
                        builder
                            .status(200)
                            .header("content-length", bytes.len())
                            .body(Body::from(bytes.clone()))
                            .unwrap()
                    }
                }
                None => StatusCode::NOT_FOUND.into_response(),
            };
        }

        let token = if matches!(
            path,
            "/api/v1/namespaces/system"
                | "/api/v1/namespaces/team-a"
                | "/api/v1/namespaces/team-b"
                | "/api/v1/namespaces/system/serviceaccounts/prokrust-web-api"
        ) {
            "Bearer broker"
        } else {
            "Bearer caller"
        };
        let denied = headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(token)
            || (path.contains("/prokrustpolicies/") && *mock.deny_policy.lock().unwrap())
            || (path.contains("/secrets/") && *mock.deny_secret.lock().unwrap())
            || (path.contains("/trainingruns/") && *mock.deny_run.lock().unwrap());
        if denied {
            return (StatusCode::FORBIDDEN, axum::Json(json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","message":"forbidden","code":403}))).into_response();
        }
        // Explicit simulated worker transport. This unit fixture does not run
        // ingestion; normalization itself is covered by the data-job tests.
        if method == axum::http::Method::POST && path.ends_with("/configmaps") {
            let mut config: Value = serde_json::from_slice(&body).unwrap();
            config["metadata"]["name"] = json!("source-inspection-fixture");
            config["metadata"]["uid"] = json!("inspection-config-1");
            config["metadata"]["resourceVersion"] = json!("1");
            mock.inspection_inputs.lock().unwrap().push(
                serde_json::from_str(config["data"]["request.json"].as_str().unwrap()).unwrap(),
            );
            mock.kube
                .lock()
                .unwrap()
                .insert(format!("{path}/source-inspection-fixture"), config.clone());
            return axum::Json(config).into_response();
        }
        if method == axum::http::Method::POST && path.ends_with("/jobs") {
            let mut job: Value = serde_json::from_slice(&body).unwrap();
            mock.inspection_jobs.lock().unwrap().push(job.clone());
            job["metadata"]["uid"] = json!("inspection-job-1");
            job["status"] = json!({"succeeded":1});
            mock.kube
                .lock()
                .unwrap()
                .insert(format!("{path}/source-inspection-fixture"), job.clone());
            return axum::Json(job).into_response();
        }
        if method == axum::http::Method::PATCH && path.contains("/configmaps/") {
            return axum::Json(mock.kube.lock().unwrap().get(path).unwrap().clone())
                .into_response();
        }
        if method == axum::http::Method::DELETE
            && (path.contains("/jobs/") || path.contains("/configmaps/"))
        {
            mock.kube.lock().unwrap().remove(path);
            return axum::Json(json!({"apiVersion":"v1","kind":"Status","status":"Success"}))
                .into_response();
        }
        if path == "/api/v1/namespaces/team-a/pods" {
            return axum::Json(json!({"apiVersion":"v1","kind":"PodList","metadata":{},"items":[{
                "apiVersion":"v1","kind":"Pod","metadata":{"name":"inspection-pod","ownerReferences":[{"apiVersion":"batch/v1","kind":"Job","name":"source-inspection-fixture","uid":"inspection-job-1","controller":true}]},
                "spec":{"containers":[{"name":"inspect"}],"serviceAccountName":"source-reader"},
                "status":{"containerStatuses":[{"name":"inspect","image":"fixture","imageID":"fixture","ready":false,"restartCount":0,"state":{"terminated":{"exitCode":0}}}]}
            }]})).into_response();
        }
        if path == "/api/v1/namespaces/team-a/pods/inspection-pod/log" {
            let config = mock
                .kube
                .lock()
                .unwrap()
                .get("/api/v1/namespaces/team-a/configmaps/source-inspection-fixture")
                .unwrap()
                .clone();
            let bytes = config["data"]["request.json"].as_str().unwrap().as_bytes();
            let digest = if *mock.invalid_inspection_receipt.lock().unwrap() {
                "sha256:wrong".into()
            } else {
                prokrust_s3::sha256(bytes)
            };
            return serde_json::to_string(&json!({"requestDigest":digest,"response":mock.inspection_response.lock().unwrap().clone()})).unwrap().into_response();
        }
        match mock.kube.lock().unwrap().get(path) {
            Some(value) => axum::Json(value.clone()).into_response(),
            None => (StatusCode::NOT_FOUND, axum::Json(json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","message":"missing","code":404}))).into_response(),
        }
    }

    struct Harness {
        mock: Arc<Mock>,
        state: Kubernetes,
        client: Client,
        server: tokio::task::JoinHandle<()>,
        config: kube::Config,
    }
    impl Drop for Harness {
        fn drop(&mut self) {
            self.server.abort();
        }
    }
    async fn harness() -> Harness {
        let mock = Arc::new(Mock::default());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        mock.set(
            "artifactstores",
            "default",
            resource(
                "ArtifactStore",
                "default",
                "store-1",
                json!({
                    "storage": {"backend":"S3", "s3":{"bucket":"artifacts","prefix":"team-a/","region":"test","endpoint":endpoint,"forcePathStyle":true,"tls":{"verify":true},"auth":{"type":"Secret","secretRef":{"name":"artifact-secret","accessKeyIdKey":"AWS_ACCESS_KEY_ID","secretAccessKeyKey":"AWS_SECRET_ACCESS_KEY"}}}},
                    "publication":"ManifestLast", "retentionPolicy":"Retain"
                }),
            ),
        );
        let secret = Secret {
            metadata: kube::api::ObjectMeta {
                namespace: Some("team-a".into()),
                name: Some("artifact-secret".into()),
                ..Default::default()
            },
            data: Some(BTreeMap::from([
                (
                    "AWS_ACCESS_KEY_ID".into(),
                    k8s_openapi::ByteString(b"fixture-access".to_vec()),
                ),
                (
                    "AWS_SECRET_ACCESS_KEY".into(),
                    k8s_openapi::ByteString(b"fixture-secret".to_vec()),
                ),
            ])),
            ..Default::default()
        };
        mock.kube.lock().unwrap().insert(
            "/api/v1/namespaces/team-a/secrets/artifact-secret".into(),
            serde_json::to_value(secret).unwrap(),
        );
        let secret_ref = json!({"name":"artifact-secret","accessKeyIdKey":"AWS_ACCESS_KEY_ID","secretAccessKeyKey":"AWS_SECRET_ACCESS_KEY"});
        let mut policy = resource(
            "ProkrustPolicy",
            "default",
            "policy-1",
            json!({
                "execution":{"identities":{"connectionProbe":"source-reader"},
                "images":{"dataJob":format!("fixture/data-job@sha256:{}", "a".repeat(64))}},
                "authorization":{"connections":{"rules":[{"connectionName":"artifacts","purpose":"Source","bucket":"artifacts","allowedPrefixes":["team-a/"],"endpoint":{"origin":endpoint},"forcePathStyle":true,"auth":{"secretRefs":[secret_ref],"serviceAccounts":["source-reader"]}}]}}
            }),
        );
        policy["status"]["resolved"] = json!({"serviceAccountUids":{"source-reader":"reader-1"}});
        mock.set("prokrustpolicies", "default", policy);
        mock.kube.lock().unwrap().insert("/api/v1/namespaces/team-a/serviceaccounts/source-reader".into(),json!({"apiVersion":"v1","kind":"ServiceAccount","metadata":{"name":"source-reader","uid":"reader-1"}}));
        let app = Router::new().fallback(serve).with_state(mock.clone());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut config = kube::Config::new(endpoint.parse().unwrap());
        config.headers.push((
            axum::http::header::AUTHORIZATION,
            "Bearer caller".parse().unwrap(),
        ));
        let client = crate::kubernetes::client_from_config(config.clone()).unwrap();
        let state = Kubernetes::new(config.clone());
        Harness {
            mock,
            state,
            client,
            server,
            config,
        }
    }

    async fn irsa_harness() -> Harness {
        let mut h = harness().await;
        h.state.broker_config.default_namespace = "system".into();
        h.state.broker_config.headers[0].1 = "Bearer broker".parse().unwrap();
        let mut kube = h.mock.kube.lock().unwrap();
        kube.insert(
            "/api/v1/namespaces/system".into(),
            json!({
                "apiVersion":"v1","kind":"Namespace","metadata":{"name":"system","uid":"system-uid"}
            }),
        );
        kube.insert(
            "/api/v1/namespaces/system/serviceaccounts/prokrust-web-api".into(),
            json!({
                "apiVersion":"v1","kind":"ServiceAccount",
                "metadata":{"namespace":"system","name":"prokrust-web-api","uid":"api-uid"}
            }),
        );
        // Fixed vectors exercise the exact Helm label wire format independently.
        for (name, label) in [
            (
                "team-a",
                "0d2e702343b1d9e8ad8f4f22675b1261bbda13b75a3fbff20518",
            ),
            (
                "team-b",
                "1549976151f61275532fb719c226fb542faac5c33bdd461d2e37",
            ),
        ] {
            let uid = format!("{name}-uid");
            kube.insert(format!("/api/v1/namespaces/{name}"), json!({
                "apiVersion":"v1","kind":"Namespace","metadata":{"name":name,"uid":uid,
                    "labels":{"prokrust.ai/installation":"system","prokrust.ai/artifact-irsa":label},
                    "annotations":{"prokrust.ai/enrollment-phase":"Ready","prokrust.ai/enrollment-uid":uid,
                        "prokrust.ai/enrollment-installation":"system"}}
            }));
            let role = format!("arn:aws:iam::123456789012:role/{name}");
            let bucket = format!("{name}-artifacts");
            let prefix = format!("{name}/");
            let mut store = resource(
                "ArtifactStore",
                "default",
                &format!("store-{name}"),
                json!({
                    "publication":"ManifestLast","retentionPolicy":"Retain",
                    "storage":{"backend":"S3","s3":{
                        "bucket":bucket,"prefix":prefix,"region":"us-east-1","forcePathStyle":false,
                        "tls":{"verify":true},"serviceAccountName":"probe",
                        "auth":{"type":"WorkloadIdentity","workloadIdentity":{"provider":"IRSA","roleArn":role}}
                    }}
                }),
            );
            let mut policy = resource(
                "ProkrustPolicy",
                "default",
                &format!("policy-{name}"),
                json!({
                    "authorization":{"connections":{"rules":[{
                        "purpose":"Artifact","connectionName":"default","bucket":bucket,
                        "allowedPrefixes":[prefix],"forcePathStyle":false,
                        "endpoint":{"origin":"https://s3.dualstack.us-east-1.amazonaws.com"},
                        "auth":{"workloadIdentityBindings":[{"provider":"IRSA","roleArn":role,
                            "namespace":"system","serviceAccount":"prokrust-web-api"}]}
                    }]}}
                }),
            );
            for (plural, value) in [
                ("artifactstores", &mut store),
                ("prokrustpolicies", &mut policy),
            ] {
                value["metadata"]["namespace"] = json!(name);
                kube.insert(
                    format!(
                        "/apis/platform.prokrust.ai/v1beta1/namespaces/{name}/{plural}/default"
                    ),
                    value.clone(),
                );
            }
        }
        drop(kube);
        h
    }

    async fn irsa_target(
        h: &Harness,
        namespace: &str,
        retained: Option<&Workspace>,
    ) -> Result<String, ConnectError> {
        let store = api(h.client.clone(), namespace, Kind::ArtifactStore)
            .get("default")
            .await
            .map_err(kube_error)?;
        ready(&store)?;
        let host = ArtifactHostIdentity::configured(&store.data["spec"]["storage"]["s3"], |key| {
            Some(
                match key {
                    "RP_ARTIFACT_AUTH_MODE" => "workspace-irsa",
                    "PROKRUST_WEB_API_SERVICE_ACCOUNT_NAMESPACE" => "system",
                    "PROKRUST_WEB_API_SERVICE_ACCOUNT_NAME" => "prokrust-web-api",
                    _ => return None,
                }
                .to_owned(),
            )
        })?;
        host.authorize(&h.state, retained, h.client.clone(), namespace, &store)
            .await?;
        Ok(host.role)
    }

    #[tokio::test]
    async fn workspace_irsa_binds_each_role_and_rejects_copied_store_and_policy() {
        let h = irsa_harness().await;
        let (a, b) = tokio::join!(
            irsa_target(&h, "team-a", None),
            irsa_target(&h, "team-b", None)
        );
        assert_eq!(a.unwrap(), "arn:aws:iam::123456789012:role/team-a");
        assert_eq!(b.unwrap(), "arn:aws:iam::123456789012:role/team-b");
        {
            let mut kube = h.mock.kube.lock().unwrap();
            for plural in ["artifactstores", "prokrustpolicies"] {
                let path = format!(
                    "/apis/platform.prokrust.ai/v1beta1/namespaces/team-b/{plural}/default"
                );
                let spec = kube[&path]["spec"].clone();
                kube.get_mut(&path.replace("team-b", "team-a")).unwrap()["spec"] = spec;
            }
        }
        assert_eq!(
            irsa_target(&h, "team-a", None).await.unwrap_err().code,
            ErrorCode::PermissionDenied
        );
        irsa_target(&h, "team-b", None).await.unwrap();
        assert!(
            !h.mock
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|p| p.contains("/secrets/"))
        );
    }

    #[tokio::test]
    async fn workspace_irsa_rechecks_enrollment_and_retained_profile_uids() {
        let h = irsa_harness().await;
        let before = Workspace::get(&h.state, "team-a", true).await.unwrap();
        let path = "/api/v1/namespaces/team-a";
        let update = |key: &str, value: &str| {
            *h.mock
                .kube
                .lock()
                .unwrap()
                .get_mut(path)
                .unwrap()
                .pointer_mut(key)
                .unwrap() = json!(value);
        };
        let phase = "/metadata/annotations/prokrust.ai~1enrollment-phase";
        update(phase, "Draining");
        assert!(irsa_target(&h, "team-a", None).await.is_err());
        irsa_target(&h, "team-a", Some(&before)).await.unwrap();
        update(phase, "Released");
        assert!(irsa_target(&h, "team-a", Some(&before)).await.is_err());
        update(phase, "Ready");
        update("/metadata/uid", "new-uid");
        assert!(irsa_target(&h, "team-a", None).await.is_err());
        update(
            "/metadata/annotations/prokrust.ai~1enrollment-uid",
            "new-uid",
        );
        assert!(irsa_target(&h, "team-a", Some(&before)).await.is_err());
        update("/metadata/labels/prokrust.ai~1installation", "finance");
        update(
            "/metadata/annotations/prokrust.ai~1enrollment-installation",
            "finance",
        );
        assert!(irsa_target(&h, "team-a", None).await.is_err());
        irsa_target(&h, "team-b", None).await.unwrap();
    }

    #[tokio::test]
    async fn workspace_irsa_never_elevates_caller_permissions_or_accepts_static_host_roles() {
        let h = irsa_harness().await;
        *h.mock.deny_run.lock().unwrap() = true;
        let request = GetArtifactRequest {
            namespace: "team-a".into(),
            name: "run".into(),
            uid: "run-uid".into(),
            ..Default::default()
        };
        assert_eq!(
            h.state
                .training_report(h.client.clone(), Kind::TrainingRun, request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        assert_eq!(h.mock.requests.lock().unwrap().len(), 1);
        *h.mock.deny_policy.lock().unwrap() = true;
        assert_eq!(
            irsa_target(&h, "team-a", None).await.unwrap_err().code,
            ErrorCode::PermissionDenied
        );
        assert_eq!(h.mock.requests.lock().unwrap().len(), 3);
        *h.mock.deny_policy.lock().unwrap() = false;
        let path = "/api/v1/namespaces/system/serviceaccounts/prokrust-web-api";
        h.mock.kube.lock().unwrap().get_mut(path).unwrap()["metadata"]["annotations"] =
            json!({"eks.amazonaws.com/role-arn":"arn:aws:iam::123456789012:role/team-a"});
        assert_eq!(
            irsa_target(&h, "team-a", None).await.unwrap_err().code,
            ErrorCode::FailedPrecondition
        );
    }

    #[tokio::test]
    async fn committed_source_receipt_is_verified_through_caller_authorized_storage() {
        let h = harness().await;
        h.mock.source_bound_table();
        let receipt =
            snapshot_source_receipt(&h.state, h.client.clone(), "team-a", "snapshot", "owner-1")
                .await
                .unwrap();
        assert_eq!(receipt.table.uid, "table-1");
        assert_eq!(receipt.connection.uid, "connection-1");
        *h.mock.deny_secret.lock().unwrap() = true;
        assert_eq!(
            snapshot_source_receipt(&h.state, h.client.clone(), "team-a", "snapshot", "owner-1")
                .await
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
    }
    #[tokio::test]
    async fn source_receipt_corruption_or_replacement_does_not_qualify_reuse() {
        let h = harness().await;
        let source = h.mock.source_bound_table();
        h.mock.objects.lock().unwrap().insert(
            "/artifacts/team-a/source-resolution.json".into(),
            Bytes::from_static(b"{}"),
        );
        assert_eq!(
            snapshot_source_receipt(&h.state, h.client.clone(), "team-a", "snapshot", "owner-1")
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
        h.mock.source_bound_table();
        let path = "/apis/data.prokrust.ai/v1beta1/namespaces/team-a/tablesnapshots/snapshot";
        h.mock.kube.lock().unwrap().get_mut(path).unwrap()["metadata"]["uid"] =
            json!("replacement");
        assert_eq!(
            snapshot_source_receipt(&h.state, h.client.clone(), "team-a", "snapshot", "owner-1")
                .await
                .unwrap_err()
                .code,
            ErrorCode::FailedPrecondition
        );
        assert!(!source.digest.is_empty());
    }
    #[test]
    fn large_report_display_preserves_counts_and_original_digest() {
        let original = json!({"rowCount":9007199254740991u64,"diagnostics":[{"logicalRecord":9007199254740991u64}],
            "unitReports": vec!["r".repeat(1024); 4096], "unitReceipts": vec!["c".repeat(1024); 4096]});
        let reference = as_ref(
            "large-report.json",
            &canonical(&original),
            "application/vnd.prokrust.conversion-report.v1+json",
        );
        let response = report_response(original, &reference, digest(), 4097).unwrap();
        let displayed: Value = serde_json::from_str(&response.report_json).unwrap();
        assert!(response.truncated);
        assert_eq!(response.report_digest, reference.digest);
        assert!(displayed["unitReceipts"].as_array().unwrap().len() < 4096);
        assert_eq!(displayed["rowCount"].as_u64(), Some(9007199254740991));
        assert_eq!(
            displayed["diagnostics"][0]["logicalRecord"].as_u64(),
            Some(9007199254740991)
        );
        assert!(serde_json::to_vec(&response).unwrap().len() <= METADATA_LIMIT);
    }

    #[tokio::test]
    async fn conversion_report_requires_committed_manifest_and_verified_execution() {
        use prokrust_contracts::{
            CONVERSION_PLAN_MEDIA_TYPE, CONVERSION_REPORT_MEDIA_TYPE, CONVERSION_WORK_MEDIA_TYPE,
        };
        let h = harness().await;
        h.mock.table();
        let work = as_ref("unit.json", b"{}", CONVERSION_WORK_MEDIA_TYPE);
        let plan = h.mock.json("plan.json", &json!({"contractVersion":"prokrust.conversion-plan/v1","executionDigest":digest(),
            "recipeDigest":digest(),"normalizerVersion":"v1","timezoneDatabaseVersion":"2026a","units":[work]}), CONVERSION_PLAN_MEDIA_TYPE);
        let unit_report = as_ref("unit-report.json", b"{}", CONVERSION_REPORT_MEDIA_TYPE);
        let report = h.mock.json("normalization.json", &json!({"contractVersion":"prokrust.normalization-report/v1","executionDigest":digest(),
            "normalizerVersion":"v1","timezoneDatabaseVersion":"2026a","plan":plan,"rowCount":2,"workUnits":1,"completedWorkUnits":1,
            "nullCounts":{"label":1},"approximatedValues":0,"maxRowBytes":32,"omittedColumnCount":0,"omittedColumns":[],
            "omittedColumnsTruncated":false,"unitReports":[unit_report]}), CONVERSION_REPORT_MEDIA_TYPE);
        let raw = h.mock.objects.lock().unwrap()["/artifacts/team-a/table-manifest.json"].clone();
        let mut manifest: Value = serde_json::from_slice(&raw).unwrap();
        manifest["inputs"] = json!([report]);
        let manifest = h.mock.json(
            "table-manifest.json",
            &manifest,
            "application/vnd.prokrust.table-snapshot.v1+json",
        );
        let result = h.mock.json("table-result.json", &json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"TableSnapshotResult",
            "tableSnapshot":pin("TableSnapshot","snapshot","owner-1"),"executionDigest":digest(),"manifest":manifest,"createdAt":"2026-10-02T00:00:00Z"}),
            "application/vnd.prokrust.table-snapshot-result.v1+json");
        h.mock.set(
            "tablesnapshots",
            "snapshot",
            committed(
                resource("TableSnapshot", "snapshot", "owner-1", json!({})),
                &result,
            ),
        );
        let request = GetConversionReportRequest {
            namespace: "team-a".into(),
            name: "snapshot".into(),
            uid: "owner-1".into(),
            manifest_digest: manifest.digest.clone(),
            ..Default::default()
        };
        let response = h
            .state
            .conversion_report(h.client.clone(), request.clone())
            .await
            .unwrap();
        assert_eq!(response.report_digest, report.digest);
        assert_eq!(response.total_reports, 2);
        assert_eq!(
            serde_json::from_str::<Value>(&response.report_json).unwrap()["nullCounts"]["label"],
            1
        );
        h.mock.set(
            "tablesnapshots",
            "snapshot",
            committed(
                resource("TableSnapshot", "snapshot", "owner-1", json!({})),
                &manifest,
            ),
        );
        let direct = h
            .state
            .conversion_report(h.client.clone(), request.clone())
            .await
            .unwrap();
        assert_eq!(direct.report_digest, response.report_digest);
        assert_eq!(direct.report_json, response.report_json);
        assert_eq!(direct.total_reports, response.total_reports);
        let mut wrong = request.clone();
        wrong.manifest_digest = digest();
        assert_eq!(
            h.state
                .conversion_report(h.client.clone(), wrong)
                .await
                .unwrap_err()
                .code,
            ErrorCode::FailedPrecondition
        );
        h.mock.objects.lock().unwrap().insert(
            "/artifacts/team-a/normalization.json".into(),
            Bytes::from_static(b"{}"),
        );
        assert_eq!(
            h.state
                .conversion_report(h.client.clone(), request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
    }

    #[tokio::test]
    async fn failed_report_index_cannot_select_another_owner_execution() {
        use prokrust_contracts::{
            CONVERSION_FAILURE_INDEX_MEDIA_TYPE, CONVERSION_REPORT_MEDIA_TYPE,
        };
        let h = harness().await;
        let report = h
            .mock
            .put("failed-report.json", b"{}", CONVERSION_REPORT_MEDIA_TYPE);
        let index = h.mock.json("failed-index.json",&json!({"contractVersion":"prokrust.conversion-failure-index/v1",
            "ownerUid":"replacement-owner","executionDigest":digest(),"workflowUid":"wf-1","reports":[report]}),CONVERSION_FAILURE_INDEX_MEDIA_TYPE);
        let mut owner = resource("TableSnapshot", "failed", "owner-1", json!({}));
        owner["status"]["phase"] = json!("Failed");
        owner["status"]["lastBuildRef"] =
            json!({"name":"failed-build","uid":"build-1","ordinal":1});
        let mut build = resource(
            "SnapshotBuild",
            "failed-build",
            "build-1",
            json!({"request":{"snapshotRef":{"kind":"TableSnapshot","name":"failed","uid":"owner-1"}}}),
        );
        build["status"] = json!({"phase":"Failed","observedGeneration":1,"workflowRef":{"name":"wf","uid":"wf-1"},"executionDigest":digest(),"failure":{"details":index}});
        h.mock.set("snapshotbuilds", "failed-build", build);
        h.mock.set("tablesnapshots", "failed", owner);
        let error = h
            .state
            .conversion_report(
                h.client.clone(),
                GetConversionReportRequest {
                    namespace: "team-a".into(),
                    name: "failed".into(),
                    uid: "owner-1".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::DataLoss);
        assert!(
            !h.mock
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|path| path.ends_with("/failed-report.json"))
        );
    }
    fn list_request() -> ListArtifactFilesRequest {
        ListArtifactFilesRequest {
            namespace: "team-a".into(),
            name: "snapshot".into(),
            uid: "owner-1".into(),
            ..Default::default()
        }
    }
    fn preview_request(digest: &str) -> PreviewArtifactRequest {
        PreviewArtifactRequest {
            namespace: "team-a".into(),
            name: "snapshot".into(),
            uid: "owner-1".into(),
            manifest_digest: digest.into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn published_table_round_trip_preserves_exact_values_and_file_identity() {
        table_round_trip(false).await;
    }

    #[tokio::test]
    async fn directly_published_table_round_trip_preserves_exact_values_and_file_identity() {
        table_round_trip(true).await;
    }

    #[tokio::test]
    async fn published_table_v2_reads_lists_and_downloads_exact_bytes() {
        let h = harness().await;
        let (manifest, expected_bytes) = h.mock.table_v2();
        let listed = h
            .state
            .artifact_files(h.client.clone(), Kind::TableSnapshot, list_request())
            .await
            .unwrap();
        assert_eq!(listed.manifest_digest, manifest.digest);
        assert_eq!(listed.files.len(), 1);
        assert_eq!(listed.files[0].digest, sha256(&expected_bytes));
        let preview = h
            .state
            .preview_artifact(
                h.client.clone(),
                Kind::TableSnapshot,
                preview_request(&manifest.digest),
            )
            .await
            .unwrap();
        assert_eq!(preview.rows.len(), 3);
        assert_eq!(preview.rows[0].values[0].text, i64::MAX.to_string());
        assert_eq!(preview.rows[1].values[0].text, i64::MIN.to_string());
        assert_eq!(
            preview.rows[0].values[1]
                .items
                .iter()
                .map(|v| v.text.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "null"]
        );
        assert!(!preview.rows[0].values[1].items[1].is_null);
        assert!(preview.rows[1].values[1].items.is_empty());
        assert!(!preview.rows[1].values[1].is_null);
        assert!(preview.rows[2].values[1].is_null);
        assert!(!preview.has_more);
        let mut stream = h
            .state
            .download_artifact(
                h.client.clone(),
                Kind::TableSnapshot,
                DownloadArtifactFileRequest {
                    namespace: "team-a".into(),
                    name: "snapshot".into(),
                    uid: "owner-1".into(),
                    manifest_digest: manifest.digest,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let mut downloaded = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.unwrap();
            assert_eq!(chunk.offset, downloaded.len() as u64);
            downloaded.extend_from_slice(&chunk.data);
        }
        assert_eq!(downloaded, expected_bytes);
    }

    #[tokio::test]
    async fn published_table_v2_rejects_substitution_before_reading_result() {
        let h = harness().await;
        let owner_path = "/apis/data.prokrust.ai/v1beta1/namespaces/team-a/tablesnapshots/snapshot";
        for case in [
            "owner",
            "result_digest",
            "manifest_version",
            "manifest_role",
            "root_bytes",
        ] {
            h.mock.table_v2();
            let mut root: Value = serde_json::from_slice(
                &h.mock.objects.lock().unwrap()["/artifacts/team-a/snapshot-publication.json"],
            )
            .unwrap();
            let mut candidate: Value = serde_json::from_slice(
                &h.mock.objects.lock().unwrap()["/artifacts/team-a/publication-candidate.json"],
            )
            .unwrap();
            match case {
                "owner" => {
                    root["target"]["snapshot"]["uid"] = json!("substituted-owner");
                    candidate["snapshot"] = root["target"].clone();
                }
                "result_digest" => candidate["manifests"][1]["body"]["digest"] = json!(digest()),
                "manifest_version" => {
                    candidate["manifests"][0]["body"]["mediaType"] =
                        json!("application/vnd.prokrust.table-snapshot.v1+json")
                }
                "manifest_role" => candidate["manifests"][0]["role"] = json!("GraphSnapshot"),
                "root_bytes" => {}
                _ => unreachable!(),
            }
            // Recompute byte references so relationship checks, rather than stale
            // checksums, reject the substitutions. The final case tests byte integrity.
            let provenance = h.mock.json(
                "publication-candidate.json",
                &candidate,
                "application/vnd.prokrust.publication-candidate.v1+json",
            );
            root["provenance"] = json!(provenance);
            let root_reference = h.mock.json(
                "snapshot-publication.json",
                &root,
                prokrust_contracts::SNAPSHOT_PUBLICATION_MEDIA_TYPE,
            );
            {
                let mut kube = h.mock.kube.lock().unwrap();
                let status = &mut kube.get_mut(owner_path).unwrap()["status"]["publication"];
                status["root"] = json!(root_reference);
                status["provenance"] = json!(provenance);
            }
            if case == "root_bytes" {
                h.mock.objects.lock().unwrap().insert(
                    "/artifacts/team-a/snapshot-publication.json".into(),
                    Bytes::from_static(b"{}"),
                );
            }
            h.mock.requests.lock().unwrap().clear();
            let error = h
                .state
                .artifact_files(h.client.clone(), Kind::TableSnapshot, list_request())
                .await
                .unwrap_err();
            assert_eq!(error.code, ErrorCode::DataLoss, "{case}");
            assert!(
                !h.mock
                    .requests
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|path| path == "/artifacts/team-a/table-result.json"
                        || path == "/artifacts/team-a/part.parquet"),
                "{case}"
            );
        }
    }

    async fn table_round_trip(direct: bool) {
        let h = harness().await;
        let manifest = h.mock.table();
        if direct {
            h.mock.set(
                "tablesnapshots",
                "snapshot",
                committed(
                    resource("TableSnapshot", "snapshot", "owner-1", json!({})),
                    &manifest,
                ),
            );
        }
        let listed = h
            .state
            .artifact_files(h.client.clone(), Kind::TableSnapshot, list_request())
            .await
            .unwrap();
        assert_eq!(listed.manifest_digest, manifest.digest);
        assert_eq!(listed.files.len(), 1);
        assert_eq!(listed.files[0].filename, "part.parquet");
        assert!(!listed.has_more);
        let mut req = preview_request(&manifest.digest);
        req.row_limit = 1;
        let first = h
            .state
            .preview_artifact(h.client.clone(), Kind::TableSnapshot, req.clone())
            .await
            .unwrap();
        assert_eq!(first.rows[0].values[0].text, i64::MAX.to_string());
        assert_eq!(first.rows[0].values[1].text, "1700000000000000001");
        assert_eq!(first.rows[0].values[2].text, "null");
        assert!(!first.rows[0].values[2].is_null);
        assert!(first.has_more);
        assert_eq!(first.next_row_offset, 1);
        req.row_offset = 1;
        let second = h
            .state
            .preview_artifact(h.client.clone(), Kind::TableSnapshot, req)
            .await
            .unwrap();
        assert_eq!(second.rows[0].values[0].text, i64::MIN.to_string());
        assert!(second.rows[0].values[2].is_null);
        assert!(!second.has_more);
        let mut stream = h
            .state
            .download_artifact(
                h.client.clone(),
                Kind::TableSnapshot,
                DownloadArtifactFileRequest {
                    namespace: "team-a".into(),
                    name: "snapshot".into(),
                    uid: "owner-1".into(),
                    manifest_digest: manifest.digest,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.unwrap();
            assert_eq!(chunk.offset, bytes.len() as u64);
            assert!(chunk.data.len() <= 64 * 1024);
            bytes.extend_from_slice(&chunk.data);
        }
        assert_eq!(bytes, table_parquet_file());
        assert!(
            h.mock
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|p| p.ends_with("/secrets/artifact-secret"))
        );
    }

    #[tokio::test]
    async fn direct_manifest_requires_committed_status_and_matching_owner_identity() {
        let h = harness().await;
        let manifest = h.mock.table();
        let mut owner = committed(
            resource("TableSnapshot", "snapshot", "owner-1", json!({})),
            &manifest,
        );
        owner["status"]["phase"] = json!("Pending");
        owner["status"]["conditions"][0]["status"] = json!("False");
        h.mock.set("tablesnapshots", "snapshot", owner.clone());
        assert_eq!(
            h.state
                .artifact_files(h.client.clone(), Kind::TableSnapshot, list_request())
                .await
                .unwrap_err()
                .code,
            ErrorCode::FailedPrecondition
        );
        assert!(
            !h.mock
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|path| path.starts_with("/artifacts/"))
        );
        owner["status"]["phase"] = json!("Succeeded");
        owner["status"]["conditions"][0]["status"] = json!("True");
        owner["status"]["publication"]["committed"]["digest"] = json!(digest());
        h.mock.set("tablesnapshots", "snapshot", owner);
        assert_eq!(
            h.state
                .artifact_files(h.client.clone(), Kind::TableSnapshot, list_request())
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
        let raw = h.mock.objects.lock().unwrap()["/artifacts/team-a/table-manifest.json"].clone();
        let mut foreign: Value = serde_json::from_slice(&raw).unwrap();
        foreign["contract"]["tableSnapshot"]["uid"] = json!("another-owner");
        let foreign = h.mock.json(
            "foreign-manifest.json",
            &foreign,
            "application/vnd.prokrust.table-snapshot.v1+json",
        );
        h.mock.set(
            "tablesnapshots",
            "snapshot",
            committed(
                resource("TableSnapshot", "snapshot", "owner-1", json!({})),
                &foreign,
            ),
        );
        assert_eq!(
            h.state
                .artifact_files(h.client.clone(), Kind::TableSnapshot, list_request())
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
    }

    #[tokio::test]
    async fn permissions_missing_credentials_replacement_and_namespace_fail_closed() {
        let h = harness().await;
        h.mock.table();
        *h.mock.deny_secret.lock().unwrap() = true;
        assert_eq!(
            h.state
                .artifact_files(h.client.clone(), Kind::TableSnapshot, list_request())
                .await
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        assert!(
            !h.mock
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|p| p.starts_with("/artifacts/"))
        );
        *h.mock.deny_secret.lock().unwrap() = false;
        h.mock
            .kube
            .lock()
            .unwrap()
            .get_mut("/api/v1/namespaces/team-a/secrets/artifact-secret")
            .unwrap()["data"] = json!({});
        assert_eq!(
            h.state
                .artifact_files(h.client.clone(), Kind::TableSnapshot, list_request())
                .await
                .unwrap_err()
                .code,
            ErrorCode::FailedPrecondition
        );
        let mut request = list_request();
        request.uid = "replacement".into();
        assert_eq!(
            h.state
                .artifact_files(h.client.clone(), Kind::TableSnapshot, request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::FailedPrecondition
        );
        let mut request = list_request();
        request.namespace = "team-b".into();
        assert_eq!(
            h.state
                .artifact_files(h.client.clone(), Kind::TableSnapshot, request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        let mut request = list_request();
        request.uid.clear();
        assert_eq!(
            h.state
                .artifact_files(h.client.clone(), Kind::TableSnapshot, request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }

    #[tokio::test]
    async fn publication_checks_precede_payload_and_corruption_is_not_returned() {
        let h = harness().await;
        let manifest = h.mock.table();
        let path = "/apis/data.prokrust.ai/v1beta1/namespaces/team-a/tablesnapshots/snapshot";
        h.mock.kube.lock().unwrap().get_mut(path).unwrap()["status"]["conditions"][0]["status"] =
            json!("False");
        assert_eq!(
            h.state
                .artifact_files(h.client.clone(), Kind::TableSnapshot, list_request())
                .await
                .unwrap_err()
                .code,
            ErrorCode::FailedPrecondition
        );
        assert!(
            !h.mock
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|p| p.starts_with("/artifacts/"))
        );
        h.mock.table();
        h.mock.objects.lock().unwrap().insert(
            "/artifacts/team-a/part.parquet".into(),
            Bytes::from_static(b"corrupt"),
        );
        assert_eq!(
            h.state
                .preview_artifact(
                    h.client.clone(),
                    Kind::TableSnapshot,
                    preview_request(&manifest.digest)
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
        assert_eq!(
            h.state
                .preview_artifact(
                    h.client.clone(),
                    Kind::TableSnapshot,
                    preview_request(&digest())
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::FailedPrecondition
        );
        h.mock.objects.lock().unwrap().insert(
            "/artifacts/team-a/table-manifest.json".into(),
            Bytes::from_static(b"{}"),
        );
        assert_eq!(
            h.state
                .artifact_files(h.client.clone(), Kind::TableSnapshot, list_request())
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
    }

    #[tokio::test]
    async fn frozen_storage_identity_and_escaping_references_are_rejected() {
        let h = harness().await;
        h.mock.table();
        let path = "/apis/platform.prokrust.ai/v1beta1/namespaces/team-a/artifactstores/default";
        h.mock.kube.lock().unwrap().get_mut(path).unwrap()["metadata"]["uid"] = json!("new-store");
        assert_eq!(
            h.state
                .artifact_files(h.client.clone(), Kind::TableSnapshot, list_request())
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
        h.mock.kube.lock().unwrap().get_mut(path).unwrap()["metadata"]["uid"] = json!("store-1");
        let reader = Reader::authorize(&h.state, h.client.clone(), "team-a", None)
            .await
            .unwrap();
        assert_eq!(reader.store_identity.kind, "ArtifactStore");
        assert_eq!(reader.store_identity.uid, "store-1");
        assert!(
            !h.mock
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|path| path.contains("/s3connections") || path.contains("/gcsconnections"))
        );
        for uri in [
            "s3://artifacts/team-b/file",
            "s3://other/team-a/file",
            "s3://artifacts/team-a/../file",
            "s3://artifacts/team-a/file?secret=foo",
        ] {
            let mut r = as_ref("x", b"x", "application/json");
            r.uri = uri.into();
            assert!(reader.location(&r).is_err(), "{uri}");
        }
        let mut r = as_ref("x", b"x", "application/json");
        r.size_bytes = FILE_LIMIT as u64 + 1;
        assert_eq!(
            reader.read(&r, FILE_LIMIT).await.unwrap_err().code,
            ErrorCode::ResourceExhausted
        );
    }

    fn training_diagnostic_scope(kind: &str, name: &str, uid: &str) -> TrainingDiagnosticScope {
        TrainingDiagnosticScope {
            resource_kind: kind.into(),
            namespace: "team-a".into(),
            name: name.into(),
            uid: uid.into(),
            attempt_uid: "pod-1".into(),
            ..Default::default()
        }
    }

    fn diagnostic_fixture(h: &Harness, run_uid: &str, input_digest: &str) -> (String, Value) {
        use prokrust_contracts::*;
        let root =
            format!("runs/training/{run_uid}/attempts/workflow-1/train/0-pod-1/diagnostics/v1/");
        let now = "2026-10-02T00:00:00Z";
        let identity = json!({"namespace":"team-a","runUid":run_uid,"workflowUid":"workflow-1","attemptUid":"pod-1","inputDigest":input_digest});
        let write_hash = |dir: &str, value: &Value, media: &str| {
            let bytes = canonical(value);
            let digest = sha256(&bytes);
            h.mock.put(
                &format!(
                    "{root}{dir}/{}.json",
                    digest.strip_prefix("sha256:").unwrap()
                ),
                &bytes,
                media,
            )
        };
        let definition = h.mock.json(&format!("{root}definition.json"), &json!({
            "apiVersion":TRAINING_DIAGNOSTICS_API_VERSION,"kind":"TrainingDiagnosticsDefinition","identity":identity,
            "createdAt":now,"backend":"Cpu","deviceCount":1,"seed":"18446744073709551615","evaluationMode":"ValidationOnly",
            "selectionMetric":"validation/objective","samplingIntervalMs":5000,
            "metrics":[{"key":"validation/objective","displayName":"Validation objective","unit":"loss","split":"Validation","phase":"Evaluation","direction":"Minimize","reduction":"mean over roots","countUnit":"root"}]
        }), TRAINING_DIAGNOSTICS_DEFINITION_MEDIA_TYPE);
        let position =
            |epoch, step, elapsed| json!({"epoch":epoch,"optimizerStep":step,"elapsedMs":elapsed});
        let eval = |sequence, pos: Value, value, checkpoint| {
            json!({"sequence":sequence,"recordedAt":now,"position":pos,
            "event":{"type":"evaluation","evaluationId":format!("eval-{sequence}"),"checkpointId":checkpoint,"metrics":[{"metricKey":"validation/objective","value":value,"count":8,"weightSum":8.0}]}})
        };
        let first = position(1, 10, 5000);
        let last = position(2, 20, 12000);
        let records = json!([
            eval(1, first.clone(), 0.9, "epoch-1"),
            {"sequence":2,"recordedAt":now,"position":position(2, 15, 8000),"event":{"type":"gap","droppedRecords":1,"reason":"Sample was not finite"}},
            eval(3, last.clone(), 0.4, "epoch-2"),
            {"sequence":4,"recordedAt":now,"position":last,"event":{"type":"checkpointSelected","selection":{"checkpointId":"epoch-2","epoch":2,"metricKey":"validation/objective","value":0.4,"position":last}}}
        ]);
        let chunk = write_hash(
            "chunks",
            &json!({"apiVersion":TRAINING_DIAGNOSTICS_API_VERSION,"kind":"TrainingDiagnosticsChunk","identity":identity,"records":records}),
            TRAINING_DIAGNOSTICS_CHUNK_MEDIA_TYPE,
        );
        let first_point =
            json!({"sequence":1,"position":first,"value":0.9,"count":8,"weightSum":8.0});
        let last_point =
            json!({"sequence":3,"position":last,"value":0.4,"count":8,"weightSum":8.0});
        let index = write_hash(
            "indexes",
            &json!({"apiVersion":TRAINING_DIAGNOSTICS_API_VERSION,"kind":"TrainingDiagnosticsIndex","identity":identity,"pages":[],"tail":[{
                "artifact":chunk,"firstSequence":1,"lastSequence":4,"firstElapsedMs":5000,"lastElapsedMs":12000,"hasGaps":true,
                "summaries":[{"metricKey":"validation/objective","pointCount":2,"first":first_point,"minimum":last_point,"maximum":first_point,"last":last_point,"hasGaps":true}]
            }]}),
            TRAINING_DIAGNOSTICS_INDEX_MEDIA_TYPE,
        );
        let head = json!({"apiVersion":TRAINING_DIAGNOSTICS_API_VERSION,"kind":"TrainingDiagnosticsHead","identity":identity,"revision":2,"updatedAt":now,"definition":definition,"index":index,"lastSequence":4,
            "progress":{"stage":"Training","position":last,"epochLimit":12,"completedEpochs":2,"selectedCheckpoint":records[3]["event"]["selection"]},"completeness":"Recording","droppedRecords":1,"terminalManifest":null});
        h.mock.json(
            &format!("{root}head.json"),
            &head,
            TRAINING_DIAGNOSTICS_HEAD_MEDIA_TYPE,
        );
        (root, head)
    }

    #[tokio::test]
    async fn diagnostics_scope_paging_and_partial_recovery_are_bounded() {
        use prokrust_contracts::TRAINING_DIAGNOSTICS_HEAD_MEDIA_TYPE;
        let h = harness().await;
        let input = h.mock.put(
            "runs/training/diagnostic-run/input.json",
            b"{}",
            "application/json",
        );
        let (prefix, mut head) = diagnostic_fixture(&h, "diagnostic-run", &input.digest);
        let mut run = resource(
            "TrainingRun",
            "diagnostic-run",
            "diagnostic-run",
            json!({"model":{"maxEpochs":12}}),
        );
        run["status"]["phase"] = json!("Running");
        run["status"]["input"] = json!(input);
        run["status"]["trainingDiagnostics"] = json!({
            "attemptRoot":"s3://artifacts/team-a/runs/training/diagnostic-run/attempts/",
            "store":{"name":"default","uid":"store-1","generation":1,"semanticDigest":digest()},
            "attempts":[{"uid":"pod-1","workflowUid":"workflow-1","recoveryOrdinal":0,"retryOrdinal":0,"phase":"Running"}]
        });
        h.mock.set("trainingruns", "diagnostic-run", run.clone());
        let scope = training_diagnostic_scope("TrainingRun", "diagnostic-run", "diagnostic-run");
        let mut request = GetTrainingDiagnosticsSummaryRequest {
            scope: scope.clone().into(),
            ..Default::default()
        };
        let summary = h
            .state
            .training_diagnostics_summary(h.client.clone(), request.clone())
            .await
            .unwrap();
        assert_eq!(summary.availability, "Live");
        assert_eq!(summary.completed_epochs, Some(2));
        assert_eq!(summary.selection.elapsed_ms, 12000);
        request.if_revision = Some(summary.revision);
        request.if_state_token = summary.state_token;
        assert!(
            h.state
                .training_diagnostics_summary(h.client.clone(), request.clone())
                .await
                .unwrap()
                .not_modified
        );

        let series_request = GetTrainingMetricSeriesRequest {
            scope: scope.clone().into(),
            metric_keys: vec!["validation/objective".into()],
            axis: "step".into(),
            from: Some(10),
            to: Some(20),
            max_points: 4,
            ..Default::default()
        };
        let series = h
            .state
            .training_metric_series(h.client.clone(), series_request.clone(), [1; 32])
            .await
            .unwrap();
        assert_eq!(
            series.series[0]
                .points
                .iter()
                .map(|point| point.value)
                .collect::<Vec<_>>(),
            [Some(0.9), Some(0.4)]
        );
        assert_eq!(series.series[0].points[1].checkpoint_id, "epoch-2");
        assert_eq!(series.gaps[0].sequence, 2);
        let mut wrong = series_request.clone();
        wrong.axis = "epoch".into();
        wrong.cursor = series.cursor.clone();
        assert!(
            h.state
                .training_metric_series(h.client.clone(), wrong, [1; 32])
                .await
                .unwrap()
                .resync
        );
        let mut wrong_key = series_request;
        wrong_key.cursor = series.cursor;
        assert!(
            h.state
                .training_metric_series(h.client.clone(), wrong_key, [2; 32])
                .await
                .unwrap()
                .resync
        );

        let events = h
            .state
            .training_diagnostic_events(
                h.client.clone(),
                GetTrainingDiagnosticEventsRequest {
                    scope: scope.clone().into(),
                    ..Default::default()
                },
                [1; 32],
            )
            .await
            .unwrap();
        assert_eq!(
            events
                .events
                .iter()
                .map(|event| event.sequence)
                .collect::<Vec<_>>(),
            [1, 2, 3, 4]
        );
        let export = h
            .state
            .export_training_diagnostics(
                h.client.clone(),
                ExportTrainingDiagnosticsRequest {
                    scope: scope.clone().into(),
                    ..Default::default()
                },
                [1; 32],
            )
            .await
            .unwrap();
        assert!(!export.has_more);
        assert_eq!(export.jsonl.lines().count(), 5);
        assert!(export.jsonl.contains("18446744073709551615"));

        // New head written before its referenced object is readable. Keep the
        // previous verified revision and expose a state change to the browser.
        head["revision"] = json!(3);
        let missing = "b".repeat(64);
        head["index"]["digest"] = json!(format!("sha256:{missing}"));
        head["index"]["uri"] = json!(format!(
            "s3://artifacts/team-a/{prefix}indexes/{missing}.json"
        ));
        h.mock.json(
            &format!("{prefix}head.json"),
            &head,
            TRAINING_DIAGNOSTICS_HEAD_MEDIA_TYPE,
        );
        let degraded = h
            .state
            .training_diagnostics_summary(h.client.clone(), request.clone())
            .await
            .unwrap();
        assert_eq!(degraded.revision, 2);
        assert_eq!(degraded.availability, "Partial");
        assert!(!degraded.not_modified);
        *h.mock.deny_secret.lock().unwrap() = true;
        assert_eq!(
            h.state
                .training_diagnostics_summary(h.client.clone(), request.clone())
                .await
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        *h.mock.deny_secret.lock().unwrap() = false;

        let mut wrong_scope = scope.clone();
        wrong_scope.uid = "reused".into();
        request.scope = wrong_scope.into();
        assert_eq!(
            h.state
                .training_diagnostics_summary(h.client.clone(), request.clone())
                .await
                .unwrap_err()
                .code,
            ErrorCode::FailedPrecondition
        );
        let mut cross_workspace = scope.clone();
        cross_workspace.namespace = "team-b".into();
        request.scope = cross_workspace.into();
        assert_eq!(
            h.state
                .training_diagnostics_summary(h.client.clone(), request.clone())
                .await
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        run["status"]["trainingDiagnostics"]["attemptRoot"] =
            json!("s3://artifacts/team-a/runs/training/another/attempts/");
        h.mock.set("trainingruns", "diagnostic-run", run);
        request.scope = scope.into();
        assert_eq!(
            h.state
                .training_diagnostics_summary(h.client.clone(), request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
        assert!(
            !h.mock
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|path| path == "/artifacts" || path.contains("/training/another/"))
        );
    }

    #[tokio::test]
    async fn retained_model_reports_require_verified_provenance_and_live_run_access() {
        let h = harness().await;
        let spec = json!({"evaluationMode":"ValidationOnly"});
        let run_uid = "retained-run";
        let run_name = "retained";
        let input = json!({
            "kind":"TrainingRunInput","owner":{"namespace":"team-a","uid":run_uid,"name":run_name,"generation":1},"spec":spec,"executionDigest":digest(),
            "query":{"name":"query","uid":"query-1","generation":1,"digest":digest()},"graphSnapshot":{"graphDigest":digest()}
        });
        let training_input = h.mock.json(
            &format!("runs/training/{run_uid}/input.json"),
            &input,
            "application/vnd.prokrust.training-input.v1+json",
        );
        let workflow_root = format!("runs/training/{run_uid}/attempts/workflow-1/");
        let packaging = format!("{workflow_root}evaluate-and-package/0-packaging-pod/");
        let report = h.mock.json(&format!("{packaging}bundle/training-result.json"), &json!({
            "kind":"TrainingResult","contractVersion":"prokrust.training/v3","trainingRunUID":run_uid,"trainingInputDigest":training_input.digest,
            "selectedEpoch":2,"evaluationMode":"ValidationOnly","train":{"meanLoss":0.3,"secondary":0.2,"count":10},"validation":{"meanLoss":0.4,"secondary":0.25,"count":8}
        }), "application/vnd.prokrust.training-result.v3+json");
        use prokrust_contracts::{
            TRAINING_DIAGNOSTICS_API_VERSION, TRAINING_DIAGNOSTICS_MANIFEST_MEDIA_TYPE,
        };
        let (diagnostic_prefix, head) = diagnostic_fixture(&h, run_uid, &training_input.digest);
        let terminal = canonical(&json!({
            "apiVersion":TRAINING_DIAGNOSTICS_API_VERSION,"kind":"TrainingDiagnosticsManifest","identity":head["identity"],
            "revision":3,"sealedBy":"Trainer","progress":head["progress"],"createdAt":head["updatedAt"],"completedAt":head["updatedAt"],
            "definition":head["definition"],"index":head["index"],"lastSequence":head["lastSequence"],
            "outcome":"Succeeded","completeness":"Partial","droppedRecords":1,"reason":"EarlyStopping"
        }));
        let terminal_digest = sha256(&terminal);
        let terminal_ref = h.mock.put(
            &format!(
                "{diagnostic_prefix}terminal/{}.json",
                terminal_digest.strip_prefix("sha256:").unwrap()
            ),
            &terminal,
            TRAINING_DIAGNOSTICS_MANIFEST_MEDIA_TYPE,
        );
        let mut manifest = manifest(
            "Model",
            json!([manifest_object("training-result.json", &report, None)]),
            json!({
                "formatVersion":"prokrust.model/v2","trainingVersion":"prokrust.training/v3","trainingInputDigest":training_input.digest,"trainingResultDigest":report.digest,
                "trainingInput":training_input,"trainingResult":report,"selectedEpoch":2,"queryDigest":digest(),"graphSnapshotDigest":digest()
            }),
            json!({"selectedEpoch":2,"metrics":{}}),
        );
        manifest["contract"]["trainingDiagnostics"] =
            json!({"attemptUid":"pod-1","manifest":terminal_ref});
        manifest["inputs"] = json!([training_input]);
        let bytes = canonical(&manifest);
        let model_hash = sha256(&bytes);
        let model_manifest = h.mock.put(
            &format!(
                "models/{run_uid}/{}/manifest.json",
                model_hash.strip_prefix("sha256:").unwrap()
            ),
            &bytes,
            "application/vnd.prokrust.model.v1+json",
        );
        let mut model = resource(
            "Model",
            "retained",
            "model-1",
            json!({
                "trainingRunRef":{"name":run_name,"uid":run_uid},"formatVersion":"prokrust.model/v2","artifact":model_manifest,
                "trainingInputDigest":training_input.digest,"trainingResultDigest":report.digest,"queryDigest":digest(),"graphSnapshotDigest":digest()
            }),
        );
        model["status"]["conditions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"ArtifactVerified","status":"True","observedGeneration":1}));
        model["status"]["trainingQueryRef"] =
            json!({"name":"query","uid":"query-1","generation":1,"semanticDigest":digest()});
        model["status"]["producerRef"] = json!({"name":run_name,"uid":run_uid,"generation":1,"semanticDigest":prokrust_contracts::canonical_sha256(&spec).unwrap()});
        model["status"]["loadedIdentity"] = json!({"modelArtifactDigest":model_manifest.digest,"trainingInputDigest":training_input.digest,"trainingResultDigest":report.digest,"queryDigest":digest(),"graphSnapshotDigest":digest()});
        h.mock.set("models", "retained", model.clone());
        let request = GetArtifactRequest {
            namespace: "team-a".into(),
            name: "retained".into(),
            uid: "model-1".into(),
            ..Default::default()
        };
        let found = h
            .state
            .training_report(h.client.clone(), Kind::Model, request.clone())
            .await
            .unwrap();
        assert_eq!(found.training_run_uid, run_uid);
        assert_eq!(found.report_digest, report.digest);
        assert_eq!(found.evaluation_mode, "ValidationOnly");
        let diagnostics_request = GetTrainingDiagnosticsSummaryRequest {
            scope: training_diagnostic_scope("Model", "retained", "model-1").into(),
            ..Default::default()
        };
        // The original Run is absent and the operator failed its optional status
        // stamp. The canonical Model link still provides the verified history.
        let summary = h
            .state
            .training_diagnostics_summary(h.client.clone(), diagnostics_request.clone())
            .await
            .unwrap();
        assert_eq!(summary.availability, "Partial");
        assert_eq!(summary.revision, 3);
        assert_eq!(summary.final_report_digest, report.digest);
        h.mock.set(
            "trainingruns",
            run_name,
            resource("TrainingRun", run_name, "same-name-replacement", json!({})),
        );
        assert_eq!(
            h.state
                .training_report(h.client.clone(), Kind::Model, request.clone())
                .await
                .unwrap()
                .training_run_uid,
            run_uid
        );
        *h.mock.deny_run.lock().unwrap() = true;
        assert_eq!(
            h.state
                .training_report(h.client.clone(), Kind::Model, request.clone())
                .await
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        assert_eq!(
            h.state
                .training_diagnostics_summary(h.client.clone(), diagnostics_request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        *h.mock.deny_run.lock().unwrap() = false;

        // Simulate a valid Model commit with neither a trainer seal nor a
        // status stamp before the producing run vanished. Recover its exact
        // winning head from the immutable packaging predecessor chain.
        manifest["contract"]
            .as_object_mut()
            .unwrap()
            .remove("trainingDiagnostics");
        let bytes = canonical(&manifest);
        let hash = sha256(&bytes);
        let staged_model = h.mock.put(
            &format!("{packaging}bundle/manifest.json"),
            &bytes,
            "application/vnd.prokrust.model.v1+json",
        );
        let model_manifest = h.mock.put(
            &format!(
                "models/{run_uid}/{}/manifest.json",
                hash.strip_prefix("sha256:").unwrap()
            ),
            &bytes,
            "application/vnd.prokrust.model.v1+json",
        );
        let predecessor = h.mock.json(&format!("{workflow_root}train/0-pod-1/train.json"), &json!({
            "apiVersion":"runtime.prokrust.ai/v1","kind":"TrainingPipelineArtifact","stage":"train","context":input,
            "data":{"type":"Trained","value":{"trainingInput":training_input}}
        }), "application/vnd.prokrust.training-pipeline.v1+json");
        let envelope = json!({"apiVersion":"runtime.prokrust.ai/v1","kind":"TrainingPipelineArtifact","stage":"evaluate-and-package","context":input,
            "predecessor":predecessor,"data":{"type":"Evaluated","value":{"modelManifest":staged_model}}});
        h.mock.json(
            &format!("{packaging}evaluate-and-package.json"),
            &envelope,
            "application/vnd.prokrust.training-pipeline.v1+json",
        );
        model["spec"]["artifact"] = json!(model_manifest);
        model["status"]["loadedIdentity"]["modelArtifactDigest"] = json!(model_manifest.digest);
        h.mock.set("models", "retained", model.clone());
        let mut earlier_head = head;
        earlier_head["progress"]["selectedCheckpoint"] = json!({
            "checkpointId":"epoch-1","epoch":1,"metricKey":"validation/objective","value":0.9,
            "position":{"epoch":1,"optimizerStep":10,"elapsedMs":5000}
        });
        h.mock.json(
            &format!("{diagnostic_prefix}head.json"),
            &earlier_head,
            prokrust_contracts::TRAINING_DIAGNOSTICS_HEAD_MEDIA_TYPE,
        );
        training_diagnostics::restart_test_history(run_uid);
        let partial_request = GetTrainingDiagnosticsSummaryRequest {
            scope: training_diagnostic_scope("Model", "retained", "model-1").into(),
            ..Default::default()
        };
        let partial = h
            .state
            .training_diagnostics_summary(h.client.clone(), partial_request.clone())
            .await
            .unwrap();
        assert_eq!(partial.availability, "Partial");
        assert_eq!(partial.revision, 2);
        assert_eq!(partial.final_report_digest, report.digest);
        assert!(partial.selection.as_option().is_none());
        assert_eq!(
            h.state
                .training_report(h.client.clone(), Kind::Model, request.clone())
                .await
                .unwrap()
                .report_digest,
            report.digest
        );
        let result = h.mock.json(&format!("runs/training/{run_uid}/result.json"), &json!({
            "apiVersion":"artifacts.prokrust.ai/v1","kind":"TrainingRunResult","trainingRun":pin("TrainingRun", run_name, run_uid),
            "executionDigest":digest(),"trainingInputDigest":training_input.digest,"trainingResultDigest":report.digest,
            "modelArtifact":model_manifest,"createdAt":"2026-10-02T00:00:00Z"
        }), "application/vnd.prokrust.training-run-result.v1+json");
        let mut successful_run = committed(
            resource("TrainingRun", run_name, run_uid, spec.clone()),
            &result,
        );
        successful_run["status"]["input"] = json!(training_input);
        successful_run["status"]["outputs"]["model"]["artifactDigest"] =
            json!(model_manifest.digest);
        successful_run["status"]["trainingDiagnostics"] = json!({
            "attemptRoot":format!("s3://artifacts/team-a/runs/training/{run_uid}/attempts/"),
            "store":{"name":"default","uid":"store-1","generation":1,"semanticDigest":digest()},
            "attempts":[{"uid":"pod-1","workflowUid":"workflow-1","recoveryOrdinal":0,"retryOrdinal":0,"phase":"Succeeded"}]
        });
        h.mock.set("trainingruns", run_name, successful_run);
        let run_request = GetTrainingDiagnosticsSummaryRequest {
            scope: training_diagnostic_scope("TrainingRun", run_name, run_uid).into(),
            ..Default::default()
        };
        let run_summary = h
            .state
            .training_diagnostics_summary(h.client.clone(), run_request)
            .await
            .unwrap();
        assert_eq!(run_summary.final_report_digest, report.digest);
        assert!(run_summary.selection.as_option().is_none());
        let mut forged = envelope;
        forged["predecessor"]["uri"] =
            json!("s3://artifacts/team-b/attempts/workflow-1/train/0-pod-1/train.json");
        h.mock.json(
            &format!("{packaging}evaluate-and-package.json"),
            &forged,
            "application/vnd.prokrust.training-pipeline.v1+json",
        );
        assert_eq!(
            h.state
                .training_diagnostics_summary(h.client.clone(), partial_request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );

        h.mock.kube.lock().unwrap().remove(&format!(
            "/apis/ml.prokrust.ai/v1beta1/namespaces/team-a/trainingruns/{run_name}"
        ));
        model["status"]["trainingQueryRef"]["uid"] = json!("forged-query");
        h.mock.set("models", "retained", model);
        assert_eq!(
            h.state
                .training_report(h.client.clone(), Kind::Model, request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
    }

    #[tokio::test]
    async fn full_and_validation_only_reports_verify_producing_run() {
        let h = harness().await;
        for validation_only in [false, true] {
            h.mock.training(validation_only);
            for (kind, name, uid) in [
                (Kind::TrainingRun, "run", "run-1"),
                (Kind::Model, "model", "model-1"),
            ] {
                let report = h
                    .state
                    .training_report(
                        h.client.clone(),
                        kind,
                        GetArtifactRequest {
                            namespace: "team-a".into(),
                            name: name.into(),
                            uid: uid.into(),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    report.evaluation_mode,
                    if validation_only {
                        "ValidationOnly"
                    } else {
                        "Full"
                    }
                );
                let json: Value = serde_json::from_str(&report.report_json).unwrap();
                assert_eq!(json.get("test").is_none(), validation_only);
            }
        }
        let path = "/apis/ml.prokrust.ai/v1beta1/namespaces/team-a/trainingruns/run";
        h.mock.kube.lock().unwrap().get_mut(path).unwrap()["metadata"]["uid"] =
            json!("replacement");
        assert_eq!(
            h.state
                .training_report(
                    h.client.clone(),
                    Kind::Model,
                    GetArtifactRequest {
                        namespace: "team-a".into(),
                        name: "model".into(),
                        uid: "model-1".into(),
                        ..Default::default()
                    }
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::FailedPrecondition
        );
    }

    #[test]
    fn ranked_prediction_preview_preserves_exact_keys_and_record_shape() {
        use arrow_array::ArrayRef;
        use arrow_buffer::{OffsetBuffer, ScalarBuffer};
        use arrow_schema::Field;
        let fields = vec![
            Arc::new(Field::new("candidate_key", DataType::Int64, false)),
            Arc::new(Field::new("score", DataType::Float32, false)),
            Arc::new(Field::new("rank", DataType::UInt32, false)),
        ];
        let records = StructArray::new(
            fields.into(),
            vec![
                Arc::new(Int64Array::from(vec![i64::MAX])) as ArrayRef,
                Arc::new(Float32Array::from(vec![0.75])),
                Arc::new(UInt32Array::from(vec![1])),
            ],
            None,
        );
        let item = Arc::new(Field::new("item", records.data_type().clone(), false));
        let list = ListArray::new(
            item,
            OffsetBuffer::new(ScalarBuffer::from(vec![0_i32, 1, 1])),
            Arc::new(records),
            None,
        );
        assert_eq!(
            column_type(list.data_type()).unwrap(),
            "list<struct<\"candidate_key\":int64,\"score\":float32,\"rank\":uint32>>"
        );
        let output = value(&list, 0, &mut 1024).unwrap();
        assert_eq!(output.items.len(), 1);
        assert_eq!(output.items[0].items[0].text, i64::MAX.to_string());
        assert_eq!(output.items[0].items[1].text, "0.75");
        assert_eq!(output.items[0].items[2].text, "1");
        let empty = value(&list, 1, &mut 1024).unwrap();
        assert!(!empty.is_null);
        assert!(empty.items.is_empty());
        assert_eq!(
            value(&list, 0, &mut 32).unwrap_err().code,
            ErrorCode::ResourceExhausted
        );
    }

    #[test]
    fn preview_bounds_and_null_semantics() {
        let bytes = parquet_file();
        let reference = as_ref("part.parquet", &bytes, PARQUET_MEDIA);
        let descriptor = ArtifactFile {
            filename: "part.parquet".into(),
            size_bytes: bytes.len() as u64,
            digest: reference.digest,
            ..Default::default()
        };
        let mut req = preview_request(&digest());
        req.max_bytes = 1;
        assert_eq!(
            preview(bytes.clone(), descriptor.clone(), Some(2), &req, None)
                .unwrap_err()
                .code,
            ErrorCode::ResourceExhausted
        );
        req.max_bytes = 0;
        req.row_offset = 3;
        assert_eq!(
            preview(bytes.clone(), descriptor.clone(), Some(2), &req, None)
                .unwrap_err()
                .code,
            ErrorCode::OutOfRange
        );
        req.row_offset = 2;
        let empty = preview(bytes.clone(), descriptor.clone(), Some(2), &req, None).unwrap();
        assert!(empty.rows.is_empty());
        assert!(!empty.has_more);
        assert_eq!(
            preview(bytes, descriptor, Some(3), &req, None)
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
        let mut budget = 8;
        assert_eq!(
            value(&Int64Array::from(vec![1]), 0, &mut budget)
                .unwrap_err()
                .code,
            ErrorCode::ResourceExhausted
        );
    }

    #[tokio::test]
    async fn concurrent_reads_are_bounded_and_cancelled_stream_releases_slot() {
        let h = harness().await;
        let one = h.state.artifact_permit().unwrap();
        let two = h.state.artifact_permit().unwrap();
        assert_eq!(
            h.state.artifact_permit().unwrap_err().code,
            ErrorCode::ResourceExhausted
        );
        drop(two);
        let stream = download_stream(
            Bytes::from(vec![0; 128 * 1024]),
            ArtifactFile::default(),
            digest(),
            one,
        );
        drop(stream);
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert_eq!(h.state.artifact_slots.available_permits(), 2);
    }

    #[tokio::test]
    async fn multi_file_tables_allow_unknown_partition_counts_and_page_by_index() {
        let h = harness().await;
        let bytes = table_parquet_file();
        let schema = h.mock.physical_schema();
        let a = h.mock.put("a.parquet", &bytes, PARQUET_MEDIA);
        let b = h.mock.put("b.parquet", &bytes, PARQUET_MEDIA);
        let m = h.mock.json("table-manifest.json", &manifest("TableSnapshot", json!([with_schema(manifest_object("a.parquet", &a, None), &schema.digest),with_schema(manifest_object("b.parquet", &b, None), &schema.digest)]), json!({"formatVersion":"prokrust.table/v1","tableSnapshot":pin("TableSnapshot","snapshot","owner-1"),"physicalSchema":schema}), json!({"rowCount":4})), "application/vnd.prokrust.table-snapshot.v1+json");
        let r = h.mock.json("table-result.json", &json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"TableSnapshotResult","tableSnapshot":pin("TableSnapshot","snapshot","owner-1"),"executionDigest":digest(),"manifest":m}), "application/vnd.prokrust.table-snapshot-result.v1+json");
        h.mock.set(
            "tablesnapshots",
            "snapshot",
            committed(
                resource("TableSnapshot", "snapshot", "owner-1", json!({})),
                &r,
            ),
        );
        let mut req = list_request();
        req.page_size = 1;
        let first = h
            .state
            .artifact_files(h.client.clone(), Kind::TableSnapshot, req.clone())
            .await
            .unwrap();
        assert!(first.has_more);
        assert_eq!(first.next_offset, 1);
        assert_eq!(first.files[0].index, 0);
        req.offset = 1;
        let last = h
            .state
            .artifact_files(h.client.clone(), Kind::TableSnapshot, req)
            .await
            .unwrap();
        assert!(!last.has_more);
        assert_eq!(last.files[0].index, 1);
        let mut req = preview_request(&m.digest);
        req.file_index = 1;
        let preview = h
            .state
            .preview_artifact(h.client.clone(), Kind::TableSnapshot, req)
            .await
            .unwrap();
        assert_eq!(preview.total_rows, 2);
        assert_eq!(preview.rows.len(), 2);
    }

    #[tokio::test]
    async fn prediction_manifest_is_bound_to_published_input() {
        let h = harness().await;
        let part = h
            .mock
            .put("prediction.parquet", &parquet_file(), PARQUET_MEDIA);
        let schema_digest = prediction_schema_digest(
            ParquetRecordBatchReaderBuilder::try_new(parquet_file())
                .unwrap()
                .schema(),
        )
        .unwrap();
        let input = as_ref("input.json", b"{}", "application/json");
        let m = h.mock.json(
            "prediction-manifest.json",
            &manifest(
                "PredictionResult",
                json!([with_schema(manifest_object("prediction.parquet", &part, Some(2)), &schema_digest)]),
                json!({"version":"prokrust.prediction/v1","inputDigest":input.digest,"schemaDigest":schema_digest}),
                json!({}),
            ),
            "application/vnd.prokrust.prediction-result.v1+json",
        );
        let result=h.mock.json("prediction-result.json",&json!({"apiVersion":"artifacts.prokrust.ai/v1","kind":"PredictionRunResult","predictionRun":pin("PredictionRun","snapshot","owner-1"),"executionDigest":digest(),"predictionInputDigest":input.digest,"manifest":m}),"application/vnd.prokrust.prediction-run-result.v1+json");
        h.mock.set(
            "predictionruns",
            "snapshot",
            committed(
                resource("PredictionRun", "snapshot", "owner-1", json!({})),
                &result,
            ),
        );
        let preview = h
            .state
            .preview_artifact(
                h.client.clone(),
                Kind::PredictionRun,
                preview_request(&m.digest),
            )
            .await
            .unwrap();
        assert_eq!(preview.rows.len(), 2);
        assert_eq!(preview.columns[3].data_type, "fixed_size_list<float32,2>");
        assert_eq!(preview.rows[0].values[3].items[1].text, "0.75");
        assert!(preview.rows[1].values[3].is_null);
        h.mock
            .kube
            .lock()
            .unwrap()
            .get_mut("/apis/ml.prokrust.ai/v1beta1/namespaces/team-a/predictionruns/snapshot")
            .unwrap()["status"]["input"]["digest"] = json!(format!("sha256:{}", "f".repeat(64)));
        assert_eq!(
            h.state
                .preview_artifact(
                    h.client.clone(),
                    Kind::PredictionRun,
                    preview_request(&m.digest)
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
    }

    #[tokio::test]
    async fn stalled_download_releases_buffer_slot_and_reports_terminal_timeout() {
        let h = harness().await;
        let permit = h.state.artifact_permit().unwrap();
        let mut stream = download_stream_with_lifetime(
            Bytes::from(vec![0; 256 * 1024]),
            ArtifactFile::default(),
            digest(),
            permit,
            Duration::from_millis(5),
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert_eq!(h.state.artifact_slots.available_permits(), 2);
        assert_eq!(stream.next().await.unwrap().unwrap().data.len(), 64 * 1024);
        assert_eq!(
            stream.next().await.unwrap().unwrap_err().code,
            ErrorCode::DeadlineExceeded
        );
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn malformed_report_metrics_mode_and_epoch_are_rejected() {
        let h = harness().await;
        h.mock.training(true);
        let map = h.mock.objects.lock().unwrap();
        let manifest: Manifest =
            serde_json::from_slice(map.get("/artifacts/team-a/model-manifest.json").unwrap())
                .unwrap();
        let report: Value =
            serde_json::from_slice(map.get("/artifacts/team-a/training-result.json").unwrap())
                .unwrap();
        drop(map);
        let run: DynamicObject = serde_json::from_value(
            h.mock
                .kube
                .lock()
                .unwrap()
                .get("/apis/ml.prokrust.ai/v1beta1/namespaces/team-a/trainingruns/run")
                .unwrap()
                .clone(),
        )
        .unwrap();
        assert_eq!(
            validate_report(
                &report,
                &manifest,
                run.metadata.uid.as_deref().unwrap(),
                run.data.pointer("/spec/evaluationMode")
            )
            .unwrap(),
            "ValidationOnly"
        );
        for (pointer, bad) in [
            ("/train", json!({})),
            ("/train/count", json!(-1)),
            ("/train/meanLoss", json!("0.5")),
            ("/validation/secondary", Value::Null),
            ("/selectedEpoch", json!(0)),
            ("/test", Value::Null),
            ("/evaluationMode", json!("Full")),
        ] {
            let mut invalid = report.clone();
            if pointer == "/test" {
                invalid["test"] = bad;
            } else {
                *invalid.pointer_mut(pointer).unwrap() = bad;
            }
            assert_eq!(
                validate_report(
                    &invalid,
                    &manifest,
                    run.metadata.uid.as_deref().unwrap(),
                    run.data.pointer("/spec/evaluationMode")
                )
                .unwrap_err()
                .code,
                ErrorCode::DataLoss,
                "{pointer}"
            );
        }
        let mut no_epoch = report.clone();
        no_epoch.as_object_mut().unwrap().remove("selectedEpoch");
        assert_eq!(
            validate_report(
                &no_epoch,
                &manifest,
                run.metadata.uid.as_deref().unwrap(),
                run.data.pointer("/spec/evaluationMode")
            )
            .unwrap_err()
            .code,
            ErrorCode::DataLoss
        );
        for f in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                value(&Float64Array::from(vec![f]), 0, &mut 1024)
                    .unwrap_err()
                    .code,
                ErrorCode::DataLoss
            );
        }
        let mut interval_report = report;
        let mut interval_manifest = manifest;
        let check = |report: &Value, manifest: &Manifest| {
            validate_report(
                report,
                manifest,
                run.metadata.uid.as_deref().unwrap(),
                run.data.pointer("/spec/evaluationMode"),
            )
        };
        interval_report["selectedOptimizerStep"] = json!(512);
        assert!(check(&interval_report, &interval_manifest).is_err());
        interval_manifest.contract.0["selectedOptimizerStep"] = json!(512);
        interval_manifest.summary.0["selectedOptimizerStep"] = json!(512);
        assert_eq!(
            check(&interval_report, &interval_manifest).unwrap(),
            "ValidationOnly"
        );
        interval_manifest.summary.0["selectedOptimizerStep"] = json!(1024);
        assert!(check(&interval_report, &interval_manifest).is_err());
        for invalid in [
            json!(0),
            json!(-1),
            json!("512"),
            json!(1.5),
            Value::Null,
            json!(9_007_199_254_740_992_u64),
        ] {
            assert!(selected_step(&json!({"selectedOptimizerStep":invalid})).is_err());
        }
    }

    #[test]
    fn ranking_report_preserves_undefined_scores_and_rejects_inconsistent_totals() {
        let empty = json!({"rows":0,"nonemptyRows":0,"hits":0,"recallAtKNonempty":null});
        let mut d = json!({"k":10,"rows":8,"nonemptyRows":0,"hits":0,"expectedRandomHits":0.0,
            "recallAtKNonempty":null,"liftOverRandom":null,"distinctPositivePairs":0,"seenTrainingPairs":0,
            "cohorts":{"trainingPositive":empty,"trainingNegativeOnly":empty,
                "newSource":{"rows":8,"nonemptyRows":0,"hits":0,"recallAtKNonempty":null}}});
        assert!(valid_task_metrics(&json!({"rankingDiagnostics":d})));
        d["cohorts"]["newSource"] =
            json!({"rows":8,"nonemptyRows":2,"hits":1,"recallAtKNonempty":0.5});
        d["nonemptyRows"] = json!(2);
        d["hits"] = json!(1);
        d["expectedRandomHits"] = json!(0.1);
        d["liftOverRandom"] = json!(10.0);
        d["recallAtKNonempty"] = json!(0.5);
        d["distinctPositivePairs"] = json!(2);
        assert!(valid_task_metrics(
            &json!({"ndcgAtK":0.1,"rankingDiagnostics":d})
        ));
        for (key, bad) in [
            ("k", json!(0)),
            ("rows", json!(7)),
            ("hits", json!(2)),
            ("liftOverRandom", json!(0.1)),
            ("seenTrainingPairs", json!(3)),
            ("extra", json!(true)),
        ] {
            let mut invalid = d.clone();
            invalid[key] = bad;
            assert!(!valid_ranking_diagnostics(&invalid));
        }
        let repeat = json!({"relevant":2, "recommended":2, "hits":1});
        let discovery = json!({"relevant":0, "recommended":3, "hits":0});
        d["temporal"] = json!({
            "repeat":repeat,"discovery":discovery,
            "personalFrequency":{"version":1,"ndcgAtK":0.0,
                "repeat":{"hits":0,"recommended":2,"relevant":2},"discovery":discovery}
        });
        assert!(valid_ranking_diagnostics(&d));
        for (path, value) in [
            ("/repeat/hits", json!(0)),
            ("/repeat/relevant", json!(0)),
            ("/repeat/recommended", json!(0)),
            ("/discovery/recommended", json!(u64::MAX)),
            ("/personalFrequency/ndcgAtK", json!(1.01)),
            ("/personalFrequency/version", json!(2)),
            ("/personalFrequency/repeat/relevant", json!(1)),
            ("/personalFrequency/discovery/hits", json!(1)),
            ("/personalFrequency/discovery/recommended", json!(99)),
        ] {
            let mut invalid = d.clone();
            *invalid["temporal"].pointer_mut(path).unwrap() = value;
            assert!(!valid_ranking_diagnostics(&invalid), "{path}");
        }
        d["cohorts"]["newSource"]["recallAtKNonempty"] = json!(1.01);
        assert!(!valid_ranking_diagnostics(&d));
    }

    #[tokio::test]
    async fn version_three_reports_preserve_task_metrics_and_legacy_meanings() {
        let h = harness().await;
        h.mock.training(true);
        let objects = h.mock.objects.lock().unwrap();
        let mut manifest: Manifest = serde_json::from_slice(
            objects
                .get("/artifacts/team-a/model-manifest.json")
                .unwrap(),
        )
        .unwrap();
        let mut report: Value = serde_json::from_slice(
            objects
                .get("/artifacts/team-a/training-result.json")
                .unwrap(),
        )
        .unwrap();
        drop(objects);
        let run: DynamicObject = serde_json::from_value(
            h.mock
                .kube
                .lock()
                .unwrap()
                .get("/apis/ml.prokrust.ai/v1beta1/namespaces/team-a/trainingruns/run")
                .unwrap()
                .clone(),
        )
        .unwrap();
        let metrics = json!({"mae":12.0,"mse":160.0,"perHorizon":[
            {"horizonIndex":0,"count":4,"mae":12.0,"mse":160.0}]});
        report["validation"]["taskMetrics"] = metrics.clone();
        assert!(
            validate_report(
                &report,
                &manifest,
                run.metadata.uid.as_deref().unwrap(),
                run.data.pointer("/spec/evaluationMode")
            )
            .is_err()
        );
        report["contractVersion"] = json!("prokrust.training/v3");
        manifest.contract.0["trainingVersion"] = json!("prokrust.training/v3");
        manifest.contract.0["formatVersion"] = json!("prokrust.model/v2");
        assert_eq!(
            validate_report(
                &report,
                &manifest,
                run.metadata.uid.as_deref().unwrap(),
                run.data.pointer("/spec/evaluationMode")
            )
            .unwrap(),
            "ValidationOnly"
        );
        for invalid in [
            json!({"microF1":1.1}),
            json!({"mae":-1.0}),
            json!({"unknownMetric":1.0}),
            json!({"perHorizon":[
                {"horizonIndex":0,"count":0,"mae":1.0,"mse":1.0}]}),
        ] {
            report["validation"]["taskMetrics"] = invalid;
            assert!(
                validate_report(
                    &report,
                    &manifest,
                    run.metadata.uid.as_deref().unwrap(),
                    run.data.pointer("/spec/evaluationMode")
                )
                .is_err()
            );
        }
        report["validation"]["taskMetrics"] = metrics;
        report.as_object_mut().unwrap().remove("evaluationMode");
        assert!(
            validate_report(
                &report,
                &manifest,
                run.metadata.uid.as_deref().unwrap(),
                run.data.pointer("/spec/evaluationMode")
            )
            .is_err()
        );
    }

    #[test]
    fn preview_byte_budget_truncates_and_decoded_data_limit_rejects_compressed_bombs() {
        let bytes = parquet_file();
        let mut req = preview_request(&digest());
        req.row_limit = 1;
        let first = preview(bytes.clone(), ArtifactFile::default(), None, &req, None).unwrap();
        req.row_limit = 100;
        req.max_bytes = serde_json::to_vec(&first).unwrap().len() as u32;
        let bounded = preview(bytes, ArtifactFile::default(), None, &req, None).unwrap();
        assert_eq!(bounded.rows.len(), 1);
        assert!(bounded.has_more);
        assert_eq!(bounded.next_row_offset, 1);
        let schema = Arc::new(Schema::new(vec![Field::new("big", DataType::Utf8, false)]));
        let text = "x".repeat(DECODED_LIMIT + 1);
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![Arc::new(StringArray::from(vec![text.as_str()]))],
        )
        .unwrap();
        let mut bytes = Vec::new();
        let props = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::try_new(3).unwrap()))
            .set_dictionary_enabled(false)
            .build();
        let mut writer = ArrowWriter::try_new(&mut bytes, schema, Some(props)).unwrap();
        writer.write(&batch).unwrap();
        writer.close().unwrap();
        assert!(bytes.len() < FILE_LIMIT);
        assert_eq!(
            preview(
                bytes.into(),
                ArtifactFile::default(),
                None,
                &preview_request(&digest()),
                None,
            )
            .unwrap_err()
            .code,
            ErrorCode::ResourceExhausted
        );
    }

    fn http(
        addr: std::net::SocketAddr,
        method: &str,
        body: Value,
        stream: bool,
        bearer: Option<&str>,
    ) -> Vec<u8> {
        use std::io::{Read, Write};
        let json = serde_json::to_vec(&body).unwrap();
        let body = if stream {
            let mut bytes = vec![0];
            bytes.extend_from_slice(&(json.len() as u32).to_be_bytes());
            bytes.extend_from_slice(&json);
            bytes
        } else {
            json
        };
        let auth = bearer
            .map(|b| format!("Authorization: Bearer {b}\r\n"))
            .unwrap_or_default();
        let header = format!(
            "POST /prokrust.api.v1alpha1.{method} HTTP/1.1\r\nHost: localhost\r\nContent-Type: {}\r\nConnect-Protocol-Version: 1\r\nConnection: close\r\n{auth}Content-Length: {}\r\n\r\n",
            if stream {
                "application/connect+json"
            } else {
                "application/json"
            },
            body.len()
        );
        let mut socket = std::net::TcpStream::connect(addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        socket.write_all(header.as_bytes()).unwrap();
        socket.write_all(&body).unwrap();
        let mut response = Vec::new();
        socket.read_to_end(&mut response).unwrap();
        response
    }

    #[tokio::test]
    async fn connect_artifact_routes_forward_bearer_and_stream_verified_bytes() {
        let h = harness().await;
        let manifest = h.mock.table();
        h.mock.training(true);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let config = h.config.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, crate::router(Arc::new(config)))
                .await
                .unwrap()
        });
        for (method, body, stream) in [
            (
                "CatalogService/ListTableSnapshotFiles",
                json!({"namespace":"team-a","name":"snapshot","uid":"owner-1"}),
                false,
            ),
            (
                "CatalogService/PreviewTableSnapshot",
                json!({"namespace":"team-a","name":"snapshot","uid":"owner-1","manifestDigest":manifest.digest}),
                false,
            ),
            (
                "CatalogService/DownloadTableSnapshotFile",
                json!({"namespace":"team-a","name":"snapshot","uid":"owner-1","manifestDigest":manifest.digest}),
                true,
            ),
            (
                "TrainingService/GetTrainingRunReport",
                json!({"namespace":"team-a","name":"run","uid":"run-1"}),
                false,
            ),
            (
                "TrainingService/GetModelReport",
                json!({"namespace":"team-a","name":"model","uid":"model-1"}),
                false,
            ),
        ] {
            let response = tokio::task::spawn_blocking(move || {
                http(addr, method, body, stream, Some("caller"))
            })
            .await
            .unwrap();
            let response = String::from_utf8_lossy(&response);
            assert!(response.starts_with("HTTP/1.1 200"), "{method}: {response}");
            assert!(response.contains("manifestDigest"), "{method}: {response}");
        }
        let missing = tokio::task::spawn_blocking(move || {
            http(
                addr,
                "CatalogService/ListTableSnapshotFiles",
                json!({"namespace":"team-a","name":"snapshot","uid":"owner-1"}),
                false,
                None,
            )
        })
        .await
        .unwrap();
        assert!(String::from_utf8_lossy(&missing).starts_with("HTTP/1.1 401"));
        let denied = tokio::task::spawn_blocking(move || {
            http(
                addr,
                "CatalogService/ListTableSnapshotFiles",
                json!({"namespace":"team-a","name":"snapshot","uid":"owner-1"}),
                false,
                Some("other"),
            )
        })
        .await
        .unwrap();
        assert!(String::from_utf8_lossy(&denied).starts_with("HTTP/1.1 403"));
        server.abort();
    }

    #[tokio::test]
    async fn admitted_http_does_not_require_tls_but_https_cannot_disable_verification() {
        let h = harness().await;
        let path = "/apis/platform.prokrust.ai/v1beta1/namespaces/team-a/artifactstores/default";
        h.mock.kube.lock().unwrap().get_mut(path).unwrap()["spec"]["storage"]["s3"]["tls"]["verify"] =
            json!(false);
        assert!(
            Reader::authorize(&h.state, h.client.clone(), "team-a", None)
                .await
                .is_ok()
        );
        h.mock.kube.lock().unwrap().get_mut(path).unwrap()["spec"]["storage"]["s3"]["endpoint"] =
            json!("https://s3.example.test");
        let Err(error) = Reader::authorize(&h.state, h.client.clone(), "team-a", None).await else {
            panic!("HTTPS verification bypassed")
        };
        assert_eq!(error.code, ErrorCode::FailedPrecondition);
        h.mock.kube.lock().unwrap().get_mut(path).unwrap()["spec"]["storage"]["s3"]["tls"] =
            json!({"verify":true,"caBundleSecretRef":{"name":"ca"}});
        let Err(error) = Reader::authorize(&h.state, h.client.clone(), "team-a", None).await else {
            panic!("custom CA ignored")
        };
        assert_eq!(error.code, ErrorCode::FailedPrecondition);
    }

    #[tokio::test]
    async fn preview_schema_must_match_verified_sidecar_or_prediction_digest() {
        let h = harness().await;
        h.mock.table();
        let physical: PhysicalSchema = serde_json::from_slice(
            h.mock
                .objects
                .lock()
                .unwrap()
                .get("/artifacts/team-a/physical-schema.json")
                .unwrap(),
        )
        .unwrap();
        let builder = ParquetRecordBatchReaderBuilder::try_new(table_parquet_file()).unwrap();
        assert!(
            ExpectedSchema::Table(physical.clone())
                .verify(builder.schema())
                .is_ok()
        );
        let mut incorrect = physical;
        incorrect.fields[0].nullable = true;
        assert_eq!(
            ExpectedSchema::Table(incorrect)
                .verify(builder.schema())
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
        assert_eq!(
            ExpectedSchema::Prediction(digest())
                .verify(builder.schema())
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
        let correct = prediction_schema_digest(builder.schema()).unwrap();
        assert!(
            ExpectedSchema::Prediction(correct)
                .verify(builder.schema())
                .is_ok()
        );
        h.mock.objects.lock().unwrap().insert(
            "/artifacts/team-a/physical-schema.json".into(),
            Bytes::from_static(b"{}"),
        );
        let manifest = h
            .state
            .artifact_files(h.client.clone(), Kind::TableSnapshot, list_request())
            .await
            .unwrap();
        assert_eq!(
            h.state
                .preview_artifact(
                    h.client.clone(),
                    Kind::TableSnapshot,
                    preview_request(&manifest.manifest_digest)
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
    }
}

#[cfg(test)]
mod workload_identity_authorization_tests {
    use super::*;
    use serde_json::json;
    fn host() -> ArtifactHostIdentity {
        ArtifactHostIdentity {
            namespace: "system".into(),
            account: "api".into(),
            provider: "irsa".into(),
            workspace_irsa: false,
            role: "arn:aws:iam::123456789012:role/artifacts".into(),
        }
    }
    fn artifact_store() -> DynamicObject {
        serde_json::from_value(json!({"apiVersion":"platform.prokrust.ai/v1beta1","kind":"ArtifactStore","metadata":{"namespace":"team-a","name":"default","uid":"store-1"},"spec":{"storage":{"backend":"S3","s3":{"bucket":"artifacts","prefix":"tenant/","region":"us-east-1","forcePathStyle":false,"serviceAccountName":"probe","auth":{"type":"WorkloadIdentity","workloadIdentity":{"provider":"IRSA","roleArn":"arn:aws:iam::123456789012:role/artifacts"}}}}}})).unwrap()
    }
    fn policy() -> Value {
        json!({"spec":{"authorization":{"connections":{"rules":[{"connectionName":"default","purpose":"Artifact","bucket":"artifacts","allowedPrefixes":["tenant/"],"forcePathStyle":false,"endpoint":{"origin":"https://s3.dualstack.us-east-1.amazonaws.com"},"auth":{"workloadIdentityBindings":[{"namespace":"system","serviceAccount":"api","provider":"IRSA","roleArn":"arn:aws:iam::123456789012:role/artifacts"}]}}]}}}})
    }
    #[test]
    fn workspace_irsa_rejects_other_backends_before_any_credential_lookup() {
        let mut spec = artifact_store().data["spec"].clone();
        spec["publication"] = json!("ManifestLast");
        spec["retentionPolicy"] = json!("Retain");
        spec["storage"]["s3"]["tls"] = json!({"verify":true});
        let mode = Some("workspace-irsa");
        assert!(checked_storage(&spec, mode).is_ok());
        spec["storage"]["s3"]["auth"]["workloadIdentity"]["provider"] = json!("EKSPodIdentity");
        assert!(checked_storage(&spec, Some("workload-identity")).is_ok());
        assert_eq!(
            checked_storage(&spec, mode).unwrap_err().code,
            ErrorCode::FailedPrecondition
        );
        spec["storage"]["s3"]["auth"] = json!({
            "type":"Secret","secretRef":{"name":"writer","accessKeyIdKey":"accessKeyId","secretAccessKeyKey":"secretAccessKey"}
        });
        assert!(checked_storage(&spec, None).is_ok());
        assert_eq!(
            checked_storage(&spec, mode).unwrap_err().code,
            ErrorCode::FailedPrecondition
        );
        spec["storage"] = json!({"backend":"GCS","gcs":{"bucket":"artifacts","prefix":"tenant/"}});
        assert!(checked_storage(&spec, None).is_ok());
        assert_eq!(
            checked_storage(&spec, mode).unwrap_err().code,
            ErrorCode::FailedPrecondition
        );
    }

    #[test]
    fn ambiguous_host_grants_fail_closed() {
        let mut p = policy();
        let bindings = p
            .pointer_mut("/spec/authorization/connections/rules/0/auth/workloadIdentityBindings")
            .unwrap()
            .as_array_mut()
            .unwrap();
        let mut conflicting = bindings[0].clone();
        conflicting["roleArn"] = json!("arn:aws:iam::123456789012:role/other");
        bindings.push(conflicting);
        assert!(host().admitted(&p, &artifact_store(), "team-a").is_err());
        let mut p = policy();
        let rules = p
            .pointer_mut("/spec/authorization/connections/rules")
            .unwrap()
            .as_array_mut()
            .unwrap();
        rules.push(rules[0].clone());
        assert!(host().admitted(&p, &artifact_store(), "team-a").is_err());
    }

    #[test]
    fn inline_host_requires_explicit_namespace_role_purpose_and_root_binding() {
        let h = host();
        let c = artifact_store();
        assert!(h.admitted(&policy(), &c, "team-a").is_ok());
        for (pointer, value) in [
            (
                "/spec/authorization/connections/rules/0/auth/workloadIdentityBindings/0/namespace",
                json!("team-a"),
            ),
            (
                "/spec/authorization/connections/rules/0/purpose",
                json!("Source"),
            ),
            (
                "/spec/authorization/connections/rules/0/allowedPrefixes",
                json!(["tenant-other/"]),
            ),
            (
                "/spec/authorization/connections/rules/0/auth/workloadIdentityBindings/0/roleArn",
                json!("arn:aws:iam::123456789012:role/other"),
            ),
        ] {
            let mut p = policy();
            *p.pointer_mut(pointer).unwrap() = value;
            assert!(h.admitted(&p, &c, "team-a").is_err(), "{pointer}");
        }
        let mut p = policy();
        p.pointer_mut("/spec/authorization/connections/rules/0/auth/workloadIdentityBindings/0")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("namespace");
        assert!(h.admitted(&p, &c, "team-a").is_err());
        let mut c = c;
        c.data["spec"]["storage"]["s3"]["auth"]["workloadIdentity"]["provider"] =
            json!("EKSPodIdentity");
        assert!(h.admitted(&policy(), &c, "team-a").is_err());
    }
    #[test]
    fn server_identity_requires_installer_opt_in_not_an_ambient_role() {
        assert!(ArtifactHostIdentity::configured(&Value::Null, |_| None).is_err());
        let mut values = std::collections::BTreeMap::from([
            ("RP_ARTIFACT_AUTH_MODE", "workload-identity"),
            ("PROKRUST_WEB_API_SERVICE_ACCOUNT_NAMESPACE", "system"),
            ("PROKRUST_WEB_API_SERVICE_ACCOUNT_NAME", "api"),
            ("RP_ARTIFACT_AWS_IDENTITY_PROVIDER", "irsa"),
            (
                "RP_ARTIFACT_AWS_ROLE_ARN",
                "arn:aws:iam::123456789012:role/artifacts",
            ),
        ]);
        assert!(
            ArtifactHostIdentity::configured(&Value::Null, |k| values
                .get(k)
                .map(|v| v.to_string()))
            .is_ok()
        );
        values.insert("RP_ARTIFACT_AUTH_MODE", "mounted-secret");
        assert!(
            ArtifactHostIdentity::configured(&Value::Null, |k| values
                .get(k)
                .map(|v| v.to_string()))
            .is_err()
        );
    }
}

#[cfg(test)]
mod snapshot_profile_tests {
    use super::*;
    #[test]
    fn timestamp_nanoseconds_are_decoded_exactly_without_javascript_numbers() {
        assert_eq!(profile_timestamp(Some(&serde_json::json!({"physicalType":"TimestampNanosecondUtc","value":"1793232000123456789"}))).unwrap().unwrap(), "2026-10-29T00:00:00.123456789Z");
        assert_eq!(
            profile_timestamp(Some(
                &serde_json::json!({"physicalType":"TimestampNanosecondUtc","value":"-1"})
            ))
            .unwrap()
            .unwrap(),
            "1969-12-31T23:59:59.999999999Z"
        );
        assert_eq!(profile_timestamp(None).unwrap(), None);
        assert!(profile_timestamp(Some(&serde_json::json!({"physicalType":"TimestampNanosecondUtc","value":1793232000123456789_u64}))).is_err());
    }
}

/// Read only a controller-published artifact in this capture's immutable prefix.
pub(crate) async fn performance_bytes(
    state: &Kubernetes,
    client: Client,
    namespace: &str,
    capture_uid: &str,
    reference: &prokrust_api::ArtifactReference,
) -> Result<Vec<u8>, ConnectError> {
    let reader = Reader::authorize(state, client, namespace, None).await?;
    let prefix = reader.workspace_uri(&format!("performance/{capture_uid}/"));
    if !reference.uri.starts_with(&prefix) {
        return Err(corrupt());
    }
    let reference = ArtifactReference {
        uri: reference.uri.clone(),
        digest: reference.digest.clone(),
        media_type: reference.media_type.clone(),
        size_bytes: u64::try_from(reference.size_bytes).map_err(|_| corrupt())?,
    };
    Ok(reader.read(&reference, 268_435_456).await?.to_vec())
}
