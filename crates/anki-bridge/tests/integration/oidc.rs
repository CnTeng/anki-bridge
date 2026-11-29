use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anki_bridge_api::{OidcConfig, oidc_router};
use anki_bridge_server::AccountStore;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Redirect;
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::{Cookie, SameSite};
use openidconnect::core::{
    CoreIdToken, CoreIdTokenClaims, CoreJwsSigningAlgorithm, CoreRsaPrivateSigningKey,
};
use openidconnect::reqwest::{Client, Url, redirect};
use openidconnect::{
    AccessToken, JsonWebKeyId, PkceCodeChallenge, PkceCodeVerifier, PrivateSigningKey,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::support::{RestClient, SyncMode, TEST_KEY, TestClient, serve, write_users};

#[derive(Clone, Copy, Debug)]
enum Mode {
    Good,
    UnknownSubject,
    WrongNonce,
    WrongAudience,
    WrongIssuer,
    Expired,
    BadSignature,
    BadAccessHash,
}

#[derive(Deserialize)]
struct AuthQuery {
    client_id: String,
    redirect_uri: String,
    response_type: String,
    scope: String,
    state: String,
    nonce: String,
    code_challenge: String,
    code_challenge_method: String,
}

struct Provider {
    issuer: String,
    signing: CoreRsaPrivateSigningKey,
    mode: Mutex<Mode>,
    codes: Mutex<HashMap<String, AuthQuery>>,
    token_calls: AtomicUsize,
    seq: AtomicUsize,
}

async fn authorize(State(idp): State<Arc<Provider>>, Query(q): Query<AuthQuery>) -> Redirect {
    assert_eq!(
        (
            &*q.client_id,
            &*q.response_type,
            &*q.scope,
            &*q.code_challenge_method
        ),
        ("anki", "code", "openid", "S256")
    );
    let code = format!("code-{}", idp.seq.fetch_add(1, Ordering::SeqCst));
    let mut cb = Url::parse(&q.redirect_uri).unwrap();
    cb.query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &q.state);
    idp.codes.lock().unwrap().insert(code, q);
    Redirect::to(cb.as_str())
}

async fn token(
    State(idp): State<Arc<Provider>>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    idp.token_calls.fetch_add(1, Ordering::SeqCst);
    assert_eq!(headers["authorization"], "Basic YW5raTpzZWNyZXQ=");
    assert_eq!(form["grant_type"], "authorization_code");
    let auth = idp
        .codes
        .lock()
        .unwrap()
        .remove(&form["code"])
        .ok_or(StatusCode::BAD_REQUEST)?;
    assert_eq!(auth.redirect_uri, form["redirect_uri"]);
    assert_eq!(
        PkceCodeChallenge::from_code_verifier_sha256(&PkceCodeVerifier::new(
            form["code_verifier"].clone()
        ))
        .as_str(),
        auth.code_challenge
    );
    let mode = *idp.mode.lock().unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let claims: CoreIdTokenClaims = serde_json::from_value(json!({
        "iss": if matches!(mode, Mode::WrongIssuer) { format!("{}/other", idp.issuer) } else { idp.issuer.clone() },
        "sub": if matches!(mode, Mode::UnknownSubject) { "unknown-user" } else { "pocket-user-id" },
        "aud": [if matches!(mode, Mode::WrongAudience) { "other-client" } else { "anki" }],
        "iat": now - 120,
        "exp": if matches!(mode, Mode::Expired) { now - 60 } else { now + 60 },
        "nonce": if matches!(mode, Mode::WrongNonce) { "wrong-nonce".into() } else { auth.nonce },
    }))
    .unwrap();
    let access = AccessToken::new("valid-access-token".into());
    let mut jwt = CoreIdToken::new(
        claims,
        &idp.signing,
        CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
        Some(&access),
        None,
    )
    .unwrap()
    .to_string();
    if matches!(mode, Mode::BadSignature) {
        let i = jwt.rfind('.').unwrap() + 1;
        jwt.replace_range(i..i + 1, if jwt.as_bytes()[i] == b'A' { "B" } else { "A" });
    }
    Ok(Json(json!({
        "access_token": if matches!(mode, Mode::BadAccessHash) { "substituted-token" } else { access.secret() },
        "token_type": "Bearer",
        "id_token": jwt,
    })))
}

async fn begin(http: &Client, base: &str) -> (String, String) {
    let resp = http
        .get(format!("{base}/v1/auth/oidc"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(resp.headers()["cache-control"], "no-store");
    let c = Cookie::parse(resp.headers()["set-cookie"].to_str().unwrap()).unwrap();
    assert_eq!(
        (c.http_only(), c.path(), c.same_site()),
        (Some(true), Some("/"), Some(SameSite::Lax))
    );
    let browser_cookie = format!("{}={}", c.name(), c.value());
    let resp = http
        .get(resp.headers()["location"].to_str().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    (
        resp.headers()["location"].to_str().unwrap().to_owned(),
        browser_cookie,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pocket_id_flow_verifies_tokens_binding_and_browser_state() {
    let idp_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", idp_listener.local_addr().unwrap());
    let idp = Arc::new(Provider {
        issuer: issuer.clone(),
        signing: CoreRsaPrivateSigningKey::from_pem(
            include_str!("fixtures/oidc-test-key.pem"),
            Some(JsonWebKeyId::new("test-key".into())),
        )
        .unwrap(),
        mode: Mutex::new(Mode::Good),
        codes: Mutex::new(HashMap::new()),
        token_calls: AtomicUsize::new(0),
        seq: AtomicUsize::new(0),
    });
    let provider = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(|State(p): State<Arc<Provider>>| async move {
                Json(json!({
                    "issuer": p.issuer,
                    "authorization_endpoint": format!("{}/authorize", p.issuer),
                    "token_endpoint": format!("{}/token", p.issuer),
                    "jwks_uri": format!("{}/jwks", p.issuer),
                    "response_types_supported": ["code"],
                    "subject_types_supported": ["public"],
                    "id_token_signing_alg_values_supported": ["RS256"],
                    "token_endpoint_auth_methods_supported": ["client_secret_basic"],
                    "code_challenge_methods_supported": ["S256"],
                }))
            }),
        )
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .route(
            "/jwks",
            get(|State(p): State<Arc<Provider>>| async move {
                Json(json!({"keys": [p.signing.as_verification_key()]}))
            }),
        )
        .with_state(idp.clone());
    let (stop_idp, idp_task) = serve(idp_listener, provider);

    let data = tempfile::tempdir().unwrap();
    write_users(data.path(), &[("alice", TEST_KEY)]);
    let path = data.path().join("users.json");
    let mut users: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    users["alice"]["oidc"] = json!({"issuer": issuer, "subject": "pocket-user-id"});
    std::fs::write(&path, serde_json::to_vec(&users).unwrap()).unwrap();
    let server = AccountStore::open(data.path()).unwrap();

    let app_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", app_listener.local_addr().unwrap());
    let config = || OidcConfig {
        issuer: idp.issuer.clone(),
        client_id: "anki".into(),
        client_secret: "secret".into(),
        public_url: base.clone(),
    };
    let app = anki_bridge_api::router(server.clone())
        .merge(oidc_router(server.clone(), config()).await.unwrap());
    let (stop_app, app_task) = serve(app_listener, app);

    let http = Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();

    // Happy path: login returns the account token for both REST and native sync.
    let (callback, cookie) = begin(&http, &base).await;
    let resp = http
        .get(&callback)
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["cache-control"], "no-store");
    assert_eq!(resp.headers()["referrer-policy"], "no-referrer");
    let value: Value = resp.json().await.unwrap();
    assert_eq!(
        (&value["username"], &value["token"]),
        (&json!("alice"), &json!(TEST_KEY))
    );

    let api = RestClient::new(base.clone(), TEST_KEY);
    let note_id = api
        .add_note("Pocket ID to native sync", "Account token only")
        .await["id"]
        .as_i64()
        .unwrap();
    let native_dir = tempfile::tempdir().unwrap();
    let mut native = TestClient::new(native_dir.path(), &base, "alice", TEST_KEY);
    native.sync(SyncMode::Download).await.unwrap();
    assert_eq!(
        native.engine().note(note_id).unwrap().note.fields()[0],
        "Pocket ID to native sync"
    );
    native.shutdown();

    // Login cookies cannot authenticate REST or replay callbacks.
    for url in [format!("{base}/v1/decks"), callback.clone()] {
        assert_eq!(
            http.get(url)
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }

    // Invalid ID tokens and unbound subjects are rejected without leaking keys.
    for (mode, status) in [
        (Mode::UnknownSubject, StatusCode::FORBIDDEN),
        (Mode::WrongNonce, StatusCode::UNAUTHORIZED),
        (Mode::WrongAudience, StatusCode::UNAUTHORIZED),
        (Mode::WrongIssuer, StatusCode::UNAUTHORIZED),
        (Mode::Expired, StatusCode::UNAUTHORIZED),
        (Mode::BadSignature, StatusCode::UNAUTHORIZED),
        (Mode::BadAccessHash, StatusCode::UNAUTHORIZED),
    ] {
        *idp.mode.lock().unwrap() = mode;
        let (cb, ck) = begin(&http, &base).await;
        let resp = http.get(cb).header("cookie", ck).send().await.unwrap();
        assert_eq!(resp.status(), status, "{mode:?}");
        assert!(!resp.text().await.unwrap().contains(TEST_KEY));
    }

    // Reject invalid browser state and provider denial before exchanging any code.
    *idp.mode.lock().unwrap() = Mode::Good;
    let (callback, cookie) = begin(&http, &base).await;
    let calls = idp.token_calls.load(Ordering::SeqCst);
    let mut forged = Url::parse(&callback).unwrap();
    forged.set_query(Some("state=forged&code=unused"));
    let mut denied = Url::parse(&callback).unwrap();
    let state = denied
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    denied
        .query_pairs_mut()
        .clear()
        .append_pair("state", &state)
        .append_pair("error", "access_denied");
    for req in [
        http.get(&callback),
        http.get(&callback).header("cookie", "anki_oidc=broken"),
        http.get(forged).header("cookie", &cookie),
        http.get(denied).header("cookie", &cookie),
    ] {
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert!(!resp.text().await.unwrap().contains(TEST_KEY));
        assert_eq!(idp.token_calls.load(Ordering::SeqCst), calls);
    }

    // HTTPS deployment uses __Host- Secure cookies; non-loopback HTTP issuer is
    // rejected.
    let mut secure = config();
    secure.public_url = "https://anki.example.com".into();
    let resp = oidc_router(server.clone(), secure)
        .await
        .unwrap()
        .oneshot(
            axum::http::Request::get("/v1/auth/oidc")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let sc = Cookie::parse(resp.headers()["set-cookie"].to_str().unwrap()).unwrap();
    assert_eq!(
        (sc.name(), sc.secure(), sc.domain()),
        ("__Host-anki_oidc", Some(true), None)
    );
    assert!(!sc.value().contains("pocket-user-id"));

    let mut invalid = config();
    invalid.issuer = "http://id.example.com".into();
    assert!(oidc_router(server.clone(), invalid).await.is_err());

    drop(http);
    let _ = stop_app.send(());
    let _ = stop_idp.send(());
    app_task.await.unwrap();
    idp_task.await.unwrap();
    server.shutdown().await.unwrap();
}
