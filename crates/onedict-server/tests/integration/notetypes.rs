use openidconnect::reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::support::{SyncMode, TestServer, basic_notetype, json_response};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn templates_preserve_cards_validate_and_sync() {
    let srv = TestServer::start(&["test@example.com"]).await;
    let api = &srv.api;
    let unrelated = api.add_note("unrelated note type", "preserved").await;

    let types = api.get("/v1/notetypes").await;
    let basic = basic_notetype(&types);
    let mut draft = api.get(&format!("/v1/notetypes/{basic}")).await;
    draft["name"] = json!("OneDict vocabulary");
    draft["css"] = json!(".card { color: green; }");
    draft["flds"][0]["name"] = json!("Word");
    draft["flds"][1]["name"] = json!("Definition");
    draft["tmpls"][0]["qfmt"] = json!("{{Word}}");
    draft["tmpls"][0]["afmt"] = json!("{{FrontSide}}<hr>{{Definition}}");
    draft["oneDict"] = json!({"custom": "preserved"});

    let mut model = api
        .send(Method::POST, "/v1/notetypes", &draft, StatusCode::CREATED)
        .await;
    let id = model["id"].as_i64().unwrap();
    assert_ne!(id, basic);
    assert_eq!(
        api.get(&format!("/v1/notetypes/{basic}")).await["flds"][0]["name"],
        "Front"
    );
    let path = format!("/v1/notetypes/{id}");
    assert_eq!(api.get(&path).await, model);

    let note = api
        .send(
            Method::POST,
            "/v1/notes",
            &json!({"notetype_id": id, "deck_id": 1, "fields": {"Word": "template test", "Definition": "meaning"}}),
            StatusCode::CREATED,
        )
        .await;
    let nid = note["id"].as_i64().unwrap();
    let card = note["card_ids"][0].clone();
    let note_path = format!("/v1/notes/{nid}");

    let native_dir = tempfile::tempdir().unwrap();
    let mut native = srv.client(
        native_dir.path(),
        &srv.users[0].email,
        &srv.users[0].sync_key,
    );
    native.sync(SyncMode::Download).await.unwrap();

    // Non-structural edits sync incrementally and preserve custom fields.
    model["name"] = json!("Vocabulary");
    model["css"] = json!(".card { color: blue; }");
    model["tmpls"][0]["qfmt"] = json!("<b>{{Word}}</b>");
    model["mod"] = json!(0);
    model["usn"] = json!(999999);
    model = api.send(Method::PUT, &path, &model, StatusCode::OK).await;
    assert!(model["mod"] != 0 && model["usn"] != 999999);
    assert_eq!(model["oneDict"]["custom"], "preserved");

    native.sync(SyncMode::Normal).await.unwrap();
    let synced = serde_json::to_value(native.engine().notetype(id).unwrap()).unwrap();
    assert_eq!(synced["name"], "Vocabulary");
    assert_eq!(synced["css"], ".card { color: blue; }");
    assert_eq!(synced["tmpls"][0]["qfmt"], "<b>{{Word}}</b>");

    // Adding a template preserves existing cards and requires a full sync.
    let mut reverse = model["tmpls"][0].clone();
    reverse["ord"] = Value::Null;
    reverse["name"] = json!("Reverse");
    reverse["qfmt"] = json!("{{Definition}}");
    reverse["afmt"] = json!("{{Word}}");
    model["tmpls"].as_array_mut().unwrap().push(reverse);
    model = api.send(Method::PUT, &path, &model, StatusCode::OK).await;
    let cards = api.get(&note_path).await["card_ids"]
        .as_array()
        .unwrap()
        .clone();
    assert!(cards.len() == 2 && cards.contains(&card));
    assert_eq!(
        native.sync(SyncMode::Normal).await.unwrap_err().code,
        "full_sync_required"
    );
    native.sync(SyncMode::Download).await.unwrap();
    assert_eq!(native.engine().note(nid).unwrap().card_ids.len(), 2);

    // Validation failures roll back both storage and caches.
    let before = api.get(&path).await;
    let mut invalid = model.clone();
    invalid["name"] = json!("must roll back");
    invalid["tmpls"][0]["qfmt"] = json!("{{UnknownField}}");
    let err = api
        .send(
            Method::PUT,
            &path,
            &invalid,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    assert_eq!(err["error"]["code"], "invalid_input");
    assert_eq!(api.get(&path).await, before);
    assert_eq!(
        native.sync(SyncMode::Normal).await.unwrap()["previously_required"],
        "NO_CHANGES"
    );

    invalid = model.clone();
    invalid["id"] = json!(basic);
    api.send(
        Method::PUT,
        &path,
        &invalid,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;

    model["tmpls"].as_array_mut().unwrap().pop();
    model = api.send(Method::PUT, &path, &model, StatusCode::OK).await;
    assert_eq!(api.get(&note_path).await["card_ids"], json!([card]));

    invalid = model.clone();
    invalid["tmpls"] = json!([]);
    api.send(
        Method::PUT,
        &path,
        &invalid,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    assert_eq!(api.get(&path).await["tmpls"].as_array().unwrap().len(), 1);

    // Deleting a notetype removes its notes while preserving unrelated notes.
    native.sync(SyncMode::Download).await.unwrap();
    assert_eq!(
        api.req(Method::DELETE, &path)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        api.get(&format!("/v1/notes/{}", unrelated["id"])).await,
        unrelated
    );
    json_response(api.req(Method::GET, &note_path), StatusCode::NOT_FOUND).await;
    json_response(api.req(Method::GET, &path), StatusCode::NOT_FOUND).await;
    assert_eq!(
        native.sync(SyncMode::Normal).await.unwrap_err().code,
        "full_sync_required"
    );
    native.sync(SyncMode::Download).await.unwrap();
    assert_eq!(
        native.engine().note(nid).unwrap_err().status,
        StatusCode::NOT_FOUND
    );

    // Cloze notetypes generate cards for each cloze ordinal.
    let cloze_id = types["notetypes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|nt| nt["name"] == "Cloze")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let mut cloze = api.get(&format!("/v1/notetypes/{cloze_id}")).await;
    cloze["name"] = json!("Custom cloze");
    cloze = api
        .send(Method::POST, "/v1/notetypes", &cloze, StatusCode::CREATED)
        .await;
    let cloze_note = api
        .send(
            Method::POST,
            "/v1/notes",
            &json!({"notetype_id": cloze["id"], "deck_id": 1, "fields": {"Text": "{{c1::one}} and {{c2::two}}", "Back Extra": ""}}),
            StatusCode::CREATED,
        )
        .await;
    assert_eq!(cloze_note["card_ids"].as_array().unwrap().len(), 2);

    native.shutdown();
    srv.shutdown().await;
}
