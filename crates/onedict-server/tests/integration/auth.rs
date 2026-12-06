use anki::services::NotetypesService;
use anki::sync::collection::meta::MetaRequest;
use anki::sync::collection::protocol::SyncProtocol;
use anki::sync::login::HostKeyRequest;
use anki::sync::request::IntoSyncRequest;
use onedict_server_api::router;
use onedict_server_sync::AccountStore;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

use crate::support::provision_user;

#[tokio::test]
async fn native_sync_keys_and_api_tokens_are_strictly_separated_persistent_and_rotatable() {
    let data = tempfile::tempdir().unwrap();
    let server = AccountStore::open(data.path()).unwrap();
    let test_user = provision_user(&server, "test@example.com").await;
    let other_user = provision_user(&server, "other@example.com").await;

    for (u, k) in [
        ("test@example.com", "old-password"),
        ("missing@example.com", test_user.sync_key.as_str()),
        ("test@example.com", other_user.sync_key.as_str()),
        ("test@example.com", test_user.api_token.as_str()),
    ] {
        let err = server
            .authenticate_sync_key(u.into(), k.into())
            .await
            .unwrap_err();
        assert_eq!(err.code, StatusCode::UNAUTHORIZED);
    }

    let req = HostKeyRequest {
        username: test_user.email.clone(),
        password: test_user.sync_key.clone(),
    }
    .try_into_sync_request()
    .unwrap();
    let key = server.host_key(req).await.unwrap().json().unwrap().key;
    assert_eq!(key, test_user.sync_key);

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

    // Strict credential separation: REST accepts API token, rejects sync_key;
    // native sync accepts sync_key, rejects API token.
    assert_eq!(
        decks(&server, &test_user.api_token).await.unwrap().status(),
        StatusCode::OK
    );
    assert_eq!(
        decks(&server, &key).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    server.meta(meta(key.clone())).await.unwrap();
    assert_eq!(
        server
            .meta(meta(test_user.api_token.clone()))
            .await
            .unwrap_err()
            .code,
        StatusCode::FORBIDDEN
    );
    server.shutdown().await.unwrap();

    // Persistence across reopen.
    let reopened = AccountStore::open(data.path()).unwrap();
    reopened.meta(meta(key.clone())).await.unwrap();
    assert_eq!(
        decks(&reopened, &test_user.api_token)
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Sync key rotation invalidates the old sync key immediately.
    let rotated = reopened
        .rotate_sync_key(test_user.email.clone())
        .await
        .unwrap();
    assert_ne!(rotated, key);
    assert_eq!(
        reopened.meta(meta(key.clone())).await.unwrap_err().code,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        reopened
            .authenticate_sync_key(test_user.email.clone(), rotated.clone())
            .await
            .unwrap(),
        rotated
    );
    reopened.meta(meta(rotated)).await.unwrap();

    // Revoking an API token invalidates it immediately.
    let tokens = reopened
        .list_api_tokens(test_user.email.clone())
        .await
        .unwrap();
    assert_eq!(tokens.len(), 1);
    reopened
        .revoke_api_token(test_user.email.clone(), tokens[0].id.clone())
        .await
        .unwrap();
    assert_eq!(
        decks(&reopened, &test_user.api_token)
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn oidc_accounts_bind_by_normalized_email() {
    let data = tempfile::tempdir().unwrap();
    let server = AccountStore::open(data.path()).unwrap();

    let first = server
        .authenticate_oidc(
            "https://id.example.com".into(),
            "sub-1".into(),
            "Alice@Example.COM".into(),
            Some("Alice".into()),
        )
        .await
        .unwrap();
    assert_eq!(first.email, "alice@example.com");
    assert_eq!(first.display_name, "Alice");

    let second = server
        .authenticate_oidc(
            "https://other.example.com".into(),
            "sub-2".into(),
            "  alice@example.com ".into(),
            Some("Alice Updated".into()),
        )
        .await
        .unwrap();
    assert_eq!(second.email, "alice@example.com");
    assert_eq!(second.sync_key, first.sync_key);
    assert_eq!(second.display_name, "Alice Updated");

    for (iss, sub, email) in [
        ("", "sub-1", "alice@example.com"),
        ("https://id.example.com", "", "alice@example.com"),
        ("https://id.example.com", "sub-1", "not-an-email"),
    ] {
        let err = server
            .authenticate_oidc(iss.into(), sub.into(), email.into(), None)
            .await
            .unwrap_err();
        assert_eq!(err.code, StatusCode::BAD_REQUEST);
    }

    server.shutdown().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn account_symlinks_are_rejected_before_media_access() {
    let (data, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let server = AccountStore::open(data.path()).unwrap();
    let user = provision_user(&server, "test@example.com").await;
    // Trigger creation of the user's storage directory, then shut down and replace it with a symlink.
    server
        .authorize(user.api_token.clone())
        .await
        .unwrap();
    server.shutdown().await.unwrap();

    let user_col_dir = std::fs::read_dir(data.path().join("collections"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::remove_dir_all(&user_col_dir).unwrap();
    std::os::unix::fs::symlink(outside.path(), &user_col_dir).unwrap();

    let reopened = AccountStore::open(data.path()).unwrap();
    assert_eq!(
        reopened
            .authorize(user.api_token)
            .await
            .unwrap_err()
            .code,
        StatusCode::BAD_REQUEST
    );
    assert!(!outside.path().join("media.db").exists() && !outside.path().join("media").exists());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_releases_storage_with_retained_handles() {
    let data = tempfile::tempdir().unwrap();
    let server = AccountStore::open(data.path()).unwrap();
    let user = provision_user(&server, "test@example.com").await;
    let retained = server.clone();
    let original = server
        .read_user_collection(&user.email, NotetypesService::get_notetype_names)
        .unwrap();
    assert!(!original.entries.is_empty());
    server.shutdown().await.unwrap();

    assert_eq!(
        retained
            .read_user_collection(&user.email, NotetypesService::get_notetype_names)
            .unwrap_err()
            .code,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        retained
            .authenticate_sync_key(user.email.clone(), user.sync_key.clone())
            .await
            .unwrap_err()
            .code,
        StatusCode::SERVICE_UNAVAILABLE
    );

    let reopened = AccountStore::open(data.path()).unwrap();
    let restored = reopened
        .read_user_collection(&user.email, NotetypesService::get_notetype_names)
        .unwrap();
    assert_eq!(original.entries.len(), restored.entries.len());
    reopened.shutdown().await.unwrap();
}
