mod config;

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Context;
use clap::Parser;
use config::{Config, ListenAddr};
use onedict_server_api as api;
use onedict_server_sync::AccountStore;

#[derive(Parser)]
#[command(
    version,
    about = "Anki sync service with REST API and OpenID Connect authentication"
)]
struct Cli {
    /// Service storage directory.
    #[arg(long, env = "ONEDICT_SERVER_DATA_DIR", default_value = "data")]
    data_dir: PathBuf,
    /// JSON settings file. Defaults to config.json in the data directory.
    #[arg(long)]
    config: Option<PathBuf>,
}

enum BoundListener {
    Tcp(tokio::net::TcpListener),
    #[cfg(unix)]
    Unix(tokio::net::UnixListener, Option<PathBuf>, String),
}

impl BoundListener {
    async fn bind(addr: ListenAddr) -> anyhow::Result<Self> {
        match addr {
            ListenAddr::Tcp(sock) => {
                let listener = tokio::net::TcpListener::bind(sock)
                    .await
                    .with_context(|| format!("Could not listen on {sock}"))?;
                Ok(Self::Tcp(listener))
            }
            #[cfg(unix)]
            ListenAddr::Unix(path) => {
                use std::os::unix::fs::{FileTypeExt, PermissionsExt};

                if let Ok(meta) = std::fs::symlink_metadata(&path) {
                    if meta.file_type().is_socket() {
                        std::fs::remove_file(&path).with_context(|| {
                            format!("Could not remove stale socket {}", path.display())
                        })?;
                    } else {
                        anyhow::bail!(
                            "Could not listen on {}: path exists and is not a socket",
                            path.display()
                        );
                    }
                }
                let listener = tokio::net::UnixListener::bind(&path)
                    .with_context(|| format!("Could not listen on {}", path.display()))?;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666))
                    .with_context(|| format!("Could not chmod socket {}", path.display()))?;
                let display = format!("unix://{}", path.display());
                Ok(Self::Unix(listener, Some(path), display))
            }
            #[cfg(target_os = "linux")]
            ListenAddr::AbstractUnix(name) => {
                use std::os::linux::net::SocketAddrExt;

                let sock = std::os::unix::net::SocketAddr::from_abstract_name(&name)
                    .with_context(|| format!("Invalid abstract socket name @{name}"))?;
                let std_listener = std::os::unix::net::UnixListener::bind_addr(&sock)
                    .with_context(|| format!("Could not listen on @{name}"))?;
                std_listener.set_nonblocking(true)?;
                let listener = tokio::net::UnixListener::from_std(std_listener)?;
                Ok(Self::Unix(listener, None, format!("unix://@{name}")))
            }
        }
    }

    fn display_addr(&self) -> anyhow::Result<String> {
        match self {
            Self::Tcp(listener) => Ok(format!("http://{}", listener.local_addr()?)),
            #[cfg(unix)]
            Self::Unix(_, _, display) => Ok(display.clone()),
        }
    }

    async fn serve(self, app: axum::Router) -> std::io::Result<()> {
        match self {
            Self::Tcp(listener) => {
                axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .with_graceful_shutdown(shutdown_signal())
                .await
            }
            #[cfg(unix)]
            Self::Unix(listener, path, _) => {
                let res = axum::serve(listener, unix_connect_info(app))
                    .with_graceful_shutdown(shutdown_signal())
                    .await;
                if let Some(path) = path {
                    let _ = std::fs::remove_file(&path);
                }
                res
            }
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Cli::parse();
    anki::log::set_global_logger(None)?;
    let config = Config::load(&args.data_dir, args.config.as_deref())?;
    let listener = BoundListener::bind(config.listen).await?;
    let address = listener.display_addr()?;
    let server = AccountStore::open(&args.data_dir)
        .map_err(|error| anyhow::anyhow!("Could not start the Anki sync service: {error}"))?;
    let app = api::router(server.clone())
        .merge(api::oidc_router(server.clone(), config.oidc).await?)
        .merge(api::web_router());
    eprintln!("Listening on {address}");
    eprintln!("Data directory: {}", args.data_dir.display());
    let served = listener.serve(app).await;
    let closed = server.shutdown().await;
    served?;
    closed.map_err(|error| anyhow::anyhow!("Could not close the Anki sync service: {error}"))?;
    drop(server);
    eprintln!("Service stopped; collection closed.");
    Ok(())
}

#[cfg(unix)]
fn unix_connect_info(app: axum::Router) -> axum::Router {
    use std::net::{IpAddr, Ipv4Addr};

    use axum::extract::{ConnectInfo, Request};
    use axum::middleware::{self, Next};

    app.layer(middleware::from_fn(
        |mut req: Request, next: Next| async move {
            let ip = req
                .headers()
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .or_else(|| {
                    req.headers()
                        .get("x-forwarded-for")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.split(',').next())
                })
                .and_then(|s| s.trim().parse::<IpAddr>().ok())
                .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
            req.extensions_mut()
                .insert(ConnectInfo(SocketAddr::new(ip, 0)));
            next.run(req).await
        },
    ))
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
