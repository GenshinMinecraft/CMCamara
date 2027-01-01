use crate::error::ApiError;
use crate::secret::SecretString;
use crate::state::AppState;
use axum::http::{HeaderMap, header};
use base64::Engine as _;
use serde::Serialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const SESSION_COOKIE_NAME: &str = "cmcamara_session";

#[derive(Clone, Debug)]
pub enum Principal {
    Session { expires_at: i64, token: String },
    AdminToken,
    MediaToken,
}

impl Principal {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Session { .. } => "session",
            Self::AdminToken => "admin_token",
            Self::MediaToken => "media_token",
        }
    }

    pub fn expires_at(&self) -> Option<i64> {
        match self {
            Self::Session { expires_at, .. } => Some(*expires_at),
            Self::AdminToken | Self::MediaToken => None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionResponse {
    pub authenticated: bool,
    pub auth_type: Option<String>,
    pub expires_at: Option<String>,
}

pub fn constant_time_equal(left: &str, right: &str) -> bool {
    let left_hash = Sha256::digest(left.as_bytes());
    let right_hash = Sha256::digest(right.as_bytes());
    bool::from(left_hash.ct_eq(&right_hash))
}

fn secret_matches(candidate: &str, configured: &SecretString) -> bool {
    constant_time_equal(candidate, configured.expose())
}

pub async fn password_matches(state: &AppState, candidate: &str) -> bool {
    let config = state.config().await;
    secret_matches(candidate, &config.auth.password)
}

pub fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(token.trim())
}

pub async fn authenticate_admin(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Principal, ApiError> {
    if let Some(token) = cookie_session_token(headers)
        && let Some(expires_at) = state.session_valid(token).await
    {
        return Ok(Principal::Session {
            expires_at,
            token: token.to_owned(),
        });
    }

    let config = state.config().await;
    if let Some(token) = bearer_token(headers) {
        if secret_matches(token, &config.auth.admin_token) {
            return Ok(Principal::AdminToken);
        }
        if secret_matches(token, &config.auth.media_token) {
            return Err(ApiError::forbidden("媒体 Token 只能访问只读直播地址"));
        }
        return Err(ApiError::unauthorized());
    }
    Err(ApiError::unauthorized())
}

pub async fn authenticate_media(
    state: &AppState,
    headers: &HeaderMap,
    query_token: Option<&str>,
) -> Result<Principal, ApiError> {
    if let Some(token) = cookie_session_token(headers)
        && let Some(expires_at) = state.session_valid(token).await
    {
        return Ok(Principal::Session {
            expires_at,
            token: token.to_owned(),
        });
    }

    let config = state.config().await;
    if let Some(token) = bearer_token(headers) {
        if secret_matches(token, &config.auth.admin_token) {
            return Ok(Principal::AdminToken);
        }
        if secret_matches(token, &config.auth.media_token) {
            return Ok(Principal::MediaToken);
        }
        return Err(ApiError::unauthorized());
    }
    if let Some(password) = basic_auth_password(headers) {
        if secret_matches(&password, &config.auth.media_token) {
            return Ok(Principal::MediaToken);
        }
        return Err(ApiError::unauthorized());
    }
    if let Some(token) = query_token {
        if secret_matches(token, &config.auth.media_token) {
            return Ok(Principal::MediaToken);
        }
        if secret_matches(token, &config.auth.admin_token) {
            return Err(ApiError::forbidden("管理 Token 不应放在 URL 中"));
        }
        return Err(ApiError::unauthorized());
    }
    Err(ApiError::unauthorized())
}

pub async fn session_response(state: &AppState, headers: &HeaderMap) -> SessionResponse {
    if let Some(token) = cookie_session_token(headers)
        && let Some(expires_at) = state.session_valid(token).await
    {
        return SessionResponse {
            authenticated: true,
            auth_type: Some("session".to_owned()),
            expires_at: timestamp_iso(expires_at),
        };
    }
    let config = state.config().await;
    if let Some(token) = bearer_token(headers)
        && secret_matches(token, &config.auth.admin_token)
    {
        return SessionResponse {
            authenticated: true,
            auth_type: Some("admin_token".to_owned()),
            expires_at: None,
        };
    }
    SessionResponse {
        authenticated: false,
        auth_type: None,
        expires_at: None,
    }
}

pub fn cookie_session_token(headers: &HeaderMap) -> Option<&str> {
    for value in headers.get_all(header::COOKIE) {
        let Ok(value) = value.to_str() else {
            continue;
        };
        for pair in value.split(';') {
            let Some((name, value)) = pair.trim().split_once('=') else {
                continue;
            };
            if name == SESSION_COOKIE_NAME && !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

fn basic_auth_password(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, encoded) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(encoded.trim()))
        .ok()?;
    let decoded = String::from_utf8(decoded).ok()?;
    let (_username, password) = decoded.split_once(':')?;
    Some(password.to_owned())
}

fn timestamp_iso(seconds: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(seconds, 0).map(|value| value.to_rfc3339())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_comparison_handles_equal_and_different_values() {
        assert!(constant_time_equal("same-secret", "same-secret"));
        assert!(!constant_time_equal("same-secret", "other-secret"));
        assert!(!constant_time_equal("short", "much-longer-secret"));
    }
}
