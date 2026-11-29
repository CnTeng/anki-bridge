//! Administrator-provisioned accounts, loaded once from users.json.
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use anki::sync::error::{HttpResult, OrHttpErr};
use axum::http::StatusCode;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    sync_key: String,
    oidc: Option<OidcIdentity>,
}

#[derive(Deserialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
struct OidcIdentity {
    issuer: String,
    subject: String,
}

pub(super) struct Accounts(BTreeMap<String, Credentials>);

impl Accounts {
    pub fn open(base: &Path) -> HttpResult<Self> {
        let data = std::fs::read(base.join("users.json")).or_internal_err("read users.json")?;
        let users: BTreeMap<String, Credentials> =
            serde_json::from_slice(&data).or_bad_request("invalid users.json")?;
        if users.is_empty() {
            return None.or_bad_request("users.json must contain at least one account");
        }
        let mut keys = HashSet::new();
        let mut identities = HashSet::new();
        for (name, credentials) in &users {
            if name.is_empty()
                || name.len() > 128
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
                || matches!(name.as_str(), "." | "..")
            {
                return None.or_bad_request("invalid username in users.json");
            }
            if let Some(identity) = &credentials.oidc
                && (identity.issuer.is_empty()
                    || identity.subject.is_empty()
                    || !identities.insert(identity))
            {
                return None
                    .or_bad_request("OIDC identities must be nonempty and unique in users.json");
            }
            if credentials.sync_key.len() != 64
                || !credentials.sync_key.bytes().all(|c| c.is_ascii_hexdigit())
                || !keys.insert(&credentials.sync_key)
            {
                return None.or_bad_request(
                    "sync_key must be 64 hexadecimal characters and unique per account",
                );
            }
        }
        Ok(Self(users))
    }

    pub fn exists(&self, username: &str) -> bool {
        self.0.contains_key(username)
    }

    pub fn authenticate_sync_key(&self, username: &str, sync_key: &str) -> HttpResult<String> {
        self.0
            .get(username)
            .filter(|account| account.sync_key == sync_key)
            .map(|account| account.sync_key.clone())
            .or_http_err(StatusCode::UNAUTHORIZED, "Invalid account or sync key")
    }

    pub fn oidc_login(&self, issuer: &str, subject: &str) -> HttpResult<(String, String)> {
        self.0
            .iter()
            .find_map(|(name, account)| {
                account
                    .oidc
                    .as_ref()
                    .filter(|identity| identity.issuer == issuer && identity.subject == subject)
                    .map(|_| (name.clone(), account.sync_key.clone()))
            })
            .or_http_err(
                StatusCode::FORBIDDEN,
                "OIDC identity is not provisioned for this service",
            )
    }

    pub fn authorize(&self, token: &str) -> HttpResult<String> {
        self.0
            .iter()
            .find_map(|(name, account)| (account.sync_key == token).then(|| name.clone()))
            .or_http_err(StatusCode::UNAUTHORIZED, "Invalid account key")
    }
}
