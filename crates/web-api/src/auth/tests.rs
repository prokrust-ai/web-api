use super::*;
use axum::routing::post;
use futures::StreamExt;
use openidconnect::{
    Audience, PrivateSigningKey, StandardClaims, SubjectIdentifier,
    core::{
        CoreIdToken, CoreIdTokenClaims, CoreIdTokenVerifier, CoreJsonWebKeySet,
        CoreJwsSigningAlgorithm, CoreRsaPrivateSigningKey,
    },
};
use tower::ServiceExt;
fn provider() -> config::Provider {
    config::Provider {
        issuer: "https://issuer.example/".into(),
        client_id: "client".into(),
        client_secret_file: None,
        scopes: vec!["openid".into()],
        groups_claim: Some("groups".into()),
        claims: vec!["email_verified".into(), "department".into()],
    }
}
fn identity() -> Identity {
    normalize("p",&provider(),&json!({"iss":"https://issuer.example/","sub":"person","aud":"client","groups":["science"],"email":"person@example.test","email_verified":true})).unwrap()
}
#[test]
fn normalized_claims_are_provider_selected_typed_and_bounded() {
    let p = provider();
    let mut raw = json!({"iss":p.issuer,"sub":"person","aud":"client","email":"p@example.test","groups":["g","g"],"department":{"name":"science"},"not_exposed":"secret-profile","email_verified":false});
    let i = normalize("p", &p, &raw).unwrap();
    assert_eq!(i.groups, vec!["g"]);
    assert!(i.claims.get("not_exposed").is_none());
    assert_eq!(i.claims["email_verified"], false);
    raw["iss"] = json!("https://issuer.example");
    assert!(normalize("p", &p, &raw).is_err());
    raw["iss"] = json!(p.issuer);
    raw["azp"] = json!("other");
    assert!(normalize("p", &p, &raw).is_err());
    raw.as_object_mut().unwrap().remove("azp");
    raw["aud"] = json!(["client", "other"]);
    assert!(normalize("p", &p, &raw).is_err());
    raw["azp"] = json!("client");
    assert!(normalize("p", &p, &raw).is_ok());
    raw["groups"] = json!([1]);
    assert!(normalize("p", &p, &raw).is_err());
    raw.as_object_mut().unwrap().remove("groups");
    assert!(normalize("p", &p, &raw).unwrap().groups.is_empty());
    raw["email"] = json!(false);
    assert!(normalize("p", &p, &raw).is_err());
}
#[test]
fn signature_issuer_audience_nonce_and_time_are_required() {
    use rsa::pkcs1::EncodeRsaPrivateKey;
    let ephemeral = rsa::RsaPrivateKey::new(&mut rand::thread_rng(), 2048)
        .unwrap()
        .to_pkcs1_pem(rsa::pkcs1::LineEnding::LF)
        .unwrap();
    let key = CoreRsaPrivateSigningKey::from_pem(&ephemeral, None).unwrap();
    let p = provider();
    let time = chrono::Utc::now();
    let claims = CoreIdTokenClaims::new(
        IssuerUrl::new(p.issuer.clone()).unwrap(),
        vec![Audience::new(p.client_id.clone())],
        time + chrono::Duration::seconds(600),
        time,
        StandardClaims::new(SubjectIdentifier::new("person".into())),
        Default::default(),
    )
    .set_nonce(Some(Nonce::new("nonce".into())))
    .set_auth_time(Some(time));
    let sign = |claims| {
        CoreIdToken::new(
            claims,
            &key,
            CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
            None,
            None,
        )
        .unwrap()
    };
    let verifier = || {
        CoreIdTokenVerifier::new_public_client(
            ClientId::new(p.client_id.clone()),
            IssuerUrl::new(p.issuer.clone()).unwrap(),
            CoreJsonWebKeySet::new(vec![key.as_verification_key()]),
        )
    };
    let check = |token: &CoreIdToken, nonce: &str| {
        validate_token("p", &p, token, verifier(), nonce.into(), now())
    };
    let valid = sign(claims.clone());
    assert!(check(&valid, "nonce").is_ok());
    assert!(check(&valid, "wrong").is_err());
    assert!(
        check(
            &sign(
                claims
                    .clone()
                    .set_issuer(IssuerUrl::new("https://wrong.example/".into()).unwrap())
            ),
            "nonce"
        )
        .is_err()
    );
    assert!(
        check(
            &sign(
                claims
                    .clone()
                    .set_audiences(vec![Audience::new("other".into())])
            ),
            "nonce"
        )
        .is_err()
    );
    assert!(
        check(
            &sign(
                claims
                    .clone()
                    .set_expiration(time - chrono::Duration::seconds(1))
            ),
            "nonce"
        )
        .is_err()
    );
    assert!(check(&sign(claims.clone().set_auth_time(None)), "nonce").is_err());
    assert!(
        check(
            &sign(claims.set_auth_time(Some(time - chrono::Duration::hours(1)))),
            "nonce"
        )
        .is_err()
    );
    let mut encoded = valid.to_string().into_bytes();
    let index = encoded.len() - 12;
    encoded[index] = if encoded[index] == b'A' { b'B' } else { b'A' };
    let invalid: CoreIdToken = String::from_utf8(encoded).unwrap().parse().unwrap();
    assert!(check(&invalid, "nonce").is_err());
}
#[test]
fn duplicate_cookie_fields_and_csrf_are_rejected() {
    let mut headers = HeaderMap::new();
    let id = "a".repeat(64);
    headers.append(
        header::COOKIE,
        HeaderValue::from_str(&format!("{COOKIE}={id}")).unwrap(),
    );
    assert_eq!(cookie(&headers, COOKIE), Some(id.as_str()));
    headers.append(
        header::COOKIE,
        HeaderValue::from_str(&format!("{COOKIE}={id}")).unwrap(),
    );
    assert!(cookie(&headers, COOKIE).is_none());
}
#[derive(Clone)]
struct Mock {
    provider: String,
    target: String,
    rule: String,
    uid: String,
    phase: String,
    title: Option<String>,
}
async fn fixture(url: &str) -> (Arc<Auth>, Arc<Mutex<Mock>>, tokio::task::JoinHandle<()>) {
    let state = Arc::new(Mutex::new(Mock {
        provider: "p".into(),
        target: "reader".into(),
        rule: "subject == 'person'".into(),
        uid: "sa-1".into(),
        phase: "Ready".into(),
        title: None,
    }));
    let ns_state = state.clone();
    let binding_state = state.clone();
    let sa_state = state.clone();
    let mock=Router::new()
        .route("/api/v1/namespaces/team",get(move || {
            let state = ns_state.clone();
            async move {
                let state = state.lock().unwrap();
                let mut annotations = json!({
                    "prokrust.ai/enrollment-phase":state.phase, "prokrust.ai/enrollment-uid":"ns-1",
                    "prokrust.ai/enrollment-installation":"system"
                });
                if let Some(title) = &state.title {
                    annotations["prokrust.ai/title"] = json!(title);
                }
                Json(json!({"apiVersion":"v1","kind":"Namespace","metadata":{"name":"team","uid":"ns-1",
                    "labels":{"prokrust.ai/installation":"system"},"annotations":annotations}}))
            }
        }))
        .route("/apis/platform.prokrust.ai/v1beta1/namespaces/team/prokrustaccessbindings",get(move||{let s=binding_state.clone();async move {let current=s.lock().unwrap().clone();let rule=current.rule;Json(json!({"apiVersion":"platform.prokrust.ai/v1beta1","kind":"ProkrustAccessBindingList","metadata":{},"items":[{"apiVersion":"platform.prokrust.ai/v1beta1","kind":"ProkrustAccessBinding","metadata":{"name":"reader","namespace":"team","uid":"binding-1"},"spec":{"providerRef":current.provider,"serviceAccountRef":{"name":current.target},"rule":rule}}]}))}}))
        .route("/api/v1/namespaces/team/serviceaccounts/reader",get(move||{let s=sa_state.clone();async move {let uid=s.lock().unwrap().uid.clone();Json(json!({"apiVersion":"v1","kind":"ServiceAccount","metadata":{"name":"reader","namespace":"team","uid":uid}}))}}))
        .route("/api/v1/namespaces/team/configmaps/data",get(|headers:HeaderMap|async move {
            assert_eq!(headers.get("impersonate-user").unwrap(),"system:serviceaccount:team:reader");assert!(headers.get("impersonate-group").is_none());
            Json(json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"data","namespace":"team"}}))
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let config = config::Config {
        revision: 1,
        installation_namespace: "system".into(),
        redis_url_file: "unused".into(),
        artifact_host: None,
        oidc: config::Oidc {
            providers: BTreeMap::from([("p".into(), provider())]),
        },
        installation_grants: vec![],
        targets: vec![config::Target {
            namespace: "team".into(),
            service_account: "reader".into(),
            installation_reports: false,
            installation_activation: false,
        }],
    };
    let broker_config = kube::Config::new(format!("http://{address}").parse().unwrap());
    let auth = Auth {
        installation_policy: Arc::new(installation::Policy::compile(&config).unwrap()),
        config: Arc::new(config),
        origin: "https://ui.example.test".into(),
        digest: "config-one".into(),
        secrets: Arc::new(BTreeMap::new()),
        store: store::Store::new(url, &format!("test-{}", random().unwrap())).unwrap(),
        broker: crate::kubernetes::client_from_config(broker_config.clone()).unwrap(),
        broker_config,
        programs: Arc::new(Mutex::new(HashMap::new())),
    };
    (Arc::new(auth), state, task)
}
fn app(auth: Arc<Auth>) -> Router {
    Router::new().route("/auth/session",get(restore).delete(logout)).with_state(auth.clone())
        .route("/prokrust.test/Read",post(|request:Request|async move {
            // Exercise the same RequestContext extension boundary as Connect handlers.
            let config=kube::Config::new("http://unusable.invalid".parse().unwrap());
            let kube=crate::kubernetes::Kubernetes::new(config);
            let ctx=connectrpc::RequestContext::new(request.headers().clone()).with_extensions(request.extensions().clone());
            let client=kube.client(&ctx).unwrap();
            match kube::Api::<k8s_openapi::api::core::v1::ConfigMap>::namespaced(client,"team").get("data").await {Ok(_)=>StatusCode::OK,Err(_)=>StatusCode::FORBIDDEN}
        }))
        .route("/prokrust.test/Stream",post(||async {axum::body::Body::from_stream(async_stream::stream!{yield Ok::<_,std::io::Error>(axum::body::Bytes::from_static(b"first"));std::future::pending::<()>().await;})}))
        .layer(middleware::from_fn_with_state(auth,authenticate))
}
fn request(method: &str, path: &str, id: &str, context: &str) -> Request {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, format!("{COOKIE}={id}"))
        .header(header::ORIGIN, "https://ui.example.test")
        .header("x-prokrust-csrf", "1")
        .header("x-prokrust-context", context)
        .body(axum::body::Body::empty())
        .unwrap()
}
#[tokio::test]
async fn workspace_title_is_optional_and_does_not_change_oidc_context_identity() {
    let (auth, state, server) = fixture("redis://:unused@127.0.0.1:1/").await;
    let original = auth.contexts(&identity()).await.unwrap().remove(0);
    assert!(
        serde_json::to_value(&original)
            .unwrap()
            .get("workspace_title")
            .is_none()
    );
    for (annotation, expected) in [
        ("  Sales analytics  ", Some("Sales analytics")),
        ("  ", None),
        ("Sales\nanalytics", Some("Sales\nanalytics")),
    ] {
        state.lock().unwrap().title = Some(annotation.to_owned());
        let context = auth.contexts(&identity()).await.unwrap().remove(0);
        assert_eq!(context.workspace_title.as_deref(), expected);
        assert_eq!(context.id, original.id);
        assert_eq!(context.namespace, original.namespace);
        assert_eq!(context.display_name, original.display_name);
    }
    let long_title = "Display title ".repeat(48) + "distinct suffix";
    state.lock().unwrap().title = Some(long_title.clone());
    assert_eq!(
        auth.contexts(&identity()).await.unwrap()[0]
            .workspace_title
            .as_ref(),
        Some(&long_title)
    );
    state.lock().unwrap().rule = "false".into();
    assert!(auth.contexts(&identity()).await.unwrap().is_empty());
    server.abort();
}
#[tokio::test]
#[ignore = "requires PROKRUST_TEST_REDIS_URL pointing to an isolated authenticated Redis"]
async fn redis_two_instances_restart_atomic_login_logout_policy_and_stream_revocation() {
    let url = std::env::var("PROKRUST_TEST_REDIS_URL").expect("Redis test URL");
    let (first, state, kube_task) = fixture(&url).await;
    first.current().await.unwrap();
    let id = random().unwrap();
    let session = Session {
        identity: identity(),
        expires: now() + 600,
        digest: first.digest.clone(),
    };
    first
        .store
        .put("session", &id, &session, 600)
        .await
        .unwrap();
    // Independently constructed store, same Redis keyspace; survives dropping process-local caches.
    let rotated = random().unwrap();
    first
        .store
        .replace_session(&rotated, Some(&id), &session, 600)
        .await
        .unwrap();
    assert!(
        first
            .store
            .get::<Session>("session", &id, false)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        first
            .store
            .get::<Session>("session", &rotated, false)
            .await
            .unwrap()
            .is_some()
    );
    first
        .store
        .replace_session(&id, Some(&rotated), &session, 600)
        .await
        .unwrap();
    let second = Arc::new(Auth {
        programs: Arc::new(Mutex::new(HashMap::new())),
        ..(*first).clone()
    });
    let contexts = second.contexts(&identity()).await.unwrap();
    assert_eq!(contexts.len(), 1);
    let context = contexts[0].id.clone();
    assert_eq!(
        app(second.clone())
            .oneshot(request("POST", "/prokrust.test/Read", &id, &context))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let mut bad = request("POST", "/prokrust.test/Read", &id, &context);
    bad.headers_mut().remove("x-prokrust-csrf");
    assert_eq!(
        app(first.clone()).oneshot(bad).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app(second.clone())
            .oneshot(request("POST", "/prokrust.test/Read", &id, &"f".repeat(64)))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let client = second
        .scoped_client(id.clone(), context.clone(), &contexts[0])
        .unwrap();
    assert!(
        kube::Api::<k8s_openapi::api::core::v1::ConfigMap>::namespaced(client, "other")
            .get("data")
            .await
            .is_err()
    );
    state.lock().unwrap().provider = "other-provider".into();
    assert!(second.contexts(&identity()).await.unwrap().is_empty());
    state.lock().unwrap().provider = "p".into();
    state.lock().unwrap().target = "controller".into();
    assert!(second.contexts(&identity()).await.unwrap().is_empty());
    state.lock().unwrap().target = "reader".into();
    state.lock().unwrap().rule = "false".into();
    assert!(second.grant(&id, &context).await.is_err());
    state.lock().unwrap().rule = "this is invalid CEL".into();
    assert!(second.grant(&id, &context).await.is_err());
    state.lock().unwrap().rule = "true".into();
    state.lock().unwrap().uid = "sa-recreated".into();
    assert!(second.grant(&id, &context).await.is_err());
    state.lock().unwrap().uid = "sa-1".into();
    state.lock().unwrap().phase = "Draining".into();
    assert!(second.grant(&id, &context).await.is_err());
    state.lock().unwrap().phase = "Ready".into();
    let callback_state = random().unwrap();
    first
        .store
        .put(
            "login",
            &callback_state,
            &Transaction {
                provider: "p".into(),
                nonce: "nonce".into(),
                verifier: "verifier".into(),
                browser: "b".repeat(64),
                digest: first.digest.clone(),
                created: now(),
            },
            60,
        )
        .await
        .unwrap();
    let mut callback_headers = HeaderMap::new();
    callback_headers.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{LOGIN_COOKIE}={}", "c".repeat(64))).unwrap(),
    );
    assert!(
        finish_login(
            &second,
            "p",
            &callback_headers,
            Callback {
                state: Some(callback_state.clone()),
                code: Some("code".into())
            }
        )
        .await
        .is_err()
    );
    assert!(
        first
            .store
            .get::<Transaction>("login", &callback_state, false)
            .await
            .unwrap()
            .is_none()
    );
    let tx = random().unwrap();
    first
        .store
        .put("login", &tx, &json!({"transaction":"one"}), 60)
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        first.store.get::<Value>("login", &tx, true),
        second.store.get::<Value>("login", &tx, true)
    );
    assert_eq!(
        usize::from(a.unwrap().is_some()) + usize::from(b.unwrap().is_some()),
        1
    );
    let stream = app(second.clone())
        .oneshot(request("POST", "/prokrust.test/Stream", &id, &context))
        .await
        .unwrap();
    assert_eq!(stream.status(), StatusCode::OK);
    let mut body = stream.into_body().into_data_stream();
    assert_eq!(body.next().await.unwrap().unwrap(), "first");
    assert_eq!(
        app(first.clone())
            .oneshot(request("DELETE", "/auth/session", &id, &context))
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    assert!(second.session(&id).await.is_err());
    let terminated = tokio::time::timeout(Duration::from_secs(15), body.next())
        .await
        .expect("stream must terminate within revocation bound");
    assert!(terminated.unwrap().is_err());
    first
        .store
        .put("session", &id, &session, 600)
        .await
        .unwrap();
    first.store.revision(2, "config-two").await.unwrap();
    assert!(second.session(&id).await.is_err());
    assert!(first.store.revision(2, "conflicting-digest").await.is_err());
    first.store.delete("session", &id).await.unwrap();
    kube_task.abort();
}
#[tokio::test]
async fn unavailable_store_never_restores_a_session() {
    let store = store::Store::new("redis://:test@127.0.0.1:1/", "unavailable").unwrap();
    assert!(
        tokio::time::timeout(
            Duration::from_secs(7),
            store.get::<Session>("session", &"a".repeat(64), false)
        )
        .await
        .unwrap()
        .is_err()
    );
}

#[test]
fn disabled_activation_grant_preserves_existing_target_digest_input() {
    let original = r#"{"namespace":"team","serviceAccount":"reader","installationReports":false}"#;
    let mut target: config::Target = serde_json::from_str(original).unwrap();
    assert_eq!(serde_json::to_string(&target).unwrap(), original);
    target.installation_activation = true;
    assert_eq!(
        serde_json::to_value(target).unwrap()["installationActivation"],
        true
    );
}

fn installation_config() -> Config {
    serde_json::from_value(json!({
        "revision":1, "installationNamespace":"system", "redisUrlFile":"unused",
        "oidc":{"providers":{"p":provider(), "other":provider()}},
        "installationGrants":[
            {"providerRef":"p","rule":"'science' in groups","licenseReport":true},
            {"providerRef":"p","rule":"subject == 'activator'","licenseActivation":true}
        ]
    }))
    .unwrap()
}

#[test]
fn installation_policy_matches_verified_provider_and_preserves_legacy_config_digest() {
    let config = installation_config();
    let policy = installation::Policy::compile(&config).unwrap();
    let mut person = identity();
    let permissions = |who: &Identity| serde_json::to_value(policy.permissions(who)).unwrap();
    assert_eq!(
        permissions(&person),
        json!({"license_report":true,"license_activation":false})
    );
    person.provider = "other".into();
    assert_eq!(
        permissions(&person),
        json!({"license_report":false,"license_activation":false})
    );
    person.provider = "p".into();
    person.subject = "activator".into();
    assert_eq!(
        permissions(&person),
        json!({"license_report":true,"license_activation":true})
    );
    person.groups.clear();
    assert_eq!(
        permissions(&person),
        json!({"license_report":false,"license_activation":true})
    );

    let mut config = config;
    config.installation_grants[0].rule = "unknownVar".into();
    assert!(installation::Policy::compile(&config).is_err());
    config.installation_grants.clear();
    let legacy = serde_json::to_value(&config).unwrap();
    assert!(legacy.get("installationGrants").is_none());
    let mut explicit_empty = legacy.clone();
    explicit_empty["installationGrants"] = json!([]);
    assert_eq!(
        serde_json::to_vec(&serde_json::from_value::<Config>(legacy).unwrap()).unwrap(),
        serde_json::to_vec(&serde_json::from_value::<Config>(explicit_empty).unwrap()).unwrap()
    );
}

#[tokio::test]
#[ignore = "requires PROKRUST_TEST_REDIS_URL pointing to an isolated authenticated Redis"]
async fn installation_cookie_reads_use_independent_identities_and_require_no_workspace() {
    use crate::{kubernetes::Kubernetes, licensing::Licensing};
    use prokrust_api::licensing_status as report;
    let url = std::env::var("PROKRUST_TEST_REDIS_URL").expect("Redis test URL");
    let (base, _, unused_server) = fixture(&url).await;
    unused_server.abort();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let recorded = reads.clone();
    let mock = Router::new().fallback(move |req:Request| {
        let reads=recorded.clone();
        async move {
            let path=req.uri().path();
            assert_eq!(req.method(), "GET");
            let account=req.headers().get("impersonate-user").unwrap().to_str().unwrap();
            assert!(req.headers().get("impersonate-group").is_none());
            reads.lock().unwrap().push((account.to_owned(),path.to_owned()));
            match path {
                "/api/v1/namespaces/system/configmaps/prokrust-license-installation-usage" => {
                    assert_eq!(account,"system:serviceaccount:system:prokrust-installation-license-reader");
                    Json(json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"namespace":"system","name":report::LICENSE_INSTALLATION_USAGE_CONFIGMAP,"resourceVersion":"2"},"data":{(report::LICENSE_USAGE_REPORT_KEY):serde_json::to_string(&crate::licensing::tests::fixture(None)).unwrap()}}))
                }
                "/apis/platform.prokrust.ai/v1beta1/namespaces/system/licenseactivations/default" => {
                    assert_eq!(account,"system:serviceaccount:system:prokrust-installation-activation-reader");
                    Json(json!({"apiVersion":"platform.prokrust.ai/v1beta1","kind":"LicenseActivation","metadata":{"name":"default","namespace":"system","uid":"activation","resourceVersion":"1","generation":1},"status":{}}))
                }
                _ => panic!("unexpected Kubernetes request: {path}")
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let broker_config = kube::Config::new(
        format!("http://{}", listener.local_addr().unwrap())
            .parse()
            .unwrap(),
    );
    let kube_server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let config = installation_config();
    let auth = Arc::new(Auth {
        installation_policy: Arc::new(installation::Policy::compile(&config).unwrap()),
        config: Arc::new(config),
        broker_config: broker_config.clone(),
        ..(*base).clone()
    });
    let app = Router::new()
        .route("/auth/session", get(restore))
        .with_state(auth.clone())
        .fallback_service(
            connectrpc::Router::new()
                .add_service(Arc::new(Licensing {
                    state: Arc::new(Kubernetes::new(broker_config)),
                    system_namespace: "system".into(),
                }))
                .into_axum_service(),
        )
        .layer(middleware::from_fn_with_state(auth.clone(), authenticate));
    let id = random().unwrap();
    let mut session = Session {
        identity: identity(),
        expires: now() + 600,
        digest: auth.digest.clone(),
    };
    let store_session = |value: Session| {
        let auth = auth.clone();
        let id = id.clone();
        async move { auth.store.put("session", &id, &value, 600).await.unwrap() }
    };
    let rpc = |method: &str, body: Value| {
        let mut req = request(
            "POST",
            &format!("/prokrust.api.v1alpha1.LicensingService/{method}"),
            &id,
            "",
        );
        req.headers_mut().remove("x-prokrust-context");
        req.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        *req.body_mut() = axum::body::Body::from(body.to_string());
        req
    };
    let status = |req: Request| {
        let app = app.clone();
        async move { app.oneshot(req).await.unwrap().status() }
    };
    let installation = json!({"scope":"LICENSE_REPORT_SCOPE_INSTALLATION"});
    assert_eq!(
        status(rpc("GetLicenseStatus", installation.clone())).await,
        StatusCode::UNAUTHORIZED
    );
    store_session(session.clone()).await;
    let restored = app
        .clone()
        .oneshot(request("GET", "/auth/session", &id, ""))
        .await
        .unwrap();
    let json: Value = serde_json::from_slice(
        &axum::body::to_bytes(restored.into_body(), 16384)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(json["contexts"], json!([]));
    assert_eq!(
        json["installation_permissions"],
        json!({"license_report":true,"license_activation":false})
    );
    for method in ["GetLicenseStatus", "ListLicenseWorkloads"] {
        assert_eq!(
            status(rpc(method, installation.clone())).await,
            StatusCode::OK
        );
        for wrong_scope in [
            json!({"scope":"LICENSE_REPORT_SCOPE_NAMESPACE","namespace":"system"}),
            json!({"scope":"LICENSE_REPORT_SCOPE_INSTALLATION","namespace":"team"}),
        ] {
            assert_eq!(
                status(rpc(method, wrong_scope)).await,
                StatusCode::FORBIDDEN
            );
        }
    }
    assert_eq!(
        status(rpc("GetLicenseActivation", json!({}))).await,
        StatusCode::FORBIDDEN
    );
    let mut forged = rpc("GetLicenseStatus", installation.clone());
    forged
        .headers_mut()
        .insert("x-prokrust-context", "".parse().unwrap());
    assert_eq!(status(forged).await, StatusCode::FORBIDDEN);
    let mut forged = rpc("GetLicenseStatus", installation.clone());
    forged
        .headers_mut()
        .insert("x-prokrust-context", "f".repeat(64).parse().unwrap());
    assert_eq!(status(forged).await, StatusCode::FORBIDDEN);
    let mut csrf = rpc("GetLicenseStatus", installation.clone());
    csrf.headers_mut().remove("x-prokrust-csrf");
    assert_eq!(status(csrf).await, StatusCode::FORBIDDEN);
    let mut unrelated = rpc("GetLicenseStatus", installation.clone());
    *unrelated.uri_mut() = "/prokrust.api.v1alpha1.CatalogService/ListTables"
        .parse()
        .unwrap();
    assert_eq!(status(unrelated).await, StatusCode::FORBIDDEN);
    assert_eq!(reads.lock().unwrap().len(), 2);

    session.identity.groups.clear();
    store_session(session.clone()).await;
    assert_eq!(
        status(rpc("GetLicenseStatus", installation.clone())).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(rpc("GetLicenseActivation", json!({}))).await,
        StatusCode::FORBIDDEN
    );
    session.identity.subject = "activator".into();
    store_session(session).await;
    assert_eq!(
        status(rpc("GetLicenseStatus", installation.clone())).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(rpc("GetLicenseActivation", json!({}))).await,
        StatusCode::OK
    );
    auth.store.revision(2, "revised-policy").await.unwrap();
    assert_eq!(
        status(rpc("GetLicenseActivation", json!({}))).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(reads.lock().unwrap().len(), 3);
    kube_server.abort();
}

#[tokio::test]
async fn service_account_verification_and_bearer_rpc_are_independent_of_oidc_cookies() {
    let (auth, _, unused_kube) = fixture("redis://:unused@127.0.0.1:1/").await;
    unused_kube.abort();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let observed = seen.clone();
    let kube_app = Router::new().fallback(move |req: Request| {
        let seen = observed.clone();
        async move {
            assert!(req.headers().get("impersonate-user").is_none());
            let bearer = req
                .headers()
                .get(header::AUTHORIZATION)
                .unwrap()
                .to_str()
                .unwrap();
            let path = req.uri().path();
            seen.lock()
                .unwrap()
                .push((path.to_owned(), bearer.to_owned()));
            if path == "/api/v1/namespaces/target" {
                assert_eq!(req.method(), "GET");
                assert_eq!(bearer, "Bearer fixture-sa");
                return (
                    StatusCode::OK,
                    Json(json!({"apiVersion":"v1","kind":"Namespace","metadata":{
                        "name":"target","annotations":{"prokrust.ai/title":"Sales analytics"}
                    }})),
                );
            }
            let (code, username) = match (path, bearer) {
                ("/apis/authentication.k8s.io/v1/selfsubjectreviews", token) => {
                    assert_eq!(req.method(), "POST");
                    match token {
                        "Bearer fixture-sa" => (201, "system:serviceaccount:source:fixture-reader"),
                        "Bearer fixture-human" => (201, "a-human"),
                        "Bearer fixture-expired" => (401, ""),
                        "Bearer fixture-denied" => (403, ""),
                        "Bearer fixture-unavailable" => (404, ""),
                        _ => panic!("unexpected review credential"),
                    }
                }
                ("/api/v1/namespaces/restricted", "Bearer fixture-sa") => (403, ""),
                (
                    "/api/v1/namespaces/target/configmaps/prokrust-license-usage",
                    "Bearer fixture-sa",
                ) => {
                    assert_eq!(req.method(), "GET");
                    (403, "")
                }
                _ => panic!("unexpected Kubernetes request"),
            };
            let body = if code == 201 {
                json!({
                    "apiVersion":"authentication.k8s.io/v1", "kind":"SelfSubjectReview",
                    "status":{"userInfo":{"username":username}}
                })
            } else {
                json!({"apiVersion":"v1","kind":"Status","status":"Failure","code":code,
                       "reason":"Denied","message":"test error"})
            };
            (StatusCode::from_u16(code).unwrap(), Json(body))
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = kube::Config::new(
        format!("http://{}", listener.local_addr().unwrap())
            .parse()
            .unwrap(),
    );
    config.auth_info.token = Some("unused-broker-identity".into());
    let kube = Arc::new(crate::kubernetes::Kubernetes::new(config));
    let server = tokio::spawn(async move { axum::serve(listener, kube_app).await.unwrap() });
    let app = crate::session::verification_router(auth.origin.clone(), kube.clone())
        .fallback_service(
            connectrpc::Router::new()
                .add_service(Arc::new(crate::licensing::Licensing {
                    state: kube,
                    system_namespace: "system".into(),
                }))
                .into_axum_service(),
        )
        .layer(middleware::from_fn_with_state(auth.clone(), authenticate));
    let verify = "/auth/service-account/verify";
    let mut tries = 0;
    let origin = auth.origin.as_str();
    for (token, origin, csrf, namespace, expected, reads) in [
        ("fixture-sa", origin, "1", "target", 200, 2),
        ("fixture-sa", origin, "1", "restricted", 200, 2),
        ("fixture-human", origin, "1", "target", 401, 1),
        ("fixture-expired", origin, "1", "target", 401, 1),
        ("fixture-denied", origin, "1", "target", 403, 1),
        ("fixture-unavailable", origin, "1", "target", 503, 1),
        ("fixture-sa", "https://other.test", "1", "target", 403, 0),
        ("fixture-sa", origin, "", "target", 403, 0),
        ("fixture-sa", origin, "1", "bad namespace", 400, 0),
        ("fixture-sa", origin, "1", "bad.target", 400, 0),
        ("", origin, "1", "target", 401, 0),
    ] {
        let mut request = Request::builder()
            .method("POST")
            .uri(verify)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, format!("{COOKIE}={}", "c".repeat(64)))
            .header("x-prokrust-csrf", csrf);
        if !token.is_empty() {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let rsp = app
            .clone()
            .oneshot(
                request
                    .body(axum::body::Body::from(
                        json!({"namespace":namespace}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rsp.status().as_u16(), expected);
        assert!(rsp.headers().get(header::SET_COOKIE).is_none());
        assert_eq!(
            rsp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        if expected == 200 {
            let bytes = axum::body::to_bytes(rsp.into_body(), 1024).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap(),
                if namespace == "target" {
                    json!({"namespace":namespace,"workspace_title":"Sales analytics"})
                } else {
                    json!({"namespace":namespace})
                }
            );
        }
        tries += reads;
        assert_eq!(seen.lock().unwrap().len(), tries);
    }
    // RBAC for each subsequent read is enforced with the original token. A valid
    // self-review does not grant access to the requested workspace.
    let request = Request::builder()
        .method("POST")
        .uri("/prokrust.api.v1alpha1.LicensingService/GetLicenseStatus")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, "Bearer fixture-sa")
        .header(header::COOKIE, format!("{COOKIE}={}", "c".repeat(64)))
        .body(axum::body::Body::from(
            json!({"scope":"LICENSE_REPORT_SCOPE_NAMESPACE","namespace":"target"}).to_string(),
        ))
        .unwrap();
    assert_eq!(
        app.oneshot(request).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(seen.lock().unwrap().len(), tries + 1);
    server.abort();
}
