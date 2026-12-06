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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn word_memory_lookup_and_context_append() {
    let srv = TestServer::start(&["test@example.com"]).await;
    let api = &srv.api;

    // Missing word returns found: false.
    let miss = api.get("/v1/memory?word=ubiquitous").await;
    assert_eq!(miss["found"], false);

    // Create a notetype with `word` and `context` fields (matching OneDict Word
    // model).
    let basic = basic_notetype(&api.get("/v1/notetypes").await);
    let mut draft = api.get(&format!("/v1/notetypes/{basic}")).await;
    draft["name"] = json!("OneDict Word");
    draft["flds"][0]["name"] = json!("word");
    draft["flds"][1]["name"] = json!("context");
    draft["tmpls"][0]["qfmt"] = json!("{{word}}");
    draft["tmpls"][0]["afmt"] = json!("{{FrontSide}}<hr>{{context}}");
    let model = api
        .send(Method::POST, "/v1/notetypes", &draft, StatusCode::CREATED)
        .await;
    let model_id = model["id"].as_i64().unwrap();

    let note = api
        .send(
            Method::POST,
            "/v1/notes",
            &json!({
                "notetype_id": model_id,
                "deck_id": 1,
                "fields": {"word": "Ubiquitous", "context": "Initial sentence."}
            }),
            StatusCode::CREATED,
        )
        .await;
    let note_id = note["id"].as_i64().unwrap();

    // Case-insensitive lookup returns all matching notes with meaning preview and
    // existing context.
    let hit = api.get("/v1/memory?word=ubiquitous").await;
    assert_eq!(hit["found"], true);
    assert_eq!(hit["notes"].as_array().unwrap().len(), 1);
    let first = &hit["notes"][0];
    assert_eq!(first["note_id"], note_id);
    assert_eq!(first["state"], "new");
    assert_eq!(first["interval_days"], 0);
    assert_eq!(first["reps"], 0);
    assert_eq!(first["lapses"], 0);
    assert_eq!(first["has_context_field"], true);
    assert_eq!(first["context"], "Initial sentence.");

    // Adding a second note for another sense of the same word returns both notes.
    let second_note = api
        .send(
            Method::POST,
            "/v1/notes",
            &json!({
                "notetype_id": model_id,
                "deck_id": 1,
                "fields": {"word": "ubiquitous", "context": "Second sense."},
                "allow_duplicate": true
            }),
            StatusCode::CREATED,
        )
        .await;
    let second_id = second_note["id"].as_i64().unwrap();
    let multi = api.get("/v1/memory?word=ubiquitous").await;
    assert_eq!(multi["notes"].as_array().unwrap().len(), 2);

    // Append context to the first note via PATCH /v1/notes/{id}.
    api.send(
        Method::PATCH,
        &format!("/v1/notes/{note_id}"),
        &json!({"fields": {"context": "Initial sentence.\n\nAppended sentence."}}),
        StatusCode::OK,
    )
    .await;
    let updated = api.get("/v1/memory?word=ubiquitous").await;
    let updated_first = updated["notes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["note_id"] == note_id)
        .unwrap();
    let updated_second = updated["notes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["note_id"] == second_id)
        .unwrap();
    assert_eq!(
        updated_first["context"],
        "Initial sentence.\n\nAppended sentence."
    );
    assert_eq!(updated_second["context"], "Second sense.");

    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn user_settings_sync_roundtrip() {
    let srv = TestServer::start(&["test@example.com"]).await;
    let api = &srv.api;

    let initial = api.get("/v1/settings").await;
    assert_eq!(initial["settings"], json!(null));
    assert_eq!(initial["updated_at"], 0);

    let payload = json!({
        "settings": {
            "ai": { "baseUrl": "https://api.openai.com/v1", "model": "gpt-4o-mini" },
            "anki": { "deck": "English::Vocab" }
        }
    });
    let saved = api
        .send(Method::PUT, "/v1/settings", &payload, StatusCode::OK)
        .await;
    assert_eq!(saved["settings"], payload["settings"]);
    assert!(saved["updated_at"].as_i64().unwrap() > 0);

    let fetched = api.get("/v1/settings").await;
    assert_eq!(fetched["settings"], payload["settings"]);
    assert_eq!(fetched["updated_at"], saved["updated_at"]);

    // Non-object settings payload is rejected.
    api.send(
        Method::PUT,
        "/v1/settings",
        &json!({ "settings": "invalid" }),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;

    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lookup_history_records_and_exposes_count_in_memory() {
    let srv = TestServer::start(&["test@example.com"]).await;
    let api = &srv.api;

    // Empty word is rejected with 400.
    let bad = api
        .req(Method::POST, "/v1/lookups")
        .json(&json!({"word": "   "}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    // Creating a lookup returns 201 Created with resource summary.
    let created = api
        .req(Method::POST, "/v1/lookups")
        .json(&json!({"word": "Serendipity", "context": "A stroke of serendipity."}))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let body: serde_json::Value = created.json().await.unwrap();
    assert_eq!(body["word"], "Serendipity");
    assert_eq!(body["count"], 1);

    // Immediate duplicate with the same context is deduplicated and returns 200 OK.
    let dedup = api
        .req(Method::POST, "/v1/lookups")
        .json(&json!({"word": "serendipity", "context": "A stroke of serendipity."}))
        .send()
        .await
        .unwrap();
    assert_eq!(dedup.status(), StatusCode::OK);
    let dedup_body: serde_json::Value = dedup.json().await.unwrap();
    assert_eq!(dedup_body["count"], 1);

    // Same word in a different context is recorded as a new lookup (201 Created).
    let second = api
        .req(Method::POST, "/v1/lookups")
        .json(&json!({"word": "serendipity", "context": "Pure serendipity in research."}))
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::CREATED);
    let second_body: serde_json::Value = second.json().await.unwrap();
    assert_eq!(second_body["count"], 2);

    // GET /v1/lookups supports RESTful filtering.
    let list = api.get("/v1/lookups?in_anki=false&limit=10").await;
    assert_eq!(list["lookups"].as_array().unwrap().len(), 1);
    assert_eq!(list["lookups"][0]["word"], "serendipity");
    assert_eq!(list["lookups"][0]["count"], 2);
    assert_eq!(list["lookups"][0]["in_anki"], false);

    let in_anki_only = api.get("/v1/lookups?in_anki=true").await;
    assert_eq!(in_anki_only["lookups"].as_array().unwrap().len(), 0);

    // GET /v1/memory exposes lookup_count.
    let mem = api.get("/v1/memory?word=serendipity").await;
    assert_eq!(mem["found"], false);
    assert_eq!(mem["lookup_count"], 2);

    // GET /v1/insights is available on the Bearer REST API.
    let insights = api.get("/v1/insights").await;
    assert!(insights["heatmap"].is_array());
    assert!(insights["maturity"].is_object());

    // DELETE /v1/lookups/{word} returns 204, then 404 when already deleted.
    let del1 = api
        .req(Method::DELETE, "/v1/lookups/serendipity")
        .send()
        .await
        .unwrap();
    assert_eq!(del1.status(), StatusCode::NO_CONTENT);

    let del2 = api
        .req(Method::DELETE, "/v1/lookups/serendipity")
        .send()
        .await
        .unwrap();
    assert_eq!(del2.status(), StatusCode::NOT_FOUND);

    srv.shutdown().await;
}
