// Copyright: Ankitects Pty Ltd and contributors
// License: GNU AGPL, version 3 or later; http://www.gnu.org/licenses/agpl.html

use anki::collection::Collection;
use anki::prelude::TimestampMillis;
use anki::sync::collection::changes::{
    ApplyChangesRequest, UnchunkedChanges, server_apply_changes,
};
use anki::sync::collection::chunks::{ApplyChunkRequest, Chunk, server_apply_chunk, server_chunk};
use anki::sync::collection::download::server_download;
use anki::sync::collection::finish::server_finish;
use anki::sync::collection::graves::{ApplyGravesRequest, Graves, server_apply_graves};
use anki::sync::collection::meta::{MetaRequest, SyncMeta, server_meta};
use anki::sync::collection::protocol::{EmptyInput, SyncProtocol};
use anki::sync::collection::sanity::{
    SanityCheckRequest, SanityCheckResponse, SanityCheckStatus, server_sanity_check,
};
use anki::sync::collection::start::{ServerSyncState, StartRequest, server_start};
use anki::sync::collection::upload::{UploadResponse, handle_received_upload};
use anki::sync::error::{HttpResult, OrHttpErr};
use anki::sync::login::{HostKeyRequest, HostKeyResponse};
use anki::sync::media::begin::{SyncBeginRequest, SyncBeginResponse};
use anki::sync::media::changes::{MediaChangesRequest, MediaChangesResponse};
use anki::sync::media::download::DownloadFilesRequest;
use anki::sync::media::protocol::{JsonResult, MediaSyncProtocol};
use anki::sync::media::sanity::{
    MediaSanityCheckResponse, SanityCheckRequest as MediaSanityCheckRequest,
};
use anki::sync::media::upload::MediaUploadResponse;
use anki::sync::request::SyncRequest;
use anki::sync::response::SyncResponse;
use async_trait::async_trait;
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{AccountStore, Session};

impl AccountStore {
    async fn sync_step<I, O>(
        &self,
        req: SyncRequest<I>,
        operation: impl FnOnce(I, &mut Collection, &mut ServerSyncState) -> anki::error::Result<O>
        + Send
        + 'static,
    ) -> HttpResult<SyncResponse<O>>
    where
        I: DeserializeOwned + Send + 'static,
        O: Serialize + Send + 'static,
    {
        self.with_authenticated_user(req, move |user, req| {
            let skey = req.skey()?;
            let body = req.json()?;
            user.with_sync_state(skey, |col, state| operation(body, col, state))
                .and_then(SyncResponse::try_from_obj)
        })
        .await
    }
}

#[async_trait]
impl SyncProtocol for AccountStore {
    async fn host_key(
        &self,
        req: SyncRequest<HostKeyRequest>,
    ) -> HttpResult<SyncResponse<HostKeyResponse>> {
        self.login(req.json()?).await
    }

    async fn meta(&self, req: SyncRequest<MetaRequest>) -> HttpResult<SyncResponse<SyncMeta>> {
        self.with_authenticated_user(req, move |user, req| {
            let mut meta = user.with_col(|col| server_meta(req.json()?, col))?;
            meta.media_usn = user.media.last_usn()?;
            SyncResponse::try_from_obj(meta)
        })
        .await
    }

    async fn start(&self, req: SyncRequest<StartRequest>) -> HttpResult<SyncResponse<Graves>> {
        self.with_authenticated_user(req, move |user, req| {
            let skey = req.skey()?;
            let body = req.json()?;
            user.abort_sync();
            user.session = Some(Session {
                core: ServerSyncState::new(skey),
                last_activity: std::time::Instant::now(),
            });
            user.with_sync_state(skey, |col, state| server_start(body, col, state))
                .and_then(SyncResponse::try_from_obj)
        })
        .await
    }

    async fn apply_graves(
        &self,
        req: SyncRequest<ApplyGravesRequest>,
    ) -> HttpResult<SyncResponse<()>> {
        self.sync_step(req, server_apply_graves).await
    }

    async fn apply_changes(
        &self,
        req: SyncRequest<ApplyChangesRequest>,
    ) -> HttpResult<SyncResponse<UnchunkedChanges>> {
        self.sync_step(req, server_apply_changes).await
    }

    async fn chunk(&self, req: SyncRequest<EmptyInput>) -> HttpResult<SyncResponse<Chunk>> {
        self.sync_step(req, |_, col, state| server_chunk(col, state))
            .await
    }

    async fn apply_chunk(
        &self,
        req: SyncRequest<ApplyChunkRequest>,
    ) -> HttpResult<SyncResponse<()>> {
        self.sync_step(req, server_apply_chunk).await
    }

    async fn sanity_check(
        &self,
        req: SyncRequest<SanityCheckRequest>,
    ) -> HttpResult<SyncResponse<SanityCheckResponse>> {
        self.with_authenticated_user(req, move |user, req| {
            let skey = req.skey()?;
            let body = req.json()?;
            let resp = user.with_sync_state(skey, |col, _| server_sanity_check(body, col))?;
            if resp.status == SanityCheckStatus::Bad {
                // don't wait for an abort to roll back
                user.abort_sync();
            }
            SyncResponse::try_from_obj(resp)
        })
        .await
    }

    async fn finish(
        &self,
        req: SyncRequest<EmptyInput>,
    ) -> HttpResult<SyncResponse<TimestampMillis>> {
        self.with_authenticated_user(req, move |user, req| {
            let _ = req.json()?;
            let now = user.with_sync_state(req.skey()?, |col, _| server_finish(col))?;
            user.session = None;
            SyncResponse::try_from_obj(now)
        })
        .await
    }

    async fn abort(&self, req: SyncRequest<EmptyInput>) -> HttpResult<SyncResponse<()>> {
        self.with_authenticated_user(req, move |user, req| {
            let _ = req.json()?;
            user.abort_sync();
            SyncResponse::try_from_obj(())
        })
        .await
    }

    async fn upload(&self, req: SyncRequest<Vec<u8>>) -> HttpResult<SyncResponse<UploadResponse>> {
        self.with_authenticated_user(req, move |user, req| {
            user.abort_sync();
            user.ensure_col_open()?;
            handle_received_upload(&mut user.col, req.data).map(SyncResponse::from_upload_response)
        })
        .await
    }

    async fn download(&self, req: SyncRequest<EmptyInput>) -> HttpResult<SyncResponse<Vec<u8>>> {
        self.with_authenticated_user(req, move |user, req| {
            let schema_version = req.sync_version.collection_schema();
            let _ = req.json()?;
            user.abort_sync();
            user.ensure_col_open()?;
            server_download(&mut user.col, schema_version).map(SyncResponse::from_vec)
        })
        .await
    }
}

#[async_trait]
impl MediaSyncProtocol for AccountStore {
    async fn begin(
        &self,
        req: SyncRequest<SyncBeginRequest>,
    ) -> HttpResult<SyncResponse<JsonResult<SyncBeginResponse>>> {
        let host_key = req.sync_key.clone();
        self.with_authenticated_user(req, move |user, req| {
            if req.json()?.client_version.is_empty() {
                None.or_bad_request("missing client version")?;
            }
            SyncResponse::try_from_obj(JsonResult::ok(SyncBeginResponse {
                usn: user.media.last_usn()?,
                host_key,
            }))
        })
        .await
    }

    async fn media_changes(
        &self,
        req: SyncRequest<MediaChangesRequest>,
    ) -> HttpResult<SyncResponse<JsonResult<MediaChangesResponse>>> {
        self.with_authenticated_user(req, move |user, req| {
            SyncResponse::try_from_obj(JsonResult::ok(user.media.changes(req.json()?.last_usn)?))
        })
        .await
    }

    async fn upload_changes(
        &self,
        req: SyncRequest<Vec<u8>>,
    ) -> HttpResult<SyncResponse<JsonResult<MediaUploadResponse>>> {
        self.with_authenticated_user(req, move |user, req| {
            SyncResponse::try_from_obj(JsonResult::ok(user.media.process_upload(req.data)?))
        })
        .await
    }

    async fn download_files(
        &self,
        req: SyncRequest<DownloadFilesRequest>,
    ) -> HttpResult<SyncResponse<Vec<u8>>> {
        self.with_authenticated_user(req, move |user, req| {
            Ok(SyncResponse::from_vec(
                user.media.download(req.json()?.files)?,
            ))
        })
        .await
    }

    async fn media_sanity_check(
        &self,
        req: SyncRequest<MediaSanityCheckRequest>,
    ) -> HttpResult<SyncResponse<JsonResult<MediaSanityCheckResponse>>> {
        self.with_authenticated_user(req, move |user, req| {
            SyncResponse::try_from_obj(JsonResult::ok(user.media.sanity_check(req.json()?.local)?))
        })
        .await
    }
}
