//! `/api/client/account/*`: account details, two-factor, email, password,
//! activity, API keys and SSH keys.

use std::time::{Duration, Instant};

use axum::extract::{OriginalUri, Path, State};
use axum::response::Response;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde_json::{json, Value};

use super::common::*;
use super::transform;
use crate::activity::{API_KEY_CLASS, SSH_KEY_CLASS};
use crate::api::application::rules::{Rule, Validation};
use crate::auth::{Auth, KEY_TYPE_ACCOUNT};
use crate::crypto;
use crate::error::{ApiError, ApiResult};
use crate::fractal::list;
use crate::models::{ActivityLog, ApiKey, UserSshKey};
use crate::state::AppState;

pub async fn index(auth: Auth) -> ApiResult<Response> {
    Ok(ok(transform::account(&auth.user)))
}

fn app_name_default(state: &AppState) -> String {
    env_value(state, "APP_NAME").unwrap_or_else(|| state.config.app_name.clone())
}

fn rawurlencode(s: &str) -> String {
    php_urlencode(s).replace('+', "%20").replace("%7E", "~")
}

pub async fn two_factor_index(State(st): State<AppState>, auth: Auth) -> ApiResult<Response> {
    if auth.user.use_totp != 0 {
        return Err(bad_request(
            "Two-factor authentication is already enabled on this account.",
        ));
    }
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let secret: String = {
        use rand::Rng;
        let mut rng = rand::rng();
        (0..32)
            .map(|_| ALPHABET[rng.random_range(0..32)] as char)
            .collect()
    };
    sqlx::query("UPDATE users SET totp_secret = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(st.enc.encrypt(&secret))
        .bind(auth.user.id)
        .execute(&st.db)
        .await?;
    let name = setting(&st, "app:name", "APP_NAME", &app_name_default(&st)).await;
    let company = php_urlencode(&name.split_whitespace().collect::<String>());
    let url = format!(
        "otpauth://totp/{0}:{1}?secret={2}&issuer={0}",
        rawurlencode(&company),
        rawurlencode(&auth.user.email),
        rawurlencode(&secret)
    );
    Ok(ok(
        json!({ "data": { "image_url_data": url, "secret": secret } }),
    ))
}

pub async fn two_factor_store(
    State(st): State<AppState>,
    auth: Auth,
    input: ClientInput,
) -> ApiResult<Response> {
    Validation::new(&input.data)
        .rules("code", "required|string|size:6")
        .rules("password", "required|string")
        .run_sync()?;
    let password = input.str("password").unwrap_or_default();
    if !crypto::verify_password(&password, &auth.user.password) {
        return Err(bad_request("The password provided was not valid."));
    }
    let secret = auth
        .user
        .totp_secret
        .as_deref()
        .map(|s| st.enc.decrypt(s))
        .transpose()
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("{e}")))?
        .unwrap_or_default();
    let window = env_int(&st, "APP_2FA_WINDOW", 4).max(0) as u64;
    if !crypto::totp::verify(&secret, &input.str("code").unwrap_or_default(), window) {
        return Err(display(
            "TwoFactorAuthenticationTokenInvalid",
            "The provided two-factor authentication token was not valid.",
        ));
    }
    let tokens: Vec<String> = (0..10).map(|_| crypto::random_string(10)).collect();
    let mut tx = st.db.begin().await?;
    sqlx::query("DELETE FROM recovery_tokens WHERE user_id = ?")
        .bind(auth.user.id)
        .execute(&mut *tx)
        .await?;
    for t in &tokens {
        sqlx::query("INSERT INTO recovery_tokens (user_id, token, created_at) VALUES (?, ?, UTC_TIMESTAMP())").bind(auth.user.id).bind(crypto::hash_password(t)).execute(&mut *tx).await?;
    }
    sqlx::query("UPDATE users SET totp_authenticated_at = NULL, use_totp = 1, updated_at = UTC_TIMESTAMP() WHERE id = ?").bind(auth.user.id).execute(&mut *tx).await?;
    tx.commit().await?;
    account_activity(&auth, "user:two-factor.create")
        .log(&st)
        .await;
    Ok(ok(
        json!({ "object": "recovery_tokens", "attributes": { "tokens": tokens } }),
    ))
}

pub async fn two_factor_delete(
    State(st): State<AppState>,
    auth: Auth,
    input: ClientInput,
) -> ApiResult<Response> {
    let password = input.str("password").unwrap_or_default();
    if !crypto::verify_password(&password, &auth.user.password) {
        return Err(bad_request("The password provided was not valid."));
    }
    sqlx::query("UPDATE users SET totp_authenticated_at = UTC_TIMESTAMP(), use_totp = 0, updated_at = UTC_TIMESTAMP() WHERE id = ?").bind(auth.user.id).execute(&st.db).await?;
    account_activity(&auth, "user:two-factor.delete")
        .log(&st)
        .await;
    Ok(no_content())
}

fn invalid_password() -> ApiError {
    display(
        "InvalidPasswordProvidedException",
        "The password provided was invalid for this account.",
    )
}

static EMAIL_CHANGES: Lazy<DashMap<String, (Instant, u32)>> = Lazy::new(DashMap::new);

pub async fn update_email(
    State(st): State<AppState>,
    auth: Auth,
    input: ClientInput,
) -> ApiResult<Response> {
    // The route also carries the default `throttle` middleware (60 a minute).
    if !st.limiter.hit(
        &format!("throttle:email:{}", auth.user.uuid),
        60,
        Duration::from_secs(60),
    ) {
        return Err(err(429, "ThrottleRequestsException", "Too Many Attempts."));
    }
    if !crypto::verify_password(
        &input.str("password").unwrap_or_default(),
        &auth.user.password,
    ) {
        return Err(invalid_password());
    }
    Validation::new(&input.data)
        .rules("email", "required|email:strict|between:1,191")
        .rule_list(
            "email",
            vec![Rule::Unique {
                table: "users",
                column: "email".into(),
                ignore: Some(("id".into(), auth.user.id as u64)),
                wheres: vec![],
            }],
        )
        .run(&st.db)
        .await?;
    let key = auth.user.uuid.clone();
    let attempts = EMAIL_CHANGES
        .get(&key)
        .filter(|e| e.0.elapsed() < Duration::from_secs(86400))
        .map(|e| e.1)
        .unwrap_or(0);
    if attempts >= 3 {
        return Err(err(
            429,
            "TooManyRequestsHttpException",
            "Your email address has been changed too many times today. Please try again later.",
        ));
    }
    let new = input.str("email").unwrap_or_default();
    if auth.user.email.to_lowercase() != new.to_lowercase() {
        let mut e = EMAIL_CHANGES.entry(key).or_insert((Instant::now(), 0));
        if e.0.elapsed() >= Duration::from_secs(86400) {
            *e = (Instant::now(), 0);
        }
        e.1 += 1;
        drop(e);
        sqlx::query("UPDATE users SET email = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
            .bind(&new)
            .bind(auth.user.id)
            .execute(&st.db)
            .await?;
        account_activity(&auth, "user:account.email-changed")
            .prop("old", auth.user.email.clone())
            .prop("new", new)
            .log(&st)
            .await;
    }
    Ok(no_content())
}

pub async fn update_password(
    State(st): State<AppState>,
    auth: Auth,
    input: ClientInput,
) -> ApiResult<Response> {
    if !crypto::verify_password(
        &input.str("current_password").unwrap_or_default(),
        &auth.user.password,
    ) {
        return Err(invalid_password());
    }
    Validation::new(&input.data)
        .rules("password", "required|string|confirmed|min:8")
        .run_sync()?;
    let password = input.str("password").unwrap_or_default();
    sqlx::query("UPDATE users SET password = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(crypto::hash_password(&password))
        .bind(auth.user.id)
        .execute(&st.db)
        .await?;
    account_activity(&auth, "user:account.password-changed")
        .log(&st)
        .await;
    // Log out every other browser session of this account.
    match &auth.kind {
        crate::auth::AuthKind::Session { id } => {
            sqlx::query("DELETE FROM sessions WHERE user_id = ? AND id <> ?")
                .bind(auth.user.id)
                .bind(id)
                .execute(&st.db)
                .await?;
        }
        _ => {
            sqlx::query("DELETE FROM sessions WHERE user_id = ?")
                .bind(auth.user.id)
                .execute(&st.db)
                .await?;
        }
    }
    Ok(no_content())
}

// ---------------------------------------------------------------- activity

/// Shared activity listing for the account and server endpoints.
pub async fn activity_list(
    st: &AppState,
    auth: &Auth,
    uri: &axum::http::Uri,
    subject: (&str, u64),
    extra_where: &str,
    extra_binds: Vec<String>,
    path: &str,
) -> ApiResult<Value> {
    let q = query_map(uri);
    let input = query_input_value(uri);
    let mut filters: Vec<String> = vec![];
    if let Some(Value::Object(f)) = input.get("filter") {
        let unknown: Vec<&String> = f.keys().filter(|k| k.as_str() != "event").collect();
        if !unknown.is_empty() {
            let names: Vec<&str> = unknown.iter().map(|s| s.as_str()).collect();
            return Err(err(
                400,
                "InvalidFilterQuery",
                format!(
                    "Requested filter(s) `{}` are not allowed. Allowed filter(s) are `event`.",
                    names.join(", ")
                ),
            ));
        }
        if let Some(v) = f.get("event").and_then(crate::error::as_str) {
            filters = v
                .split(',')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_lowercase())
                .collect();
        }
    }
    let order = match input.get("sort").and_then(|v| v.as_str()) {
        None => " ORDER BY s.id".to_string(),
        Some(s) => {
            let mut parts = vec![];
            for p in s.split(',') {
                match p {
                    "timestamp" => parts.push("l.timestamp ASC"),
                    "-timestamp" => parts.push("l.timestamp DESC"),
                    other => {
                        return Err(err(400, "InvalidSortQuery", format!("Requested sort(s) `{}` is not allowed. Allowed sort(s) are `timestamp`.", other.trim_start_matches('-'))));
                    }
                }
            }
            format!(" ORDER BY {}", parts.join(", "))
        }
    };
    let mut where_sql = String::from(
        " WHERE s.subject_type = ? AND s.subject_id = ? AND l.event NOT IN ('server:file.upload')",
    );
    let mut binds: Vec<String> = vec![subject.0.to_string(), subject.1.to_string()];
    if !filters.is_empty() {
        where_sql.push_str(&format!(
            " AND ({})",
            filters
                .iter()
                .map(|_| "LOWER(l.event) LIKE ?")
                .collect::<Vec<_>>()
                .join(" OR ")
        ));
        for f in &filters {
            binds.push(format!(
                "%{}%",
                f.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            ));
        }
    }
    where_sql.push_str(extra_where);
    binds.extend(extra_binds);
    let from = " FROM activity_logs l JOIN activity_log_subjects s ON s.activity_log_id = l.id LEFT JOIN users u ON u.id = l.actor_id AND l.actor_type = 'user'";
    let count_sql = format!("SELECT COUNT(*){from}{where_sql}");
    let mut cq = sqlx::query_scalar::<_, i64>(&count_sql);
    for b in &binds {
        cq = cq.bind(b);
    }
    let total = cq.fetch_one(&st.db).await?;
    let per = per_page(&q, 25, 100);
    let page = current_page(&q);
    let sql = format!(
        "SELECT l.*{from}{where_sql}{order} LIMIT {} OFFSET {}",
        per.max(0),
        ((page - 1) * per).max(0)
    );
    let mut lq = sqlx::query_as::<_, ActivityLog>(&sql);
    for b in &binds {
        lq = lq.bind(b);
    }
    let rows = lq.fetch_all(&st.db).await?;
    let with_actor = includes(&input).iter().any(|i| i == "actor");
    let data = transform::render_activity(st, auth, &rows, with_actor).await?;
    Ok(paginate(st, data, total, page, per, path, uri))
}

pub fn query_input_value(uri: &axum::http::Uri) -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in query_pairs(uri) {
        crate::api::application::common::insert_form_pair(&mut m, &k, Value::String(v));
    }
    Value::Object(m)
}

pub async fn activity(
    State(st): State<AppState>,
    auth: Auth,
    OriginalUri(uri): OriginalUri,
) -> ApiResult<Response> {
    let v = activity_list(
        &st,
        &auth,
        &uri,
        (crate::activity::USER_CLASS, auth.user.id as u64),
        "",
        vec![],
        "/api/client/account/activity",
    )
    .await?;
    Ok(ok(v))
}

// ---------------------------------------------------------------- API keys

pub async fn api_keys(State(st): State<AppState>, auth: Auth) -> ApiResult<Response> {
    let keys: Vec<ApiKey> =
        sqlx::query_as("SELECT * FROM api_keys WHERE user_id = ? AND key_type = ? ORDER BY id")
            .bind(auth.user.id)
            .bind(KEY_TYPE_ACCOUNT)
            .fetch_all(&st.db)
            .await?;
    Ok(ok(list(keys.iter().map(transform::api_key).collect())))
}

/// IPTools' `Range::parse(..)->valid()`: an address, a CIDR, an `a-b` range or a `*` wildcard.
pub fn valid_ip_range(s: &str) -> bool {
    use std::net::IpAddr;
    if s.parse::<IpAddr>().is_ok() {
        return true;
    }
    if let Some((ip, bits)) = s.split_once('/') {
        let Ok(ip) = ip.parse::<IpAddr>() else {
            return false;
        };
        let Ok(bits) = bits.parse::<u8>() else {
            return false;
        };
        return bits <= if ip.is_ipv4() { 32 } else { 128 };
    }
    if let Some((a, b)) = s.split_once('-') {
        return match (a.parse::<IpAddr>(), b.parse::<IpAddr>()) {
            (Ok(a), Ok(b)) => a.is_ipv4() == b.is_ipv4(),
            _ => false,
        };
    }
    if s.contains('*') {
        let replaced = s.replace('*', "0");
        return replaced.parse::<std::net::Ipv4Addr>().is_ok()
            || replaced.parse::<std::net::Ipv6Addr>().is_ok();
    }
    false
}

pub async fn api_key_store(
    State(st): State<AppState>,
    auth: Auth,
    input: ClientInput,
) -> ApiResult<Response> {
    let mut errors = match Validation::new(&input.data)
        .rules("description", "required|nullable|string|max:500")
        .rules("allowed_ips", "nullable|array|max:50")
        .rules("allowed_ips.*", "string")
        .run_sync()
    {
        Ok(()) => vec![],
        Err(ApiError::Validation(e)) => e,
        Err(e) => return Err(e),
    };
    if let Some(Value::Array(ips)) = input.get("allowed_ips") {
        for (i, ip) in ips.iter().enumerate() {
            let s = crate::error::as_str(ip).unwrap_or_default();
            if !valid_ip_range(&s) {
                let field = format!("allowed_ips.{i}");
                if !errors.iter().any(|e| e.field == field) {
                    errors.push(crate::error::FieldError {
                        field,
                        rule: String::new(),
                        detail: format!("\"{s}\" is not a valid IP address or CIDR range."),
                    });
                }
            }
        }
    }
    if !errors.is_empty() {
        return Err(ApiError::Validation(errors));
    }
    let mut tx = st.db.begin().await?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM (SELECT id FROM api_keys WHERE user_id = ? AND key_type = ? FOR UPDATE) k").bind(auth.user.id).bind(KEY_TYPE_ACCOUNT).fetch_one(&mut *tx).await?;
    if count >= 25 {
        return Err(display(
            "DisplayException",
            "You have reached the account limit for number of API keys.",
        ));
    }
    let identifier = format!("ptlc_{}", crypto::random_string(11));
    let plain = crypto::random_string(32);
    let ips: Vec<String> = match input.get("allowed_ips") {
        Some(Value::Array(a)) => a.iter().filter_map(crate::error::as_str).collect(),
        _ => vec![],
    };
    let res = sqlx::query("INSERT INTO api_keys (user_id, key_type, identifier, token, allowed_ips, memo, created_at, updated_at, r_servers, r_nodes, r_allocations, r_users, r_locations, r_nests, r_eggs, r_database_hosts, r_server_databases) VALUES (?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP(), 0, 0, 0, 0, 0, 0, 0, 0, 0)")
        .bind(auth.user.id)
        .bind(KEY_TYPE_ACCOUNT)
        .bind(&identifier)
        .bind(st.enc.encrypt(&plain))
        .bind(serde_json::to_string(&ips).unwrap_or_else(|_| "[]".into()))
        .bind(input.str("description").unwrap_or_default())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let id = res.last_insert_id();
    let key: ApiKey = sqlx::query_as("SELECT * FROM api_keys WHERE id = ?")
        .bind(id)
        .fetch_one(&st.db)
        .await?;
    account_activity(&auth, "user:api-key.create")
        .subject(API_KEY_CLASS, id)
        .prop("identifier", identifier)
        .log(&st)
        .await;
    let mut out = transform::api_key(&key);
    out["meta"] = json!({ "secret_token": plain });
    Ok(ok(out))
}

pub async fn api_key_delete(
    State(st): State<AppState>,
    auth: Auth,
    Path(identifier): Path<String>,
) -> ApiResult<Response> {
    let key: ApiKey = sqlx::query_as(
        "SELECT * FROM api_keys WHERE user_id = ? AND key_type = ? AND identifier = ? LIMIT 1",
    )
    .bind(auth.user.id)
    .bind(KEY_TYPE_ACCOUNT)
    .bind(&identifier)
    .fetch_optional(&st.db)
    .await?
    .ok_or_else(model_not_found)?;
    account_activity(&auth, "user:api-key.delete")
        .prop("identifier", key.identifier.clone())
        .log(&st)
        .await;
    sqlx::query("DELETE FROM api_keys WHERE id = ?")
        .bind(key.id)
        .execute(&st.db)
        .await?;
    Ok(no_content())
}

// ---------------------------------------------------------------- SSH keys

pub async fn ssh_keys(State(st): State<AppState>, auth: Auth) -> ApiResult<Response> {
    let keys: Vec<UserSshKey> = sqlx::query_as(
        "SELECT * FROM user_ssh_keys WHERE user_id = ? AND deleted_at IS NULL ORDER BY id",
    )
    .bind(auth.user.id)
    .fetch_all(&st.db)
    .await?;
    Ok(ok(list(keys.iter().map(transform::ssh_key).collect())))
}

pub async fn ssh_key_store(
    State(st): State<AppState>,
    auth: Auth,
    input: ClientInput,
) -> ApiResult<Response> {
    let mut errors = match Validation::new(&input.data)
        .rules("name", "required|string")
        .rules(
            "public_key",
            &format!("required|string|max:{}", super::sshkey::MAX_LENGTH),
        )
        .run_sync()
    {
        Ok(()) => vec![],
        Err(ApiError::Validation(e)) => e,
        Err(e) => return Err(e),
    };
    let mut add = |msg: &str| {
        errors.push(crate::error::FieldError {
            field: "public_key".into(),
            rule: String::new(),
            detail: msg.into(),
        })
    };
    let mut parsed = None;
    if let Some(Value::String(pk)) = input.get("public_key") {
        let pk = pk.trim();
        if !super::sshkey::is_supported_material(pk) {
            add("The public key provided is not valid.");
        } else {
            match super::sshkey::parse(pk) {
                None => add("The public key provided is not valid."),
                Some(k) => {
                    if k.kind
                        == (super::sshkey::Kind::Dsa {
                            ssh_compatible: false,
                        })
                    {
                        // phpseclib can't fingerprint DSA keys OpenSSH doesn't support.
                        return Err(ApiError::Internal(anyhow::anyhow!(
                            "SSH only supports DSA keys with a 160-bit group order"
                        )));
                    }
                    if matches!(k.kind, super::sshkey::Kind::Dsa { .. }) {
                        add("DSA keys are not supported.");
                    }
                    if let super::sshkey::Kind::Rsa { bits } = k.kind {
                        if bits < 2048 {
                            add("RSA keys must be at least 2048 bytes in length.");
                        }
                    }
                    if !matches!(k.kind, super::sshkey::Kind::Dsa { .. }) {
                        let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_ssh_keys WHERE user_id = ? AND fingerprint = ? AND deleted_at IS NULL").bind(auth.user.id).bind(&k.fingerprint).fetch_one(&st.db).await?;
                        if exists > 0 {
                            add("The public key provided already exists on your account.");
                        }
                    }
                    parsed = Some(k);
                }
            }
        }
    }
    if !errors.is_empty() {
        return Err(ApiError::Validation(errors));
    }
    let key = parsed.ok_or_else(|| {
        ApiError::Internal(anyhow::anyhow!(
            "The public key was not properly loaded for this request."
        ))
    })?;
    let res = sqlx::query("INSERT INTO user_ssh_keys (user_id, name, fingerprint, public_key, created_at, updated_at) VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
        .bind(auth.user.id)
        .bind(input.str("name").unwrap_or_default())
        .bind(&key.fingerprint)
        .bind(&key.pkcs8)
        .execute(&st.db)
        .await?;
    let id = res.last_insert_id();
    let row: UserSshKey = sqlx::query_as("SELECT * FROM user_ssh_keys WHERE id = ?")
        .bind(id)
        .fetch_one(&st.db)
        .await?;
    account_activity(&auth, "user:ssh-key.create")
        .subject(SSH_KEY_CLASS, id)
        .prop("fingerprint", key.fingerprint.clone())
        .log(&st)
        .await;
    Ok(ok(transform::ssh_key(&row)))
}

pub async fn ssh_key_delete(
    State(st): State<AppState>,
    auth: Auth,
    input: ClientInput,
) -> ApiResult<Response> {
    Validation::new(&input.data)
        .rules("fingerprint", "required|string")
        .run_sync()?;
    let fp = input.str("fingerprint").unwrap_or_default();
    let key: Option<UserSshKey> = sqlx::query_as("SELECT * FROM user_ssh_keys WHERE user_id = ? AND fingerprint = ? AND deleted_at IS NULL LIMIT 1").bind(auth.user.id).bind(&fp).fetch_optional(&st.db).await?;
    if let Some(k) = key {
        sqlx::query("UPDATE user_ssh_keys SET deleted_at = UTC_TIMESTAMP(), updated_at = UTC_TIMESTAMP() WHERE id = ?").bind(k.id).execute(&st.db).await?;
        account_activity(&auth, "user:ssh-key.delete")
            .subject(SSH_KEY_CLASS, k.id as u64)
            .prop("fingerprint", k.fingerprint)
            .log(&st)
            .await;
    }
    Ok(no_content())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ip_ranges() {
        for ok in [
            "127.0.0.1",
            "10.0.0.0/8",
            "::1",
            "2001:db8::/32",
            "10.0.0.1-10.0.0.9",
            "192.168.1.*",
        ] {
            assert!(valid_ip_range(ok), "{ok}");
        }
        for bad in ["nope", "10.0.0.0/33", "1.2.3", "", "10.0.0.1-::1"] {
            assert!(!valid_ip_range(bad), "{bad}");
        }
    }
}
