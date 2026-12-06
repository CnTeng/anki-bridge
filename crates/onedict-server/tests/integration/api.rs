use openidconnect::reqwest::{Method, StatusCode};
use serde_json::json;

use crate::support::{SyncMode, TestServer, basic_notetype, json_response};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_validation_and_crud() {
    let srv = TestServer::start(&["test@example.com"]).await;
    let api = &srv.api;

    assert_eq!(
        api.http
            .get(format!("{}/v1/notes", srv.url))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let malformed = json_response(
        api.req(Method::POST, "/v1/notes")
            .header("Content-Type", "application/json")
            .body("{"),
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(malformed["error"]["code"], "invalid_json");

    for (method, path, code) in [
        (Method::GET, "/v1/notes/not-a-number", "invalid_path"),
        (Method::GET, "/v1/notes?limit=invalid", "invalid_query"),
        (Method::POST, "/v1/media", "invalid_query"),
    ] {
        let err = json_response(api.req(method, path), StatusCode::BAD_REQUEST).await;
        assert_eq!(err["error"]["code"], code);
    }

    let deck_id = api
        .send(
            Method::POST,
            "/v1/decks",
            &json!({"name": "OneDict::Shared"}),
            StatusCode::CREATED,
        )
        .await["id"]
        .as_i64()
        .unwrap();
    assert!(
        api.get("/v1/decks").await["decks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == deck_id)
    );

    let basic = basic_notetype(&api.get("/v1/notetypes").await);
    api.send(
        Method::POST,
        "/v1/notes",
        &json!({"notetype_id": basic, "deck_id": deck_id, "fields": {"Unknown": "invalid"}}),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    assert_eq!(api.get("/v1/notes").await["total"], 0);

    let input = json!({"notetype_id": basic, "deck_id": deck_id, "fields": {"Front": "hello", "Back": "world"}, "tags": ["OneDict"]});
    let note = api
        .send(Method::POST, "/v1/notes", &input, StatusCode::CREATED)
        .await;
    let (nid, cid) = (
        note["id"].as_i64().unwrap(),
        note["card_ids"][0].as_i64().unwrap(),
    );
    assert_eq!(note["fields"], input["fields"]);
    assert!(note.get("note").is_none());
    assert_eq!(note["tags"], json!(["OneDict"]));
    assert_eq!(
        api.get(&format!("/v1/cards/{cid}")).await["deck_id"],
        deck_id
    );

    api.send(Method::POST, "/v1/notes", &input, StatusCode::CONFLICT)
        .await;
    assert_eq!(
        api.get("/v1/notes?q=tag%3AOneDict&offset=0&limit=1").await["note_ids"],
        json!([nid])
    );
    json_response(
        api.req(Method::GET, "/v1/notes?limit=0"),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;

    let path = format!("/v1/notes/{nid}");
    api.send(
        Method::PATCH,
        &path,
        &json!({"fields": {"Unknown": "invalid"}}),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    api.send(
        Method::PATCH,
        &path,
        &json!({"fields": {"Front": "REST edit"}, "tags": ["edited"]}),
        StatusCode::OK,
    )
    .await;
    let tagged = api
        .send(
            Method::PATCH,
            &path,
            &json!({"tags": ["tags-only"]}),
            StatusCode::OK,
        )
        .await;
    assert_eq!(
        tagged["fields"],
        json!({"Front": "REST edit", "Back": "world"})
    );
    assert_eq!(tagged["card_ids"], note["card_ids"]);
    assert_eq!(tagged["tags"], json!(["tags-only"]));

    json_response(api.req(Method::DELETE, &path), StatusCode::OK).await;
    json_response(api.req(Method::GET, &path), StatusCode::NOT_FOUND).await;
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_media_upload_check_and_download() {
    let srv = TestServer::start(&["test@example.com"]).await;
    let api = &srv.api;

    let mut names = Vec::new();
    for bytes in [b"first media".as_slice(), b"second media".as_slice()] {
        let v = json_response(
            api.req(Method::POST, "/v1/media?filename=voice.mp3")
                .body(bytes.to_vec()),
            StatusCode::CREATED,
        )
        .await;
        names.push(v["filename"].as_str().unwrap().to_owned());
    }
    assert_ne!(names[0], names[1]);
    let used = &names[1];

    let nid = api
        .add_note(
            "media-check",
            &format!("[sound:{used}] [sound:missing.mp3]"),
        )
        .await["id"]
        .as_i64()
        .unwrap();

    let check = api.get("/v1/media/check").await;
    assert_eq!(check["missing"], json!(["missing.mp3"]));
    assert_eq!(check["missing_note_ids"], json!([nid]));
    let unused = check["unused"].as_array().unwrap();
    assert!(unused.contains(&json!(names[0])) && !unused.contains(&json!(used)));

    for entry in std::fs::read_dir(srv.data.path().join("collections")).unwrap() {
        let folder = entry.unwrap().path();
        assert!(
            !folder.join("collection.media").exists()
                && !folder.join("collection.media.db2").exists()
        );
    }

    let dl = api
        .req(Method::GET, &format!("/v1/media/files/{used}"))
        .send()
        .await
        .unwrap();
    assert_eq!(dl.status(), StatusCode::OK);
    assert_eq!(dl.bytes().await.unwrap().as_ref(), b"second media");
    json_response(
        api.req(Method::GET, "/v1/media/files/missing.mp3"),
        StatusCode::NOT_FOUND,
    )
    .await;
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accounts_are_isolated() {
    let srv = TestServer::start(&["test@example.com", "other@example.com"]).await;
    for (user, key) in [
        ("test@example.com", "wrong-key"),
        ("missing@example.com", srv.users[0].sync_key.as_str()),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut rejected = srv.client(dir.path(), user, key);
        assert_eq!(
            rejected.sync(SyncMode::Normal).await.unwrap_err().code,
            "sync_auth_failed"
        );
        rejected.shutdown();
    }

    let other_dir = tempfile::tempdir().unwrap();
    let mut other = srv.client(
        other_dir.path(),
        &srv.users[1].email,
        &srv.users[1].sync_key,
    );
    let private_id = other.add_note("private-other-user", "isolated").note.id.0;
    other.sync(SyncMode::Upload).await.unwrap();
    json_response(
        srv.api.req(Method::GET, &format!("/v1/notes/{private_id}")),
        StatusCode::NOT_FOUND,
    )
    .await;
    other.shutdown();
    srv.shutdown().await;
}
