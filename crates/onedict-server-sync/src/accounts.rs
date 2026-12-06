//! SQLite-backed accounts, API tokens, web sessions, and device connect
//! requests. Accounts are bound by OIDC email; no local passwords exist.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anki::sync::error::{HttpResult, OrHttpErr};
use axum::http::StatusCode;
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

const SESSION_TTL_SECS: i64 = 30 * 24 * 60 * 60;
const CONNECT_TTL_SECS: i64 = 5 * 60;

#[derive(Debug, Clone, Serialize)]
pub struct UserProfile {
    pub email: String,
    pub display_name: String,
    pub sync_key: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiTokenInfo {
    pub id: String,
    pub name: String,
    pub token_prefix: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatedApiToken {
    pub id: String,
    pub name: String,
    pub token: String,
    pub token_prefix: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StartedConnect {
    pub id: String,
    pub poll_secret: String,
    pub expires_in: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectInfo {
    pub id: String,
    pub client_name: String,
    pub status: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LookupSummary {
    pub word: String,
    pub count: i64,
    pub last_context: String,
    pub last_seen_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PollConnectResult {
    Pending,
    Approved { email: String, token: String },
    Expired,
}

pub(super) struct Accounts {
    db: Connection,
}

impl Accounts {
    pub fn open(base: &Path) -> HttpResult<Self> {
        std::fs::create_dir_all(base).or_internal_err("create data directory")?;
        let db = Connection::open(base.join("onedict.db"))
            .or_internal_err("open bridge account database")?;
        db.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;

            CREATE TABLE IF NOT EXISTS users (
                email TEXT PRIMARY KEY,
                storage_id TEXT NOT NULL UNIQUE,
                oidc_issuer TEXT NOT NULL,
                oidc_subject TEXT NOT NULL,
                display_name TEXT NOT NULL DEFAULT '',
                sync_key TEXT NOT NULL UNIQUE,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS api_tokens (
                id TEXT PRIMARY KEY,
                email TEXT NOT NULL REFERENCES users(email) ON DELETE CASCADE,
                name TEXT NOT NULL,
                token_hash TEXT NOT NULL UNIQUE,
                token_prefix TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                last_used_at INTEGER
            );

            CREATE TABLE IF NOT EXISTS web_sessions (
                token_hash TEXT PRIMARY KEY,
                email TEXT NOT NULL REFERENCES users(email) ON DELETE CASCADE,
                created_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS connect_requests (
                id TEXT PRIMARY KEY,
                poll_secret_hash TEXT NOT NULL,
                client_name TEXT NOT NULL,
                status TEXT NOT NULL,
                email TEXT,
                issued_token TEXT,
                created_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS user_settings (
                email TEXT PRIMARY KEY REFERENCES users(email) ON DELETE CASCADE,
                data TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS lookup_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                email TEXT NOT NULL REFERENCES users(email) ON DELETE CASCADE,
                word TEXT NOT NULL,
                word_norm TEXT NOT NULL,
                context TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_lookup_history_email_word
                ON lookup_history(email, word_norm);
            CREATE INDEX IF NOT EXISTS idx_lookup_history_email_created
                ON lookup_history(email, created_at DESC);
            ",
        )
        .or_internal_err("initialize bridge account schema")?;
        Ok(Self { db })
    }

    pub fn storage_id(&self, email: &str) -> HttpResult<String> {
        let normalized = normalize_email(email)?;
        self.db
            .query_row(
                "SELECT storage_id FROM users WHERE email = ?1",
                params![normalized],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .or_internal_err("lookup account storage id")?
            .or_not_found("unknown account")
    }

    pub fn get_profile(&self, email: &str) -> HttpResult<UserProfile> {
        let normalized = normalize_email(email)?;
        self.db
            .query_row(
                "SELECT email, display_name, sync_key, created_at FROM users WHERE email = ?1",
                params![normalized],
                |row| {
                    Ok(UserProfile {
                        email: row.get(0)?,
                        display_name: row.get(1)?,
                        sync_key: row.get(2)?,
                        created_at: row.get(3)?,
                    })
                },
            )
            .optional()
            .or_internal_err("query user profile")?
            .or_not_found("unknown account")
    }

    pub fn oidc_upsert_login(
        &self,
        issuer: &str,
        subject: &str,
        email: &str,
        display_name: Option<&str>,
    ) -> HttpResult<UserProfile> {
        if issuer.is_empty() || subject.is_empty() {
            return None.or_bad_request("OIDC issuer and subject must not be empty");
        }
        let email = normalize_email(email)?;
        let clean_display = display_name.unwrap_or("").trim();

        let existing: Option<UserProfile> = self
            .db
            .query_row(
                "SELECT email, display_name, sync_key, created_at FROM users WHERE email = ?1",
                params![email],
                |row| {
                    Ok(UserProfile {
                        email: row.get(0)?,
                        display_name: row.get(1)?,
                        sync_key: row.get(2)?,
                        created_at: row.get(3)?,
                    })
                },
            )
            .optional()
            .or_internal_err("lookup user by email")?;

        if let Some(mut profile) = existing {
            let next_display = if clean_display.is_empty() {
                profile.display_name.clone()
            } else {
                clean_display.to_owned()
            };
            self.db
                .execute(
                    "UPDATE users
                     SET oidc_issuer = ?1, oidc_subject = ?2, display_name = ?3
                     WHERE email = ?4",
                    params![issuer, subject, next_display, email],
                )
                .or_internal_err("update user identity")?;
            profile.display_name = next_display;
            return Ok(profile);
        }

        let storage_id = random_hex(16);
        let sync_key = random_hex(32);
        let now = now_unix();
        let final_display = clean_display.to_owned();

        self.db
            .execute(
                "INSERT INTO users (email, storage_id, oidc_issuer, oidc_subject, display_name, sync_key, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![email, storage_id, issuer, subject, final_display, sync_key, now],
            )
            .or_internal_err("create user")?;

        Ok(UserProfile {
            email,
            display_name: final_display,
            sync_key,
            created_at: now,
        })
    }

    pub fn authenticate_sync_key(&self, email: &str, sync_key: &str) -> HttpResult<String> {
        let Ok(normalized) = normalize_email(email) else {
            return None.or_http_err(StatusCode::UNAUTHORIZED, "Invalid account or sync key");
        };
        self.db
            .query_row(
                "SELECT sync_key FROM users WHERE email = ?1 AND sync_key = ?2",
                params![normalized, sync_key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .or_internal_err("authenticate sync key")?
            .or_http_err(StatusCode::UNAUTHORIZED, "Invalid account or sync key")
    }

    pub fn authorize_sync(&self, sync_key: &str) -> HttpResult<String> {
        self.db
            .query_row(
                "SELECT email FROM users WHERE sync_key = ?1",
                params![sync_key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .or_internal_err("authorize sync key")?
            .or_http_err(StatusCode::UNAUTHORIZED, "Invalid account key")
    }

    pub fn authorize_api(&self, token: &str) -> HttpResult<String> {
        let token_hash = sha256_hex(token);
        let (id, email) = self
            .db
            .query_row(
                "SELECT id, email FROM api_tokens WHERE token_hash = ?1",
                params![token_hash],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .or_internal_err("authorize API token")?
            .or_http_err(StatusCode::UNAUTHORIZED, "Invalid API key")?;
        let _ = self.db.execute(
            "UPDATE api_tokens SET last_used_at = ?1 WHERE id = ?2",
            params![now_unix(), id],
        );
        Ok(email)
    }

    pub fn rotate_sync_key(&self, email: &str) -> HttpResult<String> {
        let normalized = normalize_email(email)?;
        let new_key = random_hex(32);
        let updated = self
            .db
            .execute("UPDATE users SET sync_key = ?1 WHERE email = ?2", params![
                new_key, normalized
            ])
            .or_internal_err("rotate sync key")?;
        if updated == 0 {
            return None.or_not_found("unknown account");
        }
        Ok(new_key)
    }

    pub fn create_web_session(&self, email: &str) -> HttpResult<(String, i64)> {
        let normalized = normalize_email(email)?;
        let now = now_unix();
        let _ = self
            .db
            .execute("DELETE FROM web_sessions WHERE expires_at <= ?1", params![
                now
            ]);
        let raw = random_hex(32);
        let hash = sha256_hex(&raw);
        let expires_at = now + SESSION_TTL_SECS;
        self.db
            .execute(
                "INSERT INTO web_sessions (token_hash, email, created_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![hash, normalized, now, expires_at],
            )
            .or_internal_err("create web session")?;
        Ok((raw, expires_at))
    }

    pub fn authenticate_web_session(&self, raw: &str) -> HttpResult<UserProfile> {
        let now = now_unix();
        let hash = sha256_hex(raw);
        let email: Option<String> = self
            .db
            .query_row(
                "SELECT email FROM web_sessions WHERE token_hash = ?1 AND expires_at > ?2",
                params![hash, now],
                |row| row.get(0),
            )
            .optional()
            .or_internal_err("lookup web session")?;
        let email =
            email.or_http_err(StatusCode::UNAUTHORIZED, "Web session expired or invalid")?;
        self.get_profile(&email)
    }

    pub fn delete_web_session(&self, raw: &str) -> HttpResult<()> {
        let hash = sha256_hex(raw);
        self.db
            .execute("DELETE FROM web_sessions WHERE token_hash = ?1", params![
                hash
            ])
            .or_internal_err("delete web session")?;
        Ok(())
    }

    pub fn list_api_tokens(&self, email: &str) -> HttpResult<Vec<ApiTokenInfo>> {
        let normalized = normalize_email(email)?;
        let mut stmt = self
            .db
            .prepare(
                "SELECT id, name, token_prefix, created_at, last_used_at
                 FROM api_tokens
                 WHERE email = ?1
                 ORDER BY created_at DESC",
            )
            .or_internal_err("prepare list API tokens")?;
        let rows = stmt
            .query_map(params![normalized], |row| {
                Ok(ApiTokenInfo {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    token_prefix: row.get(2)?,
                    created_at: row.get(3)?,
                    last_used_at: row.get(4)?,
                })
            })
            .or_internal_err("list API tokens")?;
        let mut tokens = Vec::new();
        for row in rows {
            tokens.push(row.or_internal_err("read API token row")?);
        }
        Ok(tokens)
    }

    pub fn create_api_token(&self, email: &str, name: &str) -> HttpResult<CreatedApiToken> {
        let normalized = normalize_email(email)?;
        let clean_name = name.trim();
        if clean_name.is_empty() || clean_name.len() > 80 {
            return None.or_bad_request("API token name must be 1 to 80 characters");
        }
        self.storage_id(&normalized)?;
        let id = random_hex(12);
        let secret = random_hex(32);
        let token = format!("ods_{secret}");
        let token_prefix = format!("ods_{}", &secret[..8]);
        let token_hash = sha256_hex(&token);
        let now = now_unix();
        self.db
            .execute(
                "INSERT INTO api_tokens (id, email, name, token_hash, token_prefix, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, normalized, clean_name, token_hash, token_prefix, now],
            )
            .or_internal_err("insert API token")?;
        Ok(CreatedApiToken {
            id,
            name: clean_name.to_owned(),
            token,
            token_prefix,
            created_at: now,
        })
    }

    pub fn revoke_api_token(&self, email: &str, token_id: &str) -> HttpResult<()> {
        let normalized = normalize_email(email)?;
        let deleted = self
            .db
            .execute(
                "DELETE FROM api_tokens WHERE id = ?1 AND email = ?2",
                params![token_id, normalized],
            )
            .or_internal_err("revoke API token")?;
        if deleted == 0 {
            return None.or_not_found("API token not found");
        }
        Ok(())
    }

    pub fn start_connect(&self, client_name: &str) -> HttpResult<StartedConnect> {
        let now = now_unix();
        let _ = self.db.execute(
            "DELETE FROM connect_requests WHERE expires_at <= ?1",
            params![now],
        );
        let clean_name = client_name.trim();
        let final_name = if clean_name.is_empty() {
            "OneDict".to_owned()
        } else {
            clean_name.chars().take(80).collect()
        };
        let id = random_hex(16);
        let poll_secret = random_hex(32);
        let poll_secret_hash = sha256_hex(&poll_secret);
        let expires_at = now + CONNECT_TTL_SECS;
        self.db
            .execute(
                "INSERT INTO connect_requests (id, poll_secret_hash, client_name, status, created_at, expires_at)
                 VALUES (?1, ?2, ?3, 'pending', ?4, ?5)",
                params![id, poll_secret_hash, final_name, now, expires_at],
            )
            .or_internal_err("create connect request")?;
        Ok(StartedConnect {
            id,
            poll_secret,
            expires_in: CONNECT_TTL_SECS,
        })
    }

    pub fn get_connect_info(&self, id: &str) -> HttpResult<ConnectInfo> {
        let now = now_unix();
        let _ = self.db.execute(
            "DELETE FROM connect_requests WHERE expires_at <= ?1",
            params![now],
        );
        self.db
            .query_row(
                "SELECT id, client_name, status, expires_at
                 FROM connect_requests
                 WHERE id = ?1 AND expires_at > ?2",
                params![id, now],
                |row| {
                    Ok(ConnectInfo {
                        id: row.get(0)?,
                        client_name: row.get(1)?,
                        status: row.get(2)?,
                        expires_at: row.get(3)?,
                    })
                },
            )
            .optional()
            .or_internal_err("query connect request")?
            .or_not_found("Connect request expired or not found")
    }

    pub fn approve_connect(&self, id: &str, email: &str) -> HttpResult<()> {
        let normalized = normalize_email(email)?;
        let info = self.get_connect_info(id)?;
        if info.status != "pending" {
            return None.or_conflict("Connect request has already been handled");
        }
        let created = self.create_api_token(&normalized, &info.client_name)?;
        self.db
            .execute(
                "UPDATE connect_requests
                 SET status = 'approved', email = ?1, issued_token = ?2
                 WHERE id = ?3",
                params![normalized, created.token, id],
            )
            .or_internal_err("approve connect request")?;
        Ok(())
    }

    pub fn poll_connect(&self, id: &str, poll_secret: &str) -> HttpResult<PollConnectResult> {
        let now = now_unix();
        let _ = self.db.execute(
            "DELETE FROM connect_requests WHERE expires_at <= ?1",
            params![now],
        );
        let row: Option<(String, String, Option<String>, Option<String>)> = self
            .db
            .query_row(
                "SELECT poll_secret_hash, status, email, issued_token
                 FROM connect_requests
                 WHERE id = ?1 AND expires_at > ?2",
                params![id, now],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .or_internal_err("poll connect request")?;

        let Some((expected_hash, status, email, issued_token)) = row else {
            return Ok(PollConnectResult::Expired);
        };
        if sha256_hex(poll_secret) != expected_hash {
            return None.or_http_err(StatusCode::UNAUTHORIZED, "Invalid poll secret");
        }
        match status.as_str() {
            "pending" => Ok(PollConnectResult::Pending),
            "approved" => {
                let _ = self
                    .db
                    .execute("DELETE FROM connect_requests WHERE id = ?1", params![id]);
                match (email, issued_token) {
                    (Some(email), Some(token)) => Ok(PollConnectResult::Approved { email, token }),
                    _ => Ok(PollConnectResult::Expired),
                }
            }
            _ => Ok(PollConnectResult::Expired),
        }
    }

    pub fn get_user_settings(&self, email: &str) -> HttpResult<(Option<String>, i64)> {
        let normalized = normalize_email(email)?;
        let row: Option<(String, i64)> = self
            .db
            .query_row(
                "SELECT data, updated_at FROM user_settings WHERE email = ?1",
                params![normalized],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .or_internal_err("query user settings")?;
        Ok(match row {
            Some((data, updated_at)) => (Some(data), updated_at),
            None => (None, 0),
        })
    }

    pub fn put_user_settings(&self, email: &str, data: &str) -> HttpResult<i64> {
        let normalized = normalize_email(email)?;
        if data.len() > 64 * 1024 {
            return None.or_bad_request("Settings payload is too large");
        }
        let now = now_unix();
        self.db
            .execute(
                "INSERT INTO user_settings (email, data, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(email) DO UPDATE SET data = excluded.data, updated_at = excluded.updated_at",
                params![normalized, data, now],
            )
            .or_internal_err("save user settings")?;
        Ok(now)
    }

    pub fn record_lookup(&self, email: &str, word: &str, context: &str) -> HttpResult<(bool, i64)> {
        let normalized = normalize_email(email)?;
        let clean_word = word.trim();
        if clean_word.is_empty() || clean_word.chars().count() > 64 {
            return None.or_bad_request("word must be 1 to 64 characters");
        }
        let word_norm = clean_word.to_lowercase();
        let clean_context: String = context.trim().chars().take(500).collect();
        let now = now_unix();

        // Deduplicate repeated lookups of the same word with the same context within
        // 30s.
        let recent: Option<(i64, String)> = self
            .db
            .query_row(
                "SELECT created_at, context FROM lookup_history
                 WHERE email = ?1 AND word_norm = ?2
                 ORDER BY created_at DESC, id DESC LIMIT 1",
                params![normalized, word_norm],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .or_internal_err("check recent lookup")?;
        let created = if let Some((last_ts, last_ctx)) = recent
            && last_ctx == clean_context
            && now - last_ts < 30
        {
            false
        } else {
            self.db
                .execute(
                    "INSERT INTO lookup_history (email, word, word_norm, context, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![normalized, clean_word, word_norm, clean_context, now],
                )
                .or_internal_err("record lookup")?;
            true
        };
        let count: i64 = self
            .db
            .query_row(
                "SELECT COUNT(*) FROM lookup_history WHERE email = ?1 AND word_norm = ?2",
                params![normalized, word_norm],
                |row| row.get(0),
            )
            .or_internal_err("count lookup history")?;
        Ok((created, count))
    }

    pub fn lookup_count(&self, email: &str, word: &str) -> HttpResult<i64> {
        let normalized = normalize_email(email)?;
        let word_norm = word.trim().to_lowercase();
        if word_norm.is_empty() {
            return Ok(0);
        }
        self.db
            .query_row(
                "SELECT COUNT(*) FROM lookup_history WHERE email = ?1 AND word_norm = ?2",
                params![normalized, word_norm],
                |row| row.get(0),
            )
            .or_internal_err("count lookup history")
    }

    pub fn list_lookups(&self, email: &str, limit: usize) -> HttpResult<Vec<LookupSummary>> {
        let normalized = normalize_email(email)?;
        let limit = limit.clamp(1, 200) as i64;
        let mut stmt = self
            .db
            .prepare(
                "SELECT
                    (SELECT l2.word FROM lookup_history l2
                     WHERE l2.email = l.email AND l2.word_norm = l.word_norm
                     ORDER BY l2.created_at DESC, l2.id DESC LIMIT 1) AS word,
                    COUNT(*) AS cnt,
                    (SELECT l3.context FROM lookup_history l3
                     WHERE l3.email = l.email AND l3.word_norm = l.word_norm AND l3.context != ''
                     ORDER BY l3.created_at DESC, l3.id DESC LIMIT 1) AS last_context,
                    MAX(l.created_at) AS last_seen_at
                 FROM lookup_history l
                 WHERE l.email = ?1
                 GROUP BY l.word_norm
                 ORDER BY cnt DESC, last_seen_at DESC
                 LIMIT ?2",
            )
            .or_internal_err("prepare lookup list")?;
        let rows = stmt
            .query_map(params![normalized, limit], |row| {
                Ok(LookupSummary {
                    word: row.get(0)?,
                    count: row.get(1)?,
                    last_context: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    last_seen_at: row.get(3)?,
                })
            })
            .or_internal_err("query lookup list")?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.or_internal_err("read lookup row")?);
        }
        Ok(out)
    }

    pub fn delete_lookup(&self, email: &str, word: &str) -> HttpResult<()> {
        let normalized = normalize_email(email)?;
        let word_norm = word.trim().to_lowercase();
        if word_norm.is_empty() {
            return None.or_bad_request("word must not be empty");
        }
        let deleted = self
            .db
            .execute(
                "DELETE FROM lookup_history WHERE email = ?1 AND word_norm = ?2",
                params![normalized, word_norm],
            )
            .or_internal_err("delete lookup history")?;
        if deleted == 0 {
            return None.or_not_found("Lookup history entry not found");
        }
        Ok(())
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

fn sha256_hex(input: &str) -> String {
    hex::encode(Sha256::digest(input.as_bytes()))
}

fn normalize_email(raw: &str) -> HttpResult<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let Some((local, domain)) = trimmed.split_once('@') else {
        return None.or_bad_request("A valid email address is required");
    };
    if local.is_empty() || domain.is_empty() || trimmed.len() > 254 || domain.contains('@') {
        return None.or_bad_request("A valid email address is required");
    }
    Ok(trimmed)
}
