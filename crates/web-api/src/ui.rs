use axum::{
    Router,
    extract::Request,
    http::{
        HeaderValue, Method,
        header::{ACCEPT, IF_MODIFIED_SINCE, LAST_MODIFIED},
    },
    middleware,
    response::Redirect,
    routing::get,
};
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

fn resource_name(name: &str) -> bool {
    crate::kubernetes::validate_identity("ui", name).is_ok()
}

// Keep the HTML entry point limited to routes defined by ui/src/router.ts.
fn ui_route(path: &str) -> bool {
    let Some(path) = path.strip_prefix('/') else {
        return false;
    };
    let parts: Vec<_> = path.strip_suffix('/').unwrap_or(path).split('/').collect();
    match parts.as_slice() {
        [
            "activity" | "data" | "queries" | "query" | "train" | "model" | "predict" | "settings"
            | "setup" | "license",
        ] => true,
        [
            "data",
            "connections" | "tables" | "graphs" | "table-snapshots" | "graph-snapshots",
            tail @ ..,
        ] => match tail {
            [] => true,
            [name] => resource_name(name),
            _ => false,
        },
        ["queries", query]
        | [
            "queries",
            query,
            "definition" | "runs" | "models" | "predictions",
        ] => resource_name(query),
        ["queries", query, "runs", "run" | "study", name]
        | ["queries", query, "models", name]
        | ["queries", query, "predictions", "run" | "endpoint", name] => {
            resource_name(query) && resource_name(name)
        }
        ["train", "run" | "study", name]
        | ["model", name]
        | ["predict", "run" | "endpoint", name] => resource_name(name),
        ["settings", "workspace", "storage" | "policy" | "ballista"]
        | ["settings", "installation", "license" | "connectors"]
        | ["settings", "workspace" | "installation" | "browser"] => true,
        _ => false,
    }
}

fn accepts_html(request: &Request) -> bool {
    request.headers().get(ACCEPT).is_none_or(|accept| {
        accept.to_str().is_ok_and(|value| {
            value.split(',').any(|entry| {
                entry
                    .split(';')
                    .next()
                    .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("text/html"))
            })
        })
    })
}

/// Mount only the trusted build output. RPCs retain their existing fallback and authorization.
pub fn with_ui(router: Router, directory: impl AsRef<std::path::Path>) -> Router {
    let assets = ServeDir::new(&directory);
    let index = ServeFile::new(directory.as_ref().join("index.html"));
    let files = Router::new()
        .fallback(move |mut request: Request| {
            let assets = assets.clone();
            let index = index.clone();
            async move {
                // Reproducible images give different releases the same file timestamps.
                // Only the content-hashed asset URLs can safely reuse a cached response.
                let versioned = request.uri().path().starts_with("/assets/");
                if !versioned {
                    request.headers_mut().remove(IF_MODIFIED_SINCE);
                }
                let response = if matches!(*request.method(), Method::GET | Method::HEAD)
                    && ui_route(request.uri().path())
                    && accepts_html(&request)
                {
                    index.oneshot(request).await
                } else {
                    assets.oneshot(request).await
                };
                let mut response = response.unwrap_or_else(|never| match never {});
                if !versioned {
                    response.headers_mut().remove(LAST_MODIFIED);
                }
                response
            }
        })
        .layer(middleware::map_response(|mut response: axum::response::Response| async move {
            for (name, value) in [
                ("content-security-policy", "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; font-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"),
                ("x-content-type-options", "nosniff"),
                ("referrer-policy", "no-referrer"),
                ("cache-control", "no-cache"),
            ] {
                response.headers_mut().insert(name, HeaderValue::from_static(value));
            }
            response
        }));
    router
        .route("/", get(|| async { Redirect::temporary("/ui/") }))
        .nest_service("/ui", files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        sync::Arc,
    };

    #[tokio::test]
    async fn serves_ui_with_headers_and_preserves_rpc_authentication() {
        let directory =
            std::env::temp_dir().join(format!("prokrust-ui-test-{}", std::process::id()));
        std::fs::create_dir_all(directory.join("assets")).unwrap();
        std::fs::write(
            directory.join("index.html"),
            "<!doctype html><title>Prokrust</title>",
        )
        .unwrap();
        std::fs::write(directory.join("assets/app.js"), "export const ui = true;").unwrap();
        // Published images use the epoch for every version of index.html.
        std::fs::File::open(directory.join("index.html"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        let config = kube::Config::new("http://127.0.0.1:1".parse().unwrap());
        let app = with_ui(crate::router(Arc::new(config)), &directory);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let direct = [
            ("/", "GET", "text/html", "307", "location: /ui/"),
            (
                "/ui/assets/app.js",
                "GET",
                "*/*",
                "200",
                "export const ui = true",
            ),
            ("/healthz", "GET", "*/*", "200", "ok"),
            (
                "/ui/queries/example/models/demo",
                "HEAD",
                "text/html",
                "200",
                "content-type: text/html",
            ),
            ("/ui/queries/missing.js", "GET", "*/*", "404", ""),
            (
                "/ui/queries/example/models/app.js",
                "GET",
                "application/javascript",
                "404",
                "",
            ),
            (
                "/ui/settings/workspace/policy",
                "POST",
                "text/html",
                "405",
                "",
            ),
            (
                "/prokrust.api.v1alpha1.CatalogService/ListTables",
                "POST",
                "application/json",
                "401",
                "unauthenticated",
            ),
        ];
        let navigations = [
            "/ui/",
            "/ui/index.html",
            "/ui/activity",
            "/ui/data/graphs/commerce?uid=exact",
            "/ui/queries/new/definition",
            "/ui/queries/order.value/runs/study/my-study",
            "/ui/queries/order-value/predictions/endpoint/demo",
            "/ui/train/run/my-run",
            "/ui/predict/endpoint/my-endpoint",
            "/ui/settings/workspace/policy",
            "/ui/settings/installation/connectors",
            "/ui/settings/browser",
            "/ui/settings/browser?reload=1",
        ];
        let not_found = [
            "/ui/unknown",
            "/ui/missing.js",
            "/ui/assets/missing.js",
            "/ui/data/graphs/commerce/unknown",
            "/ui/settings/workspace/unknown",
            "/ui/settings/browser/unknown",
            "/ui/queries/order-value/runs/unknown/example",
            "/ui/data/graphs/%2e%2e",
            "/ui/%2e%2e/Cargo.toml",
        ];
        let cases = direct
            .into_iter()
            .chain(
                navigations
                    .map(|path| (path, "GET", "text/html", "200", "<title>Prokrust</title>")),
            )
            .chain(not_found.map(|path| (path, "GET", "text/html", "404", "")));
        for (path, method, accept, status, contains) in cases {
            let response = tokio::task::spawn_blocking(move || {
                let mut socket = std::net::TcpStream::connect(address).unwrap();
                socket.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
                write!(socket, "{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nAccept: {accept}\r\nIf-Modified-Since: Thu, 01 Jan 1970 00:00:00 GMT\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}").unwrap();
                let mut bytes = Vec::new(); socket.read_to_end(&mut bytes).unwrap();
                String::from_utf8(bytes).unwrap()
            }).await.unwrap();
            assert!(
                response.starts_with(&format!("HTTP/1.1 {status}")),
                "{path}: {response}"
            );
            assert!(response.contains(contains), "{path}: {response}");
            if path.starts_with("/ui/") && status == "200" {
                assert_eq!(
                    response.contains("last-modified:"),
                    path.starts_with("/ui/assets/"),
                    "{path}: {response}"
                );
                assert!(response.contains("content-security-policy:"));
                assert!(response.contains("x-content-type-options: nosniff"));
            }
        }
        server.abort();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
