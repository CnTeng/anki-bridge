use std::net::SocketAddr;
use std::path::Path;

use anki_bridge_api::OidcConfig;
use anyhow::Context;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub listen: SocketAddr,
    pub oidc: Option<OidcConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 8766)),
            oidc: None,
        }
    }
}

impl Config {
    pub fn load(data_dir: &Path, explicit: Option<&Path>) -> anyhow::Result<Self> {
        let default = data_dir.join("config.json");
        let path = explicit.unwrap_or(&default);
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("Invalid configuration: {}", path.display())),
            Err(error) if explicit.is_none() && error.kind() == std::io::ErrorKind::NotFound => {
                Ok(Self::default())
            }
            Err(error) => Err(error)
                .with_context(|| format!("Could not read configuration: {}", path.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_file_precedence() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        assert_eq!(Config::load(root.path(), None)?.listen.port(), 8766);
        std::fs::write(
            root.path().join("config.json"),
            r#"{"listen":"127.0.0.1:9000"}"#,
        )?;
        assert_eq!(Config::load(root.path(), None)?.listen.port(), 9000);
        let explicit = root.path().join("explicit.json");
        std::fs::write(&explicit, r#"{"listen":"127.0.0.1:9001"}"#)?;
        assert_eq!(
            Config::load(root.path(), Some(&explicit))?.listen.port(),
            9001
        );
        Ok(())
    }
}
