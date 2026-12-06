//! Static accounts, native Anki sync hosting, and shared collection access.
//! Collection sync algorithms come from the unmodified Anki SDK.

mod accounts;
mod media;
mod protocol;
mod routes;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anki::collection::{Collection, CollectionBuilder};
use anki::sync::collection::start::ServerSyncState;
use anki::sync::error::{HttpError, HttpResult, OrHttpErr};
use anki::sync::login::{HostKeyRequest, HostKeyResponse};
use anki::sync::request::SyncRequest;
use anki::sync::response::SyncResponse;
use axum::http::StatusCode;
use tokio::sync::Semaphore;

pub use self::accounts::{
    ApiTokenInfo, ConnectInfo, CreatedApiToken, LookupSummary, PollConnectResult, StartedConnect,
    UserProfile,
};
use self::media::MediaStore;

const QUEUE_CAPACITY: u32 = 32;
const SYNC_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone)]
pub struct AccountStore {
    state: Arc<Mutex<StoreInner>>,
    queue: Arc<Semaphore>,
}

struct StoreInner {
    closed: bool,
    base: PathBuf,
    accounts: accounts::Accounts,
    users: HashMap<String, User>,
}

struct Session {
    core: ServerSyncState,
    last_activity: Instant,
}

struct User {
    collection_path: PathBuf,
    col: Option<Collection>,
    session: Option<Session>,
    media: MediaStore,
}

impl User {
    fn ensure_col_open(&mut self) -> HttpResult<()> {
        if self.col.is_none() {
            self.col = Some(
                CollectionBuilder::new(&self.collection_path)
                    .set_server(true)
                    .build()
                    .or_internal_err("open collection")?,
            );
        }
        Ok(())
    }

    fn abort_sync(&mut self) {
        if self.session.take().is_some() {
            // Closing SQLite rolls back the unfinished official sync transaction.
            self.col = None;
        }
    }

    fn with_col<T>(
        &mut self,
        operation: impl FnOnce(&mut Collection) -> HttpResult<T>,
    ) -> HttpResult<T> {
        self.abort_sync();
        self.ensure_col_open()?;
        operation(self.col.as_mut().unwrap())
    }

    fn with_sync_state<T>(
        &mut self,
        key: &str,
        operation: impl FnOnce(&mut Collection, &mut ServerSyncState) -> anki::error::Result<T>,
    ) -> HttpResult<T> {
        match self.session.as_ref() {
            None => return None.or_conflict("no active sync"),
            Some(session) if session.core.skey != key => {
                return None.or_conflict("active sync with different key");
            }
            _ => (),
        }
        self.ensure_col_open()?;
        let session = self.session.as_mut().unwrap();
        let result = operation(self.col.as_mut().unwrap(), &mut session.core);
        session.last_activity = Instant::now();
        if result.is_err() {
            self.abort_sync();
        }
        result.or_bad_request("sync operation failed")
    }
}

impl StoreInner {
    fn user(&mut self, email: &str) -> HttpResult<&mut User> {
        if !self.users.contains_key(email) {
            let storage_id = self.accounts.storage_id(email)?;
            let folder = self.base.join("collections").join(storage_id);
            if folder.exists()
                && folder
                    .canonicalize()
                    .or_internal_err("resolve account directory")?
                    != folder
            {
                return None
                    .or_bad_request("account directory aliases another location through symlinks");
            }
            let media = MediaStore::new(&folder)?;
            self.users.insert(email.to_owned(), User {
                collection_path: folder.join("collection.anki2"),
                col: None,
                session: None,
                media,
            });
        }
        Ok(self.users.get_mut(email).unwrap())
    }

    fn idle_user(&mut self, name: &str) -> HttpResult<&mut User> {
        let user = self.user(name)?;
        if user.session.is_some() {
            return None.or_conflict("sync_in_progress");
        }
        Ok(user)
    }
}

impl AccountStore {
    pub async fn shutdown(&self) -> HttpResult<()> {
        let permit = self
            .queue
            .acquire_many(QUEUE_CAPACITY)
            .await
            .or_http_err(StatusCode::SERVICE_UNAVAILABLE, "server queue closed")?;
        let server = self.clone();
        let closed = tokio::task::spawn_blocking(move || {
            server.locked(|state| {
                let mut result = Ok(());
                for user in state.users.values_mut() {
                    user.abort_sync();
                    if let Some(col) = user.col.take() {
                        let closed = col.close(None).or_internal_err("close account collection");
                        if result.is_ok() {
                            result = closed;
                        }
                    }
                }
                state.users.clear();
                state.closed = true;
                result
            })
        })
        .await
        .or_internal_err("close collections worker failed");
        self.queue.close();
        drop(permit);
        closed?
    }

    pub fn open(base: &Path) -> HttpResult<Self> {
        let accounts = accounts::Accounts::open(base)?;
        let base = base
            .canonicalize()
            .or_internal_err("resolve server directory")?;
        let collections = base.join("collections");
        if collections.exists()
            && collections
                .canonicalize()
                .or_internal_err("resolve collections directory")?
                != collections
        {
            return None.or_bad_request("collections directory must not be a symlink");
        }
        Ok(Self {
            state: Arc::new(Mutex::new(StoreInner {
                closed: false,
                base,
                accounts,
                users: HashMap::new(),
            })),
            queue: Arc::new(Semaphore::new(QUEUE_CAPACITY as usize)),
        })
    }

    pub async fn authenticate_sync_key(
        &self,
        username: String,
        sync_key: String,
    ) -> HttpResult<String> {
        self.run(move |state| state.accounts.authenticate_sync_key(&username, &sync_key))
            .await
    }

    /// Resolve or provision an identity already verified by the OIDC relying
    /// party.
    pub async fn authenticate_oidc(
        &self,
        issuer: String,
        subject: String,
        email: String,
        display_name: Option<String>,
    ) -> HttpResult<UserProfile> {
        self.run(move |state| {
            state
                .accounts
                .oidc_upsert_login(&issuer, &subject, &email, display_name.as_deref())
        })
        .await
    }

    pub async fn authorize(&self, token: String) -> HttpResult<String> {
        self.run(move |state| {
            let user = state.accounts.authorize_api(&token)?;
            state.user(&user)?;
            Ok(user)
        })
        .await
    }

    pub async fn get_profile(&self, username: String) -> HttpResult<UserProfile> {
        self.run(move |state| state.accounts.get_profile(&username))
            .await
    }

    pub async fn rotate_sync_key(&self, username: String) -> HttpResult<String> {
        self.run(move |state| state.accounts.rotate_sync_key(&username))
            .await
    }

    pub async fn create_web_session(&self, username: String) -> HttpResult<(String, i64)> {
        self.run(move |state| state.accounts.create_web_session(&username))
            .await
    }

    pub async fn authenticate_web_session(&self, raw: String) -> HttpResult<UserProfile> {
        self.run(move |state| state.accounts.authenticate_web_session(&raw))
            .await
    }

    pub async fn delete_web_session(&self, raw: String) -> HttpResult<()> {
        self.run(move |state| state.accounts.delete_web_session(&raw))
            .await
    }

    pub async fn list_api_tokens(&self, username: String) -> HttpResult<Vec<ApiTokenInfo>> {
        self.run(move |state| state.accounts.list_api_tokens(&username))
            .await
    }

    pub async fn create_api_token(
        &self,
        username: String,
        name: String,
    ) -> HttpResult<CreatedApiToken> {
        self.run(move |state| state.accounts.create_api_token(&username, &name))
            .await
    }

    pub async fn revoke_api_token(&self, username: String, token_id: String) -> HttpResult<()> {
        self.run(move |state| state.accounts.revoke_api_token(&username, &token_id))
            .await
    }

    pub async fn start_connect(&self, client_name: String) -> HttpResult<StartedConnect> {
        self.run(move |state| state.accounts.start_connect(&client_name))
            .await
    }

    pub async fn get_connect_info(&self, id: String) -> HttpResult<ConnectInfo> {
        self.run(move |state| state.accounts.get_connect_info(&id))
            .await
    }

    pub async fn approve_connect(&self, id: String, username: String) -> HttpResult<()> {
        self.run(move |state| state.accounts.approve_connect(&id, &username))
            .await
    }

    pub async fn poll_connect(
        &self,
        id: String,
        poll_secret: String,
    ) -> HttpResult<PollConnectResult> {
        self.run(move |state| state.accounts.poll_connect(&id, &poll_secret))
            .await
    }

    pub async fn get_user_settings(&self, username: String) -> HttpResult<(Option<String>, i64)> {
        self.run(move |state| state.accounts.get_user_settings(&username))
            .await
    }

    pub async fn put_user_settings(&self, username: String, data: String) -> HttpResult<i64> {
        self.run(move |state| state.accounts.put_user_settings(&username, &data))
            .await
    }

    pub async fn record_lookup(
        &self,
        username: String,
        word: String,
        context: String,
    ) -> HttpResult<(bool, i64)> {
        self.run(move |state| state.accounts.record_lookup(&username, &word, &context))
            .await
    }

    pub async fn lookup_count(&self, username: String, word: String) -> HttpResult<i64> {
        self.run(move |state| state.accounts.lookup_count(&username, &word))
            .await
    }

    pub async fn list_lookups(
        &self,
        username: String,
        limit: usize,
    ) -> HttpResult<Vec<LookupSummary>> {
        self.run(move |state| state.accounts.list_lookups(&username, limit))
            .await
    }

    pub async fn delete_lookup(&self, username: String, word: String) -> HttpResult<()> {
        self.run(move |state| state.accounts.delete_lookup(&username, &word))
            .await
    }

    fn locked<T>(&self, operation: impl FnOnce(&mut StoreInner) -> HttpResult<T>) -> HttpResult<T> {
        let mut state = self.state.lock().map_err(|_| {
            HttpError::new_without_source(
                StatusCode::INTERNAL_SERVER_ERROR,
                "account store unavailable",
            )
        })?;
        if state.closed {
            return None.or_http_err(StatusCode::SERVICE_UNAVAILABLE, "account store is closed");
        }
        operation(&mut state)
    }

    async fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut StoreInner) -> HttpResult<T> + Send + 'static,
    ) -> HttpResult<T> {
        self.run_blocking(move |server| server.locked(operation))
            .await
    }

    pub async fn run_user<T: Send + 'static>(
        &self,
        user: Arc<str>,
        operation: impl FnOnce(&Self, &str) -> HttpResult<T> + Send + 'static,
    ) -> HttpResult<T> {
        self.run_blocking(move |server| {
            server.expire_idle_sync(&user, SYNC_IDLE_TIMEOUT)?;
            operation(server, &user)
        })
        .await
    }

    async fn run_blocking<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Self) -> HttpResult<T> + Send + 'static,
    ) -> HttpResult<T> {
        let permit = self
            .queue
            .clone()
            .acquire_owned()
            .await
            .or_http_err(StatusCode::SERVICE_UNAVAILABLE, "server queue closed")?;
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            operation(&this)
        })
        .await
        .or_internal_err("server worker failed")?
    }

    async fn with_authenticated_user<I: Send + 'static, T: Send + 'static>(
        &self,
        request: SyncRequest<I>,
        operation: impl FnOnce(&mut User, SyncRequest<I>) -> HttpResult<T> + Send + 'static,
    ) -> HttpResult<T> {
        self.run(move |state| {
            // Native clients expect 403 for an invalid cached host key.
            let name = state
                .accounts
                .authorize_sync(&request.sync_key)
                .map_err(native_auth_error)?;
            let user = state.user(&name)?;
            operation(user, request)
        })
        .await
    }

    async fn login(&self, request: HostKeyRequest) -> HttpResult<SyncResponse<HostKeyResponse>> {
        // The upstream protocol names this field password; only an opaque sync key is
        // accepted.
        let key = self
            .authenticate_sync_key(request.username, request.password)
            .await
            .map_err(native_auth_error)?;
        SyncResponse::try_from_obj(HostKeyResponse { key })
    }

    pub fn expire_idle_sync(&self, name: &str, timeout: Duration) -> HttpResult<bool> {
        self.locked(|state| {
            let user = state.user(name)?;
            let expired = user
                .session
                .as_ref()
                .is_some_and(|session| session.last_activity.elapsed() >= timeout);
            if expired {
                user.abort_sync();
            }
            Ok(expired)
        })
    }

    pub fn read_user_collection<T, E: Into<Box<dyn std::error::Error + Send + Sync>>>(
        &self,
        name: &str,
        operation: impl FnOnce(&mut Collection) -> Result<T, E>,
    ) -> HttpResult<T> {
        self.locked(|state| {
            let user = state.idle_user(name)?;
            user.ensure_col_open()?;
            operation(user.col.as_mut().unwrap()).or_bad_request("collection read failed")
        })
    }

    pub fn write_user_collection<T, E: Into<Box<dyn std::error::Error + Send + Sync>>>(
        &self,
        name: &str,
        operation: impl FnOnce(&mut Collection) -> Result<T, E>,
    ) -> HttpResult<T> {
        self.locked(|state| {
            let user = state.idle_user(name)?;
            user.ensure_col_open()?;
            let col = user.col.as_mut().unwrap();
            let before = col
                .sync_meta()
                .or_internal_err("collection metadata")?
                .modified
                .0;
            col.storage
                .db()
                .execute_batch("SAVEPOINT rest_api")
                .or_internal_err("begin REST operation")?;
            let result = (|| {
                let output = operation(col).or_bad_request("collection write failed")?;
                let modified = anki::prelude::TimestampMillis::now()
                    .0
                    .max(before.saturating_add(1));
                // SqliteStorage::db() is upstream's public escape hatch. Only
                // server change bookkeeping is SQL; note/card writes use Anki.
                col.storage
                    .db()
                    .execute("UPDATE col SET usn=usn+1, mod=?1", [modified])
                    .or_internal_err("update server metadata")?;
                col.storage
                    .db()
                    .execute_batch("RELEASE rest_api")
                    .or_internal_err("commit REST operation")?;
                Ok(output)
            })();
            if result.is_err() {
                let rollback = col
                    .storage
                    .db()
                    .execute_batch("ROLLBACK TO rest_api; RELEASE rest_api");
                // Reopen after failure instead of accessing private cache/undo
                // cleanup methods. No borrowed Collection can escape callbacks.
                user.col = None;
                rollback.or_internal_err("rollback REST operation")?;
            }
            result
        })
    }

    pub fn add_user_media(
        &self,
        name: &str,
        filename: String,
        data: Vec<u8>,
    ) -> HttpResult<String> {
        self.locked(|state| state.idle_user(name)?.media.add_file(filename, data))
    }

    pub fn read_user_media(&self, name: &str, filename: String) -> HttpResult<Vec<u8>> {
        self.locked(|state| state.idle_user(name)?.media.read_file(filename))
    }

    pub fn check_user_media(
        &self,
        name: &str,
    ) -> HttpResult<anki_proto::media::CheckMediaResponse> {
        self.locked(|state| {
            let user = state.idle_user(name)?;
            user.ensure_col_open()?;
            user.media
                .check(user.col.as_mut().unwrap())
                .or_internal_err("check server media")
        })
    }
}

fn native_auth_error(mut error: HttpError) -> HttpError {
    if error.code == StatusCode::UNAUTHORIZED {
        error.code = StatusCode::FORBIDDEN;
    }
    error
}
