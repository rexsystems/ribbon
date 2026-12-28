//! `POST /sftp/auth`: the daemon's SFTP server checks a login with the panel.
//! Usernames look like `{username}.{server}` where the server part is the
//! short or full uuid; passwords and public keys are both accepted.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use dashmap::DashMap;
use serde_json::{json, Value};

use super::{forbidden, Input, RemoteNode};
use crate::activity::{Activity, USER_CLASS};
use crate::api::application::rules::Validation;
use crate::api::client::sshkey;
use crate::auth::ClientIp;
use crate::error::{ApiError, ApiResult};
use crate::models::{Server, User};
use crate::services::servers::{is_installed, STATUS_RESTORING_BACKUP, STATUS_SUSPENDED};
use crate::state::AppState;

const MAX_ATTEMPTS: u32 = 5;
const DECAY: Duration = Duration::from_secs(60);

/// Failed login attempts per `{server}|{ip}`, like Laravel's login throttle:
/// five failures lock the key until a minute after the first one.
fn attempts() -> &'static DashMap<String, (Instant, u32)> {
    static A: OnceLock<DashMap<String, (Instant, u32)>> = OnceLock::new();
    A.get_or_init(DashMap::new)
}

/// Seconds left on the lockout, if the key is locked.
fn locked_for(key: &str) -> Option<u64> {
    let map = attempts();
    let entry = map.get(key).map(|e| *e)?;
    let elapsed = entry.0.elapsed();
    if elapsed >= DECAY {
        drop(map.remove(key));
        return None;
    }
    (entry.1 >= MAX_ATTEMPTS).then(|| (DECAY - elapsed).as_secs_f64().round() as u64)
}

fn hit(key: &str) {
    let map = attempts();
    let now = Instant::now();
    let mut e = map.entry(key.to_string()).or_insert((now, 0));
    if now.duration_since(e.0) >= DECAY {
        *e = (now, 0);
    }
    e.1 += 1;
    drop(e);
    if map.len() > 100_000 {
        map.retain(|_, v| now.duration_since(v.0) < DECAY);
    }
}

fn credentials_rejected(key: &str, count: bool) -> ApiError {
    if count {
        hit(key);
    }
    forbidden("Authorization credentials were not correct, please try again.")
}

/// Split `user.name.server` at the last dot (usernames may contain dots).
fn parse_username(value: &str) -> (&str, &str) {
    match value.rfind('.') {
        Some(i) => (&value[..i], &value[i + 1..]),
        None => ("", value),
    }
}

/// `GetUserPermissionsService`.
async fn permissions(state: &AppState, server: &Server, user: &User) -> ApiResult<Value> {
    if user.root_admin != 0 || user.id == server.owner_id {
        let mut p = vec![json!("*")];
        if user.root_admin != 0 {
            p.extend([
                json!("admin.websocket.errors"),
                json!("admin.websocket.install"),
                json!("admin.websocket.transfer"),
            ]);
        }
        return Ok(Value::Array(p));
    }
    let perms: Option<Option<sqlx::types::Json<Value>>> = sqlx::query_scalar(
        "SELECT permissions FROM subusers WHERE server_id = ? AND user_id = ? LIMIT 1",
    )
    .bind(server.id)
    .bind(user.id)
    .fetch_optional(&state.db)
    .await?;
    Ok(perms.flatten().map(|j| j.0).unwrap_or_else(|| json!([])))
}

/// `Server::validateCurrentState()`.
async fn validate_state(state: &AppState, server: &Server) -> ApiResult<()> {
    let maintenance: bool = sqlx::query_scalar("SELECT maintenance_mode FROM nodes WHERE id = ?")
        .bind(server.node_id)
        .fetch_optional(&state.db)
        .await?
        .unwrap_or(false);
    let transferring = super::servers::active_transfer(state, server.id)
        .await?
        .is_some();
    let msg = if server.status.as_deref() == Some(STATUS_SUSPENDED) {
        "This server is currently suspended and the functionality requested is unavailable."
    } else if maintenance {
        "The node of this server is currently under maintenance and the functionality requested is unavailable."
    } else if !is_installed(server) {
        "This server has not yet completed its installation process, please try again later."
    } else if server.status.as_deref() == Some(STATUS_RESTORING_BACKUP) {
        "This server is currently restoring from a backup, please try again later."
    } else if transferring {
        "This server is currently being transferred to a new machine, please try again later."
    } else {
        return Ok(());
    };
    Err(ApiError::new(
        StatusCode::CONFLICT,
        "ServerStateConflictException",
        msg,
    ))
}

pub async fn authenticate(
    State(state): State<AppState>,
    RemoteNode(node): RemoteNode,
    ClientIp(ip): ClientIp,
    Input(input): Input,
) -> Result<Response, ApiError> {
    Validation::new(&input)
        .rules("type", "nullable|in:password,public_key")
        .rules("username", "required|string")
        .rules("password", "required|string")
        .run_sync()?;
    let raw_username = input["username"].as_str().unwrap_or_default();
    let password = input["password"].as_str().unwrap_or_default();
    let (username, server_ref) = parse_username(raw_username);
    if server_ref.is_empty() {
        return Err(ApiError::bad_request(
            "No valid server identifier was included in the request.",
        ));
    }
    let key = format!("{}|{}", server_ref.to_lowercase(), ip);
    if let Some(seconds) = locked_for(&key) {
        let mut resp = ApiError::too_many(format!(
            "Too many login attempts for this account, please try again in {seconds} seconds."
        ))
        .into_response();
        if let Ok(v) = HeaderValue::from_str(&seconds.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        return Ok(resp);
    }

    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE username = ? LIMIT 1")
        .bind(username)
        .fetch_optional(&state.db)
        .await?;
    let Some(user) = user else {
        return Err(credentials_rejected(&key, true));
    };
    let server = sqlx::query_as::<_, Server>(
        "SELECT * FROM servers WHERE (uuid = ? OR uuidShort = ?) AND node_id = ? LIMIT 1",
    )
    .bind(server_ref)
    .bind(server_ref)
    .bind(node.id)
    .fetch_optional(&state.db)
    .await?;
    let Some(server) = server else {
        return Err(credentials_rejected(&key, true));
    };

    if input.get("type").and_then(|v| v.as_str()) != Some("public_key") {
        if !crate::crypto::verify_password(password, &user.password) {
            Activity::new("auth:sftp.fail")
                .ip(ip)
                .subject(USER_CLASS, user.id as u64)
                .prop("method", "password")
                .log(&state)
                .await;
            return Err(credentials_rejected(&key, true));
        }
    } else {
        let material = password.trim();
        let parsed = if sshkey::is_supported_material(material) {
            sshkey::parse(material).filter(|k| !k.fingerprint.is_empty())
        } else {
            None
        };
        let known = match &parsed {
            Some(k) => sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM user_ssh_keys WHERE user_id = ? AND fingerprint = ? AND deleted_at IS NULL")
                .bind(user.id)
                .bind(&k.fingerprint)
                .fetch_one(&state.db)
                .await?
                > 0,
            None => false,
        };
        if !known {
            // Daemons try every key a client offers, so unknown keys are not
            // logged or counted; only unreadable material counts.
            return Err(credentials_rejected(&key, parsed.is_none()));
        }
    }

    if user.root_admin == 0 && server.owner_id != user.id {
        let perms = permissions(&state, &server, &user).await?;
        let allowed = perms
            .as_array()
            .map(|a| a.iter().any(|p| p.as_str() == Some("file.sftp")))
            .unwrap_or(false);
        if !allowed {
            Activity::new("server:sftp.denied")
                .ip(ip)
                .actor(user.id)
                .server(server.id)
                .log(&state)
                .await;
            return Err(forbidden(
                "You do not have permission to access SFTP for this server.",
            ));
        }
    }
    validate_state(&state, &server).await?;

    let perms = permissions(&state, &server, &user).await?;
    Ok(
        Json(json!({ "user": user.uuid, "server": server.uuid, "permissions": perms }))
            .into_response(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames_split_at_last_dot() {
        assert_eq!(parse_username("owner1.abcd1234"), ("owner1", "abcd1234"));
        assert_eq!(
            parse_username("dotted.user.abcd1234"),
            ("dotted.user", "abcd1234")
        );
        assert_eq!(parse_username("owner1"), ("", "owner1"));
        assert_eq!(parse_username("owner1."), ("owner1", ""));
    }

    #[test]
    fn throttle_locks_after_five() {
        let key = "test-throttle|127.0.0.1";
        for _ in 0..4 {
            hit(key);
            assert!(locked_for(key).is_none());
        }
        hit(key);
        assert!(locked_for(key).unwrap() <= 60);
    }
}
