//! Layer 1 E2E tests: full HTTP + SQLite + Mock OIDC Provider + native sync + embedded SPA.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use onedict_server_api::{OidcConfig, oidc_router, router as api_router, web_router};
use onedict_server_sync::AccountStore;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use openidconnect::core::{
    CoreEdDsaPrivateSigningKey, CoreIdToken, CoreIdTokenClaims, CoreJsonWebKeySet,
    CoreJwsSigningAlgorithm,
};
use openidconnect::{AccessToken, JsonWebKeyId, PrivateSigningKey};
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceExt;

const TEST_ED25519_PEM: &str = "\
-----BEGIN PRIVATE KEY-----
MC4CAQAwBQYDK2VwBCIEIEJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJC
-----END PRIVATE KEY-----";

const CLIENT_ID: &str = "onedict-server-test";
const CLIENT_SECRET: &str = "onedict-server-secret";

#[derive(Clone)]
struct MockOidcUser {
    sub: String,
    email: String,
    name: String,
}

#[derive(Clone)]
struct MockOidcState {
    issuer: String,
    signing_key: Arc<CoreEdDsaPrivateSigningKey>,
    codes: Arc<Mutex<HashMap<String, (String, MockOidcUser)>>>,
}

impl MockOidcState {
    async fn spawn() -> (String, Self) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock oidc");
        let addr = listener.local_addr().expect("local addr");
        let issuer = format!("http://{addr}");
        let signing_key = CoreEdDsaPrivateSigningKey::from_ed25519_pem(
            TEST_ED25519_PEM,
            Some(JsonWebKeyId::new("test-k1".to_owned())),
        )
        .expect("parse test ed25519 key");

        let state = Self {
            issuer: issuer.clone(),
            signing_key: Arc::new(signing_key),
            codes: Arc::new(Mutex::new(HashMap::new())),
        };

        let app = Router::new()
            .route("/.well-known/openid-configuration", get(mock_discovery))
            .route("/jwks", get(mock_jwks))
            .route("/token", post(mock_token))
            .with_state(state.clone());

        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        (issuer, state)
    }

    fn issue_code(&self, code: &str, nonce: String, user: MockOidcUser) {
        self.codes
            .lock()
            .expect("lock codes")
            .insert(code.to_owned(), (nonce, user));
    }
}

async fn mock_discovery(State(state): State<MockOidcState>) -> Json<Value> {
    Json(json!({
        "issuer": state.issuer,
        "authorization_endpoint": format!("{}/authorize", state.issuer),
        "token_endpoint": format!("{}/token", state.issuer),
        "jwks_uri": format!("{}/jwks", state.issuer),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["EdDSA"],
    }))
}

async fn mock_jwks(State(state): State<MockOidcState>) -> Json<CoreJsonWebKeySet> {
    Json(CoreJsonWebKeySet::new(vec![
        state.signing_key.as_verification_key(),
    ]))
}

#[derive(Deserialize)]
struct TokenForm {
    code: String,
}

async fn mock_token(
    State(state): State<MockOidcState>,
    Form(form): Form<TokenForm>,
) -> Result<Json<Value>, StatusCode> {
    let (nonce, user) = state
        .codes
        .lock()
        .expect("lock codes")
        .remove(&form.code)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("unix time")
        .as_secs() as i64;
    let claims: CoreIdTokenClaims = serde_json::from_value(json!({
        "iss": state.issuer,
        "sub": user.sub,
        "aud": [CLIENT_ID],
        "exp": now + 3600,
        "iat": now,
        "nonce": nonce,
        "email": user.email,
        "name": user.name,
    }))
    .expect("build id token claims");
    let access_token = AccessToken::new("mock-access-token".to_owned());
    let id_token = CoreIdToken::new(
        claims,
        state.signing_key.as_ref(),
        CoreJwsSigningAlgorithm::EdDsa,
        Some(&access_token),
        None,
    )
    .expect("sign id token");

    Ok(Json(json!({
        "access_token": access_token.secret(),
        "token_type": "Bearer",
        "expires_in": 3600,
        "id_token": id_token.to_string(),
    })))
}

struct TestHarness {
    _dir: tempfile::TempDir,
    app: Router,
    oidc: MockOidcState,
}

impl TestHarness {
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let (issuer, oidc) = MockOidcState::spawn().await;
        let server = AccountStore::open(dir.path()).expect("open account store");
        let config = OidcConfig {
            issuer,
            client_id: CLIENT_ID.to_owned(),
            client_secret: CLIENT_SECRET.to_owned(),
            public_url: "http://127.0.0.1:8766".to_owned(),
        };
        let app = api_router(server.clone())
            .merge(oidc_router(server, config).await.expect("build oidc router"))
            .merge(web_router());
        Self {
            _dir: dir,
            app,
            oidc,
        }
    }

    async fn send(&self, req: Request<Body>) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let resp = self.app.clone().oneshot(req).await.expect("oneshot");
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("read body")
            .to_vec();
        (status, headers, bytes)
    }

    async fn oidc_login(&self, next: &str, code: &str, user: MockOidcUser) -> (String, String) {
        let start_uri = format!("/v1/auth/oidc?next={next}");
        let (status, headers, _) = self
            .send(
                Request::builder()
                    .uri(&start_uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(status, StatusCode::SEE_OTHER);

        let oidc_cookie = extract_cookie(&headers, "onedict_oidc").expect("onedict_oidc cookie");
        let location = headers
            .get(header::LOCATION)
            .expect("location")
            .to_str()
            .unwrap();
        let parsed = openidconnect::reqwest::Url::parse(location).expect("parse authorize url");
        let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
        let state = params.get("state").expect("state param").clone();
        let nonce = params.get("nonce").expect("nonce param").clone();

        self.oidc.issue_code(code, nonce, user);

        let cb_uri = format!("/v1/auth/oidc/callback?code={code}&state={state}");
        let (cb_status, cb_headers, _) = self
            .send(
                Request::builder()
                    .uri(&cb_uri)
                    .header(header::COOKIE, oidc_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(cb_status, StatusCode::SEE_OTHER);
        let session_cookie =
            extract_cookie(&cb_headers, "onedict_session").expect("onedict_session cookie");
        let redirect_to = cb_headers
            .get(header::LOCATION)
            .expect("callback redirect")
            .to_str()
            .unwrap()
            .to_owned();
        (session_cookie, redirect_to)
    }
}

fn extract_cookie(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|raw| {
            let pair = raw.split(';').next()?;
            pair.starts_with(&prefix).then(|| pair.to_owned())
        })
}

fn json_body(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("parse json response")
}

#[tokio::test]
async fn oidc_login_jit_provisioning_and_logout() {
    let h = TestHarness::new().await;

    // Unauthenticated /v1/me -> 401
    let (status, _, _) = h
        .send(Request::builder().uri("/v1/me").body(Body::empty()).unwrap())
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // First OIDC login provisions user by email
    let (session1, redirect) = h
        .oidc_login(
            "/",
            "code-1",
            MockOidcUser {
                sub: "sub-alice".into(),
                email: "Alice@Example.com".into(),
                name: "Alice Wonderland".into(),
            },
        )
        .await;
    assert_eq!(redirect, "/");

    let (status, _, body) = h
        .send(
            Request::builder()
                .uri("/v1/me")
                .header(header::COOKIE, &session1)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let me1 = json_body(&body);
    assert_eq!(me1["email"], "alice@example.com");
    assert_eq!(me1["display_name"], "Alice Wonderland");
    let sync_key1 = me1["sync_key"].as_str().unwrap().to_owned();
    assert_eq!(sync_key1.len(), 64);

    // Same email (even with a different sub) binds to the same account and sync_key
    let (session1_again, _) = h
        .oidc_login(
            "/",
            "code-2",
            MockOidcUser {
                sub: "sub-alice-rebound".into(),
                email: "alice@example.com".into(),
                name: "Alice Rebound".into(),
            },
        )
        .await;
    let (_, _, body) = h
        .send(
            Request::builder()
                .uri("/v1/me")
                .header(header::COOKIE, &session1_again)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(json_body(&body)["sync_key"], sync_key1);

    // Create and list decks from Web session
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/me/decks")
                .header(header::COOKIE, &session1_again)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"name":"English::Vocab"}"#))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, _, body) = h
        .send(
            Request::builder()
                .uri("/v1/me/decks")
                .header(header::COOKIE, &session1_again)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let overview = json_body(&body);
    let deck_names: Vec<&str> = overview["decks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["name"].as_str())
        .collect();
    assert!(deck_names.contains(&"English::Vocab"));

    // Logout invalidates session
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/auth/logout")
                .header(header::COOKIE, &session1)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _, _) = h
        .send(
            Request::builder()
                .uri("/v1/me")
                .header(header::COOKIE, &session1)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn credential_isolation_and_sync_key_rotation() {
    let h = TestHarness::new().await;
    let (session, _) = h
        .oidc_login(
            "/",
            "code-iso",
            MockOidcUser {
                sub: "sub-bob".into(),
                email: "bob@example.com".into(),
                name: "Bob".into(),
            },
        )
        .await;

    let (_, _, body) = h
        .send(
            Request::builder()
                .uri("/v1/me")
                .header(header::COOKIE, &session)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    let sync_key = json_body(&body)["sync_key"].as_str().unwrap().to_owned();

    // sync_key MUST NOT work for REST API (no backward compatibility fallback)
    let (status, _, _) = h
        .send(
            Request::builder()
                .uri("/v1/decks")
                .header(header::AUTHORIZATION, format!("Bearer {sync_key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Create a dedicated API token
    let (status, _, body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/me/tokens")
                .header(header::COOKIE, &session)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"name":"CLI"}"#))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let created = json_body(&body);
    let api_token = created["token"].as_str().unwrap().to_owned();
    let token_id = created["id"].as_str().unwrap().to_owned();
    assert!(api_token.starts_with("ods_"));

    // API token works on /v1/decks
    let (status, _, _) = h
        .send(
            Request::builder()
                .uri("/v1/decks")
                .header(header::AUTHORIZATION, format!("Bearer {api_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Rotate sync_key returns a different 64-hex key
    let (status, _, body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/me/sync-key/rotate")
                .header(header::COOKIE, &session)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let rotated = json_body(&body)["sync_key"].as_str().unwrap().to_owned();
    assert_eq!(rotated.len(), 64);
    assert_ne!(rotated, sync_key);

    // Revoke API token immediately invalidates Bearer access
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/v1/me/tokens/{token_id}"))
                .header(header::COOKIE, &session)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _, _) = h
        .send(
            Request::builder()
                .uri("/v1/decks")
                .header(header::AUTHORIZATION, format!("Bearer {api_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn onedict_connect_flow_end_to_end() {
    let h = TestHarness::new().await;

    // 1. OneDict starts connect flow
    let (status, _, body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/auth/connect/start")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"client_name":"OneDict (Chrome)"}"#))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let started = json_body(&body);
    let id = started["id"].as_str().unwrap().to_owned();
    let poll_secret = started["poll_secret"].as_str().unwrap().to_owned();
    assert!(
        started["verification_url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/connect?id={id}"))
    );

    // 2. Poll before approval -> pending
    let (status, _, body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/auth/connect/poll")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"id": id, "poll_secret": poll_secret}).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_body(&body)["status"], "pending");

    // Wrong poll_secret -> 401
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/auth/connect/poll")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"id": id, "poll_secret": "wrong"}).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 3. Browser signs in via OIDC with ?next=/connect?id=...
    let next_path = format!("/connect?id={id}");
    let (session, redirect) = h
        .oidc_login(
            &next_path,
            "code-connect",
            MockOidcUser {
                sub: "sub-carol".into(),
                email: "carol@example.com".into(),
                name: "Carol".into(),
            },
        )
        .await;
    assert_eq!(redirect, next_path);

    // 4. Browser fetches connect info and approves
    let (status, _, body) = h
        .send(
            Request::builder()
                .uri(format!("/v1/auth/connect/{id}"))
                .header(header::COOKIE, &session)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_body(&body)["client_name"], "OneDict (Chrome)");

    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/v1/auth/connect/{id}/approve"))
                .header(header::COOKIE, &session)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // 5. OneDict polls and receives dedicated token ONCE
    let (status, _, body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/auth/connect/poll")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"id": id, "poll_secret": poll_secret}).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let approved = json_body(&body);
    assert_eq!(approved["status"], "approved");
    assert_eq!(approved["email"], "carol@example.com");
    let token = approved["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("ods_"));

    // Second poll is rejected as expired (one-time retrieval)
    let (status, _, body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/auth/connect/poll")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"id": id, "poll_secret": poll_secret}).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_body(&body)["status"], "expired");

    // 6. Issued token accesses REST API
    let (status, _, _) = h
        .send(
            Request::builder()
                .uri("/v1/decks")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn embedded_spa_and_api_404_isolation() {
    let h = TestHarness::new().await;

    for path in ["/", "/login", "/connect?id=abc"] {
        let (status, headers, _) = h
            .send(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await;
        assert_eq!(status, StatusCode::OK, "SPA path {path}");
        let ct = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(ct.contains("text/html"), "expected html for {path}, got {ct}");
    }

    let (status, _, body) = h
        .send(
            Request::builder()
                .uri("/v1/does-not-exist")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json_body(&body)["error"]["code"], "not_found");
}
