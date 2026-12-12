//! Browser sessions hold caller credentials server-side, never in browser storage.
use crate::kubernetes::{Kubernetes, validate_identity};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use k8s_openapi::api::{authentication::v1::SelfSubjectReview, core::v1::Namespace};
use kube::{Api, Client, api::PostParams};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
const COOKIE: &str = "__Host-prokrust-session";
const TTL: Duration = Duration::from_secs(3600);
const MAX_SESSIONS: usize = 1024;
#[derive(Clone)]
struct Entry {
    token: String,
    namespace: String,
    expires: Instant,
}
#[derive(Clone)]
struct Sessions {
    origin: Option<String>,
    entries: Arc<Mutex<HashMap<String, Entry>>>,
    kube: Arc<Kubernetes>,
}
impl Sessions {
    fn active_entry(&self, id: &str) -> Option<Entry> {
        self.entries
            .lock()
            .expect("session lock")
            .get(id)
            .filter(|entry| entry.expires > Instant::now())
            .cloned()
    }
}
#[derive(Deserialize)]
struct Login {
    namespace: String,
}
#[derive(Serialize, Default)]
struct WorkspaceInfo {
    namespace: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_title: Option<String>,
}
impl WorkspaceInfo {
    async fn read(namespace: String, client: Client) -> Self {
        // Namespace metadata is optional. Listing workspaces or borrowing the broker's
        // privileges here would disclose names the token does not authorize.
        let api = Api::<Namespace>::all(client);
        let workspace_title = tokio::time::timeout(Duration::from_secs(2), api.get(&namespace))
            .await
            .ok()
            .and_then(Result::ok)
            .filter(|ns| ns.metadata.name.as_deref() == Some(&namespace))
            .and_then(|ns| crate::kubernetes::workspace_title(&ns));
        Self {
            namespace,
            workspace_title,
        }
    }
}

#[derive(Serialize)]
struct SessionInfo {
    #[serde(flatten)]
    workspace: WorkspaceInfo,
    expires_in_seconds: u64,
}
fn cookie(headers: &HeaderMap) -> Option<&str> {
    let mut matches = headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|part| part.trim().strip_prefix(&format!("{COOKIE}=")));
    let value = matches.next()?;
    (matches.next().is_none() && value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit()))
        .then_some(value)
}
fn permitted(headers: &HeaderMap, sessions: &Sessions) -> bool {
    sessions
        .origin
        .as_deref()
        .is_some_and(|origin| origin_csrf(headers, origin))
}
pub(super) fn origin_csrf(headers: &HeaderMap, origin: &str) -> bool {
    headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) == Some(origin)
        && headers.get("x-prokrust-csrf").is_some_and(|v| v == "1")
}
fn result(status: StatusCode, set_cookie: Option<String>) -> Response {
    session_response(
        status,
        WorkspaceInfo::default(),
        if status == StatusCode::OK {
            TTL.as_secs()
        } else {
            0
        },
        set_cookie,
    )
}
fn session_response(
    status: StatusCode,
    workspace: WorkspaceInfo,
    expires_in_seconds: u64,
    set_cookie: Option<String>,
) -> Response {
    let mut response = (
        status,
        Json(SessionInfo {
            workspace,
            expires_in_seconds,
        }),
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(value) = set_cookie {
        response.headers_mut().insert(
            header::SET_COOKIE,
            HeaderValue::from_str(&value).expect("generated cookie"),
        );
    }
    response
}
fn clear_cookie() -> String {
    format!("{COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0")
}
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let token = values.next()?.to_str().ok()?.strip_prefix("Bearer ")?;
    (values.next().is_none()
        && !token.is_empty()
        && token.len() <= 16384
        && !token.chars().any(char::is_whitespace))
    .then_some(token)
}

async fn reviewed_user(kube: &Kubernetes, token: &str) -> Result<(String, Client), StatusCode> {
    let client = kube
        .client_with_bearer(token)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let review = tokio::time::timeout(
        Duration::from_secs(15),
        Api::<SelfSubjectReview>::all(client.clone())
            .create(&PostParams::default(), &SelfSubjectReview::default()),
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .map_err(|err| match err {
        kube::Error::Api(status) if status.code == 401 => StatusCode::UNAUTHORIZED,
        kube::Error::Api(status) if status.code == 403 => StatusCode::FORBIDDEN,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    })?;
    let username = review
        .status
        .and_then(|s| s.user_info)
        .and_then(|u| u.username)
        .filter(|u| !u.is_empty())
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    Ok((username, client))
}

// A verified token remains a native Kubernetes credential. Do not persist it or
// issue, rotate, or consume an OIDC cookie when using this endpoint.
async fn verify_service_account(
    State((origin, kube)): State<(String, Arc<Kubernetes>)>,
    headers: HeaderMap,
    Json(body): Json<Login>,
) -> Result<Json<WorkspaceInfo>, StatusCode> {
    if !origin_csrf(&headers, &origin) {
        return Err(StatusCode::FORBIDDEN);
    }
    validate_identity(&body.namespace, "default").map_err(|_| StatusCode::BAD_REQUEST)?;
    if body
        .namespace
        .bytes()
        .any(|c| c == b'.' || c.is_ascii_uppercase())
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let (username, client) =
        reviewed_user(&kube, bearer(&headers).ok_or(StatusCode::UNAUTHORIZED)?).await?;
    let service_account = username
        .strip_prefix("system:serviceaccount:")
        .and_then(|name| name.split_once(':'));
    if !service_account.is_some_and(|(namespace, name)| validate_identity(namespace, name).is_ok())
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(Json(WorkspaceInfo::read(body.namespace, client).await))
}

pub(super) fn verification_router(origin: String, kube: Arc<Kubernetes>) -> Router {
    Router::new()
        .route("/auth/service-account/verify", post(verify_service_account))
        .with_state((origin, kube))
}

async fn login(
    State(sessions): State<Sessions>,
    headers: HeaderMap,
    Json(body): Json<Login>,
) -> Response {
    if sessions.origin.is_none() {
        return result(StatusCode::NOT_IMPLEMENTED, None);
    }
    if !permitted(&headers, &sessions) || validate_identity(&body.namespace, "default").is_err() {
        return result(StatusCode::FORBIDDEN, None);
    }
    let Some(token) = bearer(&headers) else {
        return result(StatusCode::UNAUTHORIZED, None);
    };
    let client = match reviewed_user(&sessions.kube, token).await {
        Ok((username, client)) if username != "system:anonymous" => client,
        Err(StatusCode::UNAUTHORIZED) => return result(StatusCode::UNAUTHORIZED, None),
        _ => return result(StatusCode::SERVICE_UNAVAILABLE, None),
    };
    let workspace = WorkspaceInfo::read(body.namespace.clone(), client).await;
    let mut random = [0u8; 32];
    if getrandom::fill(&mut random).is_err() {
        return result(StatusCode::INTERNAL_SERVER_ERROR, None);
    }
    let id: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let mut entries = sessions.entries.lock().expect("session lock");
    entries.retain(|_, e| e.expires > Instant::now());
    if let Some(previous) = cookie(&headers) {
        entries.remove(previous);
    }
    if entries.len() >= MAX_SESSIONS {
        return result(StatusCode::SERVICE_UNAVAILABLE, None);
    }
    entries.insert(
        id.clone(),
        Entry {
            token: token.into(),
            namespace: body.namespace.clone(),
            expires: Instant::now() + TTL,
        },
    );
    session_response(
        StatusCode::OK,
        workspace,
        TTL.as_secs(),
        Some(format!(
            "{COOKIE}={id}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={}",
            TTL.as_secs()
        )),
    )
}
async fn restore(State(sessions): State<Sessions>, headers: HeaderMap) -> Response {
    if sessions.origin.is_none() {
        return result(StatusCode::NOT_IMPLEMENTED, None);
    }
    if headers
        .get("sec-fetch-site")
        .is_some_and(|h| h != "same-origin" && h != "none")
    {
        return result(StatusCode::FORBIDDEN, None);
    }
    if let Some(id) = cookie(&headers)
        && let Some(entry) = sessions.active_entry(id)
    {
        let workspace = match sessions.kube.client_with_bearer(&entry.token) {
            Ok(client) => WorkspaceInfo::read(entry.namespace, client).await,
            Err(_) => WorkspaceInfo {
                namespace: entry.namespace,
                workspace_title: None,
            },
        };
        // A concurrent logout or expiry during the optional read takes precedence.
        if let Some(current) = sessions.active_entry(id) {
            let remaining = current
                .expires
                .saturating_duration_since(Instant::now())
                .as_secs();
            return session_response(StatusCode::OK, workspace, remaining, None);
        }
    }
    result(StatusCode::UNAUTHORIZED, Some(clear_cookie()))
}
async fn logout(State(sessions): State<Sessions>, headers: HeaderMap) -> Response {
    if sessions.origin.is_none() {
        return result(StatusCode::NOT_IMPLEMENTED, None);
    }
    if !permitted(&headers, &sessions) {
        return result(StatusCode::FORBIDDEN, None);
    }
    if let Some(id) = cookie(&headers) {
        sessions.entries.lock().expect("session lock").remove(id);
    }
    result(StatusCode::OK, Some(clear_cookie()))
}
async fn authenticate(
    State(sessions): State<Sessions>,
    mut request: Request,
    next: Next,
) -> Response {
    if request.headers().contains_key(header::AUTHORIZATION)
        || !request.uri().path().starts_with("/prokrust.")
    {
        return next.run(request).await;
    }
    let id = cookie(request.headers()).map(str::to_owned);
    let entry = id.as_deref().and_then(|id| sessions.active_entry(id));
    if let Some(entry) = entry {
        if !permitted(request.headers(), &sessions) || request.method() != Method::POST {
            return StatusCode::FORBIDDEN.into_response();
        }
        let Ok(mut bearer) = HeaderValue::from_str(&format!("Bearer {}", entry.token)) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        bearer.set_sensitive(true);
        request.headers_mut().insert(header::AUTHORIZATION, bearer);
        let mut response = next.run(request).await;
        if response.status() == StatusCode::UNAUTHORIZED {
            if let Some(id) = id {
                sessions.entries.lock().expect("session lock").remove(&id);
            }
            response.headers_mut().insert(
                header::SET_COOKIE,
                HeaderValue::from_str(&clear_cookie()).expect("cookie"),
            );
        }
        return response;
    }
    next.run(request).await
}
/// Enable only with an explicitly configured HTTPS browser origin. Never trust
/// an arbitrary Host or X-Forwarded-* header to choose cookie/CSRF policy.
pub(crate) fn mount(router: Router, kube: Arc<Kubernetes>) -> Router {
    let origin = std::env::var("PROKRUST_UI_ORIGIN").ok().filter(|s| !s.is_empty()).inspect(|value| {
        let valid = value.parse::<axum::http::Uri>().ok().is_some_and(|uri|
            uri.scheme_str() == Some("https")
            && uri.authority().is_some_and(|a| !a.as_str().contains('@'))
            && uri.path() == "/" && uri.query().is_none()) && !value.ends_with('/');
        assert!(valid, "PROKRUST_UI_ORIGIN must be an exact HTTPS origin without credentials, path, query or trailing slash");
    });
    if let Ok(path) = std::env::var("PROKRUST_AUTH_CONFIG") {
        let origin = origin.expect("OIDC requires PROKRUST_UI_ORIGIN");
        return crate::auth::mount(
            router.merge(verification_router(origin.clone(), kube.clone())),
            origin,
            kube.broker_config.clone(),
            &path,
        );
    }
    let sessions = Sessions {
        origin,
        entries: Arc::new(Mutex::new(HashMap::new())),
        kube,
    };
    router
        .merge(
            Router::new()
                .route("/auth/session", get(restore).post(login).delete(logout))
                .with_state(sessions.clone()),
        )
        .layer(middleware::from_fn_with_state(sessions, authenticate))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cookie_parser_rejects_ambiguity_and_untrusted_values() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!("{COOKIE}={}", "a".repeat(64))).unwrap(),
        );
        assert!(cookie(&headers).is_some());
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!(
                "{COOKIE}={}; {COOKIE}={}",
                "a".repeat(64),
                "b".repeat(64)
            ))
            .unwrap(),
        );
        assert!(cookie(&headers).is_none());
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("__Host-prokrust-session=token"),
        );
        assert!(cookie(&headers).is_none());
    }
    async fn request(
        address: std::net::SocketAddr,
        method: &str,
        path: &str,
        headers: &str,
        body: &str,
    ) -> String {
        use std::io::{Read, Write};
        let (method, path, headers, body) = (
            method.to_owned(),
            path.to_owned(),
            headers.to_owned(),
            body.to_owned(),
        );
        tokio::task::spawn_blocking(move||{
            let mut stream=std::net::TcpStream::connect(address).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            write!(stream,"{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            let mut bytes=Vec::new();stream.read_to_end(&mut bytes).unwrap();String::from_utf8(bytes).unwrap()
        }).await.unwrap()
    }
    #[tokio::test]
    async fn browser_cookie_cannot_bypass_origin_expiry_or_logout() {
        use axum::routing::post;
        let kube_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let kube_address = kube_listener.local_addr().unwrap();
        let kube_app=Router::new().route("/apis/authentication.k8s.io/v1/selfsubjectreviews",post(|headers:HeaderMap|async move {
            if headers.get(header::AUTHORIZATION).is_some_and(|h|h=="Bearer test-caller") {
                (StatusCode::CREATED,Json(serde_json::json!({"apiVersion":"authentication.k8s.io/v1","kind":"SelfSubjectReview","status":{"userInfo":{"username":"test-user"}}})))
            } else {(StatusCode::UNAUTHORIZED,Json(serde_json::json!({"kind":"Status","apiVersion":"v1","status":"Failure","code":401,"reason":"Unauthorized","message":"test"})))}
        }));
        let title = Arc::new(Mutex::new("Research".to_string()));
        let current_title = title.clone();
        let kube_app = kube_app.route("/api/v1/namespaces/tenant", get(move |headers: HeaderMap| {
            let title = current_title.clone();
            async move {
                assert_eq!(headers[header::AUTHORIZATION], "Bearer test-caller");
                Json(serde_json::json!({"apiVersion":"v1","kind":"Namespace","metadata":{
                    "name":"tenant","annotations":{"prokrust.ai/workspace-title":*title.lock().unwrap()}
                }}))
            }
        }));
        let kube_task =
            tokio::spawn(async move { axum::serve(kube_listener, kube_app).await.unwrap() });
        let sessions = Sessions {
            origin: Some("https://ui.example.test".into()),
            entries: Arc::new(Mutex::new(HashMap::new())),
            kube: Arc::new(Kubernetes::new(kube::Config::new(
                format!("http://{kube_address}").parse().unwrap(),
            ))),
        };
        let app = Router::new()
            .route("/auth/session", get(restore).post(login).delete(logout))
            .with_state(sessions.clone())
            .route(
                "/prokrust.test/Read",
                post(|headers: HeaderMap| async move {
                    if headers
                        .get(header::AUTHORIZATION)
                        .is_some_and(|h| h == "Bearer test-caller")
                    {
                        StatusCode::OK
                    } else {
                        StatusCode::UNAUTHORIZED
                    }
                }),
            )
            .layer(middleware::from_fn_with_state(
                sessions.clone(),
                authenticate,
            ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let good = "Origin: https://ui.example.test\r\nX-Prokrust-CSRF: 1\r\nAuthorization: Bearer test-caller\r\n";
        let cross = "Origin: https://other.example.test\r\nX-Prokrust-CSRF: 1\r\nAuthorization: Bearer test-caller\r\n";
        assert!(
            request(
                address,
                "POST",
                "/auth/session",
                cross,
                r#"{"namespace":"tenant"}"#
            )
            .await
            .starts_with("HTTP/1.1 403")
        );
        let logged_in = request(
            address,
            "POST",
            "/auth/session",
            good,
            r#"{"namespace":"tenant"}"#,
        )
        .await;
        assert!(logged_in.starts_with("HTTP/1.1 200"), "{logged_in}");
        let cookie = logged_in
            .lines()
            .find_map(|l| l.strip_prefix("set-cookie: "))
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        assert!(logged_in.contains("HttpOnly; Secure; SameSite=Strict"));
        assert!(!logged_in.contains("test-caller"));
        assert!(logged_in.contains(r#""workspace_title":"Research""#));
        *title.lock().unwrap() = "New title".into();
        let auth = format!(
            "Origin: https://ui.example.test\r\nX-Prokrust-CSRF: 1\r\nCookie: {cookie}\r\n"
        );
        assert!(
            request(address, "POST", "/prokrust.test/Read", &auth, "{}")
                .await
                .starts_with("HTTP/1.1 200")
        );
        assert!(
            request(
                address,
                "POST",
                "/prokrust.test/Read",
                &format!("Cookie: {cookie}\r\n"),
                "{}"
            )
            .await
            .starts_with("HTTP/1.1 403")
        );
        assert!(
            request(
                address,
                "GET",
                "/auth/session",
                &format!("Cookie: {cookie}\r\nSec-Fetch-Site: same-origin\r\n"),
                ""
            )
            .await
            .contains(r#""workspace_title":"New title""#)
        );
        assert!(
            request(
                address,
                "GET",
                "/auth/session",
                &format!("Cookie: {cookie}\r\nSec-Fetch-Site: cross-site\r\n"),
                ""
            )
            .await
            .starts_with("HTTP/1.1 403")
        );
        assert!(
            request(address, "DELETE", "/auth/session", &auth, "")
                .await
                .starts_with("HTTP/1.1 200")
        );
        assert!(
            request(address, "POST", "/prokrust.test/Read", &auth, "{}")
                .await
                .starts_with("HTTP/1.1 401")
        );
        let id = "a".repeat(64);
        sessions.entries.lock().unwrap().insert(
            id.clone(),
            Entry {
                token: "test-caller".into(),
                namespace: "tenant".into(),
                expires: Instant::now() - Duration::from_secs(1),
            },
        );
        assert!(
            request(
                address,
                "GET",
                "/auth/session",
                &format!("Cookie: {COOKIE}={id}\r\n"),
                ""
            )
            .await
            .starts_with("HTTP/1.1 401")
        );
        task.abort();
        kube_task.abort();
    }
}
