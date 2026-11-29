//! Pocket ID login. Protocol verification is owned by openidconnect; cookies by
//! Axum.
use std::net::IpAddr;
use std::time::{Duration, SystemTime};

use anki_bridge_core::ApiError;
use anki_bridge_server::AccountStore;
use anyhow::{Context, ensure};
use axum::extract::{FromRef, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Redirect};
use axum::routing::get;
use axum::{Json, Router};
use axum_extra::extract::cookie::{Cookie, Key, PrivateCookieJar, SameSite};
use openidconnect::core::{CoreAuthenticationFlow, CoreClient, CoreProviderMetadata};
use openidconnect::reqwest::{Client as HttpClient, Url, redirect};
use openidconnect::{
    AccessTokenHash, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointMaybeSet,
    EndpointNotSet, EndpointSet, IssuerUrl, Nonce, OAuth2TokenResponse, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, TokenResponse,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ApiQuery;

const LOGIN_TTL: Duration = Duration::from_secs(300);
const PRIVATE_HEADERS: [(header::HeaderName, &str); 2] = [
    (header::CACHE_CONTROL, "no-store"),
    (header::REFERRER_POLICY, "no-referrer"),
];
type Client = CoreClient<
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OidcConfig {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    pub public_url: String,
}

#[derive(Clone)]
struct LoginState {
    server: AccountStore,
    client: Client,
    http: HttpClient,
    key: Key,
    cookie: Cookie<'static>,
}

impl FromRef<LoginState> for Key {
    fn from_ref(state: &LoginState) -> Self {
        state.key.clone()
    }
}

#[derive(Serialize, Deserialize)]
struct Challenge {
    state: CsrfToken,
    nonce: Nonce,
    verifier: PkceCodeVerifier,
    expires: SystemTime,
}

#[derive(Deserialize)]
struct CallbackQuery {
    state: String,
    code: Option<String>,
    error: Option<String>,
}

fn server_url(value: &str) -> anyhow::Result<Url> {
    let url = Url::parse(value).context("Invalid OIDC URL")?;
    let loopback = url.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && loopback),
        "OIDC URLs require HTTPS (HTTP is allowed on loopback for local development)"
    );
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "OIDC URLs must not contain credentials, a query, or a fragment"
    );
    Ok(url)
}

/// Add Pocket ID browser login without adding authentication to native sync
/// routes.
pub async fn router(server: AccountStore, config: OidcConfig) -> anyhow::Result<Router> {
    server_url(&config.issuer)?;
    let public = server_url(&config.public_url)?;
    ensure!(
        public.path() == "/",
        "OIDC public_url must be the service origin without a path prefix"
    );
    ensure!(
        !config.client_id.is_empty() && !config.client_secret.is_empty(),
        "OIDC client credentials must not be empty"
    );
    let http = HttpClient::builder()
        .redirect(redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()?;
    let metadata = CoreProviderMetadata::discover_async(IssuerUrl::new(config.issuer)?, &http)
        .await
        .context("Could not discover Pocket ID OIDC configuration")?;
    let client = CoreClient::from_provider_metadata(
        metadata,
        ClientId::new(config.client_id),
        Some(ClientSecret::new(config.client_secret)),
    )
    .set_redirect_uri(RedirectUrl::new(
        public.join("v1/auth/oidc/callback")?.to_string(),
    )?);
    let secure = public.scheme() == "https";
    let cookie = Cookie::build(if secure {
        "__Host-anki_oidc"
    } else {
        "anki_oidc"
    })
    .path("/")
    .secure(secure)
    .http_only(true)
    .same_site(SameSite::Lax)
    .build();
    Ok(Router::new()
        .route("/v1/auth/oidc", get(start))
        .route("/v1/auth/oidc/callback", get(complete))
        .with_state(LoginState {
            server,
            client,
            http,
            key: Key::generate(),
            cookie,
        }))
}

fn failed() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "oidc_login_failed",
        "OpenID Connect login failed",
    )
}

async fn start(
    State(login): State<LoginState>,
    jar: PrivateCookieJar,
) -> Result<impl IntoResponse, ApiError> {
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, state, nonce) = login
        .client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .set_pkce_challenge(challenge)
        .url();
    let pending = Challenge {
        state,
        nonce,
        verifier,
        expires: SystemTime::now() + LOGIN_TTL,
    };
    let mut cookie = login.cookie.clone();
    cookie.set_value(serde_json::to_string(&pending).map_err(|_| failed())?);
    let cookie = Cookie::build(cookie)
        .max_age(LOGIN_TTL.try_into().map_err(|_| failed())?)
        .build();
    Ok((PRIVATE_HEADERS, jar.add(cookie), Redirect::to(url.as_str())))
}

async fn complete(
    State(login): State<LoginState>,
    jar: PrivateCookieJar,
    ApiQuery(query): ApiQuery<CallbackQuery>,
) -> impl IntoResponse {
    let result = exchange(&login, &jar, query).await;
    (PRIVATE_HEADERS, jar.remove(login.cookie), result)
}

async fn exchange(
    login: &LoginState,
    jar: &PrivateCookieJar,
    query: CallbackQuery,
) -> Result<Json<Value>, ApiError> {
    let pending: Challenge =
        serde_json::from_str(jar.get(login.cookie.name()).ok_or_else(failed)?.value())
            .map_err(|_| failed())?;
    if pending.state != CsrfToken::new(query.state)
        || pending.expires <= SystemTime::now()
        || query.error.is_some()
    {
        return Err(failed());
    }
    let response = login
        .client
        .exchange_code(AuthorizationCode::new(query.code.ok_or_else(failed)?))
        .map_err(|_| failed())?
        .set_pkce_verifier(pending.verifier)
        .request_async(&login.http)
        .await
        .map_err(|_| failed())?;
    let token = response.id_token().ok_or_else(failed)?;
    let verifier = login.client.id_token_verifier();
    let claims = token
        .claims(&verifier, &pending.nonce)
        .map_err(|_| failed())?;
    if let Some(expected) = claims.access_token_hash() {
        let actual = AccessTokenHash::from_token(
            response.access_token(),
            token.signing_alg().map_err(|_| failed())?,
            token.signing_key(&verifier).map_err(|_| failed())?,
        )
        .map_err(|_| failed())?;
        if actual != *expected {
            return Err(failed());
        }
    }
    let (username, token) = login
        .server
        .authenticate_oidc(claims.issuer().to_string(), claims.subject().to_string())
        .await
        .map_err(ApiError::from)?;
    Ok(Json(
        json!({"username":username,"token":token,"token_type":"Bearer"}),
    ))
}
