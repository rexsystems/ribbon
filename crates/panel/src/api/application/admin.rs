//! Ribbon additions to the Application API (Pterodactyl only offers these in
//! its server-rendered admin pages): overview, settings, application API keys,
//! database hosts, mounts and server mounts.

use axum::extract::{Path, State};
use axum::response::Response;
use serde_json::{json, Value};

use super::common::*;
use super::rules::{Rule, Validation};
use super::transform::{one, render_db_hosts, render_mounts, Inc};
use crate::api::client::servers::STARTUP_EDITING;
use crate::auth::{AppResource, Auth, KEY_TYPE_APPLICATION};
use crate::db::{set_setting, setting};
use crate::error::{as_bool, as_i64, ApiError, ApiResult};
use crate::fractal::{item, list, ts, ListQuery};
use crate::models::{ApiKey, DatabaseHost, Mount};
use crate::services::server_config::EULA_SETTING;
use crate::state::AppState;

// ---------- overview ----------

pub async fn overview(State(st): State<AppState>, auth: Auth) -> ApiResult<Response> {
    admin_only(&auth)?;
    let row: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM users), (SELECT COUNT(*) FROM servers), (SELECT COUNT(*) FROM nodes), (SELECT COUNT(*) FROM locations), (SELECT COUNT(*) FROM nests), (SELECT COUNT(*) FROM eggs)",
    )
    .fetch_one(&st.db)
    .await?;
    Ok(ok(json!({
        "version": ribbon_updater::VERSION,
        "counts": { "users": row.0, "servers": row.1, "nodes": row.2, "locations": row.3, "nests": row.4, "eggs": row.5 },
    })))
}

// ---------- updates ----------

async fn update_body(st: &AppState, check: Option<ribbon_updater::Check>) -> Value {
    let (self_update, reason) = crate::update::self_update(st);
    let check = check.or_else(|| st.updates.last.read().clone());
    json!({
        "current": ribbon_updater::VERSION,
        "commit": ribbon_updater::COMMIT,
        "arch": ribbon_updater::arch(),
        "repository": crate::update::repo(st),
        "check": check,
        "self_update": { "available": self_update, "reason": reason },
        "commands": { "panel": "ribbon update", "wings": "ribbon-wings update" },
        "status": crate::update::status(st),
    })
}

pub async fn update_get(State(st): State<AppState>, auth: Auth) -> ApiResult<Response> {
    admin_only(&auth)?;
    Ok(ok(update_body(&st, None).await))
}

pub async fn update_check(State(st): State<AppState>, auth: Auth) -> ApiResult<Response> {
    admin_only(&auth)?;
    let c = crate::update::check_now(&st).await;
    Ok(ok(update_body(&st, Some(c)).await))
}

/// Starts a one-click update. Only signed-in root admins can do this, not API keys.
pub async fn update_start(
    State(st): State<AppState>,
    auth: Auth,
    body: Option<axum::Json<Value>>,
) -> ApiResult<Response> {
    admin_only(&auth)?;
    if auth.api_key().is_some() {
        return Err(ApiError::forbidden_msg(
            "Updates can only be started by a signed-in administrator.",
        ));
    }
    let (available, reason) = crate::update::self_update(&st);
    if !available {
        return Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "DisplayException",
            format!("{reason} Run `ribbon update` as root on the panel's machine."),
        ));
    }
    if let Some(s) = crate::update::status(&st) {
        let recent = s
            .updated_at
            .map(|t| chrono::Utc::now() - t < chrono::Duration::minutes(10))
            .unwrap_or(false);
        if recent && matches!(s.state.as_str(), "queued" | "running") {
            return Err(ApiError::new(
                axum::http::StatusCode::CONFLICT,
                "DisplayException",
                "An update is already running.",
            ));
        }
    }
    let version = body
        .as_ref()
        .and_then(|b| b.get("version"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(String::from);
    if let Some(v) = &version {
        if ribbon_updater::parse_version(v).is_none() {
            return Err(ApiError::new(
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                "DisplayException",
                "The version must look like v0.1.4.",
            ));
        }
    }
    crate::update::request(&st, version.as_deref()).map_err(ApiError::Internal)?;
    crate::activity::Activity::new("admin:panel.update")
        .by(&auth)
        .prop("version", json!(version))
        .log(&st)
        .await;
    Ok(ok(update_body(&st, None).await))
}

// ---------- settings ----------

fn env_or(st: &AppState, key: &str, def: &str) -> String {
    st.config
        .raw
        .get(key)
        .cloned()
        .unwrap_or_else(|| def.to_string())
}

fn truthy_str(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "true" | "(true)" | "1" | "on" | "yes"
    )
}

async fn read_settings(st: &AppState) -> ApiResult<Value> {
    let get = |k: &'static str| async move { setting(&st.db, k).await };
    let alloc_enabled = get("pterodactyl:client_features:allocations:enabled")
        .await?
        .unwrap_or_else(|| env_or(st, "PTERODACTYL_CLIENT_ALLOCATIONS_ENABLED", "false"));
    let start = get("pterodactyl:client_features:allocations:range_start")
        .await?
        .or_else(|| {
            st.config
                .raw
                .get("PTERODACTYL_CLIENT_ALLOCATIONS_RANGE_START")
                .cloned()
        });
    let end = get("pterodactyl:client_features:allocations:range_end")
        .await?
        .or_else(|| {
            st.config
                .raw
                .get("PTERODACTYL_CLIENT_ALLOCATIONS_RANGE_END")
                .cloned()
        });
    let num = |s: Option<String>| s.and_then(|v| v.trim().parse::<i64>().ok());
    Ok(json!({
        "app_name": get("app:name").await?.unwrap_or_else(|| st.config.app_name.clone()),
        "locale": get("app:locale").await?.unwrap_or_else(|| env_or(st, "APP_LOCALE", "en")),
        "require_2fa": get("pterodactyl:auth:2fa_required").await?.unwrap_or_else(|| env_or(st, "APP_2FA_REQUIRED", "0")).trim().parse::<i64>().unwrap_or(0),
        "recaptcha_enabled": truthy_str(&get("recaptcha:enabled").await?.unwrap_or_else(|| env_or(st, "RECAPTCHA_ENABLED", "false"))),
        "recaptcha_site_key": get("recaptcha:website_key").await?.unwrap_or_else(|| env_or(st, "RECAPTCHA_WEBSITE_KEY", "")),
        "mail_from_address": get("mail:from:address").await?.unwrap_or_else(|| st.config.mail.from_address.clone()),
        "mail_from_name": get("mail:from:name").await?.unwrap_or_else(|| st.config.mail.from_name.clone()),
        "mail_host": get("mail:mailers:smtp:host").await?.unwrap_or_else(|| st.config.mail.host.clone()),
        "mail_port": num(get("mail:mailers:smtp:port").await?).unwrap_or(st.config.mail.port as i64),
        "mail_encryption": get("mail:mailers:smtp:encryption").await?.unwrap_or_else(|| st.config.mail.encryption.clone()),
        "mail_username": get("mail:mailers:smtp:username").await?.unwrap_or_else(|| st.config.mail.username.clone()),
        "mail_driver": st.config.mail.mailer,
        "startup_editing": get(STARTUP_EDITING).await?.unwrap_or_else(|| "code".into()),
        "eula_auto_accept": get(EULA_SETTING).await?.as_deref() == Some("true"),
        "allocation_auto_enabled": truthy_str(&alloc_enabled),
        "client_allocations_enabled": truthy_str(&alloc_enabled),
        "allocation_auto_start": num(start),
        "allocation_auto_end": num(end),
    }))
}

pub async fn settings_get(State(st): State<AppState>, auth: Auth) -> ApiResult<Response> {
    admin_only(&auth)?;
    Ok(ok(item("settings", read_settings(&st).await?)))
}

pub async fn settings_update(
    State(st): State<AppState>,
    auth: Auth,
    Input(body): Input,
) -> ApiResult<Response> {
    admin_only(&auth)?;
    if auth
        .api_key()
        .map(|k| k.key_type == KEY_TYPE_APPLICATION && k.r_users & 2 == 0)
        .unwrap_or(false)
    {
        return Err(ApiError::forbidden());
    }
    Validation::new(&body)
        .rules("app_name", "sometimes|required|string|max:191")
        .rule_list(
            "locale",
            vec![
                "sometimes".into(),
                "required".into(),
                "string".into(),
                Rule::Text(format!("in:{}", super::users::LANGUAGES.join(","))),
            ],
        )
        .rules("require_2fa", "sometimes|required|integer|in:0,1,2")
        .rules("recaptcha_enabled", "sometimes|boolean")
        .rules("recaptcha_site_key", "sometimes|nullable|string|max:191")
        .rules("recaptcha_secret_key", "sometimes|nullable|string|max:191")
        .rules("mail_from_address", "sometimes|nullable|string|email")
        .rules("mail_from_name", "sometimes|nullable|string|max:191")
        .rules("mail_host", "sometimes|nullable|string")
        .rules("mail_port", "sometimes|nullable|integer|between:1,65535")
        .rules("mail_encryption", "sometimes|nullable|in:tls,ssl")
        .rules("mail_username", "sometimes|nullable|string|max:191")
        .rules("mail_password", "sometimes|nullable|string|max:191")
        .rules("eula_auto_accept", "sometimes|boolean")
        .rules("startup_editing", "sometimes|required|in:off,code,all")
        .rules("allocation_auto_enabled", "sometimes|boolean")
        .rules("client_allocations_enabled", "sometimes|boolean")
        .rules(
            "allocation_auto_start",
            "sometimes|nullable|integer|between:1024,65535",
        )
        .rules(
            "allocation_auto_end",
            "sometimes|nullable|integer|between:1024,65535|gt:allocation_auto_start",
        )
        .attribute("app_name", "Company Name")
        .attribute("require_2fa", "Require 2-Factor Authentication")
        .attribute("locale", "Default Language")
        .attribute("allocation_auto_start", "Starting Port")
        .attribute("allocation_auto_end", "Ending Port")
        .run(&st.db)
        .await?;
    let bool_s = |v: &Value| {
        if as_bool(v).unwrap_or(false) {
            "true"
        } else {
            "false"
        }
        .to_string()
    };
    let plain = |v: &Value| crate::error::as_str(v).unwrap_or_default();
    let mut writes: Vec<(&str, String)> = vec![];
    let map: &[(&str, &str, u8)] = &[
        ("app_name", "app:name", 0),
        ("locale", "app:locale", 0),
        ("require_2fa", "pterodactyl:auth:2fa_required", 0),
        ("recaptcha_enabled", "recaptcha:enabled", 1),
        ("recaptcha_site_key", "recaptcha:website_key", 0),
        ("recaptcha_secret_key", "recaptcha:secret_key", 0),
        ("mail_from_address", "mail:from:address", 0),
        ("mail_from_name", "mail:from:name", 0),
        ("mail_host", "mail:mailers:smtp:host", 0),
        ("mail_port", "mail:mailers:smtp:port", 0),
        ("mail_encryption", "mail:mailers:smtp:encryption", 0),
        ("mail_username", "mail:mailers:smtp:username", 0),
        ("mail_password", "mail:mailers:smtp:password", 2),
        ("eula_auto_accept", EULA_SETTING, 1),
        ("startup_editing", STARTUP_EDITING, 0),
        (
            "client_allocations_enabled",
            "pterodactyl:client_features:allocations:enabled",
            1,
        ),
        (
            "allocation_auto_enabled",
            "pterodactyl:client_features:allocations:enabled",
            1,
        ),
        (
            "allocation_auto_start",
            "pterodactyl:client_features:allocations:range_start",
            0,
        ),
        (
            "allocation_auto_end",
            "pterodactyl:client_features:allocations:range_end",
            0,
        ),
    ];
    for (field, key, kind) in map {
        let Some(v) = body.get(*field) else { continue };
        let value = match kind {
            1 => bool_s(v),
            2 => {
                // Only the SMTP password is stored encrypted (SettingsServiceProvider).
                let p = plain(v);
                if p.is_empty() {
                    continue;
                }
                st.enc.encrypt(&p)
            }
            _ => plain(v),
        };
        writes.push((key, value));
    }
    for (k, v) in writes {
        set_setting(&st.db, k, Some(&v)).await?;
    }
    Ok(ok(item("settings", read_settings(&st).await?)))
}

// ---------- application API keys ----------

const RESOURCES: &[&str] = &[
    "r_servers",
    "r_nodes",
    "r_allocations",
    "r_users",
    "r_locations",
    "r_nests",
    "r_eggs",
    "r_database_hosts",
    "r_server_databases",
];

fn key_attrs(k: &ApiKey) -> Value {
    let ips: Value = k
        .allowed_ips
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(json!([]));
    json!({
        "identifier": k.identifier, "description": k.memo, "memo": k.memo, "allowed_ips": ips,
        "r_servers": k.r_servers, "r_nodes": k.r_nodes, "r_allocations": k.r_allocations, "r_users": k.r_users, "r_locations": k.r_locations,
        "r_nests": k.r_nests, "r_eggs": k.r_eggs, "r_database_hosts": k.r_database_hosts, "r_server_databases": k.r_server_databases,
        "last_used_at": ts(&k.last_used_at), "created_at": ts(&k.created_at), "updated_at": ts(&k.updated_at),
    })
}

fn keys_allowed(auth: &Auth) -> ApiResult<()> {
    admin_only(auth)?;
    // Application keys can't mint more keys.
    if auth
        .api_key()
        .map(|k| k.key_type == KEY_TYPE_APPLICATION)
        .unwrap_or(false)
    {
        return Err(ApiError::forbidden());
    }
    Ok(())
}

pub async fn keys_index(State(st): State<AppState>, auth: Auth) -> ApiResult<Response> {
    keys_allowed(&auth)?;
    let keys: Vec<ApiKey> =
        sqlx::query_as("SELECT * FROM api_keys WHERE key_type = ? AND user_id = ? ORDER BY id")
            .bind(KEY_TYPE_APPLICATION)
            .bind(auth.user.id)
            .fetch_all(&st.db)
            .await?;
    Ok(ok(list(
        keys.iter().map(|k| item("api_key", key_attrs(k))).collect(),
    )))
}

pub async fn keys_store(
    State(st): State<AppState>,
    auth: Auth,
    Input(body): Input,
) -> ApiResult<Response> {
    keys_allowed(&auth)?;
    // `description` is accepted as an alias of `memo`.
    let mut body = body;
    if body.get("memo").is_none() && body.get("description").is_some() {
        body["memo"] = body["description"].clone();
    }
    let mut v = Validation::new(&body)
        .rules("memo", "required|nullable|string|max:500")
        .rules("allowed_ips", "nullable|array")
        .rules("allowed_ips.*", "string")
        .attribute("memo", "Description");
    for r in RESOURCES {
        v = v.rules(r, "integer|min:0|max:3");
    }
    v.run(&st.db).await?;
    let ips: Vec<String> = body
        .get("allowed_ips")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    for ip in &ips {
        if ip.parse::<std::net::IpAddr>().is_err() && ip.parse::<ipnet::IpNet>().is_err() {
            return Err(display_err(
                "DisplayException",
                format!("The IP address \"{ip}\" is not a valid IP address or CIDR range."),
            ));
        }
    }
    let identifier = format!("ptla_{}", crate::crypto::random_string(11));
    let token = crate::crypto::random_string(32);
    let perm = |k: &str| body.get(k).and_then(as_i64).unwrap_or(0).clamp(0, 3) as u8;
    sqlx::query(
        "INSERT INTO api_keys (user_id, key_type, identifier, token, allowed_ips, memo, r_servers, r_nodes, r_allocations, r_users, r_locations, r_nests, r_eggs, r_database_hosts, r_server_databases, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(auth.user.id)
    .bind(KEY_TYPE_APPLICATION)
    .bind(&identifier)
    .bind(st.enc.encrypt(&token))
    .bind(serde_json::to_string(&ips).unwrap())
    .bind(body.get("memo").and_then(|v| v.as_str()))
    .bind(perm("r_servers"))
    .bind(perm("r_nodes"))
    .bind(perm("r_allocations"))
    .bind(perm("r_users"))
    .bind(perm("r_locations"))
    .bind(perm("r_nests"))
    .bind(perm("r_eggs"))
    .bind(perm("r_database_hosts"))
    .bind(perm("r_server_databases"))
    .execute(&st.db)
    .await?;
    let key: ApiKey = sqlx::query_as("SELECT * FROM api_keys WHERE identifier = ?")
        .bind(&identifier)
        .fetch_one(&st.db)
        .await?;
    let mut out = item("api_key", key_attrs(&key));
    out["meta"] = json!({ "secret_token": format!("{identifier}{token}") });
    Ok(created(out))
}

pub async fn keys_delete(
    State(st): State<AppState>,
    auth: Auth,
    Path(identifier): Path<String>,
) -> ApiResult<Response> {
    keys_allowed(&auth)?;
    let res =
        sqlx::query("DELETE FROM api_keys WHERE key_type = ? AND identifier = ? AND user_id = ?")
            .bind(KEY_TYPE_APPLICATION)
            .bind(&identifier)
            .bind(auth.user.id)
            .execute(&st.db)
            .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found());
    }
    Ok(no_content())
}

// ---------- database hosts ----------

async fn find_host(st: &AppState, id: &str) -> ApiResult<DatabaseHost> {
    let id = parse_id(id)?;
    sqlx::query_as("SELECT * FROM database_hosts WHERE id = ?")
        .bind(id)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn hosts_index(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
) -> ApiResult<Response> {
    acl(&auth, AppResource::DatabaseHosts, false)?;
    let (page, per_page) = page_params(&q)?;
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM database_hosts")
        .fetch_one(&st.db)
        .await?;
    let rows: Vec<DatabaseHost> = sqlx::query_as(&format!(
        "SELECT * FROM database_hosts ORDER BY id LIMIT {per_page} OFFSET {}",
        (page - 1) * per_page
    ))
    .fetch_all(&st.db)
    .await?;
    let data = render_db_hosts(&st, &auth, rows, Inc::new(&q.include)).await?;
    Ok(ok(paginate(
        data,
        total as u64,
        page,
        per_page,
        &st.url("/api/application/database-hosts"),
    )))
}

pub async fn hosts_view(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let host = find_host(&st, &id).await?;
    acl(&auth, AppResource::DatabaseHosts, false)?;
    Ok(ok(one(render_db_hosts(
        &st,
        &auth,
        vec![host],
        Inc::new(&q.include),
    ))
    .await?))
}

fn host_validation(body: &Value, creating: bool) -> Validation<'_> {
    let req = if creating {
        "required"
    } else {
        "sometimes|required"
    };
    Validation::new(body)
        .rules("name", &format!("{req}|string|max:191"))
        .rules("host", &format!("{req}|string|regex:/^[\\w\\-\\.]+$/"))
        .rules("port", &format!("{req}|numeric|between:1,65535"))
        .rules("username", &format!("{req}|string|max:32"))
        .rules(
            "password",
            if creating {
                "required|string"
            } else {
                "nullable|string"
            },
        )
        .rule_list(
            "node_id",
            vec![
                "sometimes".into(),
                "nullable".into(),
                "integer".into(),
                Rule::Exists {
                    table: "nodes",
                    column: "id".into(),
                    extra: None,
                },
            ],
        )
}

async fn test_host(st: &AppState, host: &DatabaseHost) -> ApiResult<()> {
    let mut conn = crate::services::databases::connect_host(st, host).await.map_err(|e| display_err("DisplayException", format!("There was an error while trying to connect to the host or while executing a query: {e:#}")))?;
    sqlx::Executor::execute(&mut conn, "SELECT 1 FROM dual").await.map_err(|e| display_err("DisplayException", format!("There was an error while trying to connect to the host or while executing a query: {e}")))?;
    Ok(())
}

pub async fn hosts_store(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Input(body): Input,
) -> ApiResult<Response> {
    acl(&auth, AppResource::DatabaseHosts, true)?;
    host_validation(&body, true).run(&st.db).await?;
    let mut host = DatabaseHost {
        id: 0,
        name: body["name"].as_str().unwrap_or_default().into(),
        host: body["host"].as_str().unwrap_or_default().into(),
        port: as_i64(&body["port"]).unwrap_or(3306) as u32,
        username: body["username"].as_str().unwrap_or_default().into(),
        password: st
            .enc
            .encrypt(body["password"].as_str().unwrap_or_default()),
        max_databases: None,
        node_id: body.get("node_id").and_then(as_i64).map(|n| n as u32),
        created_at: None,
        updated_at: None,
    };
    test_host(&st, &host).await?;
    let res = sqlx::query("INSERT INTO database_hosts (name, host, port, username, password, max_databases, node_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, NULL, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
        .bind(&host.name)
        .bind(&host.host)
        .bind(host.port)
        .bind(&host.username)
        .bind(&host.password)
        .bind(host.node_id)
        .execute(&st.db)
        .await?;
    host = find_host(&st, &res.last_insert_id().to_string()).await?;
    Ok(created(
        one(render_db_hosts(
            &st,
            &auth,
            vec![host],
            Inc::new(&includes(&q, &body)),
        ))
        .await?,
    ))
}

pub async fn hosts_update(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let mut host = find_host(&st, &id).await?;
    acl(&auth, AppResource::DatabaseHosts, true)?;
    host_validation(&body, false).run(&st.db).await?;
    if let Some(v) = body.get("name").and_then(|v| v.as_str()) {
        host.name = v.into();
    }
    if let Some(v) = body.get("host").and_then(|v| v.as_str()) {
        host.host = v.into();
    }
    if let Some(v) = body.get("port").and_then(as_i64) {
        host.port = v as u32;
    }
    if let Some(v) = body.get("username").and_then(|v| v.as_str()) {
        host.username = v.into();
    }
    if let Some(v) = body
        .get("password")
        .and_then(|v| v.as_str())
        .filter(|p| !p.is_empty())
    {
        host.password = st.enc.encrypt(v);
    }
    if body.get("node_id").is_some() {
        host.node_id = body.get("node_id").and_then(as_i64).map(|n| n as u32);
    }
    test_host(&st, &host).await?;
    sqlx::query("UPDATE database_hosts SET name = ?, host = ?, port = ?, username = ?, password = ?, node_id = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(&host.name)
        .bind(&host.host)
        .bind(host.port)
        .bind(&host.username)
        .bind(&host.password)
        .bind(host.node_id)
        .bind(host.id)
        .execute(&st.db)
        .await?;
    let host = find_host(&st, &id).await?;
    Ok(ok(one(render_db_hosts(
        &st,
        &auth,
        vec![host],
        Inc::new(&includes(&q, &body)),
    ))
    .await?))
}

pub async fn hosts_delete(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let host = find_host(&st, &id).await?;
    acl(&auth, AppResource::DatabaseHosts, true)?;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM `databases` WHERE database_host_id = ?")
        .bind(host.id)
        .fetch_one(&st.db)
        .await?;
    if n > 0 {
        return Err(display_err(
            "HasActiveServersException",
            "Cannot delete a database host server that has active databases linked to it.",
        ));
    }
    sqlx::query("DELETE FROM database_hosts WHERE id = ?")
        .bind(host.id)
        .execute(&st.db)
        .await?;
    Ok(no_content())
}

// ---------- mounts ----------

const INVALID_SOURCES: &str = "/etc/pterodactyl,/var/lib/pterodactyl/volumes,/srv/daemon-data,/etc/ribbon-wings,/var/lib/ribbon-wings/volumes";
const INVALID_TARGETS: &str = "/home/container";

async fn find_mount(st: &AppState, id: &str) -> ApiResult<Mount> {
    let id = parse_id(id)?;
    sqlx::query_as("SELECT * FROM mounts WHERE id = ?")
        .bind(id)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn mounts_index(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
) -> ApiResult<Response> {
    acl(&auth, AppResource::Nodes, false)?;
    let (page, per_page) = page_params(&q)?;
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mounts")
        .fetch_one(&st.db)
        .await?;
    let rows: Vec<Mount> = sqlx::query_as(&format!(
        "SELECT * FROM mounts ORDER BY id LIMIT {per_page} OFFSET {}",
        (page - 1) * per_page
    ))
    .fetch_all(&st.db)
    .await?;
    let data = render_mounts(&st, &auth, rows, Inc::new(&q.include)).await?;
    Ok(ok(paginate(
        data,
        total as u64,
        page,
        per_page,
        &st.url("/api/application/mounts"),
    )))
}

pub async fn mounts_view(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let m = find_mount(&st, &id).await?;
    acl(&auth, AppResource::Nodes, false)?;
    Ok(ok(one(render_mounts(
        &st,
        &auth,
        vec![m],
        Inc::new(&q.include),
    ))
    .await?))
}

fn mount_validation(body: &Value, ignore: Option<u32>, creating: bool) -> Validation<'_> {
    let req = if creating {
        "required"
    } else {
        "sometimes|required"
    };
    Validation::new(body)
        .rule_list(
            "name",
            vec![
                Rule::Text(req.into()),
                "string".into(),
                "min:2".into(),
                "max:64".into(),
                Rule::Unique {
                    table: "mounts",
                    column: "name".into(),
                    ignore: ignore.map(|i| ("id".into(), i as u64)),
                    wheres: vec![],
                },
            ],
        )
        .rules("description", "nullable|string|max:191")
        .rules("source", &format!("{req}|string|not_in:{INVALID_SOURCES}"))
        .rules("target", &format!("{req}|string|not_in:{INVALID_TARGETS}"))
        .rules("read_only", "sometimes|boolean")
        .rules("user_mountable", "sometimes|boolean")
}

pub async fn mounts_store(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Input(body): Input,
) -> ApiResult<Response> {
    acl(&auth, AppResource::Nodes, true)?;
    mount_validation(&body, None, true).run(&st.db).await?;
    let b = |k: &str| body.get(k).and_then(as_bool).unwrap_or(false) as u8;
    let res = sqlx::query("INSERT INTO mounts (uuid, name, description, source, target, read_only, user_mountable) VALUES (?, ?, ?, ?, ?, ?, ?)")
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(body["name"].as_str())
        .bind(body.get("description").and_then(|v| v.as_str()))
        .bind(body["source"].as_str())
        .bind(body["target"].as_str())
        .bind(b("read_only"))
        .bind(b("user_mountable"))
        .execute(&st.db)
        .await?;
    let m = find_mount(&st, &res.last_insert_id().to_string()).await?;
    Ok(created(
        one(render_mounts(
            &st,
            &auth,
            vec![m],
            Inc::new(&includes(&q, &body)),
        ))
        .await?,
    ))
}

pub async fn mounts_update(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let m = find_mount(&st, &id).await?;
    acl(&auth, AppResource::Nodes, true)?;
    mount_validation(&body, Some(m.id), false)
        .run(&st.db)
        .await?;
    let s = |k: &str, cur: &str| {
        body.get(k)
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| cur.to_string())
    };
    let desc = if body.get("description").is_some() {
        body["description"].as_str().map(String::from)
    } else {
        m.description.clone()
    };
    let b = |k: &str, cur: u8| {
        body.get(k)
            .and_then(as_bool)
            .map(|x| x as u8)
            .unwrap_or(cur)
    };
    sqlx::query("UPDATE mounts SET name = ?, description = ?, source = ?, target = ?, read_only = ?, user_mountable = ? WHERE id = ?")
        .bind(s("name", &m.name))
        .bind(desc)
        .bind(s("source", &m.source))
        .bind(s("target", &m.target))
        .bind(b("read_only", m.read_only))
        .bind(b("user_mountable", m.user_mountable))
        .bind(m.id)
        .execute(&st.db)
        .await?;
    let m = find_mount(&st, &id).await?;
    Ok(ok(one(render_mounts(
        &st,
        &auth,
        vec![m],
        Inc::new(&includes(&q, &body)),
    ))
    .await?))
}

pub async fn mounts_delete(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let m = find_mount(&st, &id).await?;
    acl(&auth, AppResource::Nodes, true)?;
    sqlx::query("DELETE FROM mounts WHERE id = ?")
        .bind(m.id)
        .execute(&st.db)
        .await?;
    Ok(no_content())
}

async fn link(
    st: &AppState,
    auth: &Auth,
    id: &str,
    body: &Value,
    kind: &str,
    attach: bool,
) -> ApiResult<Response> {
    let m = find_mount(st, id).await?;
    acl(auth, AppResource::Nodes, true)?;
    let (field, table, link_table, col) = if kind == "eggs" {
        ("eggs", "eggs", "egg_mount", "egg_id")
    } else {
        ("nodes", "nodes", "mount_node", "node_id")
    };
    let ids: Vec<u32> = match body.get(field) {
        Some(Value::Array(a)) => a.iter().filter_map(as_i64).map(|i| i as u32).collect(),
        Some(v) => as_i64(v).map(|i| vec![i as u32]).unwrap_or_default(),
        None => vec![],
    };
    if attach {
        let tbl: &'static str = if table == "eggs" { "eggs" } else { "nodes" };
        Validation::new(body)
            .rule_list(
                field,
                vec![
                    "required".into(),
                    Rule::Exists {
                        table: tbl,
                        column: "id".into(),
                        extra: None,
                    },
                ],
            )
            .run(&st.db)
            .await?;
        for i in &ids {
            sqlx::query(&format!(
                "INSERT IGNORE INTO {link_table} ({col}, mount_id) VALUES (?, ?)"
            ))
            .bind(i)
            .bind(m.id)
            .execute(&st.db)
            .await?;
        }
    } else {
        for i in &ids {
            sqlx::query(&format!(
                "DELETE FROM {link_table} WHERE {col} = ? AND mount_id = ?"
            ))
            .bind(i)
            .bind(m.id)
            .execute(&st.db)
            .await?;
        }
    }
    Ok(no_content())
}

pub async fn mounts_add_eggs(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    link(&st, &auth, &id, &body, "eggs", true).await
}
pub async fn mounts_remove_eggs(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    link(&st, &auth, &id, &body, "eggs", false).await
}
pub async fn mounts_add_nodes(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    link(&st, &auth, &id, &body, "nodes", true).await
}
pub async fn mounts_remove_nodes(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    link(&st, &auth, &id, &body, "nodes", false).await
}
pub async fn mounts_remove_egg(
    State(st): State<AppState>,
    auth: Auth,
    Path((id, egg)): Path<(String, String)>,
) -> ApiResult<Response> {
    link(
        &st,
        &auth,
        &id,
        &json!({ "eggs": [parse_id(&egg)?] }),
        "eggs",
        false,
    )
    .await
}
pub async fn mounts_remove_node(
    State(st): State<AppState>,
    auth: Auth,
    Path((id, node)): Path<(String, String)>,
) -> ApiResult<Response> {
    link(
        &st,
        &auth,
        &id,
        &json!({ "nodes": [parse_id(&node)?] }),
        "nodes",
        false,
    )
    .await
}

// ---------- server mounts ----------

pub async fn server_mount_add(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let server = super::servers::find(&st, &id).await?;
    acl(&auth, AppResource::Servers, true)?;
    Validation::new(&body)
        .rule_list(
            "mount_id",
            vec![
                "required".into(),
                "integer".into(),
                Rule::Exists {
                    table: "mounts",
                    column: "id".into(),
                    extra: None,
                },
            ],
        )
        .run(&st.db)
        .await?;
    sqlx::query("INSERT IGNORE INTO mount_server (server_id, mount_id) VALUES (?, ?)")
        .bind(server.id)
        .bind(as_i64(&body["mount_id"]))
        .execute(&st.db)
        .await?;
    Ok(no_content())
}

pub async fn server_mount_remove(
    State(st): State<AppState>,
    auth: Auth,
    Path((id, mount)): Path<(String, String)>,
) -> ApiResult<Response> {
    let server = super::servers::find(&st, &id).await?;
    let mount = find_mount(&st, &mount).await?;
    acl(&auth, AppResource::Servers, true)?;
    sqlx::query("DELETE FROM mount_server WHERE server_id = ? AND mount_id = ?")
        .bind(server.id)
        .bind(mount.id)
        .execute(&st.db)
        .await?;
    Ok(no_content())
}
