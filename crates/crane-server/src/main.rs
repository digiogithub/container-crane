//! container-crane server entry point.

use anyhow::Context;
use clap::Parser;
use crane_server::config::{Config, LogFormat};
use crane_server::state::AppState;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Config::parse();
    init_tracing(&config);

    let state = AppState::open(config.clone()).await?;
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    if config.snapshot_interval > 0 {
        crane_server::jobs::spawn_snapshots(
            state.clone(),
            std::time::Duration::from_secs(config.snapshot_interval),
            shutdown_rx,
        );
    }
    let app = crane_server::api::router(state);

    if config.http_disabled {
        anyhow::bail!("HTTPS listener not implemented yet; --http-disabled leaves nothing to serve");
    }
    let listener =
        tokio::net::TcpListener::bind(config.bind).await.with_context(|| format!("binding {}", config.bind))?;
    tracing::info!(addr = %config.bind, version = env!("CARGO_PKG_VERSION"), "container-crane listening");
    axum::serve(listener, app).with_graceful_shutdown(shutdown_signal()).await?;
    let _ = shutdown_tx.send(true);
    tracing::info!("shut down");
    Ok(())
}

fn init_tracing(config: &Config) {
    let filter = EnvFilter::try_new(&config.log_level).unwrap_or_else(|_| EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    match config.log_format {
        LogFormat::Json => builder.json().init(),
        LogFormat::Pretty => builder.init(),
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
}
