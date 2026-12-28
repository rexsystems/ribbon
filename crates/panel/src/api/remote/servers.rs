//! Server configuration, install status and transfer callbacks for daemons.

use axum::extract::{Path, Query, State};
use axum::response::Response;
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;

use super::{input_bool, no_content, node_forbidden, php_int, record_not_found, Input, RemoteNode};
use crate::activity::{Activity, BACKUP_CLASS};
use crate::api::application::rules::Validation;
use crate::auth::ClientIp;
use crate::error::{ApiError, ApiResult};
use crate::models::{Server, ServerTransfer};
use crate::services::server_config;
use crate::services::servers::{
    STATUS_INSTALLING, STATUS_INSTALL_FAILED, STATUS_REINSTALL_FAILED, STATUS_RESTORING_BACKUP,
    STATUS_SUSPENDED,
};
use crate::state::AppState;

/// `ServerRepository::getByUuid`: by uuid or short uuid.
pub(crate) async fn find_server(state: &AppState, uuid: &str) -> ApiResult<Server> {
    sqlx::query_as::<_, Server>("SELECT * FROM servers WHERE uuidShort = ? OR uuid = ? LIMIT 1")
        .bind(uuid)
        .bind(uuid)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(record_not_found)
}

/// The server's unfinished transfer (`Server::transfer`).
pub(crate) async fn active_transfer(
    state: &AppState,
    server_id: u32,
) -> ApiResult<Option<ServerTransfer>> {
    Ok(sqlx::query_as::<_, ServerTransfer>("SELECT * FROM server_transfers WHERE server_id = ? AND successful IS NULL ORDER BY id DESC LIMIT 1")
        .bind(server_id)
        .fetch_optional(&state.db)
        .await?)
}

// ---------------------------------------------------------------- configuration

/// `GET /servers/{uuid}`: the server's configuration. During a transfer both
/// the old and the new node may ask.
pub async fn details(
    State(state): State<AppState>,
    RemoteNode(node): RemoteNode,
    Path(uuid): Path<String>,
) -> ApiResult<Json<Value>> {
    let server = find_server(&state, &uuid).await?;
    let valid = match active_transfer(&state, server.id).await? {
        Some(t) => node.id == t.old_node || node.id == t.new_node,
        None => node.id == server.node_id,
    };
    if !valid {
        return Err(node_forbidden());
    }
    Ok(Json(server_config::for_server(&state.db, server).await?))
}

/// Laravel's `Paginator::resolveCurrentPage()`: a valid integer of at least 1.
fn current_page(raw: Option<&String>) -> i64 {
    let Some(raw) = raw.map(|s| s.trim()) else {
        return 1;
    };
    let digits = raw.strip_prefix(['+', '-']).unwrap_or(raw);
    if digits.is_empty()
        || !digits.chars().all(|c| c.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return 1;
    }
    raw.parse::<i64>().ok().filter(|p| *p >= 1).unwrap_or(1)
}

/// The `meta.links` list of Laravel's length-aware paginator (a window of
/// three pages on each side, with `...` gaps).
fn page_links(url: &dyn Fn(i64) -> String, current: i64, last: i64) -> Vec<Value> {
    const EACH_SIDE: i64 = 3;
    let range = |from: i64, to: i64| -> Vec<i64> { (from.max(1)..=to.min(last).max(0)).collect() };
    let window = EACH_SIDE + 4;
    let (first, slider, tail): (Vec<i64>, Option<Vec<i64>>, Option<Vec<i64>>) =
        if last < EACH_SIDE * 2 + 8 {
            (range(1, last), None, None)
        } else if current <= window {
            (
                range(1, window + EACH_SIDE),
                None,
                Some(range(last - 1, last)),
            )
        } else if current > last - window {
            (
                range(1, 2),
                None,
                Some(range(last - (window + (EACH_SIDE - 1)), last)),
            )
        } else {
            (
                range(1, 2),
                Some(range(current - EACH_SIDE, current + EACH_SIDE)),
                Some(range(last - 1, last)),
            )
        };
    let page = |p: i64| json!({ "url": url(p), "label": p.to_string(), "page": p, "active": p == current });
    let gap = || json!({ "url": null, "label": "...", "active": false });
    let mut out = vec![json!({
        "url": if current > 1 { Value::String(url(current - 1)) } else { Value::Null },
        "label": "&laquo; Previous",
        "page": if current > 1 { json!(current - 1) } else { Value::Null },
        "active": false,
    })];
    out.extend(first.into_iter().map(page));
    if let Some(s) = slider {
        out.push(gap());
        out.extend(s.into_iter().map(page));
    }
    if let Some(t) = tail {
        out.push(gap());
        out.extend(t.into_iter().map(page));
    }
    out.push(json!({
        "url": if current < last { Value::String(url(current + 1)) } else { Value::Null },
        "label": "Next &raquo;",
        "page": if current < last { json!(current + 1) } else { Value::Null },
        "active": false,
    }));
    out
}

/// `GET /servers`: every server on the node with its configuration, paginated
/// like a Laravel resource collection.
pub async fn list(
    State(state): State<AppState>,
    RemoteNode(node): RemoteNode,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    // `(int) $request->input('per_page', 50)`; zero falls back to Eloquent's 15.
    let mut per_page = q.get("per_page").map(|v| php_int(v)).unwrap_or(50);
    if per_page == 0 {
        per_page = 15;
    }
    let page = current_page(q.get("page"));
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM servers WHERE node_id = ?")
        .bind(node.id)
        .fetch_one(&state.db)
        .await?;
    let servers: Vec<Server> = if total == 0 {
        vec![]
    } else if per_page < 0 {
        // A negative limit is ignored by the query builder.
        sqlx::query_as("SELECT * FROM servers WHERE node_id = ? ORDER BY id")
            .bind(node.id)
            .fetch_all(&state.db)
            .await?
    } else {
        sqlx::query_as("SELECT * FROM servers WHERE node_id = ? ORDER BY id LIMIT ? OFFSET ?")
            .bind(node.id)
            .bind(per_page)
            .bind((page - 1).saturating_mul(per_page))
            .fetch_all(&state.db)
            .await?
    };
    let contexts = server_config::load_contexts(&state.db, servers).await?;
    let data: Vec<Value> = contexts
        .iter()
        .map(|c| json!({ "uuid": c.server.uuid, "settings": server_config::settings(c), "process_configuration": server_config::process_configuration(c) }))
        .collect();

    let last = ((total as f64) / (per_page as f64)).ceil().max(1.0) as i64;
    let path = state.url("/api/remote/servers");
    let url = |p: i64| format!("{path}?page={}", p.max(1));
    let count = data.len() as i64;
    let from = if count > 0 {
        json!((page - 1) * per_page + 1)
    } else {
        Value::Null
    };
    let to = if count > 0 {
        json!((page - 1) * per_page + count)
    } else {
        Value::Null
    };
    let prev = if page > 1 {
        Value::String(url(page - 1))
    } else {
        Value::Null
    };
    let next = if page < last {
        Value::String(url(page + 1))
    } else {
        Value::Null
    };
    Ok(Json(json!({
        "data": data,
        "links": { "first": url(1), "last": url(last), "prev": prev, "next": next },
        "meta": {
            "current_page": page,
            "from": from,
            "last_page": last,
            "links": page_links(&url, page, last),
            "path": path,
            "per_page": per_page,
            "to": to,
            "total": total,
        }
    })))
}

/// `POST /servers/reset`: the daemon restarted, so nothing on it is still
/// installing or restoring. Interrupted restores are logged as failed.
pub async fn reset(
    State(state): State<AppState>,
    RemoteNode(node): RemoteNode,
    ClientIp(ip): ClientIp,
) -> ApiResult<Response> {
    let restoring: Vec<u32> =
        sqlx::query_scalar("SELECT id FROM servers WHERE node_id = ? AND status = ? ORDER BY id")
            .bind(node.id)
            .bind(STATUS_RESTORING_BACKUP)
            .fetch_all(&state.db)
            .await?;
    let mut failed = Vec::new();
    for server_id in restoring {
        let activity: Option<u64> = sqlx::query_scalar(
            "SELECT l.id FROM activity_logs l JOIN activity_log_subjects s ON s.activity_log_id = l.id AND s.subject_type = 'server' AND s.subject_id = ? WHERE l.event = 'server:backup.restore-started' ORDER BY l.timestamp DESC, l.id DESC LIMIT 1",
        )
        .bind(server_id)
        .fetch_optional(&state.db)
        .await?;
        let Some(activity) = activity else { continue };
        let backup: Option<(u64, String)> = sqlx::query_as(
            "SELECT b.id, b.name FROM activity_log_subjects s JOIN backups b ON b.id = s.subject_id AND b.deleted_at IS NULL WHERE s.activity_log_id = ? AND s.subject_type = 'backup' ORDER BY s.id LIMIT 1",
        )
        .bind(activity)
        .fetch_optional(&state.db)
        .await?;
        if let Some((backup_id, name)) = backup {
            failed.push((server_id, backup_id, name));
        }
    }
    for (server_id, backup_id, name) in failed {
        Activity::new("server:backup.restore-failed")
            .ip(ip)
            .server(server_id)
            .subject(BACKUP_CLASS, backup_id)
            .prop("name", name)
            .log(&state)
            .await;
    }
    sqlx::query("UPDATE servers SET status = NULL, updated_at = UTC_TIMESTAMP() WHERE node_id = ? AND status IN (?, ?)")
        .bind(node.id)
        .bind(STATUS_INSTALLING)
        .bind(STATUS_RESTORING_BACKUP)
        .execute(&state.db)
        .await?;
    Ok(no_content())
}

// ---------------------------------------------------------------- installation

/// `GET /servers/{uuid}/install`: the egg's install script.
pub async fn install_script(
    State(state): State<AppState>,
    RemoteNode(node): RemoteNode,
    Path(uuid): Path<String>,
) -> ApiResult<Json<Value>> {
    let server = find_server(&state, &uuid).await?;
    if server.node_id != node.id {
        return Err(node_forbidden());
    }
    let egg = crate::services::eggs::load_egg(&state.db, server.egg_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let source = match egg.copy_script_from {
        Some(id) if id != egg.id => crate::services::eggs::load_egg(&state.db, id).await?,
        Some(_) => Some(egg.clone()),
        None => None,
    };
    let script = server_config::install_script(&egg, source.as_ref());
    Ok(Json(
        json!({ "container_image": script.container_image, "entrypoint": script.entrypoint, "script": script.script }),
    ))
}

/// `POST /servers/{uuid}/install`: the daemon finished (or failed) installing.
pub async fn install_status(
    State(state): State<AppState>,
    RemoteNode(node): RemoteNode,
    Path(uuid): Path<String>,
    Input(input): Input,
) -> ApiResult<Response> {
    Validation::new(&input)
        .rules("successful", "present|boolean")
        .rules("reinstall", "sometimes|boolean")
        .run_sync()?;
    let server = find_server(&state, &uuid).await?;
    if server.node_id != node.id {
        return Err(node_forbidden());
    }
    let mut status = None;
    if !input_bool(&input, "successful") {
        status = Some(if input_bool(&input, "reinstall") {
            STATUS_REINSTALL_FAILED
        } else {
            STATUS_INSTALL_FAILED
        });
    }
    if server.status.as_deref() == Some(STATUS_SUSPENDED) {
        status = Some(STATUS_SUSPENDED);
    }
    sqlx::query("UPDATE servers SET status = ?, installed_at = UTC_TIMESTAMP(), updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(status)
        .bind(server.id)
        .execute(&state.db)
        .await?;

    // Pterodactyl's `Installed` event: mail the owner (install and reinstall
    // notifications can be turned off separately).
    let initial = server.installed_at.is_none();
    let setting = if initial {
        "PTERODACTYL_SEND_INSTALL_NOTIFICATION"
    } else {
        "PTERODACTYL_SEND_REINSTALL_NOTIFICATION"
    };
    let enabled = crate::api::client::common::env_value(&state, setting)
        .map(|v| crate::api::client::common::truthy(&v))
        .unwrap_or(true);
    if enabled {
        let state = state.clone();
        tokio::spawn(async move {
            let owner: Option<(String, String)> =
                sqlx::query_as("SELECT email, username FROM users WHERE id = ?")
                    .bind(server.owner_id)
                    .fetch_optional(&state.db)
                    .await
                    .ok()
                    .flatten();
            if let Some((email, username)) = owner {
                let body = format!(
                    "Hello {username}.\n\nYour server has finished installing and is now ready for you to use.\n\nServer Name: {}\n\nLogin and Begin Using: {}\n",
                    server.name,
                    state.url("/")
                );
                if let Err(e) = crate::mail::send(&state, &email, "Server Installed", &body).await {
                    tracing::warn!(error = %e, server = server.id, "could not send the server installed mail");
                }
            }
        });
    }
    Ok(no_content())
}

// ---------------------------------------------------------------- transfers

fn id_list(raw: &Option<String>) -> Vec<u32> {
    let Some(raw) = raw else { return vec![] };
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Array(a)) => a
            .iter()
            .filter_map(|v| crate::error::as_i64(v).map(|n| n as u32))
            .collect(),
        _ => vec![],
    }
}

async fn release_allocations(tx: &mut sqlx::MySqlConnection, ids: &[u32]) -> ApiResult<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let sql = format!(
        "UPDATE allocations SET server_id = NULL, updated_at = UTC_TIMESTAMP() WHERE id IN ({})",
        vec!["?"; ids.len()].join(", ")
    );
    let mut q = sqlx::query(&sql);
    for id in ids {
        q = q.bind(id);
    }
    q.execute(tx).await?;
    Ok(())
}

async fn transfer_of(state: &AppState, uuid: &str) -> ApiResult<(Server, ServerTransfer)> {
    let server = find_server(state, uuid).await?;
    let transfer = active_transfer(state, server.id)
        .await?
        .ok_or_else(|| ApiError::conflict("Server is not being transferred."))?;
    Ok((server, transfer))
}

/// `POST /servers/{uuid}/transfer/failure`: either node reports a failed
/// transfer; the reserved allocations on the new node are released.
pub async fn transfer_failure(
    State(state): State<AppState>,
    RemoteNode(node): RemoteNode,
    Path(uuid): Path<String>,
) -> ApiResult<Response> {
    let (_, transfer) = transfer_of(&state, &uuid).await?;
    if node.id != transfer.new_node && node.id != transfer.old_node {
        return Err(node_forbidden());
    }
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "UPDATE server_transfers SET successful = 0, updated_at = UTC_TIMESTAMP() WHERE id = ?",
    )
    .bind(transfer.id)
    .execute(&mut *tx)
    .await?;
    let mut ids = vec![transfer.new_allocation];
    ids.extend(id_list(&transfer.new_additional_allocations));
    release_allocations(&mut tx, &ids).await?;
    tx.commit().await?;
    Ok(no_content())
}

/// `POST /servers/{uuid}/transfer/success`: the new node has the server. Move
/// it over, release the old allocations and remove it from the old node.
pub async fn transfer_success(
    State(state): State<AppState>,
    RemoteNode(node): RemoteNode,
    Path(uuid): Path<String>,
) -> ApiResult<Response> {
    let (server, transfer) = transfer_of(&state, &uuid).await?;
    if node.id != transfer.new_node {
        return Err(node_forbidden());
    }
    let mut tx = state.db.begin().await?;
    let mut ids = vec![transfer.old_allocation];
    ids.extend(id_list(&transfer.old_additional_allocations));
    release_allocations(&mut tx, &ids).await?;
    sqlx::query("UPDATE servers SET allocation_id = ?, node_id = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(transfer.new_allocation)
        .bind(transfer.new_node)
        .bind(server.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE server_transfers SET successful = 1, updated_at = UTC_TIMESTAMP() WHERE id = ?",
    )
    .bind(transfer.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    // Remove the copy on the old node; a failure there is only logged.
    let old = crate::wings::node_by_id(&state, transfer.old_node).await;
    if let Ok(old) = old {
        let state = state.clone();
        let server_uuid = server.uuid.clone();
        let transfer_id = transfer.id;
        tokio::spawn(async move {
            if let Err(e) = crate::wings::Wings::new(&state, &old)
                .delete_server(&server_uuid)
                .await
            {
                tracing::warn!(transfer_id, error = ?e, "could not delete the transferred server from its old node");
            }
        });
    }
    Ok(no_content())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(current: i64, last: i64) -> Vec<String> {
        let url = |p: i64| format!("u{p}");
        page_links(&url, current, last)
            .iter()
            .map(|l| l["label"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn link_windows_match_laravel() {
        assert_eq!(
            labels(2, 4),
            ["&laquo; Previous", "1", "2", "3", "4", "Next &raquo;"]
        );
        assert_eq!(
            labels(1, 20),
            [
                "&laquo; Previous",
                "1",
                "2",
                "3",
                "4",
                "5",
                "6",
                "7",
                "8",
                "9",
                "10",
                "...",
                "19",
                "20",
                "Next &raquo;"
            ]
        );
        assert_eq!(
            labels(10, 20),
            [
                "&laquo; Previous",
                "1",
                "2",
                "...",
                "7",
                "8",
                "9",
                "10",
                "11",
                "12",
                "13",
                "...",
                "19",
                "20",
                "Next &raquo;"
            ]
        );
        assert_eq!(
            labels(18, 20),
            [
                "&laquo; Previous",
                "1",
                "2",
                "...",
                "11",
                "12",
                "13",
                "14",
                "15",
                "16",
                "17",
                "18",
                "19",
                "20",
                "Next &raquo;"
            ]
        );
    }

    #[test]
    fn page_parsing() {
        assert_eq!(current_page(Some(&"0".into())), 1);
        assert_eq!(current_page(Some(&"05".into())), 1);
        assert_eq!(current_page(Some(&"3".into())), 3);
        assert_eq!(current_page(Some(&"x".into())), 1);
    }
}
