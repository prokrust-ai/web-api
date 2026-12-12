//! OIDC browser identity broker. Tokens never become Kubernetes credentials.
pub(crate) mod access;
mod config;
pub(crate) mod installation;
mod rules;
mod store;

use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use base64::Engine;
use config::Config;
use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, IssuerUrl, Nonce, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, Scope, TokenResponse,
    core::{CoreAuthPrompt, CoreAuthenticationFlow, CoreClient, CoreProviderMetadata},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const COOKIE: &str = "__Host-prokrust-session";
const LOGIN_COOKIE: &str = "__Host-prokrust-login";
const SESSION_SECONDS: u64 = 3600;
const RECHECK: Duration = Duration::from_secs(10);
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Identity {
    provider: String,
    issuer: String,
    subject: String,
    email: Option<String>,
    groups: Vec<String>,
    #[serde(default)]
    claims: Value,
}
#[derive(Clone, Serialize, Deserialize)]
struct Session {
    identity: Identity,
    expires: u64,
    digest: String,
}
#[derive(Serialize, Deserialize)]
struct Transaction {
    provider: String,
    nonce: String,
    verifier: String,
    browser: String,
    digest: String,
    created: u64,
}
#[derive(Clone)]
struct Auth {
    config: Arc<Config>,
    installation_policy: Arc<installation::Policy>,
    origin: String,
    digest: String,
    secrets: Arc<BTreeMap<String, String>>,
    store: store::Store,
    broker: kube::Client,
    broker_config: kube::Config,
    programs: Arc<Mutex<HashMap<String, Option<Arc<cel::Program>>>>>,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn random() -> Result<String, &'static str> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| "random_unavailable")?;
    Ok(hex::encode(bytes))
}
fn hash(value: &[u8]) -> String {
    hex::encode(Sha256::digest(value))
}
fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let prefix = format!("{name}=");
    let mut values = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|p| p.trim().strip_prefix(&prefix));
    let value = values.next()?;
    (values.next().is_none() && value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit()))
        .then_some(value)
}
fn set_cookie(name: &str, id: &str, seconds: u64) -> String {
    format!("{name}={id}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={seconds}")
}
fn failure(code: &'static str) -> Response {
    let status = match code {
        "unauthenticated" | "invalid_callback" | "invalid_identity" => StatusCode::UNAUTHORIZED,
        "forbidden" | "context_revoked" => StatusCode::FORBIDDEN,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    let connect_code = match status {
        StatusCode::UNAUTHORIZED => "unauthenticated",
        StatusCode::FORBIDDEN => "permission_denied",
        _ => "unavailable",
    };
    let mut response = (
        status,
        Json(json!({"error":code,"code":connect_code,"message":code})),
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
fn csrf(headers: &HeaderMap, auth: &Auth) -> bool {
    crate::session::origin_csrf(headers, &auth.origin)
}
fn same_site(headers: &HeaderMap) -> bool {
    !headers
        .get("sec-fetch-site")
        .is_some_and(|v| v != "same-origin" && v != "none")
}
impl Auth {
    fn load(path: &str, origin: String, broker_config: kube::Config) -> Result<Self, &'static str> {
        let text = std::fs::read_to_string(path).map_err(|_| "cannot read auth config")?;
        let config: Config = toml::from_str(&text).map_err(|_| "invalid auth TOML")?;
        config.validate()?;
        let installation_policy = Arc::new(installation::Policy::compile(&config)?);
        let mut secrets = BTreeMap::new();
        for (id, p) in &config.oidc.providers {
            if let Some(path) = &p.client_secret_file {
                let secret =
                    std::fs::read_to_string(path).map_err(|_| "cannot read OIDC secret")?;
                if secret.trim().is_empty() {
                    return Err("empty OIDC secret");
                }
                secrets.insert(id.clone(), secret.trim().into());
            }
        }
        let digest = hash(
            &serde_json::to_vec(&(&config, &secrets)).map_err(|_| "invalid auth configuration")?,
        );
        let redis = std::fs::read_to_string(&config.redis_url_file)
            .map_err(|_| "cannot read session store secret")?;
        let store = store::Store::new(redis.trim(), &config.installation_namespace)?;
        let broker = crate::kubernetes::client_from_config(broker_config.clone())
            .map_err(|_| "cannot initialize auth discovery client")?;
        Ok(Self {
            config: Arc::new(config),
            installation_policy,
            origin,
            digest,
            secrets: Arc::new(secrets),
            store,
            broker,
            broker_config,
            programs: Arc::new(Mutex::new(HashMap::new())),
        })
    }
    async fn current(&self) -> Result<(), &'static str> {
        self.store
            .revision(self.config.revision, &self.digest)
            .await
    }
    async fn session(&self, id: &str) -> Result<Session, &'static str> {
        self.current().await?;
        self.store
            .get::<Session>("session", id, false)
            .await?
            .filter(|s| {
                s.expires > now()
                    && s.digest == self.digest
                    && self
                        .config
                        .oidc
                        .providers
                        .contains_key(&s.identity.provider)
            })
            .ok_or("unauthenticated")
    }
    async fn metadata(
        &self,
        provider: &config::Provider,
    ) -> Result<CoreProviderMetadata, &'static str> {
        CoreProviderMetadata::discover_async(
            IssuerUrl::new(provider.issuer.clone()).map_err(|_| "provider_unavailable")?,
            &bounded_http,
        )
        .await
        .map_err(|_| "provider_unavailable")
    }
    fn callback(&self, id: &str) -> RedirectUrl {
        RedirectUrl::new(format!("{}/auth/callback/{id}", self.origin)).expect("validated callback")
    }
}
async fn bounded_http(
    request: openidconnect::HttpRequest,
) -> Result<openidconnect::HttpResponse, std::io::Error> {
    let fail = || std::io::Error::other("OIDC HTTPS request failed");
    if request.uri().scheme_str() != Some("https") {
        return Err(fail());
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| fail())?;
    let mut response = client
        .request(request.method().clone(), request.uri().to_string())
        .headers(request.headers().clone())
        .body(request.body().clone())
        .send()
        .await
        .map_err(|_| fail())?;
    let mut result = axum::http::Response::builder().status(response.status());
    *result.headers_mut().ok_or_else(fail)? = response.headers().clone();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| fail())? {
        if body.len() + chunk.len() > 128 * 1024 {
            return Err(fail());
        }
        body.extend_from_slice(&chunk);
    }
    result.body(body).map_err(|_| fail())
}
async fn providers(State(auth): State<Arc<Auth>>) -> Response {
    Json(json!({"providers":auth.config.oidc.providers.keys().map(|id|json!({"id":id,"login_url":format!("/auth/login/{id}")})).collect::<Vec<_>>()})).into_response()
}
async fn login(State(auth): State<Arc<Auth>>, Path(id): Path<String>) -> Response {
    match start_login(&auth, &id).await {
        Ok(response) => response,
        Err(code) => failure(code),
    }
}
async fn start_login(auth: &Auth, id: &str) -> Result<Response, &'static str> {
    auth.current().await?;
    let provider = auth
        .config
        .oidc
        .providers
        .get(id)
        .ok_or("invalid_callback")?;
    let metadata = auth.metadata(provider).await?;
    let client = CoreClient::from_provider_metadata(
        metadata,
        ClientId::new(provider.client_id.clone()),
        auth.secrets.get(id).map(|s| ClientSecret::new(s.clone())),
    )
    .set_redirect_uri(auth.callback(id));
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let state = random()?;
    let nonce = random()?;
    let browser = random()?;
    let auth_state = state.clone();
    let auth_nonce = nonce.clone();
    let mut request = client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            move || CsrfToken::new(auth_state),
            move || Nonce::new(auth_nonce),
        )
        .set_pkce_challenge(challenge)
        .add_prompt(CoreAuthPrompt::Login)
        .set_max_age(Duration::ZERO);
    for scope in &provider.scopes {
        if scope != "openid" {
            request = request.add_scope(Scope::new(scope.clone()));
        }
    }
    let (url, _, _) = request.url();
    if url.scheme() != "https" {
        return Err("provider_unavailable");
    }
    auth.store
        .put(
            "login",
            &state,
            &Transaction {
                provider: id.into(),
                nonce,
                verifier: verifier.secret().into(),
                browser: browser.clone(),
                digest: auth.digest.clone(),
                created: now(),
            },
            300,
        )
        .await?;
    let mut response = Redirect::to(url.as_str()).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&set_cookie(LOGIN_COOKIE, &browser, 300)).expect("cookie"),
    );
    Ok(response)
}
#[derive(Deserialize)]
struct Callback {
    state: Option<String>,
    code: Option<String>,
}
async fn callback(
    State(auth): State<Arc<Auth>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Callback>,
) -> Response {
    match finish_login(&auth, &id, &headers, query).await {
        Ok(r) => r,
        Err(code) => failure(code),
    }
}
async fn finish_login(
    auth: &Auth,
    id: &str,
    headers: &HeaderMap,
    query: Callback,
) -> Result<Response, &'static str> {
    auth.current().await?;
    let state = query
        .state
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("invalid_callback")?;
    let code = query
        .code
        .filter(|s| !s.is_empty() && s.len() <= 16384)
        .ok_or("invalid_callback")?;
    let browser = cookie(headers, LOGIN_COOKIE).ok_or("invalid_callback")?;
    // GETDEL is one operation shared by all replicas. A code is exchanged once.
    let transaction = auth
        .store
        .get::<Transaction>("login", &state, true)
        .await?
        .ok_or("invalid_callback")?;
    if transaction.provider != id
        || transaction.digest != auth.digest
        || transaction.browser != browser
        || transaction.created + 300 < now()
    {
        return Err("invalid_callback");
    }
    let provider = auth
        .config
        .oidc
        .providers
        .get(id)
        .ok_or("invalid_callback")?;
    let client = CoreClient::from_provider_metadata(
        auth.metadata(provider).await?,
        ClientId::new(provider.client_id.clone()),
        auth.secrets.get(id).map(|s| ClientSecret::new(s.clone())),
    )
    .set_redirect_uri(auth.callback(id));
    let token = client
        .exchange_code(AuthorizationCode::new(code))
        .map_err(|_| "invalid_callback")?
        .set_pkce_verifier(PkceCodeVerifier::new(transaction.verifier))
        .request_async(&bounded_http)
        .await
        .map_err(|_| "invalid_callback")?;
    let id_token = token.id_token().ok_or("invalid_identity")?;
    let (identity, expires) = validate_token(
        id,
        provider,
        id_token,
        client.id_token_verifier(),
        transaction.nonce,
        transaction.created,
    )?;
    // Recheck revision after external calls so a trust change cannot create a usable stale session.
    auth.current().await?;
    let ttl = expires.saturating_sub(now());
    if ttl == 0 {
        return Err("invalid_identity");
    }
    let session_id = random()?;
    auth.store
        .replace_session(
            &session_id,
            cookie(headers, COOKIE),
            &Session {
                identity,
                expires,
                digest: auth.digest.clone(),
            },
            ttl,
        )
        .await?;
    let mut response = Redirect::to("/ui/").into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&set_cookie(COOKIE, &session_id, ttl)).expect("cookie"),
    );
    response.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&set_cookie(LOGIN_COOKIE, "", 0)).expect("cookie"),
    );
    Ok(response)
}
fn validate_token(
    id: &str,
    provider: &config::Provider,
    id_token: &openidconnect::core::CoreIdToken,
    verifier: openidconnect::core::CoreIdTokenVerifier<'_>,
    nonce: String,
    created: u64,
) -> Result<(Identity, u64), &'static str> {
    let verifier = verifier
        .set_auth_time_verifier_fn(move |time| {
            if time.is_some_and(|t| {
                t.timestamp() >= created.saturating_sub(60) as i64
                    && t.timestamp() <= now() as i64 + 60
            }) {
                Ok(())
            } else {
                Err("recent authentication required".into())
            }
        })
        .set_issue_time_verifier_fn(move |time| {
            if time.timestamp() >= created.saturating_sub(60) as i64
                && time.timestamp() <= now() as i64 + 60
            {
                Ok(())
            } else {
                Err("invalid issue time".into())
            }
        });
    let verified = id_token
        .claims(&verifier, &Nonce::new(nonce))
        .map_err(|_| "invalid_identity")?;
    let expires = std::cmp::min(
        now() + SESSION_SECONDS,
        u64::try_from(verified.expiration().timestamp()).map_err(|_| "invalid_identity")?,
    );
    let encoded = id_token.to_string();
    let raw = encoded.split('.').nth(1).ok_or("invalid_identity")?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| "invalid_identity")?;
    let claims: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_identity")?;
    let identity = normalize(id, provider, &claims)?;
    if expires <= now() {
        return Err("invalid_identity");
    }
    Ok((identity, expires))
}
fn normalize(id: &str, provider: &config::Provider, raw: &Value) -> Result<Identity, &'static str> {
    if raw.to_string().len() > 32768
        || !rules::bounded_json(raw, 0, &mut 0)
        || raw["iss"].as_str() != Some(&provider.issuer)
    {
        return Err("invalid_identity");
    }
    // Tighten OIDC's multi-audience recommendation to a required authorized party.
    if (raw.get("azp").is_some() || raw["aud"].as_array().is_some_and(|a| a.len() > 1))
        && raw["azp"].as_str() != Some(&provider.client_id)
    {
        return Err("invalid_identity");
    }
    let subject = raw["sub"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("invalid_identity")?
        .to_owned();
    let email = match raw.get("email") {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        _ => return Err("invalid_identity"),
    };
    let mut groups = match provider.groups_claim.as_ref().and_then(|key| raw.get(key)) {
        None => Vec::new(),
        Some(Value::Array(values)) => values
            .iter()
            .map(|v| v.as_str().map(str::to_owned).ok_or("invalid_identity"))
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err("invalid_identity"),
    };
    groups.sort();
    groups.dedup();
    let claims: serde_json::Map<String, Value> = provider
        .claims
        .iter()
        .filter_map(|key| raw.get(key).map(|v| (key.clone(), v.clone())))
        .collect();
    Ok(Identity {
        provider: id.into(),
        issuer: provider.issuer.clone(),
        subject,
        email,
        groups,
        claims: Value::Object(claims),
    })
}
async fn restore(State(auth): State<Arc<Auth>>, headers: HeaderMap) -> Response {
    if !same_site(&headers) {
        return failure("forbidden");
    }
    let result=async {
        let session=auth.session(cookie(&headers,COOKIE).ok_or("unauthenticated")?).await?;
        let contexts=auth.contexts(&session.identity).await?;
        let i=&session.identity;
        Ok::<_,&'static str>(Json(json!({"identity":{"provider":i.provider,"issuer":i.issuer,"subject":i.subject,"email":i.email,"groups":i.groups},"contexts":contexts,"installation_permissions":auth.installation_policy.permissions(i),"expires_in_seconds":session.expires.saturating_sub(now())})).into_response())
    }.await;
    result.unwrap_or_else(failure)
}
async fn logout(State(auth): State<Arc<Auth>>, headers: HeaderMap) -> Response {
    if !csrf(&headers, &auth) {
        return failure("forbidden");
    }
    if let Some(id) = cookie(&headers, COOKIE)
        && let Err(code) = auth.store.delete("session", id).await
    {
        return failure(code);
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&set_cookie(COOKIE, "", 0)).expect("cookie"),
    );
    response
}
pub(crate) fn mount(router: Router, origin: String, config: kube::Config, path: &str) -> Router {
    let auth = Arc::new(Auth::load(path, origin, config).unwrap_or_else(|error| panic!("{error}")));
    router
        .merge(
            Router::new()
                .route("/auth/providers", get(providers))
                .route("/auth/login/{id}", get(login))
                .route("/auth/callback/{id}", get(callback))
                .route("/auth/session", get(restore).delete(logout))
                .with_state(auth.clone()),
        )
        .layer(middleware::from_fn_with_state(auth, authenticate))
}
async fn authenticate(State(auth): State<Arc<Auth>>, mut request: Request, next: Next) -> Response {
    let path = request.uri().path().to_owned();
    let is_auth = path.starts_with("/auth/");
    if path == "/readyz"
        && let Err(code) = auth.current().await
    {
        return failure(code);
    }
    if path.starts_with("/prokrust.") && !request.headers().contains_key(header::AUTHORIZATION) {
        if request.method() != axum::http::Method::POST || !csrf(request.headers(), &auth) {
            return failure("forbidden");
        }
        let Some(id) = cookie(request.headers(), COOKIE).map(str::to_owned) else {
            return failure("unauthenticated");
        };
        if !request.headers().contains_key("x-prokrust-context") {
            return installation::authenticate(auth, id, request, next).await;
        }
        let Some(context) = request
            .headers()
            .get("x-prokrust-context")
            .and_then(|v| v.to_str().ok())
            .filter(|v| v.len() == 64)
            .map(str::to_owned)
        else {
            return failure("context_revoked");
        };
        let request_id = random().unwrap_or_default();
        let identity = match auth.session(&id).await {
            Ok(s) => s.identity,
            Err(code) => return failure(code),
        };
        let grant = match auth.grant(&id, &context).await {
            Ok(g) => g,
            Err(code) => {
                eprintln!(
                    "{}",
                    json!({"event":"human_request_denied","request_id":request_id,"issuer":identity.issuer,"subject":identity.subject,"action":path,"reason":code})
                );
                return failure(code);
            }
        };
        let client = match auth.scoped_client(id.clone(), context.clone(), &grant) {
            Ok(c) => c,
            Err(code) => return failure(code),
        };
        request
            .extensions_mut()
            .insert(access::CallerClient(client));
        request.extensions_mut().insert(access::CallerPrincipal {
            issuer: identity.issuer.clone(),
            subject: identity.subject.clone(),
            namespace: grant.namespace.clone(),
            namespace_uid: grant.namespace_uid.clone(),
        });
        eprintln!(
            "{}",
            json!({"event":"human_request","request_id":request_id,"issuer":identity.issuer,"subject":identity.subject,"namespace":grant.namespace,"service_account":grant.service_account,"action":path})
        );
        let mut response = next.run(request).await;
        let status = response.status().as_u16();
        eprintln!(
            "{}",
            json!({"event":"human_response","request_id":request_id,"status":status})
        );
        let body = std::mem::replace(response.body_mut(), axum::body::Body::empty());
        let auth = auth.clone();
        // Revalidate even quiet streams. Drop the underlying body on any revocation/outage.
        let guarded: std::pin::Pin<
            Box<dyn futures::Stream<Item = Result<axum::body::Bytes, std::io::Error>> + Send>,
        > = Box::pin(async_stream::try_stream! {
            use futures::StreamExt;
            let mut stream=body.into_data_stream();
            let mut tick=tokio::time::interval_at(tokio::time::Instant::now()+RECHECK, RECHECK);
            loop {
                let event = tokio::select! {
                    biased;
                    _=tick.tick()=>auth.grant(&id,&context).await.map(|_|None).map_err(std::io::Error::other),
                    item=stream.next()=>Ok(Some(item)),
                };
                if let Some(item) = event? {
                    match item {Some(bytes)=>yield bytes.map_err(std::io::Error::other)?,None=>break}
                }
            }

        });
        *response.body_mut() = axum::body::Body::from_stream(guarded);
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return response;
    }
    let mut response = next.run(request).await;
    if is_auth {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response.headers_mut().insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        );
    }
    response
}

#[cfg(test)]
mod tests;
