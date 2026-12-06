//! Session-authenticated user self-service console endpoints (`/v1/me/*`).

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum_extra::extract::cookie::CookieJar;
use onedict_server_core::ApiError;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{LoginState, PRIVATE_HEADERS, require_session};
use crate::auth::SharedHandle;
use crate::{ApiJson, ApiPath, ApiQuery};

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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PutSettingsRequest {
    settings: Value,
}

#[derive(Deserialize)]
pub(super) struct ListLookupsQuery {
    #[serde(default = "default_lookup_limit")]
    limit: usize,
    in_anki: Option<bool>,
}
fn default_lookup_limit() -> usize {
    100
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RecordLookupRequest {
    word: String,
    #[serde(default)]
    context: String,
}

async fn session_handle(login: &LoginState, jar: &CookieJar) -> Result<SharedHandle, ApiError> {
    let user = require_session(login, jar).await?;
    Ok(SharedHandle::for_user(login.server.clone(), user.email))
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
    let handle = session_handle(&login, &jar).await?;
    let overview = handle.read(|engine| engine.deck_overview()).await?;
    Ok((PRIVATE_HEADERS, Json(overview)))
}

pub(super) async fn create_deck(
    State(login): State<LoginState>,
    jar: CookieJar,
    ApiJson(req): ApiJson<CreateDeckRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let handle = session_handle(&login, &jar).await?;
    let created = handle
        .write(move |engine| engine.create_deck(req.name))
        .await?;
    Ok((StatusCode::CREATED, PRIVATE_HEADERS, Json(created)))
}

pub(super) async fn delete_deck(
    State(login): State<LoginState>,
    jar: CookieJar,
    ApiPath(id): ApiPath<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let handle = session_handle(&login, &jar).await?;
    handle.write(move |engine| engine.delete_deck(id)).await?;
    Ok((StatusCode::NO_CONTENT, PRIVATE_HEADERS))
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

pub(super) async fn get_settings(
    State(login): State<LoginState>,
    jar: CookieJar,
) -> Result<impl IntoResponse, ApiError> {
    let handle = session_handle(&login, &jar).await?;
    Ok((PRIVATE_HEADERS, Json(handle.get_settings().await?)))
}

pub(super) async fn put_settings(
    State(login): State<LoginState>,
    jar: CookieJar,
    ApiJson(req): ApiJson<PutSettingsRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let handle = session_handle(&login, &jar).await?;
    Ok((
        PRIVATE_HEADERS,
        Json(handle.put_settings(req.settings).await?),
    ))
}

#[derive(Deserialize)]
pub(super) struct InsightsQuery {
    year: Option<i32>,
}

pub(super) async fn insights(
    State(login): State<LoginState>,
    jar: CookieJar,
    ApiQuery(query): ApiQuery<InsightsQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let handle = session_handle(&login, &jar).await?;
    let data = handle
        .read(move |engine| engine.insights(query.year))
        .await?;
    Ok((PRIVATE_HEADERS, Json(data)))
}

pub(super) async fn list_lookups(
    State(login): State<LoginState>,
    jar: CookieJar,
    ApiQuery(query): ApiQuery<ListLookupsQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let handle = session_handle(&login, &jar).await?;
    let data = handle.list_lookups(query.limit, query.in_anki).await?;
    Ok((PRIVATE_HEADERS, Json(data)))
}

pub(super) async fn record_lookup(
    State(login): State<LoginState>,
    jar: CookieJar,
    ApiJson(req): ApiJson<RecordLookupRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let handle = session_handle(&login, &jar).await?;
    let word = req.word.trim().to_owned();
    let (created, count) = handle.record_lookup(req.word, req.context).await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        PRIVATE_HEADERS,
        Json(json!({ "word": word, "count": count })),
    ))
}

pub(super) async fn delete_lookup(
    State(login): State<LoginState>,
    jar: CookieJar,
    ApiPath(word): ApiPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    let handle = session_handle(&login, &jar).await?;
    handle.delete_lookup(word).await?;
    Ok((StatusCode::NO_CONTENT, PRIVATE_HEADERS))
}
