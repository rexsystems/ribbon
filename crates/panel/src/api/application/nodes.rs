//! `/api/application/nodes` and node allocations.

use std::collections::HashMap;

use axum::extract::{OriginalUri, Path, State};
use axum::response::Response;
use serde_json::{json, Value};

use super::common::*;
use super::rules::{Rule, Validation};
use super::transform::{one, render_allocations, render_nodes, Inc};
use crate::auth::{AppResource, Auth};
use crate::error::{as_bool, as_i64, ApiError, ApiResult};
use crate::fractal::ListQuery;
use crate::models::{Allocation, Node};
use crate::services::nodes as svc;
use crate::state::AppState;
use crate::wings::Wings;

const SPEC: ListSpec = ListSpec {
    filters: &[
        ("uuid", "uuid", FilterKind::Partial),
        ("name", "name", FilterKind::Partial),
        ("fqdn", "fqdn", FilterKind::Partial),
        ("daemon_token_id", "daemon_token_id", FilterKind::Partial),
    ],
    sorts: &[
        ("id", "id"),
        ("uuid", "uuid"),
        ("memory", "memory"),
        ("disk", "disk"),
    ],
};

const ALLOC_SPEC: ListSpec = ListSpec {
    filters: &[
        ("ip", "ip", FilterKind::Exact),
        ("port", "port", FilterKind::Exact),
        ("ip_alias", "ip_alias", FilterKind::Partial),
        ("server_id", "server_id", FilterKind::ServerId),
    ],
    sorts: &[],
};

pub async fn find(state: &AppState, id: &str) -> ApiResult<Node> {
    let id = parse_id(id)?;
    sqlx::query_as::<_, Node>("SELECT * FROM nodes WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn index(State(st): State<AppState>, auth: Auth, q: ListQuery) -> ApiResult<Response> {
    acl(&auth, AppResource::Nodes, false)?;
    let (w, binds) = filters_sql(&q, &SPEC)?;
    let order = sort_sql(&q, &SPEC, "id")?;
    let (page, per_page) = page_params(&q)?;
    let count_sql = format!("SELECT COUNT(*) FROM nodes WHERE 1=1{w}");

    let total: i64 = crate::bind_all!(sqlx::query_scalar(&count_sql), &binds)
        .fetch_one(&st.db)
        .await?;
    let sql = format!(
        "SELECT * FROM nodes WHERE 1=1{w}{order} LIMIT {per_page} OFFSET {}",
        (page - 1) * per_page
    );
    let rows: Vec<Node> = crate::bind_all!(sqlx::query_as(&sql), &binds)
        .fetch_all(&st.db)
        .await?;
    let data = render_nodes(&st, &auth, rows, Inc::new(&q.include), None).await?;
    Ok(ok(paginate(
        data,
        total as u64,
        page,
        per_page,
        &st.url("/api/application/nodes"),
    )))
}

pub async fn view(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let node = find(&st, &id).await?;
    acl(&auth, AppResource::Nodes, false)?;
    Ok(ok(one(render_nodes(
        &st,
        &auth,
        vec![node],
        Inc::new(&q.include),
        None,
    ))
    .await?))
}

pub async fn configuration(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let node = find(&st, &id).await?;
    acl(&auth, AppResource::Nodes, true)?;
    Ok(ok(svc::configuration_for(&st, &node).await?))
}

pub async fn deployable(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    OriginalUri(uri): OriginalUri,
) -> ApiResult<Response> {
    acl(&auth, AppResource::Nodes, false)?;
    let input = query_input(&uri);
    Validation::new(&input)
        .rules("page", "integer")
        .rules("memory", "required|integer|min:0")
        .rules("disk", "required|integer|min:0")
        .rules("location_ids", "array")
        .rules("location_ids.*", "integer")
        .run(&st.db)
        .await?;
    let locations: Vec<u32> = match input.get("location_ids") {
        Some(Value::Array(a)) => a.iter().filter_map(as_i64).map(|i| i as u32).collect(),
        Some(Value::Object(o)) => o.values().filter_map(as_i64).map(|i| i as u32).collect(),
        _ => vec![],
    };
    let memory = input.get("memory").and_then(as_i64).unwrap_or(0);
    let disk = input.get("disk").and_then(as_i64).unwrap_or(0);
    let paged = q.get("page").is_some();
    let page = if paged { Some(page_params(&q)?) } else { None };
    let (nodes, total) =
        crate::services::servers::find_viable_nodes(&st, &locations, memory, disk, page).await?;
    let sums: HashMap<u32, (Value, Value)> = nodes
        .iter()
        .map(|n| (n.node.id, (json!(n.sum_memory), json!(n.sum_disk))))
        .collect();
    let data = render_nodes(
        &st,
        &auth,
        nodes.into_iter().map(|n| n.node).collect(),
        Inc::new(&q.include),
        Some(sums),
    )
    .await?;
    Ok(ok(match page {
        Some((p, per)) => paginate(
            data,
            total,
            p,
            per,
            &st.url("/api/application/nodes/deployable"),
        ),
        None => super::transform::list_rel(data),
    }))
}

fn validation(body: &Value) -> Validation<'_> {
    Validation::new(body)
        .rules("name", r"required|regex:/^([\w .-]{1,100})$/")
        .rules("description", "string|nullable")
        .rule_list(
            "location_id",
            vec![
                "required".into(),
                Rule::Exists {
                    table: "locations",
                    column: "id".into(),
                    extra: None,
                },
            ],
        )
        .rules("public", "boolean")
        .rules("fqdn", "required|string")
        .rules("scheme", "required")
        .rules("behind_proxy", "boolean")
        .rules("memory", "required|numeric|min:1")
        .rules("memory_overallocate", "required|numeric|min:-1")
        .rules("disk", "required|numeric|min:1")
        .rules("disk_overallocate", "required|numeric|min:-1")
        .rules(
            "daemon_base",
            r"sometimes|required|regex:/^([\/][\d\w.\-\/]+)$/",
        )
        .rules("daemon_sftp", "required|numeric|between:1,65535")
        .rules("daemon_listen", "required|numeric|between:1,65535")
        .rules("daemon_local_port", "nullable|integer|between:1,65535")
        .rules("maintenance_mode", "boolean")
        .rules("upload_size", "int|min:1")
        .attribute("daemon_base", "Daemon Base Path")
        .attribute("upload_size", "File Upload Size Limit")
        .attribute("location_id", "Location")
        .attribute("public", "Node Visibility")
}

/// Column values from a validated node body. Missing optional fields keep `current`.
fn node_values(body: &Value, current: Option<&Node>) -> Vec<(&'static str, Value)> {
    let b = |k: &str, def: bool| body.get(k).and_then(as_bool).unwrap_or(def);
    let n = |k: &str| {
        body.get(k)
            .and_then(super::rules::php_number)
            .map(|f| f as i64)
            .unwrap_or(0)
    };
    let s = |k: &str| body.get(k).and_then(crate::error::as_str);
    let mut v: Vec<(&'static str, Value)> = vec![
        ("name", json!(s("name"))),
        ("location_id", json!(n("location_id"))),
        ("fqdn", json!(s("fqdn"))),
        ("scheme", json!(s("scheme"))),
        ("memory", json!(n("memory"))),
        ("memory_overallocate", json!(n("memory_overallocate"))),
        ("disk", json!(n("disk"))),
        ("disk_overallocate", json!(n("disk_overallocate"))),
        ("daemonListen", json!(n("daemon_listen"))),
        ("daemonSFTP", json!(n("daemon_sftp"))),
        (
            "daemonBase",
            json!(s("daemon_base").unwrap_or_else(|| "/var/lib/pterodactyl/volumes".into())),
        ),
    ];
    if body.get("description").is_some() || current.is_none() {
        v.push(("description", json!(s("description"))));
    }
    if body.get("public").is_some() || current.is_none() {
        v.push(("public", json!(b("public", true) as u8)));
    }
    if body.get("behind_proxy").is_some() || current.is_none() {
        v.push(("behind_proxy", json!(b("behind_proxy", false) as u8)));
    }
    if body.get("maintenance_mode").is_some() || current.is_none() {
        v.push((
            "maintenance_mode",
            json!(b("maintenance_mode", false) as u8),
        ));
    }
    if body.get("upload_size").is_some() {
        v.push(("upload_size", json!(n("upload_size"))));
    }
    v
}

/// Ribbon: save `daemon_local_port` if the request has it (null removes it).
async fn save_local_port(st: &AppState, node: &Node, body: &Value) -> ApiResult<()> {
    let Some(v) = body.get("daemon_local_port") else {
        return Ok(());
    };
    let port = as_i64(v)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0);
    svc::set_local_port(&st.db, node, port).await
}

fn bind_values<'q>(
    mut q: sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments>,
    vals: &'q [(&'static str, Value)],
) -> sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments> {
    for (_, v) in vals {
        q = match v {
            Value::Null => q.bind(Option::<String>::None),
            Value::Number(n) => q.bind(n.as_i64()),
            Value::String(s) => q.bind(s.as_str()),
            other => q.bind(other.to_string()),
        };
    }
    q
}

pub async fn store(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Input(body): Input,
) -> ApiResult<Response> {
    acl(&auth, AppResource::Nodes, true)?;
    validation(&body).run(&st.db).await?;
    let mut vals = node_values(&body, None);
    let (token_id, token) = svc::new_daemon_token(&st);
    vals.push(("uuid", json!(uuid::Uuid::new_v4().to_string())));
    vals.push(("daemon_token_id", json!(token_id)));
    vals.push(("daemon_token", json!(token)));
    let cols: Vec<String> = vals.iter().map(|(c, _)| format!("`{c}`")).collect();
    let sql = format!("INSERT INTO nodes ({}, created_at, updated_at) VALUES ({}, UTC_TIMESTAMP(), UTC_TIMESTAMP())", cols.join(", "), placeholders(vals.len()));
    let res = bind_values(sqlx::query(&sql), &vals)
        .execute(&st.db)
        .await?;
    let id = res.last_insert_id() as u32;
    let node = find(&st, &id.to_string()).await?;
    save_local_port(&st, &node, &body).await?;
    let mut out = one(render_nodes(
        &st,
        &auth,
        vec![node],
        Inc::new(&includes(&q, &body)),
        None,
    ))
    .await?;
    out["meta"] = json!({ "resource": st.url(&format!("/api/application/nodes/{id}")) });
    Ok(created(out))
}

pub async fn update(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let node = find(&st, &id).await?;
    acl(&auth, AppResource::Nodes, true)?;
    validation(&body).run(&st.db).await?;
    let mut vals = node_values(&body, Some(&node));
    if body.get("reset_secret") == Some(&Value::Bool(true)) {
        let (token_id, token) = svc::new_daemon_token(&st);
        vals.push(("daemon_token_id", json!(token_id)));
        vals.push(("daemon_token", json!(token)));
    }
    let sets: Vec<String> = vals.iter().map(|(c, _)| format!("`{c}` = ?")).collect();
    let sql = format!(
        "UPDATE nodes SET {}, updated_at = UTC_TIMESTAMP() WHERE id = ?",
        sets.join(", ")
    );
    bind_values(sqlx::query(&sql), &vals)
        .bind(node.id)
        .execute(&st.db)
        .await?;
    let updated = find(&st, &id).await?;
    save_local_port(&st, &updated, &body).await?;
    push_configuration(&st, &node, &updated).await?;
    Ok(ok(one(render_nodes(
        &st,
        &auth,
        vec![updated],
        Inc::new(&includes(&q, &body)),
        None,
    ))
    .await?))
}

/// Send the new configuration to the daemon, authenticated with the token it
/// still has. A failure keeps the saved change and returns Pterodactyl's error.
async fn push_configuration(st: &AppState, old: &Node, updated: &Node) -> ApiResult<()> {
    let config = svc::configuration_for(st, updated).await?;
    let mut via = old.clone();
    via.fqdn = updated.fqdn.clone();
    let mut res = Wings::new(st, &via)
        .json(reqwest::Method::POST, "/api/update", Some(&config))
        .await;
    // The old address may never have worked (port 8080 on a Cloudflare Tunnel
    // hostname, just corrected to 443): try the new one, still with the old token.
    if res.is_err() && crate::wings::node_url(&via) != crate::wings::node_url(updated) {
        via.scheme = updated.scheme.clone();
        via.daemon_listen = updated.daemon_listen;
        res = Wings::new(st, &via)
            .json(reqwest::Method::POST, "/api/update", Some(&config))
            .await;
    }
    if let Err(e) = res {
        tracing::warn!(error = ?e, node = old.id, "could not push the configuration to the daemon");
        return Err(display_err(
            "ConfigurationNotPersistedException",
            "The daemon configuration has been updated, however there was an error encountered while attempting to automatically update the configuration file on the Daemon. You will need to manually update the configuration file (config.yml) for the daemon to apply these changes.",
        ));
    }
    Ok(())
}

pub async fn delete(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let node = find(&st, &id).await?;
    acl(&auth, AppResource::Nodes, true)?;
    let servers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM servers WHERE node_id = ?")
        .bind(node.id)
        .fetch_one(&st.db)
        .await?;
    if servers > 0 {
        return Err(display_err(
            "HasActiveServersException",
            "A node must have no servers linked to it in order to be deleted.",
        ));
    }
    sqlx::query("DELETE FROM nodes WHERE id = ?")
        .bind(node.id)
        .execute(&st.db)
        .await?;
    svc::set_local_port(&st.db, &node, None).await?;
    Ok(no_content())
}

/// Ribbon: live daemon information for the admin UI.
pub async fn system(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let node = find(&st, &id).await?;
    acl(&auth, AppResource::Nodes, false)?;
    Ok(ok(match Wings::new(&st, &node).probe().await {
        Ok(Value::Object(mut o)) => {
            o.insert("online".into(), json!(true));
            Value::Object(o)
        }
        Ok(_) => json!({ "online": true }),
        Err(reason) => {
            json!({ "online": false, "reason": reason, "url": crate::wings::node_url(&node) })
        }
    }))
}

/// Ribbon: rotate the daemon token and return the new configuration.
pub async fn reset_token(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let node = find(&st, &id).await?;
    acl(&auth, AppResource::Nodes, true)?;
    let (token_id, token) = svc::new_daemon_token(&st);
    sqlx::query("UPDATE nodes SET daemon_token_id = ?, daemon_token = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?").bind(&token_id).bind(&token).bind(node.id).execute(&st.db).await?;
    let updated = find(&st, &id).await?;
    // Best effort: a running daemon picks up its new token right away.
    let _ = push_configuration(&st, &node, &updated).await;
    Ok(ok(svc::configuration_for(&st, &updated).await?))
}

// ---------- allocations ----------

pub async fn allocations(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let node = find(&st, &id).await?;
    acl(&auth, AppResource::Allocations, false)?;
    let (w, binds) = filters_sql(&q, &ALLOC_SPEC)?;
    let (page, per_page) = page_params(&q)?;
    let count_sql = format!("SELECT COUNT(*) FROM allocations WHERE node_id = ?{w}");

    let total: i64 = crate::bind_all!(sqlx::query_scalar(&count_sql).bind(node.id), &binds)
        .fetch_one(&st.db)
        .await?;
    let sql = format!(
        "SELECT * FROM allocations WHERE node_id = ?{w} ORDER BY id LIMIT {per_page} OFFSET {}",
        (page - 1) * per_page
    );
    let rows: Vec<Allocation> = crate::bind_all!(sqlx::query_as(&sql).bind(node.id), &binds)
        .fetch_all(&st.db)
        .await?;
    let data = render_allocations(&st, &auth, rows, Inc::new(&q.include)).await?;
    Ok(ok(paginate(
        data,
        total as u64,
        page,
        per_page,
        &st.url(&format!("/api/application/nodes/{}/allocations", node.id)),
    )))
}

pub async fn allocations_store(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let node = find(&st, &id).await?;
    acl(&auth, AppResource::Allocations, true)?;
    Validation::new(&body)
        .rules("ip", "required|string")
        .rules("alias", "sometimes|nullable|string|max:191")
        .rules("ports", "required|array")
        .rules("ports.*", "string")
        .run(&st.db)
        .await?;
    let ip = body["ip"].as_str().unwrap_or_default().to_string();
    let ports: Vec<String> = match &body["ports"] {
        Value::Array(a) => a
            .iter()
            .map(|p| p.as_str().unwrap_or_default().to_string())
            .collect(),
        Value::Object(o) => o
            .values()
            .map(|p| p.as_str().unwrap_or_default().to_string())
            .collect(),
        _ => vec![],
    };
    let alias = body.get("alias").and_then(|v| v.as_str()).map(String::from);
    svc::assign_allocations(&st, node.id, &ip, &ports, alias.as_deref()).await?;
    Ok(no_content())
}

pub async fn allocations_delete(
    State(st): State<AppState>,
    auth: Auth,
    Path((id, aid)): Path<(String, String)>,
) -> ApiResult<Response> {
    let node = find(&st, &id).await?;
    let aid = parse_id(&aid)?;
    let alloc: Allocation =
        sqlx::query_as("SELECT * FROM allocations WHERE id = ? AND node_id = ?")
            .bind(aid)
            .bind(node.id)
            .fetch_optional(&st.db)
            .await?
            .ok_or_else(ApiError::not_found)?;
    acl(&auth, AppResource::Allocations, true)?;
    if alloc.server_id.is_some() {
        return Err(display_err("ServerUsingAllocationException", "A server is currently assigned to this allocation. An allocation can only be deleted if no server is currently assigned."));
    }
    sqlx::query("DELETE FROM allocations WHERE id = ?")
        .bind(alloc.id)
        .execute(&st.db)
        .await?;
    Ok(no_content())
}
