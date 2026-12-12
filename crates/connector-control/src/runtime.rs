//! Verified Kubernetes routing and private mTLS transport for installed source runtimes.
use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use connectrpc::{ConnectError, ErrorCode};
use k8s_openapi::{
    api::{
        apps::v1::{Deployment, ReplicaSet},
        core::v1::{Pod, Service},
        discovery::v1::EndpointSlice,
    },
    apimachinery::pkg::apis::meta::v1::ObjectMeta,
};
use kube::{Api, Client, api::ListParams, core::DynamicObject};
use prokrust_connector_proto::prokrust::connector::v1::{
    ConnectionIdentity, GetRuntimeInfoRequest, GetRuntimeInfoResponse, ResourceRef, RuntimeInfo,
};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, Error as TlsError, RootCertStore,
    SignatureScheme,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
};
use serde::{Serialize, de::DeserializeOwned};

use crate::registry::{Provider, canonical, is_digest};

mod failure;

pub const MAX_MESSAGE: usize = 4 * 1024 * 1024;
const MAX_ENDPOINTS: usize = 256;
pub const SERVICE: &str = "prokrust.connector.v1.ConnectorService";

fn unavailable(message: &'static str) -> ConnectError {
    ConnectError::new(ErrorCode::Unavailable, message)
}

fn kube_error(error: kube::Error) -> ConnectError {
    match error {
        kube::Error::Api(error) if error.code == 404 => not_ready(),
        _ => unavailable("Connector endpoint inventory unavailable"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RuntimePurpose {
    NewWork,
    ExistingWork,
}

pub struct PinnedRuntime {
    pub identity: ConnectionIdentity,
    pub admission_epoch: u64,
    pub descriptor_digest: String,
    pub releases: Vec<String>,
    pub service: String,
    pub service_uid: String,
    pub port: u16,
    deployment_uid: String,
    object_generation: i64,
    runtime_generation: u64,
    purpose: RuntimePurpose,
}

impl PinnedRuntime {
    pub fn read(
        provider: &Provider,
        namespace: &str,
        workspace_uid: &str,
        installation_uid: &str,
        object: &DynamicObject,
        purpose: RuntimePurpose,
    ) -> Result<Self, ConnectError> {
        let status = &object.data["status"];
        let runtime = &status["runtime"];
        let generation = object
            .metadata
            .generation
            .filter(|value| *value > 0)
            .ok_or_else(not_ready)?;
        let reconciled_generation = status["observedGeneration"]
            .as_i64()
            .filter(|value| *value > 0 && *value <= generation)
            .ok_or_else(not_ready)?;
        // Deletion can advance metadata generation without changing immutable
        // source configuration. Accepted work must keep using the reconciled
        // runtime, while readiness still describes the current object below.
        let runtime_generation = if matches!(purpose, RuntimePurpose::ExistingWork)
            && object.metadata.deletion_timestamp.is_some()
        {
            reconciled_generation
        } else {
            generation
        };
        let ready = status["conditions"].as_array().is_some_and(|conditions| {
            conditions.iter().any(|condition| {
                condition["type"] == "RuntimeReady"
                    && condition["status"] == "True"
                    && condition["observedGeneration"].as_i64() == Some(generation)
            })
        });
        if (matches!(purpose, RuntimePurpose::NewWork)
            && (!provider.enabled || object.metadata.deletion_timestamp.is_some()))
            || reconciled_generation != runtime_generation
            || !ready
            || runtime["readyReplicas"].as_u64().unwrap_or(0) == 0
            || (matches!(purpose, RuntimePurpose::NewWork) && runtime["acceptsNewScans"] != true)
            || runtime["providerId"] != provider.id
            || runtime["providerMajor"].as_u64() != Some(u64::from(provider.major))
            || runtime["protocolMajor"].as_u64() != Some(u64::from(provider.protocol_major))
        {
            return Err(not_ready());
        }
        let config_digest = status["configDigest"]
            .as_str()
            .filter(|value| is_digest(value))
            .ok_or_else(not_ready)?;
        let types = object.types.as_ref().ok_or_else(not_ready)?;
        let connection = ResourceRef {
            api_version: types.api_version.clone(),
            kind: types.kind.clone(),
            namespace: namespace.into(),
            name: object.metadata.name.clone().ok_or_else(not_ready)?,
            uid: object.metadata.uid.clone().ok_or_else(not_ready)?,
            ..Default::default()
        };
        let dependencies = status["resolvedConfigRefs"]
            .as_array()
            .ok_or_else(not_ready)?;
        let encoded = canonical(&serde_json::json!({
            "apiVersion": connection.api_version,
            "kind": connection.kind,
            "uid": connection.uid,
            "spec": object.data["spec"],
            "resolvedConfigRefs": dependencies,
        }))?;
        if crate::registry::digest(&encoded) != config_digest {
            return Err(not_ready());
        }
        let service = format!("connector-{}", connection.uid);
        let port = runtime["port"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| *n == 8443)
            .ok_or_else(not_ready)?;
        if runtime["serviceName"] != service || !crate::registry::dns_label(&service) {
            return Err(not_ready());
        }
        let releases = runtime["releaseVersions"]
            .as_array()
            .ok_or_else(not_ready)?
            .iter()
            .map(|release| {
                release
                    .as_str()
                    .filter(|version| provider.releases.contains_key(*version))
                    .map(str::to_owned)
                    .ok_or_else(not_ready)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if releases.is_empty() || releases.len() > provider.releases.len() {
            return Err(not_ready());
        }
        Ok(Self {
            identity: ConnectionIdentity {
                installation_namespace_uid: installation_uid.into(),
                workspace_namespace_uid: workspace_uid.into(),
                connection: connection.into(),
                provider_id: provider.id.clone(),
                provider_major: provider.major,
                config_digest: config_digest.into(),
                ..Default::default()
            },
            admission_epoch: runtime["admissionEpoch"].as_u64().ok_or_else(not_ready)?,
            descriptor_digest: provider.releases[&provider.release]
                .descriptor_digest
                .clone(),
            releases,
            service,
            service_uid: runtime["serviceUID"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(not_ready)?
                .into(),
            port,
            object_generation: generation,
            runtime_generation: runtime_generation as u64,
            purpose,
            deployment_uid: runtime["deploymentUID"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(not_ready)?
                .into(),
        })
    }
}

pub fn not_ready() -> ConnectError {
    ConnectError::new(
        ErrorCode::FailedPrecondition,
        "Connection has no compatible ready runtime",
    )
}

fn same_scope(metadata: &ObjectMeta, identity: &ConnectionIdentity) -> bool {
    metadata.deletion_timestamp.is_none()
        && metadata.labels.as_ref().is_some_and(|labels| {
            [
                ("prokrust.ai/connector-uid", &identity.connection.uid),
                (
                    "prokrust.ai/connector-workspace-uid",
                    &identity.workspace_namespace_uid,
                ),
                (
                    "prokrust.ai/connector-installation-uid",
                    &identity.installation_namespace_uid,
                ),
            ]
            .iter()
            .all(|(key, value)| labels.get(*key) == Some(*value))
        })
}

fn owner_uid<'a>(
    metadata: &'a ObjectMeta,
    api_version: &str,
    kind: &str,
    name: Option<&str>,
) -> Option<(&'a str, &'a str)> {
    metadata
        .owner_references
        .as_ref()?
        .iter()
        .find(|owner| {
            owner.api_version == api_version
                && owner.kind == kind
                && owner.controller == Some(true)
                && name.is_none_or(|name| owner.name == name)
        })
        .map(|owner| (owner.name.as_str(), owner.uid.as_str()))
}

pub async fn resolve_endpoints(
    client: Client,
    pinned: &PinnedRuntime,
) -> Result<Vec<(SocketAddr, String)>, ConnectError> {
    let namespace = &pinned.identity.connection.namespace;
    let service_api = Api::<Service>::namespaced(client.clone(), namespace);
    let deployment_api = Api::<Deployment>::namespaced(client.clone(), namespace);
    let slice_api = Api::<EndpointSlice>::namespaced(client.clone(), namespace);
    let slice_params = ListParams::default()
        .labels(&format!("kubernetes.io/service-name={}", pinned.service))
        .limit(16);
    let (service, deployment, slices) = tokio::try_join!(
        service_api.get(&pinned.service),
        deployment_api.get(&pinned.service),
        slice_api.list(&slice_params),
    )
    .map_err(kube_error)?;
    if service.metadata.uid.as_deref() != Some(pinned.service_uid.as_str())
        || !same_scope(&service.metadata, &pinned.identity)
        || deployment.metadata.uid.as_deref() != Some(pinned.deployment_uid.as_str())
        || !same_scope(&deployment.metadata, &pinned.identity)
        || slices
            .metadata
            .continue_
            .as_ref()
            .is_some_and(|token| !token.is_empty())
        || service.spec.as_ref().is_none_or(|spec| {
            spec.type_.as_deref().unwrap_or("ClusterIP") != "ClusterIP"
                || spec.ports.as_ref().is_none_or(|ports| {
                    !ports.iter().any(|port| port.port == i32::from(pinned.port))
                })
        })
    {
        return Err(not_ready());
    }
    let mut endpoints = Vec::new();
    for slice in slices.items {
        let owned = owner_uid(&slice.metadata, "v1", "Service", Some(&pinned.service));
        if !owned.is_some_and(|(_, uid)| uid == pinned.service_uid)
            || slice.metadata.deletion_timestamp.is_some()
            || !matches!(slice.address_type.as_str(), "IPv4" | "IPv6")
            || slice
                .ports
                .as_ref()
                .is_none_or(|ports| !ports.iter().any(|p| p.port == Some(i32::from(pinned.port))))
        {
            return Err(not_ready());
        }
        for endpoint in slice.endpoints.unwrap_or_default() {
            if endpoint
                .conditions
                .as_ref()
                .is_none_or(|c| c.ready != Some(true) || c.terminating == Some(true))
            {
                continue;
            }
            let target = endpoint.target_ref.as_ref().ok_or_else(not_ready)?;
            let name = target
                .name
                .as_deref()
                .filter(|name| crate::registry::dns_label(name))
                .ok_or_else(not_ready)?;
            let uid = target
                .uid
                .as_deref()
                .filter(|uid| !uid.is_empty())
                .ok_or_else(not_ready)?;
            if target.kind.as_deref() != Some("Pod")
                || target.namespace.as_deref() != Some(namespace.as_str())
            {
                return Err(not_ready());
            }
            for address in endpoint.addresses {
                let address = address.parse::<IpAddr>().map_err(|_| not_ready())?;
                endpoints.push((address, name.to_owned(), uid.to_owned()));
            }
        }
    }
    if endpoints.is_empty() || endpoints.len() > MAX_ENDPOINTS {
        return Err(not_ready());
    }
    let mut verified = Vec::with_capacity(endpoints.len());
    for (ip, pod_name, pod_uid) in &endpoints {
        let pod = Api::<Pod>::namespaced(client.clone(), namespace)
            .get(pod_name)
            .await
            .map_err(kube_error)?;
        let (rs_name, rs_uid) =
            owner_uid(&pod.metadata, "apps/v1", "ReplicaSet", None).ok_or_else(not_ready)?;
        if pod.metadata.uid.as_ref() != Some(pod_uid)
            || !same_scope(&pod.metadata, &pinned.identity)
            || pod
                .status
                .as_ref()
                .and_then(|s| s.pod_ips.as_ref())
                .is_none_or(|ips| {
                    !ips.iter()
                        .any(|address| address.ip.parse::<IpAddr>().ok().as_ref() == Some(ip))
                })
        {
            return Err(not_ready());
        }
        let replica_set = Api::<ReplicaSet>::namespaced(client.clone(), namespace)
            .get(rs_name)
            .await
            .map_err(kube_error)?;
        if replica_set.metadata.uid.as_deref() != Some(rs_uid)
            || owner_uid(
                &replica_set.metadata,
                "apps/v1",
                "Deployment",
                Some(&pinned.service),
            )
            .is_none_or(|(_, uid)| Some(uid) != deployment.metadata.uid.as_deref())
        {
            return Err(not_ready());
        }
        let image = pod
            .spec
            .as_ref()
            .and_then(|spec| {
                spec.containers
                    .iter()
                    .find(|container| container.name == "runtime")
            })
            .and_then(|container| container.image.as_deref())
            .and_then(|image| image.rsplit_once('@').map(|(_, digest)| digest))
            .filter(|digest| is_digest(digest))
            .ok_or_else(not_ready)?;
        verified.push((SocketAddr::new(*ip, pinned.port), image.to_owned()));
    }
    verified.sort();
    verified.dedup();
    Ok(verified)
}

/// Select one replica for bounded interactive control calls.
pub async fn resolve_endpoint(
    client: Client,
    pinned: &PinnedRuntime,
) -> Result<(SocketAddr, String), ConnectError> {
    let endpoints = resolve_endpoints(client, pinned).await?;
    let mut random = [0; 8];
    getrandom::fill(&mut random)
        .map_err(|_| unavailable("Connector endpoint selection unavailable"))?;
    Ok(endpoints[(u64::from_ne_bytes(random) % endpoints.len() as u64) as usize].clone())
}

#[derive(Debug)]
struct ExactIdentity {
    verifier: Arc<WebPkiServerVerifier>,
    hostname: String,
}

impl ServerCertVerifier for ExactIdentity {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let result = self.verifier.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        )?;
        let certificate = webpki::EndEntityCert::try_from(end_entity)
            .map_err(|_| TlsError::InvalidCertificate(CertificateError::BadEncoding))?;
        if !certificate
            .valid_dns_names()
            .any(|name| name == self.hostname)
        {
            return Err(TlsError::InvalidCertificate(
                CertificateError::NotValidForName,
            ));
        }
        Ok(result)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.verifier.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.verifier.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.verifier.supported_verify_schemes()
    }
}

pub struct Rpc {
    pub client: reqwest::Client,
    pub origin: String,
}

impl Rpc {
    pub fn new(
        provider: &Provider,
        identity: &ConnectionIdentity,
        endpoint: SocketAddr,
    ) -> Result<Self, ConnectError> {
        let base = std::env::var_os("PROKRUST_CONNECTOR_TLS_DIR")
            .map(PathBuf::from)
            .ok_or_else(|| unavailable("Connector mTLS is not configured"))?;
        let profile = base.join(&provider.tls_profile);
        let read = |name| {
            std::fs::read(profile.join(name))
                .map_err(|_| unavailable("Connector TLS profile unavailable"))
        };
        if !crate::registry::dns_label(&identity.workspace_namespace_uid) {
            return Err(not_ready());
        }
        let workspace = profile.join(&identity.workspace_namespace_uid);
        let read_identity = |name| {
            std::fs::read(workspace.join(name))
                .map_err(|_| unavailable("Workspace connector TLS identity unavailable"))
        };
        Self::from_pem(
            identity,
            endpoint,
            &read("ca.crt")?,
            &read_identity("tls.crt")?,
            &read_identity("tls.key")?,
        )
    }

    pub fn from_pem(
        identity: &ConnectionIdentity,
        endpoint: SocketAddr,
        ca_pem: &[u8],
        client_certificate_pem: &[u8],
        client_key_pem: &[u8],
    ) -> Result<Self, ConnectError> {
        let hostname =
            prokrust_connector_proto::runtime_server_name(identity).map_err(|_| not_ready())?;
        let certificates = |bytes: &[u8]| {
            CertificateDer::pem_slice_iter(bytes)
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .filter(|certificates| !certificates.is_empty())
                .ok_or_else(|| unavailable("Connector TLS certificate bundle is invalid"))
        };
        let chain = certificates(client_certificate_pem)?;
        let key = PrivateKeyDer::from_pem_slice(client_key_pem)
            .map_err(|_| unavailable("Connector TLS key is invalid"))?;
        let mut roots = RootCertStore::empty();
        for root in certificates(ca_pem)? {
            roots
                .add(root)
                .map_err(|_| unavailable("Connector TLS trust bundle is invalid"))?;
        }
        let crypto = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), crypto.clone())
            .build()
            .map_err(|_| unavailable("Connector TLS verifier is invalid"))?;
        let mut tls = ClientConfig::builder_with_provider(crypto)
            .with_safe_default_protocol_versions()
            .map_err(|_| unavailable("Connector TLS protocol is unavailable"))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(ExactIdentity {
                verifier,
                hostname: hostname.clone(),
            }))
            .with_client_auth_cert(chain, key)
            .map_err(|_| unavailable("Connector TLS client identity is invalid"))?;
        tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        let builder = reqwest::Client::builder()
            .use_preconfigured_tls(tls)
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve(&hostname, endpoint);
        let client = builder
            .build()
            .map_err(|_| unavailable("Connector TLS client unavailable"))?;
        Ok(Self {
            client,
            origin: format!("https://{hostname}:{}", endpoint.port()),
        })
    }

    pub async fn unary<I: Serialize, O: DeserializeOwned>(
        &self,
        method: &'static str,
        input: &I,
        timeout: Duration,
    ) -> Result<O, ConnectError> {
        let mut response = self
            .client
            .post(format!("{}/{SERVICE}/{method}", self.origin))
            .header("Connect-Protocol-Version", "1")
            .header("Connect-Timeout-Ms", timeout.as_millis().to_string())
            .timeout(timeout)
            .json(input)
            .send()
            .await
            .map_err(transport_error)?;
        if response
            .content_length()
            .is_some_and(|size| size > MAX_MESSAGE as u64)
        {
            return Err(ConnectError::new(
                ErrorCode::ResourceExhausted,
                "Connector response exceeds 4 MiB",
            ));
        }
        let status = response.status();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            if bytes.len().saturating_add(chunk.len()) > MAX_MESSAGE {
                return Err(ConnectError::new(
                    ErrorCode::ResourceExhausted,
                    "Connector response exceeds 4 MiB",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        decode_unary_response(status.is_success(), &bytes)
    }

    /// Bounded Connect server stream. Compressed frames are not negotiated;
    /// terminal protocol errors retain their exact code and sanitized message.
    pub async fn server_stream<I: Serialize, O: DeserializeOwned>(
        &self,
        method: &'static str,
        input: &I,
        timeout: Duration,
    ) -> Result<Vec<O>, ConnectError> {
        let payload = serde_json::to_vec(input).map_err(|_| {
            ConnectError::new(ErrorCode::InvalidArgument, "Invalid connector request")
        })?;
        if payload.len() > MAX_MESSAGE {
            return Err(ConnectError::new(
                ErrorCode::ResourceExhausted,
                "Connector request exceeds 4 MiB",
            ));
        }
        let mut body = vec![0];
        body.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        body.extend_from_slice(&payload);
        let mut response = self
            .client
            .post(format!("{}/{SERVICE}/{method}", self.origin))
            .header("Content-Type", "application/connect+json")
            .header("Connect-Protocol-Version", "1")
            .header("Connect-Timeout-Ms", timeout.as_millis().to_string())
            .timeout(timeout)
            .body(body)
            .send()
            .await
            .map_err(transport_error)?;
        let success = response.status().is_success();
        if success
            && response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_none_or(|v| v.split(';').next() != Some("application/connect+json"))
        {
            return Err(ConnectError::new(
                ErrorCode::DataLoss,
                "Invalid connector stream content type",
            ));
        }
        let mut wire = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            if wire.len().saturating_add(chunk.len()) > 4 * MAX_MESSAGE {
                return Err(ConnectError::new(
                    ErrorCode::ResourceExhausted,
                    "Connector stream exceeds metadata limit",
                ));
            }
            wire.extend_from_slice(&chunk);
        }
        if !success {
            return decode_unary_response(false, &wire);
        }
        decode_stream(&wire)
    }

    /// Read and verify the selected replica before sending source requests.
    #[allow(clippy::too_many_arguments)]
    pub async fn verify(
        &self,
        provider: &Provider,
        pinned: &PinnedRuntime,
        generation: Option<i64>,
        image: &str,
        action: Option<&str>,
        schema: Option<&str>,
        timeout: Duration,
        purpose: RuntimePurpose,
    ) -> Result<RuntimeInfo, ConnectError> {
        // Callers cannot substitute a different object generation or purpose
        // after admission. The authenticated runtime uses the private config
        // generation captured by PinnedRuntime::read, never a caller override.
        if generation != Some(pinned.object_generation) || purpose != pinned.purpose {
            return Err(not_ready());
        }
        let info: GetRuntimeInfoResponse = self
            .unary(
                "GetRuntimeInfo",
                &GetRuntimeInfoRequest {
                    expected: pinned.identity.clone().into(),
                    ..Default::default()
                },
                timeout,
            )
            .await?;
        let actual = info.runtime.as_option().ok_or_else(not_ready)?;
        let release = provider
            .releases
            .get(&actual.release_version)
            .ok_or_else(not_ready)?;
        if actual.identity.as_option() != Some(&pinned.identity)
            || actual.observed_generation != pinned.runtime_generation
            || !pinned.releases.contains(&actual.release_version)
            || actual.image_digest != image
            || !release.images.contains(image)
            || actual.descriptor_digest != release.descriptor_digest
            || actual.admission_epoch != pinned.admission_epoch
            || (matches!(purpose, RuntimePurpose::NewWork) && !actual.accepts_new_scans)
            || action.is_some_and(|action| !actual.capabilities.iter().any(|c| c == action))
            || schema
                .is_some_and(|schema| !actual.selector_schema_versions.iter().any(|v| v == schema))
        {
            return Err(not_ready());
        }
        Ok(actual.clone())
    }
}

fn decode_unary_response<O: DeserializeOwned>(
    success: bool,
    bytes: &[u8],
) -> Result<O, ConnectError> {
    if success {
        return serde_json::from_slice(bytes).map_err(|_| {
            ConnectError::new(
                ErrorCode::DataLoss,
                "Connector returned an invalid response",
            )
        });
    }
    let error: ConnectError = serde_json::from_slice(bytes).map_err(|_| {
        ConnectError::new(
            ErrorCode::DataLoss,
            "Connector returned an invalid error response",
        )
    })?;
    // Preserve the protocol's retry classification, but never expose arbitrary
    // provider error text, which can contain credentials or signed source URLs.
    let message = match error.code {
        ErrorCode::DataLoss => "Connector reported corrupt source or artifact data",
        ErrorCode::PermissionDenied | ErrorCode::Unauthenticated => {
            "Connector source authentication failed"
        }
        ErrorCode::InvalidArgument => "Connector rejected source input",
        ErrorCode::NotFound => "Connector source was not found",
        ErrorCode::ResourceExhausted => "Connector request budget exhausted",
        ErrorCode::DeadlineExceeded => "Connector request deadline exceeded",
        ErrorCode::Unavailable => "Connector is temporarily unavailable",
        _ => "Connector request failed",
    };
    Err(failure::sanitize(error, message))
}

fn transport_error(error: reqwest::Error) -> ConnectError {
    if error.is_timeout() {
        ConnectError::new(
            ErrorCode::DeadlineExceeded,
            "Connector request deadline exceeded",
        )
    } else {
        unavailable("Connector transport unavailable")
    }
}

fn decode_stream<O: DeserializeOwned>(mut wire: &[u8]) -> Result<Vec<O>, ConnectError> {
    let invalid = || ConnectError::new(ErrorCode::DataLoss, "Invalid connector stream framing");
    let mut messages = Vec::new();
    while !wire.is_empty() {
        if wire.len() < 5 {
            return Err(invalid());
        }
        let flag = wire[0];
        let length = u32::from_be_bytes(wire[1..5].try_into().map_err(|_| invalid())?) as usize;
        if length > MAX_MESSAGE || wire.len() < 5 + length {
            return Err(invalid());
        }
        let payload = &wire[5..5 + length];
        wire = &wire[5 + length..];
        match flag {
            0 if messages.len() < 4096 => {
                messages.push(serde_json::from_slice(payload).map_err(|_| invalid())?)
            }
            2 if wire.is_empty() => {
                let terminal: serde_json::Value =
                    serde_json::from_slice(payload).map_err(|_| invalid())?;
                if !terminal.is_object() {
                    return Err(invalid());
                }
                if let Some(error) = terminal.get("error").filter(|error| !error.is_null()) {
                    return decode_unary_response(
                        false,
                        &serde_json::to_vec(error).map_err(|_| invalid())?,
                    );
                }
                return Ok(messages);
            }
            _ => return Err(invalid()),
        }
    }
    Err(invalid())
}

#[cfg(test)]
mod response_tests {
    use super::*;
    use serde_json::Value;
    #[test]
    fn permanent_corruption_remains_permanent_and_text_is_sanitized() {
        let error = decode_unary_response::<Value>(
            false,
            br#"{"code":"data_loss","message":"secret source URL"}"#,
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::DataLoss);
        assert!(!error.message.unwrap().contains("secret"));
        assert_eq!(
            decode_unary_response::<GetRuntimeInfoResponse>(true, b"not-json")
                .unwrap_err()
                .code,
            ErrorCode::DataLoss
        );
        assert_eq!(
            decode_unary_response::<Value>(false, br#"{"code":"unavailable"}"#)
                .unwrap_err()
                .code,
            ErrorCode::Unavailable
        );
    }
    #[test]
    fn streaming_requires_terminal_frame_and_preserves_permanent_error() {
        fn frame(flag: u8, body: &[u8]) -> Vec<u8> {
            let mut wire = vec![flag];
            wire.extend_from_slice(&(body.len() as u32).to_be_bytes());
            wire.extend_from_slice(body);
            wire
        }
        let message = frame(0, br#"{"ok":true}"#);
        assert_eq!(
            decode_stream::<Value>(&message).unwrap_err().code,
            ErrorCode::DataLoss
        );
        let mut valid = message.clone();
        valid.extend(frame(2, b"{}"));
        assert_eq!(
            decode_stream::<Value>(&valid).unwrap(),
            vec![serde_json::json!({"ok":true})]
        );
        valid.push(0);
        assert!(decode_stream::<Value>(&valid).is_err());
        let error = frame(
            2,
            br#"{"error":{"code":"data_loss","message":"source secret"}}"#,
        );
        let result = decode_stream::<Value>(&error).unwrap_err();
        assert_eq!(result.code, ErrorCode::DataLoss);
        assert!(!result.message.unwrap().contains("secret"));
        let compressed = frame(1, b"{}");
        assert!(decode_stream::<Value>(&compressed).is_err());
    }
}

#[cfg(test)]
mod generation_tests;
