//! Server list, server view, websocket credentials, resources, activity,
//! console commands, power, startup and settings.

use std::time::{Duration, Instant};

use axum::extract::{OriginalUri, State};
use axum::response::Response;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use reqwest::Method;
use serde_json::{json, Value};

use super::common::*;
use super::transform;
use crate::api::application::rules::{Rule, Validation};
use crate::auth::Auth;
use crate::error::{ApiError, ApiResult};
use crate::fractal::list;
use crate::models::{Allocation, Egg, Server};
use crate::state::AppState;

const IPV4: &str = r"^(?:[0-9]{1,3}\.){3}[0-9]{1,3}(\:\d{1,5})?$";

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

pub async fn index(
    State(st): State<AppState>,
    auth: Auth,
    OriginalUri(uri): OriginalUri,
) -> ApiResult<Response> {
    let input = super::account::query_input_value(&uri);
    let q = query_map(&uri);
    let mut where_sql = String::from(" WHERE 1=1");
    let mut binds: Vec<String> = vec![];
    let mut join = String::new();
    let inc = includes(&input);
    // Not in Pterodactyl: whose servers these are, for admins only.
    let with_owner = auth.is_admin() && inc.iter().any(|i| i == "owner");
    if let Some(Value::Object(f)) = input.get("filter") {
        let allowed = ["uuid", "name", "description", "external_id", "*"];
        let unknown: Vec<&str> = f
            .keys()
            .map(|k| k.as_str())
            .filter(|k| !allowed.contains(k))
            .collect();
        if !unknown.is_empty() {
            return Err(err(
                400,
                "InvalidFilterQuery",
                format!(
                    "Requested filter(s) `{}` are not allowed. Allowed filter(s) are `{}`.",
                    unknown.join(", "),
                    allowed.join(", ")
                ),
            ));
        }
        for name in ["uuid", "name", "description", "external_id"] {
            let Some(raw) = f.get(name).and_then(crate::error::as_str) else {
                continue;
            };
            let vals: Vec<&str> = raw.split(',').filter(|v| !v.is_empty()).collect();
            if vals.is_empty() {
                continue;
            }
            let col = format!("servers.`{name}`");
            where_sql.push_str(&format!(
                " AND ({})",
                vals.iter()
                    .map(|_| format!("LOWER({col}) LIKE ?"))
                    .collect::<Vec<_>>()
                    .join(" OR ")
            ));
            for v in vals {
                binds.push(format!("%{}%", like_escape(&v.to_lowercase())));
            }
        }
        if let Some(v) = f
            .get("*")
            .and_then(crate::error::as_str)
            .filter(|v| !v.is_empty())
        {
            let ipv4 = regex::Regex::new(IPV4).unwrap();
            let port_only = regex::Regex::new(r"^:\d{1,5}$").unwrap();
            if ipv4.is_match(&v) || port_only.is_match(&v) {
                join = " JOIN allocations ON allocations.server_id = servers.id".into();
                if let Some(port) = v.strip_prefix(':') {
                    where_sql.push_str(" AND (allocations.port LIKE ?)");
                    binds.push(format!("{port}%"));
                } else {
                    let mut parts = v.splitn(2, ':');
                    let ip = parts.next().unwrap_or("").to_string();
                    match parts.next() {
                        Some(port) => {
                            where_sql
                                .push_str(" AND (allocations.ip = ? AND allocations.port LIKE ?)");
                            binds.push(ip);
                            binds.push(format!("{port}%"));
                        }
                        None => {
                            where_sql.push_str(" AND (allocations.ip = ?)");
                            binds.push(ip);
                        }
                    }
                }
            } else {
                where_sql.push_str(" AND (servers.uuid = ? OR servers.uuid LIKE ? OR servers.uuidShort = ? OR servers.external_id = ? OR LOWER(servers.name) LIKE ?");
                binds.push(v.clone());
                binds.push(format!("{v}%"));
                binds.push(v.clone());
                binds.push(v.clone());
                binds.push(format!("%{v}%"));
                if with_owner {
                    where_sql.push_str(" OR servers.owner_id IN (SELECT id FROM users WHERE LOWER(username) LIKE ? OR LOWER(email) LIKE ? OR LOWER(CONCAT_WS(' ', name_first, name_last)) LIKE ?)");
                    let owner = format!("%{}%", like_escape(&v.to_lowercase()));
                    binds.extend([owner.clone(), owner.clone(), owner]);
                }
                where_sql.push(')');
            }
        }
    }
    let accessible = super::list::ACCESSIBLE;
    let me = auth.user.id.to_string();
    match input.get("type").and_then(|v| v.as_str()) {
        Some("admin") | Some("admin-all") => {
            if !auth.is_admin() {
                where_sql.push_str(" AND 1 = 2");
            } else if input.get("type").and_then(|v| v.as_str()) == Some("admin") {
                where_sql.push_str(&format!(
                    " AND servers.id NOT IN (SELECT id FROM ({accessible}) acc)"
                ));
                binds.push(me.clone());
                binds.push(me);
            }
        }
        Some("owner") => {
            where_sql.push_str(" AND servers.owner_id = ?");
            binds.push(me);
        }
        _ => {
            where_sql.push_str(&format!(
                " AND servers.id IN (SELECT id FROM ({accessible}) acc)"
            ));
            binds.push(me.clone());
            binds.push(me);
        }
    }
    if let Some(sort) = input.get("arrange").and_then(|v| v.as_str()) {
        let closed = input.get("closed").and_then(|v| v.as_str());
        let page = (current_page(&q), per_page(&q, 50, 100));
        let from = format!("{join}{where_sql}");
        let found =
            super::list::arranged(&st, &auth, &from, &binds, sort, closed, with_owner, page)
                .await?;
        let mut data = transform::render_servers(&st, &auth, &found.servers, &inc).await?;
        if with_owner {
            add_owners(&st, &found.servers, &mut data).await?;
        }
        let mut out = paginate(
            &st,
            data,
            found.total,
            found.page,
            page.1,
            "/api/client",
            &uri,
        );
        out["meta"]["arrangement"] = found.meta;
        return Ok(ok(out));
    }
    let count_sql = format!("SELECT COUNT(DISTINCT servers.id) FROM servers{join}{where_sql}");
    let mut cq = sqlx::query_scalar::<_, i64>(&count_sql);
    for b in &binds {
        cq = cq.bind(b);
    }
    let total = cq.fetch_one(&st.db).await?;
    let per = per_page(&q, 50, 100);
    let page = current_page(&q);
    // With owners, each one's servers stay together: your own first, then by name.
    let order = if with_owner {
        format!("servers.owner_id <> {}, (SELECT username FROM users WHERE users.id = servers.owner_id), servers.owner_id, ", auth.user.id)
    } else {
        String::new()
    };
    let sql = format!("SELECT servers.* FROM servers{join}{where_sql} GROUP BY servers.id ORDER BY {order}servers.id LIMIT {} OFFSET {}", per.max(0), ((page - 1) * per).max(0));
    let mut sq = sqlx::query_as::<_, Server>(&sql);
    for b in &binds {
        sq = sq.bind(b);
    }
    let servers = sq.fetch_all(&st.db).await?;
    let mut data = transform::render_servers(&st, &auth, &servers, &inc).await?;
    if with_owner {
        add_owners(&st, &servers, &mut data).await?;
    }
    Ok(ok(paginate(
        &st,
        data,
        total,
        page,
        per,
        "/api/client",
        &uri,
    )))
}

/// `relationships.owner`, for admins.
async fn add_owners(st: &AppState, servers: &[Server], data: &mut [Value]) -> ApiResult<()> {
    if servers.is_empty() {
        return Ok(());
    }
    let marks = vec!["?"; servers.len()].join(",");
    let sql = format!(
        "SELECT id, uuid, username, email, name_first, name_last FROM users WHERE id IN ({marks})"
    );
    let mut oq =
        sqlx::query_as::<_, (u32, String, String, String, Option<String>, Option<String>)>(&sql);
    for s in servers {
        oq = oq.bind(s.owner_id);
    }
    let owners = oq.fetch_all(&st.db).await?;
    for (s, item) in servers.iter().zip(data.iter_mut()) {
        let Some(o) = owners.iter().find(|o| o.0 as u64 == s.owner_id as u64) else {
            continue;
        };
        let name = [o.4.as_deref(), o.5.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        item["attributes"]["relationships"]["owner"] = json!({
            "object": "user",
            "attributes": { "id": o.0, "uuid": o.1, "username": o.2, "email": o.3, "name": name },
        });
    }
    Ok(())
}

pub async fn permissions(_auth: Auth) -> ApiResult<Response> {
    Ok(ok(crate::permissions::system_permissions_json()))
}

pub async fn view(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    let inc = includes(&input.data);
    let mut out = transform::render_servers(
        &srv.state,
        &srv.auth,
        std::slice::from_ref(&srv.server),
        &inc,
    )
    .await?
    .remove(0);
    out["meta"] =
        json!({ "is_server_owner": srv.is_owner(), "user_permissions": srv.permissions() });
    if let Some(pages) = crate::extensions::pages(&srv.state, &srv.server).await {
        out["meta"]["extensions"] = pages;
    }
    Ok(ok(out))
}

pub async fn websocket(srv: Srv) -> ApiResult<Response> {
    resource_limit(&srv.state, &srv.server, "websocket")?;
    if !srv.can("websocket.connect") {
        return Err(http_forbidden(
            "You do not have permission to connect to this server's websocket.",
        ));
    }
    let permissions = srv.permissions();
    let mut node = srv.node.clone();
    if let Some(t) = &srv.transfer {
        if !permissions.iter().any(|p| p == "admin.websocket.transfer") {
            return Err(http_forbidden(
                "You do not have permission to view server transfer logs.",
            ));
        }
        if t.archived {
            node = crate::wings::node_by_id(&srv.state, t.new_node).await?;
        }
    }
    let token = crate::wings::node_token(&srv.state, &node)?;
    let address = crate::wings::node_url(&node);
    let jwt = crate::jwt::NodeJwt::new(
        &srv.state.config.app_url,
        &address,
        &format!("{}{}", srv.auth.user.id, srv.server.uuid),
        chrono::Duration::minutes(10),
    )
    .user(&srv.auth.user.uuid)
    .claim("server_uuid", json!(srv.server.uuid))
    .claim("permissions", json!(permissions))
    .scope("websocket")
    .sign(&token);
    let socket = address
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    Ok(ok(
        json!({ "data": { "token": jwt, "socket": format!("{socket}/api/servers/{}/ws", srv.server.uuid) } }),
    ))
}

static STATS: Lazy<DashMap<String, (Instant, Value)>> = Lazy::new(DashMap::new);

pub async fn resources(srv: Srv) -> ApiResult<Response> {
    let key = srv.server.uuid.clone();
    if let Some(e) = STATS.get(&key) {
        if e.0.elapsed() < Duration::from_secs(20) {
            return Ok(ok(transform::stats(&e.1)));
        }
    }
    let data = srv
        .daemon()
        .call_raw(
            Method::GET,
            &format!("/api/servers/{}", srv.server.uuid),
            None,
        )
        .await
        .map_err(|f| f.into_api(false))?;
    if STATS.len() > 10_000 {
        STATS.retain(|_, v| v.0.elapsed() < Duration::from_secs(20));
    }
    STATS.insert(key, (Instant::now(), data.clone()));
    Ok(ok(transform::stats(&data)))
}

/// Ribbon: the end of the console and the state right now, without a websocket.
pub async fn console(srv: Srv) -> ApiResult<Response> {
    if !srv.can("websocket.connect") {
        return Err(unauthorized());
    }
    let base = format!("/api/servers/{}", srv.server.uuid);
    let d = srv.daemon();
    let logs = format!("{base}/logs?size=100");
    let (state, log) = tokio::join!(
        d.call_raw(Method::GET, &base, None),
        d.call_raw(Method::GET, &logs, None)
    );
    let state = state.map_err(|f| f.into_api(false))?;
    // No log yet when the server was never started.
    let log = log.unwrap_or_default();
    Ok(ok(
        json!({ "state": state["state"], "lines": log["data"].as_array().cloned().unwrap_or_default() }),
    ))
}

pub async fn activity(srv: Srv, OriginalUri(uri): OriginalUri) -> ApiResult<Response> {
    srv.authorize("activity.read")?;
    let mut extra = String::new();
    let mut binds = vec![];
    if env_bool(&srv.state, "APP_ACTIVITY_HIDE_ADMIN", false) {
        let mut ids: Vec<u32> =
            sqlx::query_scalar("SELECT user_id FROM subusers WHERE server_id = ?")
                .bind(srv.server.id)
                .fetch_all(&srv.state.db)
                .await?;
        ids.push(srv.server.owner_id);
        extra = format!(
            " AND (u.id IS NULL OR u.root_admin = 0 OR u.id IN ({}))",
            transform::placeholders(ids.len())
        );
        binds = ids.iter().map(|i| i.to_string()).collect();
    }
    let path = format!("/api/client/servers/{}/activity", srv.server.uuid_short);
    let v = super::account::activity_list(
        &srv.state,
        &srv.auth,
        &uri,
        (crate::activity::SERVER_CLASS, srv.server.id as u64),
        &extra,
        binds,
        &path,
    )
    .await?;
    Ok(ok(v))
}

pub async fn command(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("control.console")?;
    Validation::new(&input.data)
        .rules("command", "required|string|min:1")
        .run_sync()?;
    let cmd = input.str("command").unwrap_or_default();
    let body = json!({ "commands": [cmd] });
    if let Err(f) = srv
        .daemon()
        .call_raw(
            Method::POST,
            &format!("/api/servers/{}/commands", srv.server.uuid),
            Some(&body),
        )
        .await
    {
        if f.status == Some(502) {
            return Err(err(
                502,
                "HttpException",
                "Server must be online in order to send commands.",
            ));
        }
        return Err(f.into_api(true));
    }
    srv.activity("server:console.command")
        .prop("command", cmd)
        .log(&srv.state)
        .await;
    Ok(no_content())
}

pub fn power_permission(signal: &str) -> Option<&'static str> {
    match signal.trim() {
        "start" => Some("control.start"),
        "stop" | "kill" => Some("control.stop"),
        "restart" => Some("control.restart"),
        _ => None,
    }
}

pub async fn power(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    let signal = input.str("signal").unwrap_or_default();
    srv.authorize(power_permission(&signal).unwrap_or("__invalid"))?;
    Validation::new(&input.data)
        .rules("signal", "required|string|in:start,stop,restart,kill")
        .run_sync()?;
    srv.daemon()
        .call(
            Method::POST,
            &format!("/api/servers/{}/power", srv.server.uuid),
            Some(&json!({ "action": signal })),
        )
        .await?;
    srv.activity(&format!("server:power.{}", signal.to_lowercase()))
        .log(&srv.state)
        .await;
    Ok(no_content())
}

// ---------------------------------------------------------------- startup

async fn primary_allocation(st: &AppState, server: &Server) -> ApiResult<Option<Allocation>> {
    Ok(sqlx::query_as("SELECT * FROM allocations WHERE id = ?")
        .bind(server.allocation_id)
        .fetch_optional(&st.db)
        .await?)
}

async fn egg_of(st: &AppState, server: &Server) -> ApiResult<Egg> {
    Ok(sqlx::query_as("SELECT * FROM eggs WHERE id = ?")
        .bind(server.egg_id)
        .fetch_one(&st.db)
        .await?)
}

pub async fn startup(srv: Srv) -> ApiResult<Response> {
    srv.authorize("startup.read")?;
    let st = &srv.state;
    let vars = transform::variables_for(st, &[srv.server.id])
        .await?
        .remove(&srv.server.id)
        .unwrap_or_default();
    let primary = primary_allocation(st, &srv.server).await?;
    let egg = egg_of(st, &srv.server).await?;
    let mut out = list(
        vars.iter()
            .filter(|v| v.user_viewable != 0)
            .map(transform::egg_variable)
            .collect(),
    );
    out["meta"] = json!({
        "startup_command": transform::startup_command(&srv.server, primary.as_ref(), &vars, false),
        "docker_images": egg.docker_images.map(|j| j.0).unwrap_or(Value::Null),
        "raw_startup_command": srv.server.startup,
    });
    // Ribbon only, and only when true: other servers answer like Pterodactyl.
    if crate::services::eggs::runs_code(&egg_of(st, &srv.server).await?) {
        out["meta"]["runs_code"] = json!(true);
    }
    if command_editable(&srv).await? {
        out["meta"]["startup_editable"] = json!(true);
        out["meta"]["default_startup_command"] = json!(egg_of(st, &srv.server).await?.startup);
    }
    Ok(ok(out))
}

/// `settings` key: who may change a server's startup command from the client
/// area, "off", "code" (language eggs only, the default) or "all".
pub const STARTUP_EDITING: &str = "ribbon:startup_editing";

async fn command_editable(srv: &Srv) -> ApiResult<bool> {
    let mode = crate::db::setting(&srv.state.db, STARTUP_EDITING).await?;
    Ok(match mode.as_deref().unwrap_or("code") {
        "all" => true,
        "code" => crate::services::eggs::runs_code(&egg_of(&srv.state, &srv.server).await?),
        _ => false,
    })
}

/// Ribbon: change the startup command; null goes back to the egg's.
pub async fn startup_command_update(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("startup.update")?;
    if !command_editable(&srv).await? {
        return Err(bad_request(
            "The startup command of this server can only be changed by an administrator.",
        ));
    }
    Validation::new(&input.data)
        .rules("startup", "present|nullable|string|max:4000")
        .run_sync()?;
    let st = &srv.state;
    let new = match input.str("startup").filter(|s| !s.trim().is_empty()) {
        // One line: it is passed to the container as a single command.
        Some(s) => s.lines().map(str::trim).collect::<Vec<_>>().join(" "),
        None => egg_of(st, &srv.server).await?.startup.unwrap_or_default(),
    };
    let old = srv.server.startup.clone();
    if new != old {
        sqlx::query("UPDATE servers SET startup = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
            .bind(&new)
            .bind(srv.server.id)
            .execute(&st.db)
            .await?;
        srv.activity("server:startup.command")
            .props(json!({ "old": old, "new": new }))
            .log(st)
            .await;
    }
    let mut server = srv.server.clone();
    server.startup = new;
    let vars = transform::variables_for(st, &[server.id])
        .await?
        .remove(&server.id)
        .unwrap_or_default();
    let primary = primary_allocation(st, &server).await?;
    Ok(ok(json!({
        "startup_command": transform::startup_command(&server, primary.as_ref(), &vars, false),
        "raw_startup_command": server.startup,
    })))
}

pub async fn startup_update(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("startup.update")?;
    Validation::new(&input.data)
        .rules("key", "required|string")
        .rules("value", "present")
        .run_sync()?;
    let st = &srv.state;
    let key = input.str("key").unwrap_or_default();
    let vars = transform::variables_for(st, &[srv.server.id])
        .await?
        .remove(&srv.server.id)
        .unwrap_or_default();
    let Some(var) = vars.iter().find(|v| v.env_variable == key).cloned() else {
        return Err(bad_request(
            "The environment variable you are trying to edit does not exist.",
        ));
    };
    if var.user_viewable == 0 {
        return Err(bad_request(
            "The environment variable you are trying to edit does not exist.",
        ));
    }
    if var.user_editable == 0 {
        return Err(bad_request(
            "The environment variable you are trying to edit is read-only.",
        ));
    }
    Validation::new(&input.data)
        .rules("value", var.rules.as_deref().unwrap_or(""))
        .run(&st.db)
        .await?;
    // The server variable model only takes strings (DataValidationException otherwise).
    if let Some(v) = input.get("value") {
        if !v.is_string() {
            return Err(ApiError::Internal(anyhow::anyhow!(
                "variable_value must be a string"
            )));
        }
    }
    let value: Option<String> = input.get("value").map(php_string);
    let existing: Option<u32> = sqlx::query_scalar(
        "SELECT id FROM server_variables WHERE server_id = ? AND variable_id = ? LIMIT 1",
    )
    .bind(srv.server.id)
    .bind(var.id)
    .fetch_optional(&st.db)
    .await?;
    match existing {
        Some(id) => {
            sqlx::query("UPDATE server_variables SET variable_value = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?").bind(value.clone().unwrap_or_default()).bind(id).execute(&st.db).await?;
        }
        None => {
            sqlx::query("INSERT INTO server_variables (server_id, variable_id, variable_value, created_at, updated_at) VALUES (?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())").bind(srv.server.id).bind(var.id).bind(value.clone().unwrap_or_default()).execute(&st.db).await?;
        }
    }
    let vars = transform::variables_for(st, &[srv.server.id])
        .await?
        .remove(&srv.server.id)
        .unwrap_or_default();
    let mut updated = vars
        .iter()
        .find(|v| v.id == var.id)
        .cloned()
        .unwrap_or(var.clone());
    updated.server_value = value.clone();
    let primary = primary_allocation(st, &srv.server).await?;
    let startup = transform::startup_command(&srv.server, primary.as_ref(), &vars, false);
    if var.server_value != value {
        srv.activity("server:startup.edit")
            .subject(crate::activity::EGG_VARIABLE_CLASS, var.id as u64)
            .props(json!({ "variable": updated.env_variable, "old": var.server_value, "new": value.clone().unwrap_or_default() }))
            .log(st)
            .await;
    }
    let mut out = transform::egg_variable(&updated);
    out["meta"] = json!({ "startup_command": startup, "raw_startup_command": srv.server.startup });
    Ok(ok(out))
}

pub fn php_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(true) => "1".into(),
        Value::Bool(false) => String::new(),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------- settings

pub async fn rename(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("settings.rename")?;
    Validation::new(&input.data)
        .rules("name", "required|string|min:1|max:191")
        .rules("description", "string|nullable")
        .run_sync()?;
    let name = input.str("name").unwrap_or_default();
    let description = if input.has("description") {
        input.get("description").map(php_string).unwrap_or_default()
    } else {
        srv.server.description.clone()
    };
    sqlx::query(
        "UPDATE servers SET name = ?, description = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?",
    )
    .bind(&name)
    .bind(&description)
    .bind(srv.server.id)
    .execute(&srv.state.db)
    .await?;
    if srv.server.name != name {
        srv.activity("server:settings.rename")
            .props(json!({ "old": srv.server.name, "new": name }))
            .log(&srv.state)
            .await;
    }
    if srv.server.description != description {
        srv.activity("server:settings.description")
            .props(json!({ "old": srv.server.description, "new": description }))
            .log(&srv.state)
            .await;
    }
    Ok(no_content())
}

pub async fn reinstall(srv: Srv) -> ApiResult<Response> {
    srv.authorize("settings.reinstall")?;
    crate::services::servers::reinstall(&srv.state, &srv.server).await?;
    srv.activity("server:reinstall").log(&srv.state).await;
    Ok(accepted())
}

pub async fn docker_image(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("startup.docker-image")?;
    let egg = egg_of(&srv.state, &srv.server).await?;
    let images: Vec<String> = match egg.docker_images.as_ref().map(|j| &j.0) {
        Some(Value::Object(o)) => o.values().filter_map(crate::error::as_str).collect(),
        Some(Value::Array(a)) => a.iter().filter_map(crate::error::as_str).collect(),
        _ => vec![],
    };
    let allowed = images.clone();
    Validation::new(&input.data)
        .rules(
            "docker_image",
            r"required|string|max:191|regex:/^[\w#\.\/\- ]*\|?~?[\w\.\/\-:@ ]*$/",
        )
        .rule_list(
            "docker_image",
            vec![Rule::Custom {
                name: "in",
                check: Box::new(move |v: &Value| {
                    crate::error::as_str(v)
                        .map(|s| allowed.contains(&s))
                        .unwrap_or(false)
                }),
                message: "The selected :attribute is invalid.".into(),
            }],
        )
        .run_sync()?;
    if !images.contains(&srv.server.image) {
        return Err(bad_request("This server's Docker image has been manually set by an administrator and cannot be updated."));
    }
    let new = input.str("docker_image").unwrap_or_default();
    sqlx::query("UPDATE servers SET image = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(&new)
        .bind(srv.server.id)
        .execute(&srv.state.db)
        .await?;
    if srv.server.image != new {
        srv.activity("server:startup.image")
            .props(json!({ "old": srv.server.image, "new": new }))
            .log(&srv.state)
            .await;
    }
    Ok(no_content())
}
