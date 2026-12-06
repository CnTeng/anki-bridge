use std::collections::BTreeMap;
use std::time::Duration;

use anki::error::OrInvalid;
use anki::notes::{Note, NoteId};
use anki::services::NotesService;
use anki::sync::collection::protocol::{EmptyInput, SyncProtocol};
use anki::sync::collection::start::StartRequest;
use anki::sync::collection::upload::{CORRUPT_MESSAGE, UploadResponse};
use anki::sync::media::download::DownloadFilesRequest;
use anki::sync::media::protocol::MediaSyncProtocol;
use anki::sync::request::IntoSyncRequest;
use onedict_server_core::{Engine, UpdateNoteRequest};
use onedict_server_sync::AccountStore;
use openidconnect::reqwest::{Method, StatusCode};
use serde_json::json;

use crate::support::{SyncMode, TestServer, add_basic_note, json_response};

const USER: &str = "prototype@example.com";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_and_native_bidirectional_sync_and_merge() {
    let srv = TestServer::start(&[USER]).await;
    let api = &srv.api;
    let first = api.add_note("from-rest", "Shared collection").await;
    let nid = first["id"].as_i64().unwrap();
    assert_eq!(first["card_ids"].as_array().unwrap().len(), 1);

    // Same-millisecond writes must keep advancing server modification time.
    let mut modified = srv
        .store
        .read_user_collection(USER, |c| c.sync_meta())
        .unwrap()
        .modified;
    for _ in 0..16 {
        srv.store
            .write_user_collection(USER, |_| Ok::<_, anki::error::AnkiError>(()))
            .unwrap();
        let next = srv
            .store
            .read_user_collection(USER, |c| c.sync_meta())
            .unwrap()
            .modified;
        assert!(next > modified);
        modified = next;
    }

    let (left_dir, right_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut left = srv.client(left_dir.path(), USER, &srv.users[0].sync_key);
    let mut right = srv.client(right_dir.path(), USER, &srv.users[0].sync_key);

    assert_eq!(
        left.sync(SyncMode::Normal).await.unwrap_err().code,
        "full_sync_required"
    );
    left.sync(SyncMode::Download).await.unwrap();
    right.sync(SyncMode::Download).await.unwrap();
    assert_eq!(
        left.engine().note(nid).unwrap().note.fields()[0],
        "from-rest"
    );

    let note_path = format!("/v1/notes/{nid}");
    api.send(
        Method::PATCH,
        &note_path,
        &json!({"fields": {"Front": "rest-updated"}}),
        StatusCode::OK,
    )
    .await;
    left.sync(SyncMode::Normal).await.unwrap();
    right.sync(SyncMode::Normal).await.unwrap();
    assert_eq!(
        right.engine().note(nid).unwrap().note.fields()[0],
        "rest-updated"
    );

    // Concurrent edits follow Anki's modification-time merge rules.
    api.send(
        Method::PATCH,
        &note_path,
        &json!({"fields": {"Back": "older REST version"}}),
        StatusCode::OK,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    left.engine()
        .update_note(nid, UpdateNoteRequest {
            fields: BTreeMap::from([("Back".into(), "newer native version".into())]),
            tags: None,
        })
        .unwrap();
    left.sync(SyncMode::Normal).await.unwrap();
    assert_eq!(
        api.get(&note_path).await["fields"]["Back"],
        "newer native version"
    );

    // Native additions and REST deletions propagate cleanly.
    let native_note = left.add_note("from-native", "Native client").note.id.0;
    left.sync(SyncMode::Normal).await.unwrap();
    let native_path = format!("/v1/notes/{native_note}");
    assert_eq!(
        api.get(&native_path).await["fields"]["Front"],
        "from-native"
    );
    json_response(api.req(Method::DELETE, &native_path), StatusCode::OK).await;
    left.sync(SyncMode::Normal).await.unwrap();
    assert_eq!(
        left.engine().note(native_note).unwrap_err().status,
        StatusCode::NOT_FOUND
    );

    left.shutdown();
    right.shutdown();
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_rest_write_rolls_back_atomically() {
    let srv = TestServer::start(&[USER]).await;
    let nid = srv.api.add_note("original", "value").await["id"]
        .as_i64()
        .unwrap();
    let before = srv
        .store
        .read_user_collection(USER, |c| c.sync_meta())
        .unwrap();

    let failed: Result<(), _> = srv.store.write_user_collection(USER, |col| {
        let mut note: Note = NotesService::get_note(col, NoteId(nid).into())?.into();
        note.set_field(0, "must-roll-back")?;
        let _ = col.update_note(&mut note)?;
        None::<()>.or_invalid("Deliberate rollback probe")
    });
    assert!(failed.is_err());

    let after = srv
        .store
        .read_user_collection(USER, |c| c.sync_meta())
        .unwrap();
    assert_eq!((before.modified, before.usn), (after.modified, after.usn));
    assert_eq!(
        srv.api.get(&format!("/v1/notes/{nid}")).await["fields"]["Front"],
        "original"
    );
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_sync_blocks_rest_and_idle_sync_expires() {
    let srv = TestServer::start(&[USER]).await;
    let sync_key = &srv.users[0].sync_key;
    let api = &srv.api;
    let first = api.add_note("initial", "body").await;
    let nid = first["id"].as_i64().unwrap();
    let note_path = format!("/v1/notes/{nid}");
    let meta = srv
        .store
        .read_user_collection(USER, |c| c.sync_meta())
        .unwrap();

    let mut start = StartRequest {
        client_usn: meta.usn,
        local_is_newer: false,
        deprecated_client_graves: None,
    }
    .try_into_sync_request()
    .unwrap();
    start.sync_key = sync_key.clone();
    start.session_key = "held-session".into();
    srv.store.start(start).await.unwrap();

    let err = json_response(api.req(Method::GET, &note_path), StatusCode::CONFLICT).await;
    assert_eq!(err["error"]["code"], "sync_in_progress");
    api.send(
        Method::POST,
        "/v1/notes",
        &json!({"notetype_id": first["notetype_id"], "deck_id": 1, "fields": {"Front": "blocked", "Back": "Busy"}}),
        StatusCode::CONFLICT,
    )
    .await;

    let mut abort = EmptyInput::default().try_into_sync_request().unwrap();
    abort.sync_key = sync_key.clone();
    srv.store.abort(abort).await.unwrap();
    assert_eq!(api.get("/v1/notes?q=blocked").await["total"], 0);
    api.add_note("after-abort", "ok").await;

    // Abandoned session rolls back uncommitted graves when expired.
    let before = srv
        .store
        .read_user_collection(USER, |c| c.sync_meta())
        .unwrap();
    let mut abandoned = StartRequest {
        client_usn: before.usn,
        local_is_newer: false,
        deprecated_client_graves: Some(
            serde_json::from_value(
                json!({"notes": [nid], "cards": first["card_ids"], "decks": []}),
            )
            .unwrap(),
        ),
    }
    .try_into_sync_request()
    .unwrap();
    abandoned.sync_key = sync_key.clone();
    abandoned.session_key = "abandoned-session".into();
    srv.store.start(abandoned).await.unwrap();

    assert!(
        !srv.store
            .expire_idle_sync(USER, Duration::from_secs(300))
            .unwrap()
    );
    assert!(srv.store.expire_idle_sync(USER, Duration::ZERO).unwrap());

    let restored = api.get(&note_path).await;
    assert_eq!(restored["card_ids"], first["card_ids"]);
    assert_eq!(restored["fields"]["Front"], "initial");
    let after = srv
        .store
        .read_user_collection(USER, |c| c.sync_meta())
        .unwrap();
    assert_eq!((before.modified, before.usn), (after.modified, after.usn));
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn media_sync_collisions_tombstones_and_missing_files() {
    let srv = TestServer::start(&[USER]).await;
    let api = &srv.api;
    api.add_note("seed", "media").await;

    let (left_dir, right_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut left = srv.client(left_dir.path(), USER, &srv.users[0].sync_key);
    let mut right = srv.client(right_dir.path(), USER, &srv.users[0].sync_key);
    left.sync(SyncMode::Download).await.unwrap();
    right.sync(SyncMode::Download).await.unwrap();

    assert_eq!(
        api.req(Method::POST, "/v1/media?filename=rest.mp3")
            .body("shared media from REST")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    left.sync(SyncMode::Normal).await.unwrap();
    assert_eq!(
        std::fs::read(left_dir.path().join("collection.media/rest.mp3")).unwrap(),
        b"shared media from REST"
    );

    left.add_media("native.mp3", b"shared media from native");
    let collision = left.add_media("native.mp3", b"different native audio");
    assert_ne!(collision, "native.mp3");
    left.sync(SyncMode::Normal).await.unwrap();
    for (name, expected) in [
        ("native.mp3", b"shared media from native".as_slice()),
        (collision.as_str(), b"different native audio".as_slice()),
    ] {
        let bytes = api
            .req(Method::GET, &format!("/v1/media/files/{name}"))
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(bytes.as_ref(), expected);
    }

    // Native deletion propagates via media tombstones to other clients.
    left.add_media("removed.mp3", b"temporary media");
    left.sync(SyncMode::Normal).await.unwrap();
    right.sync(SyncMode::Normal).await.unwrap();
    assert!(
        right_dir
            .path()
            .join("collection.media/removed.mp3")
            .exists()
    );
    tokio::time::sleep(Duration::from_millis(1100)).await;
    std::fs::remove_file(left_dir.path().join("collection.media/removed.mp3")).unwrap();
    left.sync(SyncMode::Normal).await.unwrap();
    right.sync(SyncMode::Normal).await.unwrap();
    assert!(
        !right_dir
            .path()
            .join("collection.media/removed.mp3")
            .exists()
    );

    // Missing server file is forgotten on download conflict.
    srv.store
        .add_user_media(USER, "lost.mp3".into(), b"lost media".to_vec())
        .unwrap();
    let user_col_dir = std::fs::read_dir(srv.data.path().join("collections"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::remove_file(user_col_dir.join("media/lost.mp3")).unwrap();
    let mut dl = DownloadFilesRequest {
        files: vec!["lost.mp3".into()],
    }
    .try_into_sync_request()
    .unwrap();
    dl.sync_key = srv.users[0].sync_key.clone();
    assert_eq!(
        srv.store.download_files(dl).await.unwrap_err().code,
        StatusCode::CONFLICT
    );
    assert_eq!(
        srv.store
            .read_user_media(USER, "lost.mp3".into())
            .unwrap_err()
            .code,
        StatusCode::NOT_FOUND
    );

    left.shutdown();
    right.shutdown();
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_upload_replaces_collection_and_corrupt_upload_preserves_it() {
    let srv = TestServer::start(&[USER]).await;
    let api = &srv.api;

    let nid = srv
        .store
        .write_user_collection(USER, |col| {
            add_basic_note(
                &mut Engine::from_collection(col),
                "survives corrupt upload",
                "definition",
            )
        })
        .unwrap()
        .note
        .id
        .0;
    let mut corrupt = b"invalid SQLite collection"
        .to_vec()
        .try_into_sync_request()
        .unwrap();
    corrupt.sync_key = srv.users[0].sync_key.clone();
    assert_eq!(
        srv.store.upload(corrupt).await.unwrap().upload_response(),
        UploadResponse::Err(CORRUPT_MESSAGE.into())
    );
    assert_eq!(
        api.get(&format!("/v1/notes/{nid}")).await["fields"]["Front"],
        "survives corrupt upload"
    );

    let replacement_dir = tempfile::tempdir().unwrap();
    let mut replacement = srv.client(replacement_dir.path(), USER, &srv.users[0].sync_key);
    let replacement_note = replacement
        .add_note("replacement-collection", "Native client")
        .note
        .id
        .0;
    assert_eq!(
        replacement.sync(SyncMode::Normal).await.unwrap_err().code,
        "full_sync_required"
    );
    replacement.sync(SyncMode::Upload).await.unwrap();

    assert_eq!(
        api.get(&format!("/v1/notes/{replacement_note}")).await["fields"]["Front"],
        "replacement-collection"
    );
    json_response(
        api.req(Method::GET, &format!("/v1/notes/{nid}")),
        StatusCode::NOT_FOUND,
    )
    .await;

    let post_replace = api
        .add_note("REST-after-replacement", "Shared collection")
        .await["id"]
        .as_i64()
        .unwrap();
    replacement.sync(SyncMode::Normal).await.unwrap();
    assert_eq!(
        replacement
            .engine()
            .note(post_replace)
            .unwrap()
            .note
            .fields()[0],
        "REST-after-replacement"
    );
    assert_eq!(
        replacement.sync(SyncMode::Normal).await.unwrap()["previously_required"],
        "NO_CHANGES"
    );

    replacement.shutdown();
    let data = srv.shutdown().await;
    let reopened = AccountStore::open(data.path()).unwrap();
    assert!(
        reopened
            .read_user_collection(USER, |c| {
                NotesService::get_note(c, NoteId(post_replace).into())
            })
            .is_ok()
    );
    reopened.shutdown().await.unwrap();
}
