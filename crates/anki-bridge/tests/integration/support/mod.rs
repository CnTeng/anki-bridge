//! Fixtures private to the system integration suite.
mod sync;

use std::collections::BTreeMap;
use std::path::Path;

use anki_bridge_core::{ApiError, CreateNoteRequest, Engine, NoteResponse};
use anki_bridge_server::AccountStore;
use axum::Router;
use openidconnect::reqwest::{Client, Method, RequestBuilder, StatusCode};
use serde::Serialize;
use serde_json::{Value, json};
pub(crate) use sync::{SyncMode, TestClient};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// Fixed test-only account keys. Production keys must be generated
/// independently.
pub(crate) const TEST_KEY: &str =
    "1111111111111111111111111111111111111111111111111111111111111111";
pub(crate) const OTHER_KEY: &str =
    "2222222222222222222222222222222222222222222222222222222222222222";

pub(crate) struct RestClient {
    pub(crate) http: Client,
    pub(crate) url: String,
    key: String,
}

impl RestClient {
    pub(crate) fn new(url: String, key: &str) -> Self {
        let http = Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap();
        Self {
            http,
            url,
            key: key.into(),
        }
    }

    pub(crate) fn req(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.url))
            .bearer_auth(&self.key)
    }

    pub(crate) async fn get(&self, path: &str) -> Value {
        json_response(self.req(Method::GET, path), StatusCode::OK).await
    }

    pub(crate) async fn send<T: Serialize>(
        &self,
        method: Method,
        path: &str,
        body: &T,
        expected: StatusCode,
    ) -> Value {
        json_response(self.req(method, path).json(body), expected).await
    }

    pub(crate) async fn add_note(&self, front: &str, back: &str) -> Value {
        let nt = basic_notetype(&self.get("/v1/notetypes").await);
        self.send(
            Method::POST,
            "/v1/notes",
            &json!({"notetype_id": nt, "deck_id": 1, "fields": {"Front": front, "Back": back}}),
            StatusCode::CREATED,
        )
        .await
    }
}

pub(crate) async fn json_response(request: RequestBuilder, expected: StatusCode) -> Value {
    let response = request.send().await.unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert_eq!(status, expected, "{body}");
    serde_json::from_str(&body).unwrap()
}

pub(crate) fn serve(listener: TcpListener, app: Router) -> (oneshot::Sender<()>, JoinHandle<()>) {
    let (stop, stopping) = oneshot::channel();
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = stopping.await;
        })
        .await
        .unwrap();
    });
    (stop, task)
}

pub(crate) struct TestServer {
    pub(crate) data: TempDir,
    pub(crate) store: AccountStore,
    pub(crate) url: String,
    pub(crate) api: RestClient,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl TestServer {
    pub(crate) async fn start(users: &[(&str, &str)]) -> Self {
        let data = tempfile::tempdir().unwrap();
        write_users(data.path(), users);
        let store = AccountStore::open(data.path()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (stop, task) = serve(listener, anki_bridge_api::router(store.clone()));
        let api = RestClient::new(url.clone(), users[0].1);
        Self {
            data,
            store,
            url,
            api,
            stop,
            task,
        }
    }

    pub(crate) fn client(&self, dir: &Path, username: &str, sync_key: &str) -> TestClient {
        TestClient::new(dir, &self.url, username, sync_key)
    }

    pub(crate) async fn shutdown(self) -> TempDir {
        let _ = self.stop.send(());
        self.task.await.unwrap();
        self.store.shutdown().await.unwrap();
        self.data
    }
}

pub(crate) fn basic_notetype(types: &Value) -> i64 {
    types["notetypes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "Basic")
        .unwrap()["id"]
        .as_i64()
        .unwrap()
}

pub(crate) fn add_basic_note(
    engine: &mut Engine<'_>,
    front: &str,
    back: &str,
) -> Result<NoteResponse, ApiError> {
    let notetype_id = basic_notetype(&engine.notetypes()?);
    engine.add_note(CreateNoteRequest {
        notetype_id,
        deck_id: 1,
        fields: BTreeMap::from([("Front".into(), front.into()), ("Back".into(), back.into())]),
        tags: vec![],
        allow_duplicate: false,
    })
}

pub(crate) fn write_users(data: &Path, users: &[(&str, &str)]) {
    std::fs::create_dir_all(data).unwrap();
    let entries: serde_json::Map<_, _> = users
        .iter()
        .map(|(name, key)| ((*name).to_owned(), json!({"sync_key": key})))
        .collect();
    std::fs::write(
        data.join("users.json"),
        serde_json::to_vec_pretty(&entries).unwrap(),
    )
    .unwrap();
}
