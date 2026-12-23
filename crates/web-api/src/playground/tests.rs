use super::*;
use axum::{body::Body, http::HeaderMap, routing::get};
use kserve::tests::{ENTITY, GRAPH, MODEL, NS, PURCHASE, metadata, revision, row, serve};
use std::{
    net::SocketAddr,
    sync::atomic::{AtomicUsize, Ordering},
};

tokio::task_local! {pub(super) static PREDICTOR: SocketAddr;}

fn target() -> Value {
    json!({"namespace":"test","name":"demo","uid":"original","revisionDigest":MODEL})
}

fn endpoint() -> Value {
    json!({"apiVersion":"ml.prokrust.ai/v1beta1","kind":"InferenceEndpoint",
        "metadata":{"name":"demo","uid":"original","namespace":"test","generation":1},
        "spec":{"modelSource":{"kind":"Model","name":"example"},
            "graphSnapshotSource":{"kind":"GraphSnapshot","name":"example"},
            "deploymentMode":"Standard","replicas":{"min":1,"max":1},"resources":{"requests":{"cpu":"1","memory":"1Gi"},"limits":{"cpu":"1","memory":"1Gi"}},
            "maxBatchSize":1,"timeoutSeconds":30,
            "requestContext":{"tables":[{"alias":"invoice_lines","maxRows":1}],"maxBytes":256}},
        "status":{"observedGeneration":1,"phase":"Ready","conditions":[{"type":"Ready","status":"True",
            "reason":"Ready","message":"Ready","lastTransitionTime":"2026-01-01T00:00:00Z","observedGeneration":1}],
            "inferenceServiceRef":{"name":"demo","uid":"child","apiVersion":"serving.kserve.io/v1beta1",
            "kind":"InferenceService","executionDigest":MODEL},
            "availableRevisionDigest":MODEL,"desiredRevisionDigest":MODEL,"loadedModelDigest":MODEL,"loadedGraphDigest":GRAPH}})
}

#[test]
fn checks_generation_child_and_revision() {
    let input = serde_json::from_value(target()).unwrap();
    let check = |v| ready(&serde_json::from_value(v).unwrap(), &input).is_ok();
    assert!(check(endpoint()));
    for (path, value) in [
        ("/metadata/uid", json!("replacement")),
        ("/metadata/generation", json!(2)),
        ("/status/conditions/0/status", json!("False")),
        ("/status/conditions/0/observedGeneration", json!(0)),
        ("/status/phase", json!("Updating")),
        ("/status/inferenceServiceRef/name", json!("different")),
        ("/status/inferenceServiceRef/executionDigest", json!(GRAPH)),
        ("/status/availableRevisionDigest", json!(GRAPH)),
        ("/status/loadedGraphDigest", Value::Null),
    ] {
        let mut v = endpoint();
        *v.pointer_mut(path).unwrap() = value;
        assert!(!check(v), "{path}");
    }
}

#[test]
fn events_are_bounded_before_inference() {
    let policy = serde_json::from_value(endpoint()["spec"]["requestContext"].clone()).unwrap();
    validate_context(PURCHASE, &policy).unwrap();
    for raw in [
        "",
        "null",
        "{}",
        "[]",
        r#"{"x":[{"id":1}]}"#,
        r#"{"invoice_lines":[]}"#,
        r#"{"invoice_lines":[{}]}"#,
        r#"{"invoice_lines":[true]}"#,
    ] {
        assert_eq!(
            validate_context(raw, &policy).unwrap_err().code,
            INVALID.code
        );
    }
    for raw in [&"x".repeat(257), r#"{"invoice_lines":[{"id":1},{"id":2}]}"#] {
        assert_eq!(validate_context(raw, &policy).unwrap_err().code, LIMIT.code);
    }
}

fn request(body: Value, token: &str) -> Request {
    let mut req = Request::builder()
        .method("POST")
        .header("content-type", "application/json");
    if !token.is_empty() {
        req = req.header("authorization", format!("Bearer {token}"));
    }
    req.body(Body::from(body.to_string())).unwrap()
}

async fn server(reads: Arc<AtomicUsize>) -> Playground {
    let port=serve(Router::new()
        .route("/apis/authorization.k8s.io/v1/selfsubjectaccessreviews", post(|headers:HeaderMap,Json(data):Json<Value>|async move{
            let attr=&data["spec"]["resourceAttributes"];
            assert_eq!(attr["group"],"ml.prokrust.ai");
            assert_eq!(attr["resource"],"inferenceendpoints");
            assert_eq!(attr["verb"],"predict");
            assert_eq!(attr["namespace"],"test");
            assert_eq!(attr["name"],"demo");
            let allowed=headers["authorization"]=="Bearer caller";
            Json(json!({"status":{"allowed":allowed}}))
        }))
        .route("/api/v1/namespaces/{name}",get(|axum::extract::Path(name):axum::extract::Path<String>|async move{
            Json(json!({"metadata":{"name":name,"uid":"current","labels":{"prokrust.ai/installation":"system"},
              "annotations":{"prokrust.ai/enrollment-phase":"Ready","prokrust.ai/enrollment-uid":"current","prokrust.ai/enrollment-installation":"system"}}}))
        }))
        .route("/apis/ml.prokrust.ai/v1beta1/namespaces/test/inferenceendpoints/demo",get(move |headers:HeaderMap|{
            let reads=reads.clone();
            async move{
                assert_eq!(headers["authorization"],"Bearer caller");
                reads.fetch_add(1,Ordering::SeqCst);
                Json(endpoint())
            }
        }))).await;
    let mut config = kube::Config::new(format!("http://127.0.0.1:{port}").parse().unwrap());
    config.default_namespace = "system".into();
    Playground {
        kube: Arc::new(Kubernetes::new(config)),
        slots: Semaphore::new(1),
    }
}

#[tokio::test]
async fn rejects_bad_identity_unauthorized_callers_and_overload() {
    let reads = Arc::new(AtomicUsize::new(0));
    let state = server(reads.clone()).await;
    let status = async |req| handle(&state, req, false).await.status().as_u16();
    assert_eq!(status(request(target(), "")).await, 401);
    assert_eq!(status(request(target(), "reader")).await, 403);
    for (key, value) in [
        ("name", "demo.evil"),
        ("namespace", "a/b"),
        ("url", "http://other/"),
        ("entityId", "1"),
    ] {
        let mut v = target();
        v[key] = json!(value);
        assert_eq!(status(request(v, "caller")).await, 400);
    }
    for (ns, uid) in [("wrong", "current"), ("test", "wrong")] {
        let mut req = request(target(), "caller");
        req.extensions_mut().insert(CallerPrincipal {
            issuer: "a".into(),
            subject: "b".into(),
            namespace: ns.into(),
            namespace_uid: uid.into(),
        });
        assert_eq!(status(req).await, 403);
    }
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    let mut stale = target();
    stale["uid"] = json!("other");
    assert_eq!(status(request(stale, "caller")).await, 409);
    let _busy = state.slots.acquire().await.unwrap();
    assert_eq!(status(request(target(), "caller")).await, 429);
}

#[tokio::test]
async fn checked_route_runs_one_baseline_or_a_matched_pair() {
    let reads = Arc::new(AtomicUsize::new(0));
    let state = server(reads.clone()).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let port=serve(Router::new()
        .route("/v2/models/demo",get(||async{Json(metadata())}))
        .route("/v2/models/demo/infer",post(move |headers:HeaderMap,Json(data):Json<Value>|{
            let count=count.clone();
            async move {
                assert!(!headers.contains_key("authorization"));
                let n=count.fetch_add(1,Ordering::SeqCst);
                let inputs=&data["inputs"];
                assert_eq!(inputs[0]["data"][0],ENTITY);
                assert_eq!(inputs[1]["data"][0],NS);
                let mut result=row();
                if n==2 {
                    assert_eq!(inputs[2]["data"][0],PURCHASE);
                    result["prediction"]["value"][0]["score"]=json!(0.9);
                } else {
                    assert_eq!(inputs.as_array().unwrap().len(),2);
                }
                Json(json!({"id":data["id"],"model_name":"demo","model_version":"prokrust.model/v2","parameters":revision(),
                    "outputs":[{"name":"predictions","shape":[1],"datatype":"BYTES","data":[result.to_string()]}]}))
            }
        }))).await;
    PREDICTOR
        .scope(SocketAddr::from(([127, 0, 0, 1], port)), async {
            let call = async |v: Value, predict| {
                let response = handle(&state, request(v, "caller"), predict).await;
                assert_eq!(response.headers()["cache-control"], "no-store");
                assert_eq!(response.status(), StatusCode::OK);
                let bytes = axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap();
                serde_json::from_slice::<Value>(&bytes).unwrap()
            };
            let meta = call(target(), false).await;
            assert_eq!(meta["tables"][0]["alias"], "invoice_lines");
            assert_eq!(meta["completeThroughNs"], NS);
            let mut v = target();
            v["entityId"] = json!(ENTITY);
            v["timestampNs"] = json!(NS);
            let baseline = call(v.clone(), true).await;
            assert!(baseline.get("withEvent").is_none());
            v["context"] = json!(PURCHASE);
            let comparison = call(v, true).await;
            assert_eq!(comparison["baseline"], baseline["baseline"]);
            assert_ne!(comparison["baseline"], comparison["withEvent"]);
            assert_eq!(calls.load(Ordering::SeqCst), 3);
            assert_eq!(reads.load(Ordering::SeqCst), 5);
        })
        .await;
}
