//! Embedded modern SPA served directly from the compiled binary.

use axum::Router;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use onedict_server_core::ApiError;
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
struct WebAssets;

pub(crate) fn router() -> Router {
    Router::new().fallback(serve_spa)
}

async fn serve_spa(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("v1/")
        || path == "v1"
        || path.starts_with("sync/")
        || path.starts_with("msync/")
    {
        return ApiError::new(StatusCode::NOT_FOUND, "not_found", "Unknown API route")
            .into_response();
    }

    if !path.is_empty()
        && let Some(file) = WebAssets::get(path)
    {
        return asset_response(path, file.data.into_owned());
    }

    match WebAssets::get("index.html") {
        Some(index) => asset_response("index.html", index.data.into_owned()),
        None => (
            StatusCode::NOT_FOUND,
            "Web UI assets are missing; build web/ first.",
        )
            .into_response(),
    }
}

fn asset_response(path: &str, body: Vec<u8>) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let cache = if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        [
            (header::CONTENT_TYPE, mime.as_ref().to_owned()),
            (header::CACHE_CONTROL, cache.to_owned()),
        ],
        body,
    )
        .into_response()
}
