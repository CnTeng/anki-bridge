//! Official Anki client used by the system integration tests.
use std::path::Path;
use std::time::Duration;

use anki::collection::{Collection, CollectionBuilder};
use anki::prelude::I18n;
use anki::sync::login::{SyncAuth, sync_login};
use onedict_server_core::{ApiError, Engine, NoteResponse};
use anki_proto::sync::sync_collection_response::ChangesRequired;
use axum::http::StatusCode;
use openidconnect::reqwest::Client as HttpClient;
use serde_json::{Value, json};

use super::add_basic_note;

#[derive(Clone, Copy)]
pub(crate) enum SyncMode {
    Normal,
    Upload,
    Download,
}

pub(crate) struct TestClient {
    col: Option<Collection>,
    endpoint: String,
    username: String,
    sync_key: String,
    auth: Option<SyncAuth>,
    http: HttpClient,
    tr: I18n,
}

impl TestClient {
    pub(crate) fn new(data: &Path, base_url: &str, username: &str, sync_key: &str) -> Self {
        std::fs::create_dir_all(data).unwrap();
        let data = data.canonicalize().unwrap();
        let media = data.join("collection.media");
        std::fs::create_dir_all(&media).unwrap();
        let tr = I18n::new(&["en-US"]);
        let col = CollectionBuilder::new(data.join("collection.anki2"))
            .set_media_paths(media, data.join("collection.media.db2"))
            .set_tr(tr.clone())
            .build()
            .unwrap();
        Self {
            col: Some(col),
            endpoint: format!("{base_url}/"),
            username: username.into(),
            sync_key: sync_key.into(),
            auth: None,
            tr,
            http: HttpClient::builder().http1_only().build().unwrap(),
        }
    }

    fn err(&self, error: anki::error::AnkiError) -> ApiError {
        ApiError::from_anki(error.into_protobuf(&self.tr))
    }

    pub(crate) fn engine(&mut self) -> Engine<'_> {
        Engine::from_collection(self.col.as_mut().unwrap())
    }

    pub(crate) fn add_note(&mut self, front: &str, back: &str) -> NoteResponse {
        add_basic_note(&mut self.engine(), front, back).unwrap()
    }

    pub(crate) fn add_media(&self, name: &str, data: &[u8]) -> String {
        self.col
            .as_ref()
            .unwrap()
            .media()
            .and_then(|m| m.add_file(name, data).map(|n| n.into_owned()))
            .unwrap()
    }

    pub(crate) async fn sync(&mut self, mode: SyncMode) -> Result<Value, ApiError> {
        if self.auth.is_none() {
            let logged_in = sync_login(
                self.username.clone(),
                self.sync_key.clone(),
                Some(self.endpoint.clone()),
                self.http.clone(),
            )
            .await
            .map_err(|e| self.err(e))?;
            self.auth = Some(
                anki_proto::sync::SyncAuth {
                    hkey: logged_in.hkey,
                    endpoint: Some(self.endpoint.clone()),
                    io_timeout_secs: Some(30),
                }
                .try_into()
                .map_err(|e| self.err(e))?,
            );
        }
        let auth = self.auth.clone().unwrap();
        let output = self
            .col
            .as_mut()
            .unwrap()
            .normal_sync(auth.clone(), self.http.clone())
            .await;
        let response: anki_proto::sync::SyncCollectionResponse =
            output.map_err(|e| self.err(e))?.into();
        let required = response.required();
        let mut direction = "normal";
        if matches!(
            required,
            ChangesRequired::FullSync | ChangesRequired::FullUpload | ChangesRequired::FullDownload
        ) {
            let upload = match mode {
                SyncMode::Upload if required != ChangesRequired::FullDownload => true,
                SyncMode::Download if required != ChangesRequired::FullUpload => false,
                _ => {
                    return Err(ApiError::new(
                        StatusCode::CONFLICT,
                        "full_sync_required",
                        "Choose a full-sync direction",
                    ));
                }
            };
            let col = self.col.take().unwrap();
            let mut builder = col.as_builder();
            let res = if upload {
                col.full_upload(auth.clone(), self.http.clone()).await
            } else {
                col.full_download(auth.clone(), self.http.clone()).await
            };
            self.col = Some(builder.build().map_err(|e| self.err(e))?);
            res.map_err(|e| self.err(e))?;
            direction = if upload { "upload" } else { "download" };
        }
        let col = self.col.as_mut().unwrap();
        let media = col
            .media()
            .map_err(|e| ApiError::from_anki(e.into_protobuf(col.tr())))?;
        tokio::time::timeout(
            Duration::from_secs(120),
            media.sync_media(col.new_progress_handler(), auth, self.http.clone(), None),
        )
        .await
        .unwrap()
        .map_err(|e| self.err(e))?;
        Ok(json!({"mode": direction, "previously_required": required.as_str_name()}))
    }

    pub(crate) fn shutdown(mut self) {
        if let Some(col) = self.col.take() {
            col.close(None).unwrap();
        }
    }
}
