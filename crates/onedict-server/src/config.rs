use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use onedict_server_api::OidcConfig;
use anyhow::{Context, bail};
use serde::{Deserialize, Deserializer, de};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListenAddr {
    Tcp(SocketAddr),
    #[cfg(unix)]
    Unix(PathBuf),
    #[cfg(target_os = "linux")]
    AbstractUnix(String),
}

impl fmt::Display for ListenAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp(addr) => write!(f, "{addr}"),
            #[cfg(unix)]
            Self::Unix(path) => write!(f, "unix://{}", path.display()),
            #[cfg(target_os = "linux")]
            Self::AbstractUnix(name) => write!(f, "unix://@{name}"),
        }
    }
}

impl<'de> Deserialize<'de> for ListenAddr {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        let stripped = raw.strip_prefix("unix://");
        let candidate = stripped.unwrap_or(&raw);
        #[cfg(target_os = "linux")]
        if let Some(name) = candidate.strip_prefix('@') {
            if name.is_empty() {
                return Err(de::Error::custom(
                    "abstract unix socket name must not be empty",
                ));
            }
            return Ok(Self::AbstractUnix(name.to_owned()));
        }
        #[cfg(unix)]
        if stripped.is_some() || raw.starts_with('/') {
            if candidate.is_empty() {
                return Err(de::Error::custom("unix socket path must not be empty"));
            }
            return Ok(Self::Unix(PathBuf::from(candidate)));
        }
        raw.parse::<SocketAddr>()
            .map(Self::Tcp)
            .map_err(|_| de::Error::custom(format!("invalid socket address syntax: {raw}")))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default = "default_listen")]
    listen: ListenAddr,
    oidc: RawOidcConfig,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOidcConfig {
    issuer: String,
    public_url: String,
    client_id: Option<String>,
    client_id_file: Option<PathBuf>,
    client_secret: Option<String>,
    client_secret_file: Option<PathBuf>,
}

pub struct Config {
    pub listen: ListenAddr,
    pub oidc: OidcConfig,
}

fn default_listen() -> ListenAddr {
    ListenAddr::Tcp(SocketAddr::from(([127, 0, 0, 1], 8766)))
}

fn resolve_secret(
    field: &str,
    inline: Option<String>,
    file: Option<PathBuf>,
) -> anyhow::Result<String> {
    match (inline, file) {
        (Some(_), Some(_)) => {
            bail!("Invalid configuration: specify either `{field}` or `{field}_file`, not both")
        }
        (Some(value), None) => Ok(value),
        (None, Some(path)) => {
            let value = std::fs::read_to_string(&path)
                .with_context(|| format!("Could not read `{field}_file`: {}", path.display()))?;
            Ok(value.trim().to_owned())
        }
        (None, None) => {
            bail!("Invalid configuration: missing `{field}` or `{field}_file`")
        }
    }
}

impl Config {
    pub fn load(data_dir: &Path, explicit: Option<&Path>) -> anyhow::Result<Self> {
        let default = data_dir.join("config.json");
        let path = explicit.unwrap_or(&default);
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("Could not read configuration: {}", path.display()))?;
        let raw: RawConfig = serde_json::from_str(&text)
            .with_context(|| format!("Invalid configuration: {}", path.display()))?;
        let client_id = resolve_secret("client_id", raw.oidc.client_id, raw.oidc.client_id_file)?;
        let client_secret = resolve_secret(
            "client_secret",
            raw.oidc.client_secret,
            raw.oidc.client_secret_file,
        )?;
        Ok(Self {
            listen: raw.listen,
            oidc: OidcConfig {
                issuer: raw.oidc.issuer,
                public_url: raw.oidc.public_url,
                client_id,
                client_secret,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_config(listen: &str) -> String {
        format!(
            r#"{{"listen":"{listen}","oidc":{{"issuer":"https://id.example.com","client_id":"cid","client_secret":"csec","public_url":"https://anki.example.com"}}}}"#
        )
    }

    #[test]
    fn config_file_precedence() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::write(
            root.path().join("config.json"),
            sample_config("127.0.0.1:9000"),
        )?;
        assert_eq!(
            Config::load(root.path(), None)?.listen,
            ListenAddr::Tcp(SocketAddr::from(([127, 0, 0, 1], 9000)))
        );
        let explicit = root.path().join("explicit.json");
        std::fs::write(&explicit, sample_config("127.0.0.1:9001"))?;
        assert_eq!(
            Config::load(root.path(), Some(&explicit))?.listen,
            ListenAddr::Tcp(SocketAddr::from(([127, 0, 0, 1], 9001)))
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn parses_unix_socket_listen_paths() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        for raw in [
            "/run/onedict-server/onedict-server.sock",
            "unix:///run/onedict-server/onedict-server.sock",
        ] {
            std::fs::write(root.path().join("config.json"), sample_config(raw))?;
            assert_eq!(
                Config::load(root.path(), None)?.listen,
                ListenAddr::Unix(PathBuf::from("/run/onedict-server/onedict-server.sock"))
            );
        }
        #[cfg(target_os = "linux")]
        for raw in ["@onedict-server", "unix://@onedict-server"] {
            std::fs::write(root.path().join("config.json"), sample_config(raw))?;
            assert_eq!(
                Config::load(root.path(), None)?.listen,
                ListenAddr::AbstractUnix("onedict-server".into())
            );
        }
        Ok(())
    }

    #[test]
    fn resolves_oidc_secret_files_and_rejects_conflicts() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let id_file = root.path().join("client_id");
        let secret_file = root.path().join("client_secret");
        std::fs::write(&id_file, "my-client-id\n")?;
        std::fs::write(&secret_file, "  my-secret-value \n")?;

        let cfg_path = root.path().join("config.json");
        std::fs::write(
            &cfg_path,
            serde_json::json!({
                "oidc": {
                    "issuer": "https://id.example.com",
                    "public_url": "https://anki.example.com",
                    "client_id_file": id_file,
                    "client_secret_file": secret_file,
                }
            })
            .to_string(),
        )?;
        let loaded = Config::load(root.path(), None)?;
        assert_eq!(loaded.oidc.client_id, "my-client-id");
        assert_eq!(loaded.oidc.client_secret, "my-secret-value");

        // Specifying both inline and *_file must fail.
        std::fs::write(
            &cfg_path,
            serde_json::json!({
                "oidc": {
                    "issuer": "https://id.example.com",
                    "public_url": "https://anki.example.com",
                    "client_id": "inline",
                    "client_id_file": id_file,
                    "client_secret": "inline-secret",
                }
            })
            .to_string(),
        )?;
        assert!(Config::load(root.path(), None).is_err());
        Ok(())
    }
}
