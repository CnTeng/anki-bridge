// Copyright: Ankitects Pty Ltd and contributors
// License: GNU AGPL, version 3 or later; http://www.gnu.org/licenses/agpl.html

// Upstream's http_server::routes module is private. Keep this transport adapter
// aligned with it; request parsing and response encoding remain SDK-owned.

use anki::sync::collection::protocol::{SyncMethod, SyncProtocol};
use anki::sync::error::{HttpResult, OrHttpErr};
use anki::sync::media::begin::{SyncBeginQuery, SyncBeginRequest};
use anki::sync::media::protocol::{MediaSyncMethod, MediaSyncProtocol};
use anki::sync::request::{IntoSyncRequest, SyncRequest};
use anki::sync::version::SyncVersion;
use axum::Router;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};

use crate::AccountStore;

macro_rules! sync_method {
    ($server:ident, $req:ident, $method:ident) => {{
        let sync_version = $req.sync_version;
        $server
            .$method($req.into_output_type())
            .await?
            .make_response(sync_version)
    }};
}

async fn sync_handler(
    Path(method): Path<SyncMethod>,
    State(server): State<AccountStore>,
    request: SyncRequest<Vec<u8>>,
) -> HttpResult<Response> {
    Ok(match method {
        SyncMethod::HostKey => sync_method!(server, request, host_key),
        SyncMethod::Meta => sync_method!(server, request, meta),
        SyncMethod::Start => sync_method!(server, request, start),
        SyncMethod::ApplyGraves => sync_method!(server, request, apply_graves),
        SyncMethod::ApplyChanges => sync_method!(server, request, apply_changes),
        SyncMethod::Chunk => sync_method!(server, request, chunk),
        SyncMethod::ApplyChunk => sync_method!(server, request, apply_chunk),
        SyncMethod::SanityCheck2 => sync_method!(server, request, sanity_check),
        SyncMethod::Finish => sync_method!(server, request, finish),
        SyncMethod::Abort => sync_method!(server, request, abort),
        SyncMethod::Upload => sync_method!(server, request, upload),
        SyncMethod::Download => sync_method!(server, request, download),
    })
}

async fn media_sync_handler(
    Path(method): Path<MediaSyncMethod>,
    State(server): State<AccountStore>,
    request: SyncRequest<Vec<u8>>,
) -> HttpResult<Response> {
    Ok(match method {
        MediaSyncMethod::Begin => sync_method!(server, request, begin),
        MediaSyncMethod::MediaChanges => sync_method!(server, request, media_changes),
        MediaSyncMethod::UploadChanges => sync_method!(server, request, upload_changes),
        MediaSyncMethod::DownloadFiles => sync_method!(server, request, download_files),
        MediaSyncMethod::MediaSanity => sync_method!(server, request, media_sanity_check),
    })
}

/// The Rust code used to send a GET with query params; map it into the standard
/// structure.
async fn media_begin_get(
    Query(req): Query<SyncBeginQuery>,
    server: State<AccountStore>,
) -> HttpResult<Response> {
    let host_key = req.host_key;
    let mut req = SyncBeginRequest {
        client_version: req.client_version,
    }
    .try_into_sync_request()
    .or_bad_request("convert begin")?;
    req.sync_key = host_key;
    req.sync_version = SyncVersion::multipart();
    media_begin_post(server, req).await
}

/// Older clients sent client info in the multipart instead of the inner JSON.
async fn media_begin_post(
    server: State<AccountStore>,
    mut req: SyncRequest<SyncBeginRequest>,
) -> HttpResult<Response> {
    if let Some(ver) = &req.media_client_version {
        req.data = serde_json::to_vec(&SyncBeginRequest {
            client_version: ver.clone(),
        })
        .or_internal_err("serialize begin request")?;
    }
    media_sync_handler(Path(MediaSyncMethod::Begin), server, req.into_output_type()).await
}

impl AccountStore {
    pub fn router(&self) -> Router {
        Router::new()
            .route("/sync/{method}", post(sync_handler))
            .route("/msync/begin", get(media_begin_get).post(media_begin_post))
            .route("/msync/{method}", post(media_sync_handler))
            .route("/health", get(|| async { StatusCode::OK }))
            .with_state(self.clone())
            .layer(DefaultBodyLimit::max(
                *anki::sync::request::MAXIMUM_SYNC_PAYLOAD_BYTES,
            ))
            .layer(anki::sync::http_server::default_ip_header().into_extension())
    }
}
