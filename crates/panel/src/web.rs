//! Browser routes: the embedded web UI, session login/logout, password reset
//! and the CSRF cookie endpoint.

use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use rust_embed::RustEmbed;
use serde_json::{json, Value};

use crate::activity::Activity;
use crate::auth::{
    self, ClientIp, SessionData, SESSION_COOKIE, SESSION_LIFETIME_SECS, XSRF_COOKIE,
};
use crate::crypto;
use crate::error::{ApiError, ApiResult};
use crate::models::User;
use crate::state::AppState;

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
struct Assets;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/sanctum/csrf-cookie", get(csrf_cookie))
        // These paths are pages of the web UI too: opened directly, reloaded or
        // reached after signing out, a GET has to serve the UI, not a 405.
        .route("/auth/login", get(static_files).post(login))
        .route("/auth/login/checkpoint", post(checkpoint))
        .route("/auth/logout", post(logout))
        .route("/auth/password", get(static_files).post(forgot_password))
        .route(
            "/auth/password/reset",
            get(static_files).post(reset_password),
        )
        .route("/api/ribbon/config", get(site_config))
        .route(
            "/api/ribbon/theme/{name}",
            get(crate::api::application::look::image),
        )
        .route("/install.sh", get(install_script))
}

/// Serve embedded assets; any other GET falls back to index.html (SPA routing).
pub async fn static_files(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return ApiError::not_found().into_response();
    }
    if !path.is_empty() {
        if let Some(file) = Assets::get(path) {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            let cache = if path.starts_with("assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "public, max-age=300"
            };
            return Response::builder()
                .header(header::CONTENT_TYPE, mime.as_ref())
                .header(header::CACHE_CONTROL, cache)
                .body(Body::from(file.data.into_owned()))
                .unwrap();
        }
        if path.starts_with("assets/") {
            return StatusCode::NOT_FOUND.into_response();
        }
    }
    let index = Assets::get("index.html")
        .map(|f| f.data.into_owned())
        .unwrap_or_default();
    Response::builder()
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("X-Frame-Options", "DENY")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "same-origin")
        .body(Body::from(index))
        .unwrap()
}

fn with_cookies(mut resp: Response, cookies: &[String]) -> Response {
    for c in cookies {
        if let Ok(v) = HeaderValue::from_str(c) {
            resp.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    resp
}

async fn csrf_cookie(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let token = auth::get_cookie(&headers, XSRF_COOKIE)
        .filter(|t| t.len() >= 40)
        .unwrap_or_else(|| crypto::random_string(40));
    with_cookies(
        StatusCode::NO_CONTENT.into_response(),
        &[auth::cookie(
            &state,
            XSRF_COOKIE,
            &token,
            false,
            SESSION_LIFETIME_SECS,
        )],
    )
}

/// The installer, served by the panel so nodes can run
/// `curl -sSL https://panel/install.sh | bash -s -- --node ...`.
async fn install_script() -> Response {
    Response::builder()
        .header(header::CONTENT_TYPE, "text/x-shellscript; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(include_str!("../../../installer/install.sh")))
        .unwrap()
}

async fn site_config(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let name = crate::db::setting(&state.db, "app:name")
        .await?
        .unwrap_or_else(|| state.config.app_name.clone());
    let locale = crate::db::setting(&state.db, "app:locale")
        .await?
        .unwrap_or_else(|| "en".into());
    let (enabled, site_key) = recaptcha_settings(&state).await?;
    let look = crate::api::application::look::current(&state).await?;
    let mut out = json!({ "look": look, "name": name, "locale": locale, "version": ribbon_updater::VERSION, "recaptcha": { "enabled": enabled, "site_key": site_key } });
    if let Some(who) = crate::assistant::audience(&state).await {
        out["assistant"] = json!(who);
    }
    Ok(Json(out))
}

async fn recaptcha_settings(state: &AppState) -> ApiResult<(bool, String)> {
    let enabled = crate::db::setting(&state.db, "recaptcha:enabled")
        .await?
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);
    let key = crate::db::setting(&state.db, "recaptcha:website_key")
        .await?
        .unwrap_or_default();
    Ok((enabled && !key.is_empty(), key))
}

async fn verify_recaptcha(state: &AppState, response: Option<&str>, ip: &str) -> ApiResult<()> {
    let (enabled, _) = recaptcha_settings(state).await?;
    if !enabled {
        return Ok(());
    }
    let secret = crate::db::setting(&state.db, "recaptcha:secret_key")
        .await?
        .unwrap_or_default();
    let resp = response.unwrap_or("");
    let ok = async {
        let r: Value = state
            .http
            .post("https://www.google.com/recaptcha/api/siteverify")
            .form(&[
                ("secret", secret.as_str()),
                ("response", resp),
                ("remoteip", ip),
            ])
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        r.get("success").and_then(|v| v.as_bool())
    }
    .await
    .unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "HttpException",
            "Failed to validate reCAPTCHA data.",
        ))
    }
}

/// The `toVueObject()` shape Pterodactyl returns after login.
pub fn vue_user(u: &User) -> Value {
    json!({
        "uuid": u.uuid, "username": u.username, "email": u.email, "name_first": u.name_first, "name_last": u.name_last,
        "language": u.language, "root_admin": u.root_admin == 1, "use_totp": u.use_totp == 1, "gravatar": u.gravatar,
        "totp_authenticated_at": crate::fractal::ts(&u.totp_authenticated_at),
        "created_at": u.created_at.map(|t| crate::fractal::iso_micro(&t)), "updated_at": u.updated_at.map(|t| crate::fractal::iso_micro(&t)),
        "identifier": &u.uuid[..8],
    })
}

fn failed(msg: &str) -> ApiError {
    ApiError::display(msg)
}

async fn start_session(
    state: &AppState,
    headers: &HeaderMap,
    ip: std::net::IpAddr,
    data: SessionData,
) -> ApiResult<String> {
    // Always issue a fresh id on privilege change (session fixation).
    if let Some(old) = auth::get_cookie(headers, SESSION_COOKIE) {
        auth::delete_session(state, &old).await?;
    }
    let id = crypto::random_string(40);
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    auth::save_session(state, &id, &data, ip, ua).await?;
    Ok(id)
}

/// Who a limit counts. An IPv6 connection has at least a whole /64 to pick addresses
/// from, so that is one visitor.
fn visitor(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V6(v6) if v6.to_ipv4_mapped().is_none() => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
        _ => ip.to_string(),
    }
}

fn login_limited(state: &AppState, ip: std::net::IpAddr) -> ApiResult<()> {
    if state.limiter.hit(
        &format!("login:{}", visitor(ip)),
        10,
        Duration::from_secs(60),
    ) {
        Ok(())
    } else {
        Err(ApiError::too_many(
            "Too many login attempts. Please try again in a minute.",
        ))
    }
}

async fn complete_login(
    state: &AppState,
    headers: &HeaderMap,
    ip: std::net::IpAddr,
    user: &User,
) -> ApiResult<Response> {
    let sid = start_session(
        state,
        headers,
        ip,
        SessionData {
            user_id: Some(user.id),
            ..Default::default()
        },
    )
    .await?;
    Activity::new("auth:success")
        .ip(ip)
        .actor(user.id)
        .subject(crate::activity::USER_CLASS, user.id as u64)
        .log(state)
        .await;
    let body =
        Json(json!({ "data": { "complete": true, "intended": "/", "user": vue_user(user) } }));
    let xsrf = crypto::random_string(40);
    Ok(with_cookies(
        body.into_response(),
        &[
            auth::cookie(state, SESSION_COOKIE, &sid, true, SESSION_LIFETIME_SECS),
            auth::cookie(state, XSRF_COOKIE, &xsrf, false, SESSION_LIFETIME_SECS),
        ],
    ))
}

async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    auth::check_csrf(&headers)?;
    login_limited(&state, ip)?;
    let login = body
        .get("user")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let password = body.get("password").and_then(|v| v.as_str()).unwrap_or("");
    if login.is_empty() || password.is_empty() {
        let mut v = crate::error::Validator::new();
        v.required(&body, "user");
        v.required(&body, "password");
        v.finish()?;
    }
    verify_recaptcha(
        &state,
        body.get("g-recaptcha-response").and_then(|v| v.as_str()),
        &ip.to_string(),
    )
    .await?;
    let col = if login.contains('@') {
        "email"
    } else {
        "username"
    };
    let user: Option<User> = sqlx::query_as(&format!("SELECT * FROM users WHERE {col} = ?"))
        .bind(&login)
        .fetch_optional(&state.db)
        .await?;
    let Some(user) = user else {
        // Spend comparable time to avoid user enumeration by timing.
        crypto::verify_dummy(password);
        return Err(failed("These credentials do not match our records."));
    };
    if !crypto::verify_password(password, &user.password) {
        Activity::new("auth:fail")
            .ip(ip)
            .prop("user", login.clone())
            .log(&state)
            .await;
        return Err(failed("These credentials do not match our records."));
    }
    if user.use_totp == 1 {
        let token = crypto::random_string(64);
        let data = SessionData {
            pending_user: Some(user.id),
            pending_token: Some(token.clone()),
            pending_expires: Some(Utc::now().timestamp() + 300),
            ..Default::default()
        };
        let sid = start_session(&state, &headers, ip, data).await?;
        let body = Json(json!({ "data": { "complete": false, "confirmation_token": token } }));
        return Ok(with_cookies(
            body.into_response(),
            &[auth::cookie(
                &state,
                SESSION_COOKIE,
                &sid,
                true,
                SESSION_LIFETIME_SECS,
            )],
        ));
    }
    complete_login(&state, &headers, ip, &user).await
}

/// Whether `code` signs this person in. Each one works once: the time it stands for is
/// kept in `totp_authenticated_at`, as Pterodactyl does, and only later ones count.
async fn use_code(state: &AppState, user: &User, secret: &str, code: &str) -> ApiResult<bool> {
    let Some(step) = crypto::totp::matching_step(secret, code, 1) else {
        return Ok(false);
    };
    let at = chrono::DateTime::from_timestamp(step as i64 * crypto::totp::PERIOD, 0)
        .unwrap_or_default()
        .naive_utc();
    // One statement, so of two sign-ins at the same moment only one gets it.
    let used = sqlx::query("UPDATE users SET totp_authenticated_at = ? WHERE id = ? AND use_totp = 1 AND (totp_authenticated_at IS NULL OR totp_authenticated_at < ?)")
        .bind(at)
        .bind(user.id)
        .bind(at)
        .execute(&state.db)
        .await?;
    Ok(used.rows_affected() == 1)
}

async fn checkpoint(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    auth::check_csrf(&headers)?;
    login_limited(&state, ip)?;
    let expired =
        "The authentication token provided has expired, please refresh the page and try again.";
    let sid = auth::get_cookie(&headers, SESSION_COOKIE).ok_or_else(|| failed(expired))?;
    let data = auth::load_session(&state, &sid)
        .await?
        .ok_or_else(|| failed(expired))?;
    let token = body
        .get("confirmation_token")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let (Some(uid), Some(expected), Some(exp)) = (
        data.pending_user,
        data.pending_token.as_deref(),
        data.pending_expires,
    ) else {
        return Err(failed(expired));
    };
    if exp < Utc::now().timestamp() || !crypto::ct_eq(expected, token) {
        return Err(failed(expired));
    }
    let user = auth::find_user(&state, uid)
        .await?
        .ok_or_else(|| failed(expired))?;
    if let Some(recovery) = body
        .get("recovery_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        let tokens: Vec<(u32, String)> =
            sqlx::query_as("SELECT id, token FROM recovery_tokens WHERE user_id = ?")
                .bind(uid)
                .fetch_all(&state.db)
                .await?;
        if let Some((id, _)) = tokens
            .iter()
            .find(|(_, h)| crypto::verify_password(recovery, h))
        {
            sqlx::query("DELETE FROM recovery_tokens WHERE id = ?")
                .bind(id)
                .execute(&state.db)
                .await?;
            return complete_login(&state, &headers, ip, &user).await;
        }
        return Err(failed("The recovery token provided is not valid."));
    }
    let code = body
        .get("authentication_code")
        .and_then(crate::error::as_str)
        .unwrap_or_default();
    let secret = user
        .totp_secret
        .as_deref()
        .and_then(|s| state.enc.decrypt(s).ok())
        .unwrap_or_default();
    if !secret.is_empty() && use_code(&state, &user, &secret, &code).await? {
        return complete_login(&state, &headers, ip, &user).await;
    }
    Activity::new("auth:checkpoint")
        .ip(ip)
        .actor(user.id)
        .description("failed")
        .log(&state)
        .await;
    Err(failed("Two-factor authentication checkpoint failed."))
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(sid) = auth::get_cookie(&headers, SESSION_COOKIE) {
        auth::check_csrf(&headers)?;
        auth::delete_session(&state, &sid).await?;
    }
    Ok(with_cookies(
        StatusCode::NO_CONTENT.into_response(),
        &[auth::cookie(&state, SESSION_COOKIE, "", true, 0)],
    ))
}

async fn forgot_password(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    auth::check_csrf(&headers)?;
    if !state.limiter.hit(
        &format!("pwreset:{}", visitor(ip)),
        5,
        Duration::from_secs(60),
    ) {
        return Err(ApiError::too_many(
            "Too many attempts. Please try again in a minute.",
        ));
    }
    // Pterodactyl's `recaptcha` middleware guards this route as well as sign-in.
    verify_recaptcha(
        &state,
        body.get("g-recaptcha-response").and_then(|v| v.as_str()),
        &ip.to_string(),
    )
    .await?;
    let mut v = crate::error::Validator::new();
    v.required(&body, "email");
    v.email(&body, "email");
    v.finish()?;
    let email = body["email"].as_str().unwrap_or("").trim().to_string();
    // Always answer the same way so the endpoint can't be used to list accounts.
    let status = "We have e-mailed your password reset link!";
    let user: Option<User> = sqlx::query_as("SELECT * FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&state.db)
        .await?;
    if let Some(user) = user {
        // The lookup above matches case- and accent-insensitively (MySQL's
        // utf8mb4_unicode_ci collation), so the typed address may only look like
        // the account's. Key the reset, the link and the mail on the account's
        // own stored address so the link can only ever reach its real owner.
        let account_email = user.email.clone();
        let token = crypto::random_string(64);
        sqlx::query("DELETE FROM password_resets WHERE email = ?")
            .bind(&account_email)
            .execute(&state.db)
            .await?;
        sqlx::query(
            "INSERT INTO password_resets (email, token, created_at) VALUES (?, ?, UTC_TIMESTAMP())",
        )
        .bind(&account_email)
        .bind(crypto::hash_password(&token))
        .execute(&state.db)
        .await?;
        let link = state.url(&format!(
            "/auth/password/reset/{token}?email={}",
            url::form_urlencoded::byte_serialize(account_email.as_bytes()).collect::<String>()
        ));
        let body = format!("Hello {},\n\nYou are receiving this email because we received a password reset request for your account.\n\nReset your password: {link}\n\nThis link expires in 60 minutes. If you did not request a password reset, no further action is required.\n", user.username);
        let st = state.clone();
        tokio::spawn(async move {
            if let Err(e) = crate::mail::send(&st, &account_email, "Reset Password", &body).await {
                tracing::warn!(error = %e, "could not send the password reset mail");
            }
        });
    }
    Ok(Json(json!({ "status": status })))
}

async fn reset_password(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    auth::check_csrf(&headers)?;
    let mut v = crate::error::Validator::new();
    v.required(&body, "token");
    v.required(&body, "email");
    v.required(&body, "password");
    v.finish()?;
    let email = body["email"].as_str().unwrap_or("");
    let password = body["password"].as_str().unwrap_or("");
    if password.len() < 8 {
        return Err(ApiError::field(
            "password",
            "min",
            "The password must be at least 8 characters.",
        ));
    }
    if body.get("password_confirmation").and_then(|v| v.as_str()) != Some(password) {
        return Err(ApiError::field(
            "password",
            "confirmed",
            "The password confirmation does not match.",
        ));
    }
    let row: Option<(String, Option<chrono::DateTime<Utc>>)> =
        sqlx::query_as("SELECT token, created_at FROM password_resets WHERE email = ?")
            .bind(email)
            .fetch_optional(&state.db)
            .await?;
    let valid = row
        .map(|(hash, created)| {
            created
                .map(|c| (Utc::now() - c).num_minutes() < 60)
                .unwrap_or(false)
                && crypto::verify_password(body["token"].as_str().unwrap_or(""), &hash)
        })
        .unwrap_or(false);
    if !valid {
        return Err(ApiError::display("This password reset token is invalid."));
    }
    let user: User = sqlx::query_as("SELECT * FROM users WHERE email = ?")
        .bind(email)
        .fetch_one(&state.db)
        .await?;
    sqlx::query("UPDATE users SET password = ?, remember_token = NULL, updated_at = UTC_TIMESTAMP() WHERE id = ?").bind(crypto::hash_password(password)).bind(user.id).execute(&state.db).await?;
    sqlx::query("DELETE FROM password_resets WHERE email = ?")
        .bind(email)
        .execute(&state.db)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(user.id)
        .execute(&state.db)
        .await?;
    Activity::new("auth:password-reset")
        .ip(ip)
        .actor(user.id)
        .log(&state)
        .await;
    if user.use_totp == 1 {
        return Ok(Json(
            json!({ "success": true, "redirect_to": "/auth/login", "send_to_login": true }),
        )
        .into_response());
    }
    let sid = start_session(
        &state,
        &headers,
        ip,
        SessionData {
            user_id: Some(user.id),
            ..Default::default()
        },
    )
    .await?;
    Ok(with_cookies(
        Json(json!({ "success": true, "redirect_to": "/", "send_to_login": false }))
            .into_response(),
        &[auth::cookie(
            &state,
            SESSION_COOKIE,
            &sid,
            true,
            SESSION_LIFETIME_SECS,
        )],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ipv6_network_is_one_visitor() {
        let v = |s: &str| visitor(s.parse().unwrap());
        assert_eq!(v("2001:db8:1:2::1"), v("2001:db8:1:2:aaaa:bbbb:cccc:dddd"));
        assert_ne!(v("2001:db8:1:2::1"), v("2001:db8:1:3::1"));
        assert_ne!(v("203.0.113.1"), v("203.0.113.2"));
        assert_ne!(v("::ffff:203.0.113.1"), v("::ffff:203.0.113.2"));
    }
}
