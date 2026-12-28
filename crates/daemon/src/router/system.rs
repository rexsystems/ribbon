use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{empty, ApiError, ApiResult, AppState, JsonBody};
use crate::config::PanelConfiguration;
use crate::server::power::PowerAction;
use crate::system_info;

#[derive(Deserialize)]
pub struct SystemQuery {
    v: Option<String>,
}

pub async fn get_system(
    State(state): State<AppState>,
    Query(q): Query<SystemQuery>,
) -> ApiResult<Response> {
    let info = system_info::gather(&state.app.docker)
        .await
        .map_err(ApiError::internal)?;
    if q.v.as_deref() == Some("2") {
        return Ok(Json(info).into_response());
    }
    Ok(Json(json!({
        "architecture": info["system"]["architecture"],
        "cpu_count": info["system"]["cpu_threads"],
        "kernel_version": info["system"]["kernel_version"],
        "os": info["system"]["os_type"],
        "version": info["version"],
    }))
    .into_response())
}

pub async fn get_servers(State(state): State<AppState>) -> Json<Value> {
    Json(Value::Array(
        state
            .manager
            .all()
            .iter()
            .map(|s| s.api_response())
            .collect(),
    ))
}

#[derive(Deserialize)]
pub struct CreateServer {
    #[serde(default)]
    uuid: String,
    #[serde(default)]
    start_on_completion: bool,
}

pub async fn post_create_server(
    State(state): State<AppState>,
    JsonBody(data): JsonBody<CreateServer>,
) -> ApiResult<Response> {
    if state.manager.get(&data.uuid).is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "A server with this identifier already exists on this instance.",
        ));
    }
    if !crate::util::is_uuid_v4(&data.uuid) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "The data provided in the request could not be validated.",
        ));
    }
    let cfg = state
        .app
        .client
        .get_server_configuration(&data.uuid)
        .await
        .map_err(|e| {
            ApiError::internal(format!(
                "installer: could not get server configuration from remote API: {e}"
            ))
        })?;
    let server = state
        .manager
        .init_server(&data.uuid, &cfg.settings, &cfg.process_configuration)
        .map_err(|e| {
            ApiError::internal(format!("installer: could not init server instance: {e}"))
        })?;
    if !state.manager.add_if_missing(server.clone()) {
        server.cleanup_for_destroy();
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "A server with this identifier already exists on this instance.",
        ));
    }
    let start = data.start_on_completion;
    tokio::spawn(async move {
        if let Err(e) = server.create_environment().await {
            tracing::error!(server = %server.id(), error = %e, "failed to create server environment during install process");
            return;
        }
        if let Err(e) = server.install().await {
            tracing::error!(server = %server.id(), error = %e, "failed to run install process for server");
            return;
        }
        if start {
            tracing::debug!(server_id = %server.id(), "starting server after successful installation");
            if let Err(e) = server.handle_power_action(PowerAction::Start, 30).await {
                tracing::error!(server_id = %server.id(), action = "start", error = %e, "encountered error processing a server power action in the background");
            }
        } else {
            tracing::debug!(server_id = %server.id(), "skipping automatic start after successful server installation");
        }
    });
    Ok(empty(StatusCode::ACCEPTED))
}

pub async fn post_update(
    State(state): State<AppState>,
    JsonBody(body): JsonBody<Value>,
) -> ApiResult<Json<Value>> {
    let mut cfg = (*state.app.config.get()).clone();
    if cfg.ignore_panel_config_updates {
        return Ok(Json(json!({"applied": false})));
    }
    // Merge the incoming payload over the current panel-managed values.
    let mut current = serde_json::to_value(cfg.panel_configuration()).unwrap_or_default();
    merge(&mut current, body);
    let mut update: PanelConfiguration =
        serde_json::from_value(current).map_err(|_| ApiError::bad_json())?;
    update.api.ssl.cert = cfg.api.ssl.cert.clone();
    update.api.ssl.key = cfg.api.ssl.key.clone();
    cfg.apply_panel_configuration(update);
    let token = cfg.resolve_token(true).map_err(ApiError::internal)?;
    if token.0.is_empty() || token.1.is_empty() {
        return Err(ApiError::internal(
            "config: refusing to apply an update with an empty authentication token",
        ));
    }
    cfg.write_to(state.app.config.path())
        .map_err(ApiError::internal)?;
    state.app.config.set(cfg);
    state.app.config.set_token(token);
    Ok(Json(json!({"applied": true})))
}

fn merge(dst: &mut Value, src: Value) {
    match (dst, src) {
        (Value::Object(d), Value::Object(s)) => {
            for (k, v) in s {
                match d.get_mut(&k) {
                    Some(existing) if existing.is_object() && v.is_object() => merge(existing, v),
                    _ => {
                        d.insert(k, v);
                    }
                }
            }
        }
        (d, s) => *d = s,
    }
}

#[derive(Deserialize)]
pub struct Deauthorize {
    #[serde(default)]
    user: String,
    #[serde(default)]
    servers: Vec<String>,
}

pub async fn post_deauthorize_user(
    State(state): State<AppState>,
    JsonBody(data): JsonBody<Deauthorize>,
) -> StatusCode {
    let targets: Vec<Arc<crate::server::Server>> = if data.servers.is_empty() {
        state.manager.all()
    } else {
        data.servers
            .iter()
            .filter_map(|u| state.manager.get(u))
            .collect()
    };
    for s in targets {
        crate::tokens::deny_for_server(s.id(), &data.user);
        s.websockets.cancel_user(&data.user);
        s.sftp.cancel(&data.user);
    }
    StatusCode::NO_CONTENT
}
