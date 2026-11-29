mod config;

use std::net::SocketAddr;
use std::path::PathBuf;

use anki_bridge_api as api;
use anki_bridge_server::AccountStore;
use anyhow::Context;
use clap::Parser;
use config::Config;

#[derive(Parser)]
#[command(
    version,
    about = "Anki sync service with REST API and OpenID Connect authentication"
)]
struct Cli {
    /// Service storage directory.
    #[arg(long, env = "ANKI_BRIDGE_DATA_DIR", default_value = "data")]
    data_dir: PathBuf,
    /// JSON settings file. Defaults to config.json in the data directory.
    #[arg(long)]
    config: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Cli::parse();
    anki::log::set_global_logger(None)?;
    let config = Config::load(&args.data_dir, args.config.as_deref())?;
    let listener = tokio::net::TcpListener::bind(config.listen)
        .await
        .with_context(|| format!("Could not listen on {}", config.listen))?;
    let address = listener.local_addr()?;
    let server = AccountStore::open(&args.data_dir)
        .map_err(|error| anyhow::anyhow!("Could not start the Anki sync service: {error}"))?;
    let mut app = api::router(server.clone());
    if let Some(oidc) = config.oidc {
        app = app.merge(api::oidc_router(server.clone(), oidc).await?);
    }
    eprintln!("Listening on http://{address}");
    eprintln!("Data directory: {}", args.data_dir.display());
    let served = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await;
    let closed = server.shutdown().await;
    served?;
    closed.map_err(|error| anyhow::anyhow!("Could not close the Anki sync service: {error}"))?;
    drop(server);
    eprintln!("Service stopped; collection closed.");
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => (),
            _ = terminate.recv() => (),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
