//! Backup callbacks from the daemon: S3 upload URLs, completion status and
//! restore status.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::response::Response;
use axum::Json;
use serde_json::{json, Value};

use super::s3::S3;
use super::{input_bool, no_content, node_forbidden, php_int, Input, RemoteNode};
use crate::activity::{Activity, BACKUP_CLASS};
use crate::api::application::rules::Validation;
use crate::api::client::common::{env_int, env_value};
use crate::auth::ClientIp;
use crate::error::{ApiError, ApiResult};
use crate::models::Backup;
use crate::state::AppState;

const DEFAULT_MAX_PART_SIZE: i64 = 5 * 1024 * 1024 * 1024;

async fn find_backup(state: &AppState, uuid: &str) -> ApiResult<Backup> {
    sqlx::query_as::<_, Backup>(
        "SELECT * FROM backups WHERE uuid = ? AND deleted_at IS NULL LIMIT 1",
    )
    .bind(uuid)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(ApiError::not_found)
}

/// (server uuid, node id) of the backup's server.
async fn backup_server(state: &AppState, b: &Backup) -> ApiResult<(String, u32)> {
    sqlx::query_as("SELECT uuid, node_id FROM servers WHERE id = ?")
        .bind(b.server_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(ApiError::not_found)
}

/// The configured default backup adapter, S3 when `APP_BACKUP_DRIVER=s3`.
fn s3_adapter(state: &AppState) -> ApiResult<Option<S3>> {
    if env_value(state, "APP_BACKUP_DRIVER").as_deref() != Some("s3") {
        return Ok(None);
    }
    Ok(Some(S3::from_env(state)?))
}

fn object_key(server_uuid: &str, backup_uuid: &str) -> String {
    format!("{server_uuid}/{backup_uuid}.tar.gz")
}

/// `GET /backups/{uuid}?size=`: start a multipart upload and hand the daemon
/// one presigned URL per part.
pub async fn upload_urls(
    State(state): State<AppState>,
    RemoteNode(node): RemoteNode,
    Path(uuid): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let size = q.get("size").map(|s| php_int(s)).unwrap_or(0);
    if size == 0 {
        return Err(ApiError::bad_request(
            "A non-empty \"size\" query parameter must be provided.",
        ));
    }
    let backup = find_backup(&state, &uuid).await?;
    let (server_uuid, node_id) = backup_server(&state, &backup).await?;
    if node_id != node.id {
        return Err(node_forbidden());
    }
    if backup.completed_at.is_some() {
        return Err(ApiError::conflict(
            "This backup is already in a completed state.",
        ));
    }
    let Some(s3) = s3_adapter(&state)? else {
        return Err(ApiError::bad_request(
            "The configured backup adapter is not an S3 compatible adapter.",
        ));
    };
    let key = object_key(&server_uuid, &backup.uuid);
    let upload_id = s3.create_multipart(&state.http, &key).await?;
    let mut part_size = env_int(&state, "BACKUP_MAX_PART_SIZE", DEFAULT_MAX_PART_SIZE);
    if part_size <= 0 {
        part_size = DEFAULT_MAX_PART_SIZE;
    }
    let lifespan = env_int(&state, "BACKUP_PRESIGNED_URL_LIFESPAN", 60).max(1);
    let count = (size as f64 / part_size as f64).ceil().max(0.0) as i64;
    let parts: Vec<String> = (1..=count)
        .map(|n| {
            s3.presign(
                "PUT",
                &key,
                &[
                    ("partNumber", n.to_string()),
                    ("uploadId", upload_id.clone()),
                ],
                lifespan * 60,
            )
        })
        .collect();
    sqlx::query("UPDATE backups SET upload_id = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(&upload_id)
        .bind(backup.id)
        .execute(&state.db)
        .await?;
    Ok(Json(json!({ "parts": parts, "part_size": part_size })))
}

/// `POST /backups/{uuid}`: the daemon finished a backup (or failed).
pub async fn status(
    State(state): State<AppState>,
    RemoteNode(node): RemoteNode,
    ClientIp(ip): ClientIp,
    Path(uuid): Path<String>,
    Input(input): Input,
) -> ApiResult<Response> {
    Validation::new(&input)
        .rules("successful", "required|boolean")
        .rules("checksum", "nullable|string|required_if:successful,true")
        .rules(
            "checksum_type",
            "nullable|string|required_if:successful,true",
        )
        .rules("size", "nullable|numeric|required_if:successful,true")
        .rules("parts", "nullable|array")
        .rules("parts.*.etag", "required|string")
        .rules("parts.*.part_number", "required|numeric")
        .run_sync()?;
    let backup = find_backup(&state, &uuid).await?;
    let (server_uuid, node_id) = backup_server(&state, &backup).await?;
    if node_id != node.id {
        return Err(node_forbidden());
    }
    if backup.is_successful {
        return Err(ApiError::bad_request(
            "Cannot update the status of a backup that is already marked as completed.",
        ));
    }
    let successful = input_bool(&input, "successful");
    let checksum = successful.then(|| {
        let s = |k: &str| {
            input
                .get(k)
                .and_then(crate::error::as_str)
                .unwrap_or_default()
        };
        format!("{}:{}", s("checksum_type"), s("checksum"))
    });
    let bytes: u64 = if successful {
        input
            .get("size")
            .and_then(crate::api::application::rules::php_number)
            .map(|n| n.max(0.0) as u64)
            .unwrap_or(0)
    } else {
        0
    };

    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE backups SET is_successful = ?, is_locked = ?, checksum = ?, bytes = ?, completed_at = UTC_TIMESTAMP(), updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(successful)
        .bind(if successful { backup.is_locked } else { 0 })
        .bind(&checksum)
        .bind(bytes)
        .bind(backup.id)
        .execute(&mut *tx)
        .await?;
    if let Some(s3) = s3_adapter(&state)? {
        let key = object_key(&server_uuid, &backup.uuid);
        match backup.upload_id.as_deref().filter(|u| !u.is_empty()) {
            None if !successful => {}
            None => {
                return Err(ApiError::display(
                    "Cannot complete backup request: no upload_id present on model.",
                ))
            }
            Some(upload_id) if !successful => {
                s3.abort_multipart(&state.http, &key, upload_id).await?
            }
            Some(upload_id) => {
                let parts: Vec<(String, u64)> = match input.get("parts") {
                    Some(Value::Array(list)) => list
                        .iter()
                        .map(|p| {
                            let etag = p
                                .get("etag")
                                .and_then(crate::error::as_str)
                                .unwrap_or_default();
                            let number = p
                                .get("part_number")
                                .and_then(crate::api::application::rules::php_number)
                                .unwrap_or(0.0) as u64;
                            (etag, number)
                        })
                        .collect(),
                    _ => s3.list_parts(&state.http, &key, upload_id).await?,
                };
                s3.complete_multipart(&state.http, &key, upload_id, &parts)
                    .await?;
            }
        }
    }
    tx.commit().await?;
    let event = if successful {
        "server:backup.complete"
    } else {
        "server:backup.fail"
    };
    Activity::new(event)
        .ip(ip)
        .subject(BACKUP_CLASS, backup.id)
        .server(backup.server_id)
        .prop("name", backup.name.clone())
        .log(&state)
        .await;
    Ok(no_content())
}

/// `POST /backups/{uuid}/restore`: a restore finished; the server leaves the
/// restoring state either way.
pub async fn restore(
    State(state): State<AppState>,
    RemoteNode(node): RemoteNode,
    ClientIp(ip): ClientIp,
    Path(uuid): Path<String>,
    Input(input): Input,
) -> ApiResult<Response> {
    let backup = find_backup(&state, &uuid).await?;
    let (_, node_id) = backup_server(&state, &backup).await?;
    if node_id != node.id {
        return Err(node_forbidden());
    }
    sqlx::query("UPDATE servers SET status = NULL, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(backup.server_id)
        .execute(&state.db)
        .await?;
    // Pterodactyl logs a failed restore as `server.backup.restore-failed`
    // (with a dot); kept as is so activity filters keep matching.
    let event = if input_bool(&input, "successful") {
        "server:backup.restore-complete"
    } else {
        "server.backup.restore-failed"
    };
    Activity::new(event)
        .ip(ip)
        .subject(BACKUP_CLASS, backup.id)
        .server(backup.server_id)
        .prop("name", backup.name.clone())
        .log(&state)
        .await;
    Ok(no_content())
}
