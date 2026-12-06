//! Account-authenticated REST and native sync on one HTTP listener.

mod auth;
mod oidc;
mod routes;
mod web;

use onedict_server_core::ApiError;
use onedict_server_sync::AccountStore;
use axum::Router;
use axum::extract::{FromRequest, FromRequestParts};
pub use oidc::{OidcConfig, router as oidc_router};

#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(ApiError))]
pub(crate) struct ApiJson<T>(pub T);

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Path), rejection(ApiError))]
pub(crate) struct ApiPath<T>(pub T);

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Query), rejection(ApiError))]
pub(crate) struct ApiQuery<T>(pub T);

/// Build the service router. Each account key selects its own collection.
pub fn router(server: AccountStore) -> Router {
    let rest = auth::protect(routes::router(), server.clone());
    server.router().merge(rest)
}

/// Embedded SPA router (includes JSON 404 fallback for unknown API/sync paths).
pub fn web_router() -> Router {
    web::router()
}
