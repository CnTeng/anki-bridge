use anki::services::NotetypesService;
use anki::sync::collection::meta::MetaRequest;
use anki::sync::collection::protocol::SyncProtocol;
use anki::sync::login::HostKeyRequest;
use anki::sync::request::IntoSyncRequest;
use anki_bridge_api::router;
use anki_bridge_server::AccountStore;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::support::{OTHER_KEY, TEST_KEY, write_users};

#[tokio::test]
async fn account_configuration_is_validated_without_creating_storage() {
    let data = tempfile::tempdir().unwrap();
    let missing = data.path().join("missing");
    assert!(AccountStore::open(&missing).is_err() && !missing.exists());

    write_users(data.path(), &[("test", TEST_KEY), ("other", OTHER_KEY)]);
    let path = data.path().join("users.json");
    let original = std::fs::read(&path).unwrap();
    let valid: Value = serde_json::from_slice(&original).unwrap();

    let mut invalid = vec![json!({}), json!({"../escape": valid["test"]})];
    for (field, value) in [
        ("sync_key", json!("short-key")),
        ("unexpected", json!(true)),
    ] {
        let mut users = valid.clone();
        users["test"][field] = value;
        invalid.push(users);
    }
    let mut dup = valid.clone();
    dup["other"]["sync_key"] = valid["test"]["sync_key"].clone();
    invalid.push(dup);

    for users in invalid {
        std::fs::write(&path, serde_json::to_vec(&users).unwrap()).unwrap();
        assert!(AccountStore::open(data.path()).is_err());
        assert!(!data.path().join("collections").exists());
    }

    std::fs::write(&path, &original).unwrap();
    let server = AccountStore::open(data.path()).unwrap();
    server
        .authenticate_sync_key("test".into(), TEST_KEY.into())
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn native_account_keys_are_shared_persistent_and_rotatable() {
    let data = tempfile::tempdir().unwrap();
    write_users(data.path(), &[("test", TEST_KEY), ("other", OTHER_KEY)]);
    let path = data.path().join("users.json");
    let original = std::fs::read(&path).unwrap();
    let server = AccountStore::open(data.path()).unwrap();

    for (u, k) in [
        ("test", "old-password"),
        ("missing", TEST_KEY),
        ("test", OTHER_KEY),
    ] {
        let err = server
            .authenticate_sync_key(u.into(), k.into())
            .await
            .unwrap_err();
        assert_eq!(err.code, StatusCode::UNAUTHORIZED);
    }

    let req = HostKeyRequest {
        username: "test".into(),
        password: TEST_KEY.into(),
    }
    .try_into_sync_request()
    .unwrap();
    let key = server.host_key(req).await.unwrap().json().unwrap().key;
    assert_eq!(key, TEST_KEY);

    let decks = |s: &AccountStore, t: &str| {
        router(s.clone()).oneshot(
            Request::get("/v1/decks")
                .header("authorization", format!("Bearer {t}"))
                .body(Body::empty())
                .unwrap(),
        )
    };
    let meta = |k: String| {
        let mut r = MetaRequest {
            sync_version: 11,
            client_version: "auth-test".into(),
        }
        .try_into_sync_request()
        .unwrap();
        r.sync_key = k;
        r
    };

    assert_eq!(decks(&server, &key).await.unwrap().status(), StatusCode::OK);
    server.meta(meta(key.clone())).await.unwrap();
    server.shutdown().await.unwrap();

    let reopened = AccountStore::open(data.path()).unwrap();
    reopened.meta(meta(key.clone())).await.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original);

    let mut users: Value = serde_json::from_slice(&original).unwrap();
    let rotated = "f".repeat(64);
    users["test"]["sync_key"] = json!(rotated);
    users.as_object_mut().unwrap().remove("other");
    std::fs::write(&path, serde_json::to_vec(&users).unwrap()).unwrap();
    reopened.meta(meta(key.clone())).await.unwrap();
    assert!(reopened.authorize(rotated.clone()).await.is_err());
    reopened.shutdown().await.unwrap();

    let changed = AccountStore::open(data.path()).unwrap();
    assert_eq!(
        changed.meta(meta(key.clone())).await.unwrap_err().code,
        StatusCode::FORBIDDEN
    );
    assert!(changed.authorize(OTHER_KEY.into()).await.is_err());
    assert_eq!(
        decks(&changed, &key).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        changed
            .authenticate_sync_key("test".into(), rotated.clone())
            .await
            .unwrap(),
        rotated
    );
    changed.meta(meta(rotated)).await.unwrap();
    changed.shutdown().await.unwrap();
}

#[tokio::test]
async fn oidc_accounts_bind_issuer_and_subject_without_email_linking() {
    let data = tempfile::tempdir().unwrap();
    write_users(data.path(), &[("test", TEST_KEY), ("other", OTHER_KEY)]);
    let path = data.path().join("users.json");
    let mut users: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    users["test"]["oidc"] = json!({"issuer": "https://id.example.com", "subject": "same-subject"});
    users["other"]["oidc"] =
        json!({"issuer": "https://other.example.com", "subject": "same-subject"});
    std::fs::write(&path, serde_json::to_vec(&users).unwrap()).unwrap();

    let server = AccountStore::open(data.path()).unwrap();
    assert_eq!(
        server
            .authenticate_oidc("https://id.example.com".into(), "same-subject".into())
            .await
            .unwrap(),
        ("test".into(), TEST_KEY.into())
    );
    assert_eq!(
        server
            .authenticate_oidc("https://other.example.com".into(), "same-subject".into())
            .await
            .unwrap(),
        ("other".into(), OTHER_KEY.into())
    );
    for (iss, sub) in [
        ("https://id.example.com/", "same-subject"),
        ("https://id.example.com", "email@example.com"),
    ] {
        let err = server
            .authenticate_oidc(iss.into(), sub.into())
            .await
            .unwrap_err();
        assert_eq!(err.code, StatusCode::FORBIDDEN);
    }
    server.shutdown().await.unwrap();

    users["other"]["oidc"] = users["test"]["oidc"].clone();
    std::fs::write(&path, serde_json::to_vec(&users).unwrap()).unwrap();
    assert!(AccountStore::open(data.path()).is_err());

    users.as_object_mut().unwrap().remove("other");
    users["test"]["oidc"]["subject"] = json!("");
    std::fs::write(&path, serde_json::to_vec(&users).unwrap()).unwrap();
    assert!(AccountStore::open(data.path()).is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn account_symlinks_are_rejected_before_media_access() {
    let (data, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_users(data.path(), &[("test", TEST_KEY)]);
    let server = AccountStore::open(data.path()).unwrap();
    let token = server
        .authenticate_sync_key("test".into(), TEST_KEY.into())
        .await
        .unwrap();
    std::fs::create_dir(data.path().join("collections")).unwrap();
    std::os::unix::fs::symlink(outside.path(), data.path().join("collections/test")).unwrap();
    assert_eq!(
        server.authorize(token).await.unwrap_err().code,
        StatusCode::BAD_REQUEST
    );
    assert!(!outside.path().join("media.db").exists() && !outside.path().join("media").exists());
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_releases_storage_with_retained_handles() {
    let data = tempfile::tempdir().unwrap();
    write_users(data.path(), &[("test", TEST_KEY)]);
    let server = AccountStore::open(data.path()).unwrap();
    let retained = server.clone();
    let original = server
        .read_user_collection("test", NotetypesService::get_notetype_names)
        .unwrap();
    assert!(!original.entries.is_empty());
    server.shutdown().await.unwrap();

    assert_eq!(
        retained
            .read_user_collection("test", NotetypesService::get_notetype_names)
            .unwrap_err()
            .code,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        retained
            .authenticate_sync_key("test".into(), TEST_KEY.into())
            .await
            .unwrap_err()
            .code,
        StatusCode::SERVICE_UNAVAILABLE
    );

    let reopened = AccountStore::open(data.path()).unwrap();
    let restored = reopened
        .read_user_collection("test", NotetypesService::get_notetype_names)
        .unwrap();
    assert_eq!(original.entries.len(), restored.entries.len());
    reopened.shutdown().await.unwrap();
}
