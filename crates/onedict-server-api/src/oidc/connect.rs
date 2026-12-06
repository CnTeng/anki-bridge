//! OneDict one-click browser connect (device-authorization style) endpoints.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum_extra::extract::cookie::CookieJar;
use onedict_server_core::ApiError;
use serde::Deserialize;
use serde_json::json;

use super::{LoginState, PRIVATE_HEADERS, require_session};
use crate::{ApiJson, ApiPath};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StartConnectRequest {
    #[serde(default)]
    client_name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PollConnectRequest {
    id: String,
    poll_secret: String,
}

pub(super) async fn start(
    State(login): State<LoginState>,
    ApiJson(req): ApiJson<StartConnectRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let started = login
        .server
        .start_connect(req.client_name)
        .await
        .map_err(ApiError::from)?;
    let verification_url = format!("{}/connect?id={}", login.public_url, started.id);
    Ok((
        StatusCode::CREATED,
        PRIVATE_HEADERS,
        Json(json!({
            "id": started.id,
            "poll_secret": started.poll_secret,
            "verification_url": verification_url,
            "expires_in": started.expires_in,
        })),
    ))
}

pub(super) async fn poll(
    State(login): State<LoginState>,
    ApiJson(req): ApiJson<PollConnectRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let result = login
        .server
        .poll_connect(req.id, req.poll_secret)
        .await
        .map_err(ApiError::from)?;
    Ok((PRIVATE_HEADERS, Json(result)))
}

pub(super) async fn info(
    State(login): State<LoginState>,
    jar: CookieJar,
    ApiPath(id): ApiPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    let _user = require_session(&login, &jar).await?;
    let info = login
        .server
        .get_connect_info(id)
        .await
        .map_err(ApiError::from)?;
    Ok((PRIVATE_HEADERS, Json(info)))
}

pub(super) async fn approve(
    State(login): State<LoginState>,
    jar: CookieJar,
    ApiPath(id): ApiPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    let user = require_session(&login, &jar).await?;
    login
        .server
        .approve_connect(id, user.email)
        .await
        .map_err(ApiError::from)?;
    Ok((PRIVATE_HEADERS, Json(json!({ "status": "approved" }))))
}
