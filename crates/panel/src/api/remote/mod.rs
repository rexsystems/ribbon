//! The Remote API (`/api/remote/*`), called by node daemons (Pterodactyl's
//! Wings or Ribbon's ribbon-wings) with the node's own token.

mod activity;
mod backups;
mod s3;
mod servers;
mod sftp;

use std::sync::OnceLock;

use axum::body::Bytes;
use axum::extract::{FromRequest, FromRequestParts, OriginalUri, Request};
use axum::http::request::Parts;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use dashmap::DashMap;
use serde_json::{json, Value};

use crate::error::ApiError;
use crate::models::Node;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/sftp/auth", post(sftp::authenticate))
        .route("/servers", get(servers::list))
        .route("/servers/reset", post(servers::reset))
        .route("/activity", post(activity::process))
        .route("/servers/{uuid}", get(servers::details))
        .route(
            "/servers/{uuid}/install",
            get(servers::install_script).post(servers::install_status),
        )
        .route(
            "/servers/{uuid}/transfer/failure",
            post(servers::transfer_failure),
        )
        .route(
            "/servers/{uuid}/transfer/success",
            post(servers::transfer_success),
        )
        .route(
            "/backups/{backup}",
            get(backups::upload_urls).post(backups::status),
        )
        .route("/backups/{backup}/restore", post(backups::restore))
        .fallback(route_not_found)
}

async fn route_not_found(OriginalUri(uri): OriginalUri) -> ApiError {
    let path = uri.path().trim_start_matches('/');
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NotFoundHttpException",
        format!("The route {path} could not be found."),
    )
}

// ---------------------------------------------------------------- errors

pub(crate) fn forbidden(msg: &str) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "HttpForbiddenException", msg)
}

pub(crate) fn node_forbidden() -> ApiError {
    forbidden("Requesting node does not have permission to access this server.")
}

pub(crate) fn record_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "RecordNotFoundException", "")
}

pub(crate) fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

// ---------------------------------------------------------------- node authentication

/// The node a daemon request comes from, authenticated with
/// `Authorization: Bearer {daemon_token_id}.{daemon_token}`.
pub struct RemoteNode(pub Node);

/// Decrypted daemon tokens keyed by their ciphertext, so the AES+HMAC work is
/// done once per token rather than on every daemon request.
fn token_cache() -> &'static DashMap<String, String> {
    static CACHE: OnceLock<DashMap<String, String>> = OnceLock::new();
    CACHE.get_or_init(DashMap::new)
}

/// Laravel's `Request::bearerToken()`.
fn bearer_token(value: &str) -> Option<&str> {
    let pos = value.rfind("Bearer ")?;
    let token = &value[pos + 7..];
    Some(token.split(',').next().unwrap_or(token))
}

/// PHP's `empty()` for a string.
fn php_empty(s: &str) -> bool {
    s.is_empty() || s == "0"
}

impl FromRequestParts<AppState> for RemoteNode {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok());
        let Some(bearer) = header.and_then(bearer_token) else {
            let mut resp = ApiError::new(
                StatusCode::UNAUTHORIZED,
                "HttpException",
                "Access to this endpoint must include an Authorization header.",
            )
            .into_response();
            resp.headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
            return Err(resp);
        };
        let pieces: Vec<&str> = bearer.split('.').collect();
        if pieces.len() != 2 || php_empty(pieces[0]) || php_empty(pieces[1]) {
            return Err(ApiError::bad_request(
                "The Authorization header provided was not in a valid format.",
            )
            .into_response());
        }
        let denied = || {
            ApiError::new(
                StatusCode::FORBIDDEN,
                "AccessDeniedHttpException",
                "You are not authorized to access this resource.",
            )
            .into_response()
        };
        let node =
            sqlx::query_as::<_, Node>("SELECT * FROM nodes WHERE daemon_token_id = ? LIMIT 1")
                .bind(pieces[0])
                .fetch_optional(&state.db)
                .await
                .map_err(|e| ApiError::from(e).into_response())?;
        let Some(node) = node else {
            return Err(denied());
        };
        let cache = token_cache();
        let plain = match cache.get(&node.daemon_token) {
            Some(t) => t.clone(),
            None => {
                let Ok(t) = state.enc.decrypt(&node.daemon_token) else {
                    return Err(denied());
                };
                if cache.len() > 10_000 {
                    cache.clear();
                }
                cache.insert(node.daemon_token.clone(), t.clone());
                t
            }
        };
        if crate::crypto::ct_eq(&plain, pieces[1]) {
            Ok(RemoteNode(node))
        } else {
            Err(denied())
        }
    }
}

// ---------------------------------------------------------------- request bodies

/// The request input as Laravel sees it: a JSON body (or form body), with
/// anything unreadable treated as empty.
pub struct Input(pub Value);

impl<S: Send + Sync> FromRequest<S> for Input {
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let is_form = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.starts_with("application/x-www-form-urlencoded"))
            .unwrap_or(false);
        let bytes = Bytes::from_request(req, state)
            .await
            .map_err(IntoResponse::into_response)?;
        let value = if is_form {
            let pairs: serde_json::Map<String, Value> = url::form_urlencoded::parse(&bytes)
                .map(|(k, v)| (k.into_owned(), Value::String(v.into_owned())))
                .collect();
            Value::Object(pairs)
        } else {
            match serde_json::from_slice::<Value>(&bytes) {
                Ok(v @ Value::Object(_)) => v,
                _ => json!({}),
            }
        };
        Ok(Input(value))
    }
}

/// `$request->boolean()`: PHP's FILTER_VALIDATE_BOOLEAN.
pub(crate) fn input_bool(input: &Value, key: &str) -> bool {
    match input.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() == Some(1.0),
        Some(Value::String(s)) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "on" | "yes"
        ),
        _ => false,
    }
}

/// PHP's `(int)` cast of a string: leading whitespace, optional sign, digits.
pub(crate) fn php_int(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n: i64 = digits.parse().unwrap_or(0);
    if neg {
        -n
    } else {
        n
    }
}

/// `json_encode()` with PHP's default flags (slashes and non-ASCII escaped),
/// so rows written here read byte for byte like Pterodactyl's.
pub(crate) fn php_json(v: &Value) -> String {
    let s = serde_json::to_string(v).unwrap_or_else(|_| "null".into());
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '/' => out.push_str("\\/"),
            c if (c as u32) > 0x7f => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{:04x}", unit));
                }
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bearer_parsing() {
        assert_eq!(bearer_token("Bearer abc.def"), Some("abc.def"));
        assert_eq!(bearer_token("Basic x"), None);
        assert_eq!(bearer_token("Bearer a, Bearer b"), Some("b"));
        assert_eq!(bearer_token("Bearer "), Some(""));
    }

    #[test]
    fn php_helpers() {
        assert_eq!(php_int(" 12abc"), 12);
        assert_eq!(php_int("abc"), 0);
        assert_eq!(php_int("-3"), -3);
        assert_eq!(
            php_json(&json!({"a": "/x", "b": "é"})),
            r#"{"a":"\/x","b":"\u00e9"}"#
        );
        assert!(input_bool(&json!({"x": "TRUE"}), "x"));
        assert!(!input_bool(&json!({"x": "0"}), "x"));
    }
}
