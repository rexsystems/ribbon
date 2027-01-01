use std::io::Read;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{empty, ApiError, ApiResult, AppState, JsonBody, ServerExt};
use crate::backup::{self, Adapter};

use crate::events;
use crate::server::power::PowerAction;
use crate::server::ServerError;

pub async fn get_server(ServerExt(s): ServerExt) -> Json<Value> {
    Json(s.api_response())
}

#[derive(Deserialize)]
pub struct LogsQuery {
    size: Option<String>,
}

pub async fn get_logs(
    ServerExt(s): ServerExt,
    Query(q): Query<LogsQuery>,
) -> ApiResult<Json<Value>> {
    let mut n: i64 = q.size.as_deref().unwrap_or("100").parse().unwrap_or(0);
    if n <= 0 || n > 100 {
        n = 100;
    }
    let out = s
        .read_logfile(n as usize)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({ "data": out })))
}

#[derive(Deserialize)]
pub struct PowerBody {
    #[serde(default)]
    action: String,
    #[serde(default)]
    wait_seconds: i64,
}

pub async fn post_power(
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<PowerBody>,
) -> ApiResult<Response> {
    let Some(action) = PowerAction::parse(&data.action) else {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "The power action provided was not valid, should be one of \"stop\", \"start\", \"restart\", \"kill\"",
        ));
    };
    if action.is_start() && s.is_suspended() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "Cannot start or restart a server that is suspended.",
        ));
    }
    let wait = if data.wait_seconds < 0 || data.wait_seconds > 300 {
        30
    } else {
        data.wait_seconds as u64
    };
    tokio::spawn(async move {
        s.forget_problems(action);
        match s.handle_power_action(action, wait).await {
            Ok(()) | Err(ServerError::IsRunning) => {}
            Err(e @ ServerError::LockTimeout(_)) => {
                tracing::warn!(server = %s.id(), action = action.as_str(), error = %e, "could not process server power action")
            }
            Err(e) => {
                tracing::error!(server = %s.id(), action = action.as_str(), wait_seconds = wait, error = %e, "encountered error processing a server power action in the background")
            }
        }
    });
    Ok(empty(StatusCode::ACCEPTED))
}

#[derive(Deserialize)]
pub struct CommandsBody {
    #[serde(default)]
    commands: Vec<String>,
}

pub async fn post_commands(
    ServerExt(s): ServerExt,
    body: axum::body::Bytes,
) -> ApiResult<Response> {
    let running = match s.env.is_running().await {
        Ok(r) => r,
        Err(e) if crate::environment::is_not_found(&e) => false,
        Err(e) => return Err(ApiError::internal(e)),
    };
    if !running {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "Cannot send commands to a stopped server instance.",
        ));
    }
    let data: CommandsBody = serde_json::from_slice(&body).map_err(|_| ApiError::bad_json())?;
    for c in data.commands {
        if let Err(e) = s.env.send_command(&c).await {
            tracing::warn!(server = %s.id(), command = %c, error = %e, "failed to send command to server instance");
        }
    }
    Ok(empty(StatusCode::NO_CONTENT))
}

pub async fn post_sync(ServerExt(s): ServerExt) -> ApiResult<Response> {
    s.sync().await.map_err(ApiError::internal)?;
    Ok(empty(StatusCode::NO_CONTENT))
}

pub async fn post_install(ServerExt(s): ServerExt) -> Response {
    tokio::spawn(async move {
        tracing::info!(server = %s.id(), "syncing server state with remote source before executing installation process");
        if let Err(e) = s.sync().await {
            tracing::error!(server = %s.id(), error = %e, "failed to sync server state with Panel");
            return;
        }
        if let Err(e) = s.install().await {
            tracing::error!(server = %s.id(), error = %e, "failed to execute server installation process");
        }
    });
    empty(StatusCode::ACCEPTED)
}

pub async fn post_reinstall(ServerExt(s): ServerExt) -> ApiResult<Response> {
    if s.executing_power_action() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "Cannot execute server reinstall event while another power action is running.",
        ));
    }
    tokio::spawn(async move {
        if let Err(e) = s.reinstall().await {
            tracing::error!(server = %s.id(), error = %e, "failed to complete server re-install process");
        }
    });
    Ok(empty(StatusCode::ACCEPTED))
}

pub async fn delete_server(
    State(state): State<AppState>,
    ServerExt(s): ServerExt,
) -> ApiResult<Response> {
    s.set_suspended(true);
    if s.is_transferring() {
        s.events.publish_str(events::TRANSFER_STATUS, "completed");
    }
    s.events.publish_none(events::DELETED);
    // Give websocket listeners a moment to forward the deleted event before teardown.
    tokio::time::sleep(Duration::from_millis(50)).await;
    s.cleanup_for_destroy();
    for dl in crate::downloader::by_server(s.id()) {
        dl.cancel();
    }
    s.env.destroy().await.map_err(ApiError::internal)?;
    let path = s.fs.path().to_path_buf();
    let fs = s.fs.clone();
    tokio::task::spawn_blocking(move || {
        if let Err(e) = fs.remove_trash_folder() {
            tracing::warn!(path = %path.display(), error = %e, "failed to remove the server's trash during deletion process");
        }
        if let Err(e) = std::fs::remove_dir_all(&path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(path = %path.display(), error = %e, "failed to remove server files during deletion process");
            }
        }
    });
    state.manager.remove(s.id());
    Ok(empty(StatusCode::NO_CONTENT))
}

#[derive(Deserialize)]
pub struct DenyBody {
    #[serde(default)]
    jtis: Vec<String>,
}

pub async fn post_ws_deny(
    ServerExt(_s): ServerExt,
    JsonBody(data): JsonBody<DenyBody>,
) -> StatusCode {
    for j in data.jtis {
        crate::tokens::deny_jti(&j);
    }
    StatusCode::NO_CONTENT
}

#[derive(Deserialize)]
pub struct BackupBody {
    #[serde(default)]
    adapter: String,
    #[serde(default)]
    uuid: String,
    #[serde(default)]
    ignore: String,
}

fn parse_backup_uuid(v: &str) -> ApiResult<String> {
    crate::util::canonical_uuid(v).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "The backup identifier must be a valid UUID.",
        )
    })
}

pub async fn post_backup(
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<BackupBody>,
) -> ApiResult<Response> {
    let id = parse_backup_uuid(&data.uuid)?;
    if let Err(e) = crate::filesystem::ignore::validate(&data.ignore) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, e));
    }
    let Some(adapter) = Adapter::parse(&data.adapter) else {
        return Err(ApiError::internal(format!(
            "router/backups: provided adapter is not valid: {}",
            data.adapter
        )));
    };
    tokio::spawn(async move {
        if let Err(e) = backup::run_backup(s.clone(), adapter, id, data.ignore).await {
            tracing::error!(server = %s.id(), error = %format!("{e:#}"), "router: failed to generate server backup");
        }
    });
    Ok(empty(StatusCode::ACCEPTED))
}

#[derive(Deserialize)]
pub struct RestoreBody {
    #[serde(default)]
    adapter: String,
    #[serde(default)]
    truncate_directory: bool,
    #[serde(default)]
    download_url: String,
}

pub async fn post_restore_backup(
    State(state): State<AppState>,
    ServerExt(s): ServerExt,
    Path((_, backup_id)): Path<(String, String)>,
    JsonBody(data): JsonBody<RestoreBody>,
) -> ApiResult<Response> {
    let Some(adapter) = Adapter::parse(&data.adapter) else {
        return Err(ApiError::bad_json());
    };
    let id = parse_backup_uuid(&backup_id)?;
    if adapter == Adapter::S3 && data.download_url.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "The download_url field is required when the backup adapter is set to S3.",
        ));
    }
    if adapter == Adapter::S3 {
        validate_backup_url(&state, &data.download_url)?;
    }
    s.set_restoring(true);
    if adapter == Adapter::Local {
        if let Err(e) = backup::locate_local(&state.app, &id) {
            s.set_restoring(false);
            return Err(ApiError::internal(e));
        }
        tokio::spawn(async move {
            tracing::info!(server = %s.id(), "starting restoration process for server backup using local driver");
            if let Err(e) = backup::restore(s.clone(), id, data.truncate_directory, None).await {
                tracing::error!(server = %s.id(), error = %e, "failed to restore local backup to server");
            }
            s.events.publish_str(
                events::DAEMON_MESSAGE,
                "Completed server restoration from local backup.",
            );
            s.events.publish_str(events::BACKUP_RESTORE_COMPLETED, "");
            tracing::info!(server = %s.id(), "completed server restoration from local backup");
            s.set_restoring(false);
        });
        return Ok(empty(StatusCode::ACCEPTED));
    }

    tracing::info!(server = %s.id(), "downloading backup from remote location...");
    let allow = state
        .app
        .config
        .get()
        .system
        .backups
        .restore_host_allowlist
        .clone();
    let client = crate::downloader::guarded_client(allow, None);
    let res = match client.get(&data.download_url).send().await {
        Ok(r) => r,
        Err(e) => {
            s.set_restoring(false);
            let blocked = format!("{e:?}").contains("InternalResolution");
            if blocked {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "The provided backup link resolves to a blocked address.",
                ));
            }
            return Err(ApiError::internal(e));
        }
    };
    if res.status().as_u16() != 200 {
        s.set_restoring(false);
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!(
                "The provided backup link returned an invalid response status: {}",
                res.status()
            ),
        ));
    }
    let ct = res
        .headers()
        .get("Content-Type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let media = ct.split(';').next().unwrap_or("").trim().to_lowercase();
    if media != "application/x-gzip" && media != "application/gzip" {
        s.set_restoring(false);
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("The provided backup link is not a supported content type. \"{ct}\" is not application/x-gzip."),
        ));
    }
    let size = res.content_length().unwrap_or(0);
    let (tx, rx) = tokio::sync::mpsc::channel::<bytes::Bytes>(8);
    tokio::spawn(async move {
        let mut stream = res.bytes_stream();
        while let Some(Ok(chunk)) = stream.next().await {
            if tx.send(chunk).await.is_err() {
                break;
            }
        }
    });
    let reader: Box<dyn Read + Send> = Box::new(crate::transfer::ChannelReader::new(rx));
    tokio::spawn(async move {
        tracing::info!(server = %s.id(), "starting restoration process for server backup using S3 driver");
        let remote = Some((reader, size));
        if let Err(e) = backup::restore(s.clone(), id, data.truncate_directory, remote).await {
            tracing::error!(server = %s.id(), error = %e, "failed to restore remote S3 backup to server");
        }
        s.events.publish_str(
            events::DAEMON_MESSAGE,
            "Completed server restoration from S3 backup.",
        );
        s.events.publish_str(events::BACKUP_RESTORE_COMPLETED, "");
        tracing::info!(server = %s.id(), "completed server restoration from S3 backup");
        s.set_restoring(false);
    });
    Ok(empty(StatusCode::ACCEPTED))
}

fn validate_backup_url(state: &AppState, raw: &str) -> ApiResult<()> {
    let u = url::Url::parse(raw)
        .ok()
        .filter(|u| u.host().is_some())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "The provided backup link is not a valid URL.",
            )
        })?;
    if u.scheme() != "http" && u.scheme() != "https" {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "The provided backup link must use HTTP or HTTPS.",
        ));
    }
    let allow = state
        .app
        .config
        .get()
        .system
        .backups
        .restore_host_allowlist
        .clone();
    if crate::downloader::check_literal_host(&allow, &u).is_err() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "The provided backup link resolves to a blocked address.",
        ));
    }
    Ok(())
}

pub async fn delete_backup(
    State(state): State<AppState>,
    ServerExt(_s): ServerExt,
    Path((_, backup_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let id = parse_backup_uuid(&backup_id)?;
    match backup::locate_local(&state.app, &id) {
        Ok((p, _)) => {
            if let Err(e) = std::fs::remove_file(&p) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err(ApiError::internal(e));
                }
            }
            Ok(empty(StatusCode::NO_CONTENT))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "The requested backup was not found on this server.",
        )),
        Err(e) => Err(ApiError::internal(e)),
    }
}
