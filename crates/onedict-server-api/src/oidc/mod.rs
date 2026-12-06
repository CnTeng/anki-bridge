//! Generic OpenID Connect login, web sessions, device connect flow, and user
//! self-service APIs. Protocol verification is owned by openidconnect; cookies
//! by Axum.

mod connect;
mod me;

use std::net::IpAddr;
use std::time::{Duration, SystemTime};

use anyhow::{Context, ensure};
use axum::Router;
use axum::extract::{FromRef, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Redirect};
use axum::routing::{delete, get, post};
use axum_extra::extract::cookie::{Cookie, CookieJar, Key, PrivateCookieJar, SameSite};
use onedict_server_core::ApiError;
use onedict_server_sync::{AccountStore, UserProfile};
use openidconnect::core::{CoreAuthenticationFlow, CoreClient, CoreProviderMetadata};
use openidconnect::reqwest::{Client as HttpClient, Url, redirect};
use openidconnect::{
    AccessTokenHash, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointMaybeSet,
    EndpointNotSet, EndpointSet, IssuerUrl, Nonce, OAuth2TokenResponse, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, Scope, TokenResponse,
};
use serde::{Deserialize, Serialize};

use crate::ApiQuery;

const LOGIN_TTL: Duration = Duration::from_secs(300);
const SESSION_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
pub(super) const PRIVATE_HEADERS: [(header::HeaderName, &str); 2] = [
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
pub(super) struct LoginState {
    pub(super) server: AccountStore,
    client: Client,
    http: HttpClient,
    key: Key,
    oidc_cookie: Cookie<'static>,
    session_cookie_name: &'static str,
    secure_cookies: bool,
    pub(super) public_url: String,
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
    next: String,
    expires: SystemTime,
}

#[derive(Deserialize)]
struct StartQuery {
    #[serde(default)]
    next: Option<String>,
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

fn sanitize_next(next: Option<&str>) -> String {
    match next {
        Some(path) if path.starts_with('/') && !path.starts_with("//") && !path.contains('\\') => {
            path.to_owned()
        }
        _ => "/".to_owned(),
    }
}

/// Mount generic OpenID Connect login, session management, OneDict connect
/// flow, and user self-service APIs.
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
        .context("Could not discover OpenID Connect provider configuration")?;
    let client = CoreClient::from_provider_metadata(
        metadata,
        ClientId::new(config.client_id),
        Some(ClientSecret::new(config.client_secret)),
    )
    .set_redirect_uri(RedirectUrl::new(
        public.join("v1/auth/oidc/callback")?.to_string(),
    )?);
    let secure = public.scheme() == "https";
    let oidc_cookie = Cookie::build(if secure {
        "__Host-onedict_oidc"
    } else {
        "onedict_oidc"
    })
    .path("/")
    .secure(secure)
    .http_only(true)
    .same_site(SameSite::Lax)
    .build();
    let session_cookie_name = if secure {
        "__Host-onedict_session"
    } else {
        "onedict_session"
    };
    let public_url = public.as_str().trim_end_matches('/').to_owned();

    Ok(Router::new()
        .route("/v1/auth/oidc", get(start))
        .route("/v1/auth/oidc/callback", get(complete))
        .route("/v1/auth/logout", post(logout))
        .route("/v1/auth/connect/start", post(connect::start))
        .route("/v1/auth/connect/poll", post(connect::poll))
        .route("/v1/auth/connect/{id}", get(connect::info))
        .route("/v1/auth/connect/{id}/approve", post(connect::approve))
        .route("/v1/me", get(me::profile))
        .route("/v1/me/decks", get(me::decks).post(me::create_deck))
        .route("/v1/me/decks/{id}", delete(me::delete_deck))
        .route("/v1/me/insights", get(me::insights))
        .route(
            "/v1/me/lookups",
            get(me::list_lookups).post(me::record_lookup),
        )
        .route("/v1/me/lookups/{word}", delete(me::delete_lookup))
        .route(
            "/v1/me/settings",
            get(me::get_settings).put(me::put_settings),
        )
        .route("/v1/me/sync-key/rotate", post(me::rotate_sync_key))
        .route("/v1/me/tokens", get(me::list_tokens).post(me::create_token))
        .route("/v1/me/tokens/{id}", delete(me::revoke_token))
        .with_state(LoginState {
            server,
            client,
            http,
            key: Key::generate(),
            oidc_cookie,
            session_cookie_name,
            secure_cookies: secure,
            public_url,
        }))
}

fn failed() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "oidc_login_failed",
        "OpenID Connect login failed",
    )
}

fn unauthorized_session() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "Sign in with OpenID Connect to continue",
    )
}

fn build_session_cookie(state: &LoginState, value: String) -> Cookie<'static> {
    Cookie::build((state.session_cookie_name, value))
        .path("/")
        .secure(state.secure_cookies)
        .http_only(true)
        .same_site(SameSite::Lax)
        .max_age(
            SESSION_TTL
                .try_into()
                .expect("session TTL fits cookie duration"),
        )
        .build()
}

fn clear_session_cookie(state: &LoginState) -> Cookie<'static> {
    Cookie::build((state.session_cookie_name, ""))
        .path("/")
        .secure(state.secure_cookies)
        .http_only(true)
        .same_site(SameSite::Lax)
        .max_age(Duration::ZERO.try_into().expect("zero duration"))
        .build()
}

pub(super) async fn require_session(
    state: &LoginState,
    jar: &CookieJar,
) -> Result<UserProfile, ApiError> {
    let raw = jar
        .get(state.session_cookie_name)
        .map(|cookie| cookie.value().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(unauthorized_session)?;
    state
        .server
        .authenticate_web_session(raw)
        .await
        .map_err(|_| unauthorized_session())
}

async fn start(
    State(login): State<LoginState>,
    jar: PrivateCookieJar,
    ApiQuery(query): ApiQuery<StartQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, state, nonce) = login
        .client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .add_scope(Scope::new("profile".to_owned()))
        .add_scope(Scope::new("email".to_owned()))
        .set_pkce_challenge(challenge)
        .url();
    let pending = Challenge {
        state,
        nonce,
        verifier,
        next: sanitize_next(query.next.as_deref()),
        expires: SystemTime::now() + LOGIN_TTL,
    };
    let mut cookie = login.oidc_cookie.clone();
    cookie.set_value(serde_json::to_string(&pending).map_err(|_| failed())?);
    let cookie = Cookie::build(cookie)
        .max_age(LOGIN_TTL.try_into().map_err(|_| failed())?)
        .build();
    Ok((PRIVATE_HEADERS, jar.add(cookie), Redirect::to(url.as_str())))
}

async fn complete(
    State(login): State<LoginState>,
    private_jar: PrivateCookieJar,
    session_jar: CookieJar,
    ApiQuery(query): ApiQuery<CallbackQuery>,
) -> impl IntoResponse {
    let result = exchange(&login, &private_jar, query).await;
    let cleared_oidc = private_jar.remove(login.oidc_cookie.clone());
    match result {
        Ok((session_token, next)) => {
            let jar = session_jar.add(build_session_cookie(&login, session_token));
            (
                PRIVATE_HEADERS,
                cleared_oidc,
                jar,
                Redirect::to(&next).into_response(),
            )
        }
        Err(err) => {
            eprintln!("OIDC callback failed: {err}");
            (
                PRIVATE_HEADERS,
                cleared_oidc,
                session_jar,
                Redirect::to("/login?error=oidc_failed").into_response(),
            )
        }
    }
}

async fn exchange(
    login: &LoginState,
    jar: &PrivateCookieJar,
    query: CallbackQuery,
) -> Result<(String, String), ApiError> {
    let raw_cookie = jar
        .get(login.oidc_cookie.name())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "oidc_missing_cookie",
                "Missing OIDC state cookie (ensure browser origin matches public_url)",
            )
        })?
        .value()
        .to_owned();
    let pending: Challenge = serde_json::from_str(&raw_cookie).map_err(|err| {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "oidc_invalid_cookie",
            format!("Invalid OIDC state cookie: {err}"),
        )
    })?;
    if pending.state != CsrfToken::new(query.state)
        || pending.expires <= SystemTime::now()
        || query.error.is_some()
    {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "oidc_state_mismatch",
            "OIDC state mismatch, expired, or provider returned an error",
        ));
    }
    let response = login
        .client
        .exchange_code(AuthorizationCode::new(query.code.ok_or_else(failed)?))
        .map_err(|err| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "oidc_token_request",
                format!("Could not prepare OIDC token exchange: {err}"),
            )
        })?
        .set_pkce_verifier(pending.verifier)
        .request_async(&login.http)
        .await
        .map_err(|err| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "oidc_token_exchange",
                format!("OIDC token exchange failed: {err}"),
            )
        })?;
    let token = response.id_token().ok_or_else(|| {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "oidc_missing_id_token",
            "OIDC provider did not return an ID token",
        )
    })?;
    let verifier = login.client.id_token_verifier();
    let claims = token.claims(&verifier, &pending.nonce).map_err(|err| {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "oidc_id_token_invalid",
            format!("OIDC ID token verification failed: {err}"),
        )
    })?;
    if let Some(expected) = claims.access_token_hash() {
        let actual = AccessTokenHash::from_token(
            response.access_token(),
            token.signing_alg().map_err(|_| failed())?,
            token.signing_key(&verifier).map_err(|_| failed())?,
        )
        .map_err(|err| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "oidc_at_hash_error",
                format!("OIDC at_hash computation failed: {err}"),
            )
        })?;
        if actual != *expected {
            return Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "oidc_at_hash_mismatch",
                "OIDC access token hash mismatch",
            ));
        }
    }
    let email = claims
        .email()
        .map(|e| e.as_str().to_owned())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "oidc_missing_email",
                "OIDC ID token did not include an email claim",
            )
        })?;
    let display_name = claims
        .name()
        .and_then(|n| n.get(None))
        .map(|n| n.as_str().to_owned());

    let profile = login
        .server
        .authenticate_oidc(
            claims.issuer().to_string(),
            claims.subject().to_string(),
            email,
            display_name,
        )
        .await
        .map_err(ApiError::from)?;
    let (session_token, _) = login
        .server
        .create_web_session(profile.email)
        .await
        .map_err(ApiError::from)?;
    Ok((session_token, sanitize_next(Some(&pending.next))))
}

async fn logout(State(login): State<LoginState>, jar: CookieJar) -> impl IntoResponse {
    if let Some(cookie) = jar.get(login.session_cookie_name) {
        let _ = login
            .server
            .delete_web_session(cookie.value().to_owned())
            .await;
    }
    (
        StatusCode::NO_CONTENT,
        PRIVATE_HEADERS,
        jar.add(clear_session_cookie(&login)),
    )
}
