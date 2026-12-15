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
    crane_server::jobs::spawn_snapshots(state.clone(), shutdown_rx.clone());
    crane_server::backup_s3::spawn_scheduler(state.clone(), shutdown_rx.clone());
    crane_server::jobs::spawn_git_auto_update(state.clone(), shutdown_rx.clone());
    crane_server::project_watch::spawn(state.clone(), shutdown_rx.clone());
    if !config.tunnel_disabled {
        let addr = config.tunnel_listen();
        let listener =
            tokio::net::TcpListener::bind(addr).await.with_context(|| format!("binding the edge tunnel on {addr}"))?;
        tracing::info!(%addr, fingerprint = %state.tunnels().fingerprint(), "edge tunnel listening");
        let tunnels = state.tunnels().clone();
        tokio::spawn(async move {
            if let Err(e) = crane_server::tunnel::serve(tunnels, listener, shutdown_rx).await {
                tracing::error!(error = %e, "edge tunnel listener stopped");
            }
        });
    }
    let app = crane_server::api::router(state.clone());

    if config.http_disabled && config.https_disabled {
        anyhow::bail!("--http-disabled and --https-disabled together leave nothing to serve");
    }
    let (stop_tx, _) = tokio::sync::broadcast::channel::<()>(1);
    let mut servers = tokio::task::JoinSet::new();

    if !config.https_disabled {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let m = crane_server::tls::load_or_create(&config.data, config.tls_cert.as_deref(), config.tls_key.as_deref())
            .context("preparing the HTTPS certificate")?;
        let tls = axum_server::tls_rustls::RustlsConfig::from_pem(m.cert_pem, m.key_pem)
            .await
            .context("loading the HTTPS certificate")?;
        state.set_https(tls.clone());
        let handle = axum_server::Handle::new();
        let mut stop = stop_tx.subscribe();
        let h = handle.clone();
        tokio::spawn(async move {
            let _ = stop.recv().await;
            h.graceful_shutdown(Some(std::time::Duration::from_secs(10)));
        });
        let addr = config.bind_https;
        let app = app.clone().layer(axum::Extension(crane_server::tls::OverTls));
        tracing::info!(%addr, self_signed = m.self_signed, "HTTPS listening");
        servers.spawn(async move {
            axum_server::bind_rustls(addr, tls)
                .handle(handle)
                .serve(app.into_make_service_with_connect_info::<std::net::SocketAddr>())
                .await
                .with_context(|| format!("HTTPS listener on {addr}"))
        });
    }
    let http_off = state.runtime_settings().await.http_enabled == Some(false) && !config.https_disabled;
    if http_off {
        tracing::warn!("plain HTTP is disabled in the settings: only HTTPS is served");
    }
    if !config.http_disabled && !http_off {
        let listener =
            tokio::net::TcpListener::bind(config.bind).await.with_context(|| format!("binding {}", config.bind))?;
        tracing::info!(addr = %config.bind, "HTTP listening");
        let mut stop = stop_tx.subscribe();
        servers.spawn(async move {
            axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
                .with_graceful_shutdown(async move {
                    let _ = stop.recv().await;
                })
                .await
                .context("HTTP listener")
        });
    }
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "container-crane started");

    let mut result = Ok(());
    tokio::select! {
        _ = shutdown_signal() => {}
        _ = state.restart_requested() => {
            // Give the response that asked for it time to leave.
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            tracing::warn!("restarting to apply a restored backup; start the server again if no supervisor does");
        }
        Some(r) = servers.join_next() => {
            result = r.context("listener task").and_then(|r| r);
        }
    }
    let _ = stop_tx.send(());
    while servers.join_next().await.is_some() {}
    let _ = shutdown_tx.send(true);
    result?;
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
