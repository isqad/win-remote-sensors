mod collector;
mod config;

use anyhow::{Context, Result};
use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use collector::Collector;
use config::Config;
use remote_sensors_protocol::MetricsSnapshot;
use std::{path::PathBuf, sync::Arc};
use tokio::sync::RwLock;
use tracing::{error, info};

#[derive(Clone)]
struct AppState {
    token: Arc<str>,
    metrics: Arc<RwLock<Option<MetricsSnapshot>>>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let path = config_path();
    let config = if path.exists() {
        Config::load(&path)?
    } else {
        info!(path = %path.display(), "configuration file not found, using defaults");
        Config::default()
    };
    if config.auth_token.is_empty() {
        tracing::warn!(
            "auth_token is empty; API is accessible to the local network without authentication"
        );
    }

    let state = AppState {
        token: Arc::from(config.auth_token.as_str()),
        metrics: Arc::new(RwLock::new(None)),
    };
    let sampler_state = state.clone();
    let interval = config.sample_interval();
    tokio::spawn(async move {
        let mut collector = Collector::new();
        loop {
            match collector.sample() {
                Ok(metrics) => *sampler_state.metrics.write().await = Some(metrics),
                Err(error) => error!(%error, "failed to sample system metrics"),
            }
            tokio::time::sleep(interval).await;
        }
    });

    let app = Router::new()
        .route("/health", get(health))
        .route("/v1/metrics", get(metrics))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(config.listen)
        .await
        .with_context(|| format!("failed to bind {}", config.listen))?;
    info!(address = %config.listen, "remote sensors agent is listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP server failed")?;
    Ok(())
}

fn config_path() -> PathBuf {
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--config" {
            if let Some(path) = args.next() {
                return path.into();
            }
        }
    }
    PathBuf::from("/etc/win-remote-sensors/server.toml")
}

async fn health() -> &'static str {
    "ok"
}

async fn metrics(State(state): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    if !state.token.is_empty() {
        let expected = format!("Bearer {}", state.token);
        if headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            != Some(expected.as_str())
        {
            return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
        }
    }
    match state.metrics.read().await.clone() {
        Some(metrics) => Json(metrics).into_response(),
        None => (StatusCode::SERVICE_UNAVAILABLE, "metrics are not ready").into_response(),
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };
    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = terminate => {} }
}
