//! Email/password accounts with server-side sessions.
//!
//! Passwords: argon2id (PHC string). Sessions: 256-bit random token in an HttpOnly,
//! SameSite=Lax cookie; only its SHA-256 is stored. Sessions last 30 days.

use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng},
};
use axum::{
    Json,
    extract::{FromRequestParts, State},
    http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use base64::Engine;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{
    Shared,
    error::{ApiError, ApiResult},
};

pub const COOKIE: &str = "solvor_session";
const SESSION_DAYS: i64 = 30;

#[derive(Debug, Deserialize)]
pub struct Credentials {
    pub email: String,
    pub password: String,
}

/// The signed-in user, extracted from the session cookie.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: String,
    pub email: String,
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn session_cookie(state: &Shared, token: &str, max_age: i64) -> HeaderValue {
    let secure = if state.config.api.secure_cookies { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
    ))
    .expect("valid cookie")
}

fn cookie_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == COOKIE && !v.is_empty()).then(|| v.to_string())
        })
}

fn valid_email(e: &str) -> bool {
    let e = e.trim();
    e.len() <= 254
        && e.split_once('@').is_some_and(|(a, d)| !a.is_empty() && d.contains('.') && !d.starts_with('.'))
}

async fn start_session(state: &Shared, user_id: &str) -> ApiResult<String> {
    let mut raw = [0u8; 32];
    getrandom::getrandom(&mut raw).map_err(ApiError::internal)?;
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw);
    sqlx::query("INSERT INTO sessions (token_sha256, user_id, expires_at) VALUES ($1, $2, now() + make_interval(days => $3))")
        .bind(token_hash(&token))
        .bind(user_id)
        .bind(SESSION_DAYS as i32)
        .execute(&state.db)
        .await?;
    Ok(token)
}

fn signed_in(state: &Shared, token: &str, user: serde_json::Value, status: StatusCode) -> Response {
    let mut resp = (status, Json(user)).into_response();
    resp.headers_mut().insert(header::SET_COOKIE, session_cookie(state, token, SESSION_DAYS * 86_400));
    resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

pub async fn register(State(state): State<Shared>, Json(c): Json<Credentials>) -> ApiResult<Response> {
    let email = c.email.trim().to_lowercase();
    if !valid_email(&email) {
        return Err(ApiError::bad_request("enter a valid email address"));
    }
    if c.password.chars().count() < 10 {
        return Err(ApiError::bad_request("passwords need at least 10 characters"));
    }
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(c.password.as_bytes(), &salt)
        .map_err(ApiError::internal)?
        .to_string();
    let id = format!("user_{}", ulid_like());
    let inserted = sqlx::query(
        "INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(&id)
    .bind(&email)
    .bind(&hash)
    .execute(&state.db)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "invalid_input",
            "an account with this email already exists",
        )
        .action("Sign in instead."));
    }
    let token = start_session(&state, &id).await?;
    Ok(signed_in(&state, &token, json!({"id": id, "email": email}), StatusCode::CREATED))
}

pub async fn login(State(state): State<Shared>, Json(c): Json<Credentials>) -> ApiResult<Response> {
    let email = c.email.trim().to_lowercase();
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT id, password_hash FROM users WHERE lower(email) = $1")
            .bind(&email)
            .fetch_optional(&state.db)
            .await?;
    // Verify against a dummy hash when the user is unknown to keep timing uniform.
    const DUMMY: &str =
        "$argon2id$v=19$m=19456,t=2,p=1$c29sdm9yc29sdm9y$0ZzDyUW8wLzg7oD7xVHA7uOUa5X1YBMzXmHvYcYcN9o";
    let (id, hash) = row.clone().unwrap_or_else(|| (String::new(), DUMMY.to_string()));
    let ok = PasswordHash::new(&hash)
        .ok()
        .is_some_and(|h| Argon2::default().verify_password(c.password.as_bytes(), &h).is_ok());
    if !ok || row.is_none() {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "permission_denied",
            "email or password is incorrect",
        ));
    }
    let token = start_session(&state, &id).await?;
    Ok(signed_in(&state, &token, json!({"id": id, "email": email}), StatusCode::OK))
}

pub async fn logout(State(state): State<Shared>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(t) = cookie_token(&headers) {
        sqlx::query("DELETE FROM sessions WHERE token_sha256 = $1")
            .bind(token_hash(&t))
            .execute(&state.db)
            .await?;
    }
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut().insert(header::SET_COOKIE, session_cookie(&state, "", 0));
    Ok(resp)
}

pub async fn me(user: AuthUser) -> Json<serde_json::Value> {
    Json(json!({"id": user.id, "email": user.email}))
}

impl FromRequestParts<Shared> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Shared) -> Result<Self, Self::Rejection> {
        let token = cookie_token(&parts.headers).ok_or_else(ApiError::unauthorized)?;
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT u.id, u.email FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_sha256 = $1 AND s.expires_at > now()",
        )
        .bind(token_hash(&token))
        .fetch_optional(&state.db)
        .await?;
        let (id, email) = row.ok_or_else(ApiError::unauthorized)?;
        Ok(AuthUser { id, email })
    }
}

/// 26-character Crockford base32 id: 48-bit millisecond time + 80 random bits (ULID layout).
pub fn ulid_like() -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let ms = chrono::Utc::now().timestamp_millis() as u128;
    let mut rnd = [0u8; 10];
    getrandom::getrandom(&mut rnd).expect("OS randomness");
    let mut v: u128 = ms << 80;
    for (i, b) in rnd.iter().enumerate() {
        v |= (*b as u128) << (72 - 8 * i);
    }
    (0..26).rev().map(|i| ALPHABET[((v >> (5 * i)) & 31) as usize] as char).collect()
}
