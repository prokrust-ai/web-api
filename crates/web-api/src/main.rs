use std::{net::SocketAddr, sync::Arc};

use prokrust_web_api::{WorkloadPlacementProfile, router_with_placement, with_ui};

#[tokio::main]
async fn main() -> std::process::ExitCode {
    std::panic::set_hook(Box::new(|panic| {
        let trace = std::backtrace::Backtrace::capture();
        let backtrace = (trace.status() == std::backtrace::BacktraceStatus::Captured)
            .then(|| trace.to_string());
        eprintln!(
            "{}",
            serde_json::json!({
                "level": "error",
                "component": env!("CARGO_PKG_NAME"),
                "message": "thread panicked",
                "location": panic.location().map(|location| location.to_string()),
                "backtrace": backtrace,
            })
        );
    }));
    match run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!(
                "{}",
                serde_json::json!({
                    "level": "error",
                    "component": env!("CARGO_PKG_NAME"),
                    "message": error.to_string(),
                })
            );
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    eprintln!(
        "{}",
        serde_json::json!({
            "level": "info",
            "component": env!("CARGO_PKG_NAME"),
            "message": "starting",
            "version": option_env!("PROKRUST_BUILD_VERSION").filter(|version| !version.is_empty()).unwrap_or(env!("CARGO_PKG_VERSION")),
        })
    );
    let placement = match std::env::var("PROKRUST_WORKLOAD_PLACEMENT_PROFILE") {
        Ok(value) => WorkloadPlacementProfile::parse(&value)?,
        Err(std::env::VarError::NotPresent) => WorkloadPlacementProfile::default(),
        Err(error) => return Err(error.into()),
    };
    let mut config = kube::Config::infer().await?;
    if let Ok(namespace) = std::env::var("PROKRUST_SYSTEM_NAMESPACE") {
        config.default_namespace = namespace;
    }
    let bind: SocketAddr = std::env::var("PROKRUST_WEB_API_BIND")
        .unwrap_or_else(|_| "0.0.0.0:8080".to_owned())
        .parse()?;
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let mut app = router_with_placement(Arc::new(config), placement);
    if let Ok(directory) = std::env::var("PROKRUST_UI_DIR") {
        if !std::path::Path::new(&directory)
            .join("index.html")
            .is_file()
        {
            return Err("PROKRUST_UI_DIR must contain the built index.html".into());
        }
        app = with_ui(app, directory);
    }
    eprintln!(
        "{}",
        serde_json::json!({
            "level": "info",
            "component": env!("CARGO_PKG_NAME"),
            "message": format!("prokrust-web-api listening on {}", listener.local_addr()?),
        })
    );
    axum::serve(listener, app).await?;
    Ok(())
}
