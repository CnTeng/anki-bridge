use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use onedict_server_core::{ApiError, Engine, validate_media_filename};
use onedict_server_sync::AccountStore;
use serde_json::{Value, json};

#[derive(Clone)]
pub(crate) struct SharedHandle {
    server: AccountStore,
    user: Arc<str>,
}

impl SharedHandle {
    async fn authenticate(server: AccountStore, token: String) -> Result<Self, ApiError> {
        let user = server.authorize(token).await.map_err(ApiError::from)?;
        Ok(Self {
            server,
            user: user.into(),
        })
    }

    /// Read the account collection without advancing server change metadata.
    pub(crate) async fn read<T: Send + 'static>(
        &self,
        operation: impl for<'a> FnOnce(&mut Engine<'a>) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        self.server
            .run_user(self.user.clone(), move |server, user| {
                server
                    .read_user_collection(user, |col| operation(&mut Engine::from_collection(col)))
            })
            .await
            .map_err(ApiError::from)
    }

    /// Apply a REST mutation atomically and advance server change metadata.
    pub(crate) async fn write<T: Send + 'static>(
        &self,
        operation: impl for<'a> FnOnce(&mut Engine<'a>) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        self.server
            .run_user(self.user.clone(), move |server, user| {
                server
                    .write_user_collection(user, |col| operation(&mut Engine::from_collection(col)))
            })
            .await
            .map_err(ApiError::from)
    }

    pub(crate) async fn add_media(&self, name: String, data: Vec<u8>) -> Result<Value, ApiError> {
        validate_media_filename(&name)?;
        self.server
            .run_user(self.user.clone(), move |server, user| {
                server.add_user_media(user, name, data)
            })
            .await
            .map_err(ApiError::from)
            .map(|filename| json!({"filename": filename}))
    }

    pub(crate) async fn read_media(&self, filename: String) -> Result<Vec<u8>, ApiError> {
        self.server
            .run_user(self.user.clone(), move |server, user| {
                server.read_user_media(user, filename)
            })
            .await
            .map_err(ApiError::from)
    }

    pub(crate) async fn check_media(&self) -> Result<Value, ApiError> {
        self.server
            .run_user(self.user.clone(), |server, user| {
                server.check_user_media(user)
            })
            .await
            .map_err(ApiError::from)
            .map(|result| {
                json!({
                    "missing": result.missing,
                    "unused": result.unused,
                    "missing_note_ids": result.missing_media_notes,
                })
            })
    }
}

fn bearer(request: &Request) -> Result<&str, ApiError> {
    request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "A valid Bearer token is required",
            )
        })
}

pub(crate) fn protect(routes: Router, server: AccountStore) -> Router {
    routes.layer(middleware::from_fn_with_state(server, authenticate))
}

async fn authenticate(
    State(server): State<AccountStore>,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let token = bearer(&request)?.to_owned();
    let core = SharedHandle::authenticate(server, token).await?;
    request.extensions_mut().insert(core);
    Ok(next.run(request).await)
}
