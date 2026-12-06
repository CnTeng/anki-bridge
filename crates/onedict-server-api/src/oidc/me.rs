//! Session-authenticated user self-service console endpoints (`/v1/me/*`).

use std::sync::Arc;

use onedict_server_core::{ApiError, Engine};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum_extra::extract::cookie::CookieJar;
use serde::Deserialize;
use serde_json::json;

use super::{LoginState, PRIVATE_HEADERS, require_session};
use crate::{ApiJson, ApiPath};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateTokenRequest {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateDeckRequest {
    name: String,
}

pub(super) async fn profile(
    State(login): State<LoginState>,
    jar: CookieJar,
) -> Result<impl IntoResponse, ApiError> {
    let user = require_session(&login, &jar).await?;
    Ok((PRIVATE_HEADERS, Json(user)))
}

pub(super) async fn decks(
    State(login): State<LoginState>,
    jar: CookieJar,
) -> Result<impl IntoResponse, ApiError> {
    let user = require_session(&login, &jar).await?;
    let email: Arc<str> = user.email.into();
    let overview = login
        .server
        .run_user(email, |server, account| {
            server.read_user_collection(account, |col| {
                Engine::from_collection(col).deck_overview()
            })
        })
        .await
        .map_err(ApiError::from)?;
    Ok((PRIVATE_HEADERS, Json(overview)))
}

pub(super) async fn create_deck(
    State(login): State<LoginState>,
    jar: CookieJar,
    ApiJson(req): ApiJson<CreateDeckRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let user = require_session(&login, &jar).await?;
    let email: Arc<str> = user.email.into();
    let created = login
        .server
        .run_user(email, move |server, account| {
            server.write_user_collection(account, |col| {
                Engine::from_collection(col).create_deck(req.name)
            })
        })
        .await
        .map_err(ApiError::from)?;
    Ok((StatusCode::CREATED, PRIVATE_HEADERS, Json(created)))
}

pub(super) async fn rotate_sync_key(
    State(login): State<LoginState>,
    jar: CookieJar,
) -> Result<impl IntoResponse, ApiError> {
    let user = require_session(&login, &jar).await?;
    let sync_key = login
        .server
        .rotate_sync_key(user.email)
        .await
        .map_err(ApiError::from)?;
    Ok((PRIVATE_HEADERS, Json(json!({ "sync_key": sync_key }))))
}

pub(super) async fn list_tokens(
    State(login): State<LoginState>,
    jar: CookieJar,
) -> Result<impl IntoResponse, ApiError> {
    let user = require_session(&login, &jar).await?;
    let tokens = login
        .server
        .list_api_tokens(user.email)
        .await
        .map_err(ApiError::from)?;
    Ok((PRIVATE_HEADERS, Json(json!({ "tokens": tokens }))))
}

pub(super) async fn create_token(
    State(login): State<LoginState>,
    jar: CookieJar,
    ApiJson(req): ApiJson<CreateTokenRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let user = require_session(&login, &jar).await?;
    let created = login
        .server
        .create_api_token(user.email, req.name)
        .await
        .map_err(ApiError::from)?;
    Ok((StatusCode::CREATED, PRIVATE_HEADERS, Json(created)))
}

pub(super) async fn revoke_token(
    State(login): State<LoginState>,
    jar: CookieJar,
    ApiPath(id): ApiPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    let user = require_session(&login, &jar).await?;
    login
        .server
        .revoke_api_token(user.email, id)
        .await
        .map_err(ApiError::from)?;
    Ok((StatusCode::NO_CONTENT, PRIVATE_HEADERS))
}
