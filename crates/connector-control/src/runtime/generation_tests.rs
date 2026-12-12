use super::*;
use crate::registry::RuntimeRelease;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const INSTALLATION: &str = "test-installation";
const WORKSPACE: &str = "test-workspace";
const IMAGE: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const DESCRIPTOR: &str = "sha256:2222222222222222222222222222222222222222222222222222222222222222";

struct TestCertificates {
    ca: String,
    server: (String, String),
    planner: (String, String),
    other: (String, String),
}

fn certificates() -> &'static TestCertificates {
    use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
    static CERTIFICATES: std::sync::OnceLock<TestCertificates> = std::sync::OnceLock::new();
    CERTIFICATES.get_or_init(|| {
        let mut ca = CertificateParams::new(Vec::new()).unwrap();
        ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca.distinguished_name.push(DnType::CommonName, "Test CA");
        let pair = KeyPair::generate().unwrap();
        let certificate = ca.self_signed(&pair).unwrap().pem();
        let issuer = Issuer::new(ca, pair);
        let issue = |name: &str| {
            let mut params = CertificateParams::new(vec![name.to_owned()]).unwrap();
            params.distinguished_name.push(DnType::CommonName, name);
            let key = KeyPair::generate().unwrap();
            let cert = params.signed_by(&key, &issuer).unwrap();
            (cert.pem(), key.serialize_pem())
        };
        let identity = read(&object(), RuntimePurpose::ExistingWork)
            .unwrap()
            .identity;
        TestCertificates {
            ca: certificate,
            server: issue(&prokrust_connector_proto::runtime_server_name(&identity).unwrap()),
            planner: issue("planner.example.test"),
            other: issue("other.example.test"),
        }
    })
}

fn provider() -> Provider {
    Provider {
        id: "prokrust.ai/synthetic".into(),
        release: "1.0.0-rc.3".into(),
        major: 1,
        protocol_major: 1,
        enabled: true,
        tls_profile: "fixture".into(),
        display_name: "Synthetic".into(),
        connections: vec![],
        selectors: vec![],
        releases: BTreeMap::from([(
            "1.0.0-rc.3".into(),
            RuntimeRelease {
                descriptor_digest: DESCRIPTOR.into(),
                images: BTreeSet::from([IMAGE.into()]),
                capabilities: BTreeSet::from(["inspect".into()]),
                selectors: BTreeSet::from(["v1".into()]),
            },
        )]),
    }
}
fn object() -> DynamicObject {
    from(value())
}
fn read(object: &DynamicObject, purpose: RuntimePurpose) -> Result<PinnedRuntime, ConnectError> {
    PinnedRuntime::read(
        &provider(),
        "test-workspace",
        WORKSPACE,
        INSTALLATION,
        object,
        purpose,
    )
}
fn value() -> Value {
    let mut object = json!({
        "apiVersion": "sources.prokrust.ai/v1beta1", "kind": "SyntheticConnection",
        "metadata": {"name":"events", "namespace":"test-workspace", "uid":"connection",
            "generation":2, "deletionTimestamp":"2025-01-01T00:00:00Z"},
        "spec": {"seed":7,"partitions":1,"rowsPerPartition":4},
        "status": {
            "observedGeneration":1, "resolvedConfigRefs":[],
            "conditions":[
                {"type":"ConfigValid","status":"True","observedGeneration":2},
                {"type":"CredentialsValid","status":"True","observedGeneration":2},
                {"type":"RuntimeReady","status":"True","observedGeneration":2}
            ],
            "runtime":{
                "acceptsNewScans":false, "admissionEpoch":3,
                "deploymentUID":"deployment", "port":8443, "protocolMajor":1,
                "providerId":"prokrust.ai/synthetic","providerMajor":1, "readyReplicas":1,
                "releaseVersions":["1.0.0-rc.3"],"serviceName":"connector-connection","serviceUID":"service"
            }
        }
    });
    let encoded = canonical(&json!({
        "apiVersion":object["apiVersion"],"kind":object["kind"],"uid":object["metadata"]["uid"],
        "spec":object["spec"],"resolvedConfigRefs":[]
    }))
    .unwrap();
    object["status"]["configDigest"] = json!(crate::registry::digest(&encoded));
    object
}
fn from(value: Value) -> DynamicObject {
    serde_json::from_value(value).unwrap()
}

#[test]
fn deleting_existing_work_keeps_live_reconciled_generation_with_current_readiness() {
    let pinned = read(&object(), RuntimePurpose::ExistingWork).unwrap();
    assert_eq!(
        (
            pinned.object_generation,
            pinned.runtime_generation,
            pinned.admission_epoch
        ),
        (2, 1, 3)
    );
    assert!(read(&object(), RuntimePurpose::NewWork).is_err());
    let mut active = value();
    active["metadata"]
        .as_object_mut()
        .unwrap()
        .remove("deletionTimestamp");
    assert!(read(&from(active.clone()), RuntimePurpose::ExistingWork).is_err());
    active["metadata"]["generation"] = json!(1);
    active["status"]["conditions"][2]["observedGeneration"] = json!(1);
    active["status"]["runtime"]["acceptsNewScans"] = json!(true);
    assert!(read(&from(active.clone()), RuntimePurpose::ExistingWork).is_ok());
    assert!(read(&from(active), RuntimePurpose::NewWork).is_ok());
}

#[test]
fn deleting_generation_exception_preserves_identity_readiness_and_root_boundaries() {
    let cases: Vec<(&str, Vec<&str>, Value)> = vec![
        ("changed spec", vec!["spec", "seed"], json!(999)),
        (
            "changed refs",
            vec!["status", "resolvedConfigRefs"],
            json!([{"uid":"foreign"}]),
        ),
        ("changed UID", vec!["metadata", "uid"], json!("foreign")),
        (
            "negative reconciled",
            vec!["status", "observedGeneration"],
            json!(-1),
        ),
        (
            "zero reconciled",
            vec!["status", "observedGeneration"],
            json!(0),
        ),
        (
            "missing reconciled",
            vec!["status", "observedGeneration"],
            Value::Null,
        ),
        (
            "future reconciled",
            vec!["status", "observedGeneration"],
            json!(3),
        ),
        ("zero object", vec!["metadata", "generation"], json!(0)),
        (
            "missing object",
            vec!["metadata", "generation"],
            Value::Null,
        ),
        (
            "stale ready",
            vec!["status", "conditions", "2", "observedGeneration"],
            json!(1),
        ),
        (
            "not ready",
            vec!["status", "conditions", "2", "status"],
            json!("False"),
        ),
        (
            "no replicas",
            vec!["status", "runtime", "readyReplicas"],
            json!(0),
        ),
        (
            "wrong service",
            vec!["status", "runtime", "serviceName"],
            json!("foreign"),
        ),
        (
            "missing service UID",
            vec!["status", "runtime", "serviceUID"],
            json!(""),
        ),
        (
            "missing deployment UID",
            vec!["status", "runtime", "deploymentUID"],
            json!(""),
        ),
        (
            "unregistered release",
            vec!["status", "runtime", "releaseVersions"],
            json!(["99.0.0"]),
        ),
    ];
    for (name, path, replacement) in cases {
        let mut changed = value();
        let mut target = &mut changed;
        for segment in path {
            target = if target.is_array() {
                &mut target[segment.parse::<usize>().unwrap()]
            } else {
                &mut target[segment]
            };
        }
        *target = replacement;
        assert!(
            read(&from(changed), RuntimePurpose::ExistingWork).is_err(),
            "{name}"
        );
    }
}

fn info(pinned: &PinnedRuntime) -> RuntimeInfo {
    RuntimeInfo {
        identity: pinned.identity.clone().into(),
        observed_generation: 1,
        release_version: "1.0.0-rc.3".into(),
        image_digest: IMAGE.into(),
        descriptor_digest: DESCRIPTOR.into(),
        capabilities: vec!["inspect".into()],
        selector_schema_versions: vec!["v1".into()],
        admission_epoch: 3,
        accepts_new_scans: false,
        accepts_partitions: true,
        ..Default::default()
    }
}

// A real TLS endpoint requiring a certificate signed by the fixture CA. Its
// application role gate accepts only the exact fixture planner certificate.
// Production client certificate/name verification and GetRuntimeInfo decoding
// execute unchanged; no custom accept-all verifier or transport mock is used.
async fn endpoint(actual: RuntimeInfo) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let test = certificates();
    let mut roots = RootCertStore::empty();
    roots
        .add(
            CertificateDer::pem_slice_iter(test.ca.as_bytes())
                .next()
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    let crypto = Arc::new(rustls::crypto::ring::default_provider());
    let clients = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots),
        crypto.clone(),
    )
    .build()
    .unwrap();
    let config = rustls::ServerConfig::builder_with_provider(crypto)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(clients)
        .with_single_cert(
            CertificateDer::pem_slice_iter(test.server.0.as_bytes())
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
            PrivateKeyDer::from_pem_slice(test.server.1.as_bytes()).unwrap(),
        )
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let Ok(mut tls) = tokio_rustls::TlsAcceptor::from(Arc::new(config))
            .accept(socket)
            .await
        else {
            return;
        };
        let allowed = tls.get_ref().1.peer_certificates().unwrap()[0]
            == CertificateDer::pem_slice_iter(test.planner.0.as_bytes())
                .next()
                .unwrap()
                .unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            let count = tls.read(&mut buffer).await.unwrap_or(0);
            if count == 0 {
                return;
            }
            request.extend_from_slice(&buffer[..count]);
            if request.windows(4).any(|v| v == b"\r\n\r\n") {
                break;
            }
        }
        let (status, body) = if allowed {
            assert!(
                request
                    .starts_with(b"POST /prokrust.connector.v1.ConnectorService/GetRuntimeInfo ")
            );
            (
                "200 OK",
                serde_json::to_vec(&GetRuntimeInfoResponse {
                    runtime: actual.into(),
                    ..Default::default()
                })
                .unwrap(),
            )
        } else {
            ("403 Forbidden", br#"{"code":"permission_denied"}"#.to_vec())
        };
        let header = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        let _ = tls.write_all(header.as_bytes()).await;
        let _ = tls.write_all(&body).await;
        let _ = tls.shutdown().await;
    });
    (address, task)
}

async fn verify(
    actual: RuntimeInfo,
    generation: Option<i64>,
    purpose: RuntimePurpose,
    wrong_role: bool,
    identity: Option<ConnectionIdentity>,
) -> Result<RuntimeInfo, ConnectError> {
    let pinned = read(&object(), RuntimePurpose::ExistingWork).unwrap();
    let (address, server) = endpoint(actual).await;
    let identity = identity.unwrap_or_else(|| pinned.identity.clone());
    let test = certificates();
    let client = if wrong_role {
        &test.other
    } else {
        &test.planner
    };
    let rpc = Rpc::from_pem(
        &identity,
        address,
        test.ca.as_bytes(),
        client.0.as_bytes(),
        client.1.as_bytes(),
    )
    .unwrap();
    let result = rpc
        .verify(
            &provider(),
            &pinned,
            generation,
            IMAGE,
            Some("inspect"),
            Some("v1"),
            Duration::from_secs(3),
            purpose,
        )
        .await;
    // Invalid captured generation/purpose returns before opening a connection.
    server.abort();
    result
}

#[tokio::test]
async fn deleting_runtime_handshake_uses_pinned_generation_and_rejects_overrides() {
    let pinned = read(&object(), RuntimePurpose::ExistingWork).unwrap();
    assert_eq!(
        verify(
            info(&pinned),
            Some(2),
            RuntimePurpose::ExistingWork,
            false,
            None
        )
        .await
        .unwrap()
        .observed_generation,
        1
    );
    for generation in [None, Some(0), Some(1), Some(3)] {
        assert_eq!(
            verify(
                info(&pinned),
                generation,
                RuntimePurpose::ExistingWork,
                false,
                None
            )
            .await
            .unwrap_err()
            .code,
            ErrorCode::FailedPrecondition
        );
    }
    let mut accepting = info(&pinned);
    accepting.accepts_new_scans = true;
    assert_eq!(
        verify(accepting, Some(2), RuntimePurpose::NewWork, false, None)
            .await
            .unwrap_err()
            .code,
        ErrorCode::FailedPrecondition
    );
    for field in [
        "observedGeneration",
        "admissionEpoch",
        "identity",
        "imageDigest",
        "descriptorDigest",
        "releaseVersion",
        "capabilities",
        "selectorSchemaVersions",
    ] {
        let mut actual = serde_json::to_value(info(&pinned)).unwrap();
        actual[field] = match field {
            "observedGeneration" => json!("2"),
            "admissionEpoch" => json!("2"),
            "identity" => Value::Null,
            "capabilities" | "selectorSchemaVersions" => json!([]),
            _ => json!("foreign"),
        };
        let actual = serde_json::from_value(actual).unwrap();
        assert_eq!(
            verify(actual, Some(2), RuntimePurpose::ExistingWork, false, None)
                .await
                .unwrap_err()
                .code,
            ErrorCode::FailedPrecondition,
            "{field}"
        );
    }
    assert_eq!(
        verify(
            info(&pinned),
            Some(2),
            RuntimePurpose::ExistingWork,
            true,
            None
        )
        .await
        .unwrap_err()
        .code,
        ErrorCode::PermissionDenied
    );
    let mut other_identity = pinned.identity.clone();
    other_identity.workspace_namespace_uid = "foreign".into();
    assert!(
        verify(
            info(&pinned),
            Some(2),
            RuntimePurpose::ExistingWork,
            false,
            Some(other_identity)
        )
        .await
        .is_err()
    );
}
