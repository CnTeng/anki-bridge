//! Zero-config local preview server: runs a local Mock OIDC provider + full onedict-server
//! (native sync + REST API + embedded Web UI) on http://127.0.0.1:8766.
//!
//! Usage:
//!   cd web && npm install && npm run build
//!   cd .. && cargo run --example dev_preview

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use onedict_server_api::{OidcConfig, oidc_router, router as api_router, web_router};
use onedict_server_sync::AccountStore;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Redirect;
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use openidconnect::core::{
    CoreEdDsaPrivateSigningKey, CoreIdToken, CoreIdTokenClaims, CoreJsonWebKeySet,
    CoreJwsSigningAlgorithm,
};
use openidconnect::{AccessToken, JsonWebKeyId, PrivateSigningKey};
use serde::Deserialize;
use serde_json::{Value, json};

const DEV_ED25519_PEM: &str = "\
-----BEGIN PRIVATE KEY-----
MC4CAQAwBQYDK2VwBCIEIEJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJC
-----END PRIVATE KEY-----";

const CLIENT_ID: &str = "onedict-server-dev";
const CLIENT_SECRET: &str = "onedict-server-dev-secret";

#[derive(Clone)]
struct MockOidcState {
    issuer: String,
    signing_key: Arc<CoreEdDsaPrivateSigningKey>,
    codes: Arc<Mutex<HashMap<String, String>>>,
    seq: Arc<AtomicU64>,
}

async fn discovery(State(state): State<MockOidcState>) -> Json<Value> {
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

async fn jwks(State(state): State<MockOidcState>) -> Json<CoreJsonWebKeySet> {
    Json(CoreJsonWebKeySet::new(vec![
        state.signing_key.as_verification_key(),
    ]))
}

async fn authorize(
    State(state): State<MockOidcState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Redirect, StatusCode> {
    let redirect_uri = params.get("redirect_uri").ok_or(StatusCode::BAD_REQUEST)?;
    let auth_state = params.get("state").ok_or(StatusCode::BAD_REQUEST)?;
    let nonce = params.get("nonce").ok_or(StatusCode::BAD_REQUEST)?;
    let code = format!("dev-code-{}", state.seq.fetch_add(1, Ordering::Relaxed) + 1);
    state
        .codes
        .lock()
        .expect("lock codes")
        .insert(code.clone(), nonce.clone());
    Ok(Redirect::to(&format!(
        "{redirect_uri}?code={code}&state={auth_state}"
    )))
}

#[derive(Deserialize)]
struct TokenForm {
    code: String,
}

async fn token(
    State(state): State<MockOidcState>,
    Form(form): Form<TokenForm>,
) -> Result<Json<Value>, StatusCode> {
    let nonce = state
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
        "sub": "dev-user-1",
        "aud": [CLIENT_ID],
        "exp": now + 3600,
        "iat": now,
        "nonce": nonce,
        "email": "dev@example.com",
        "name": "Local Dev User",
    }))
    .expect("claims");
    let access_token = AccessToken::new("dev-access-token".to_owned());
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

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let oidc_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let oidc_addr = oidc_listener.local_addr()?;
    let issuer = format!("http://{oidc_addr}");
    let signing_key = CoreEdDsaPrivateSigningKey::from_ed25519_pem(
        DEV_ED25519_PEM,
        Some(JsonWebKeyId::new("dev-k1".to_owned())),
    )
    .map_err(|err| anyhow::anyhow!(err))?;

    let oidc_state = MockOidcState {
        issuer: issuer.clone(),
        signing_key: Arc::new(signing_key),
        codes: Arc::new(Mutex::new(HashMap::new())),
        seq: Arc::new(AtomicU64::new(0)),
    };
    let mock_oidc = Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/jwks", get(jwks))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .with_state(oidc_state);
    tokio::spawn(async move {
        let _ = axum::serve(oidc_listener, mock_oidc).await;
    });

    let data_dir = std::path::PathBuf::from("data-dev");
    let server = AccountStore::open(&data_dir)
        .map_err(|err| anyhow::anyhow!("Could not open data-dev: {err}"))?;

    let public_url =
        std::env::var("PUBLIC_URL").unwrap_or_else(|_| "http://127.0.0.1:8766".to_owned());
    let app = api_router(server.clone())
        .merge(
            oidc_router(
                server.clone(),
                OidcConfig {
                    issuer: issuer.clone(),
                    client_id: CLIENT_ID.to_owned(),
                    client_secret: CLIENT_SECRET.to_owned(),
                    public_url: public_url.clone(),
                },
            )
            .await?,
        )
        .merge(web_router());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8766").await?;
    eprintln!("Mock OIDC running at:  {issuer}");
    eprintln!("OneDict Server UI at:     {public_url}");
    eprintln!("Data directory:        {}", data_dir.display());
    eprintln!("Press Ctrl-C to stop.");

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;

    let _ = server.shutdown().await;
    Ok(())
}
