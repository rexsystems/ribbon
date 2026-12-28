use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Multipart, Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{empty, ApiError, ApiResult, AppState, JsonBody, ServerExt};
use crate::environment::ProcessState;
use crate::events;
use crate::server::Server;
use crate::tokens;
use crate::transfer::{self, Transfer};

#[derive(Deserialize)]
pub struct OutgoingBody {
    #[serde(default)]
    url: String,
    #[serde(default)]
    token: String,
}

pub async fn post_outgoing(
    State(state): State<AppState>,
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<OutgoingBody>,
) -> ApiResult<Response> {
    if data.url.is_empty() || data.token.is_empty() {
        return Err(ApiError::bad_json());
    }
    if !s.start_transferring() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "The server cannot be transferred while it is being transferred, installed, or restored.",
        ));
    }
    if s.env.state() != ProcessState::Offline {
        if let Err(e) = s.env.wait_for_stop(Duration::from_secs(15), false).await {
            if !e.to_string().to_lowercase().contains("no such container") {
                s.set_transferring(false);
                return Err(ApiError::internal(format!(
                    "failed to stop server for transfer: {e}"
                )));
            }
        }
    }
    let t = Transfer::new(s.clone());
    if !state.outgoing.add(t.clone()) {
        s.set_transferring(false);
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "A transfer is already in progress for this server.",
        ));
    }
    let outgoing = state.outgoing.clone();
    tokio::spawn(async move {
        let res = transfer::push_archive_to_target(t.clone(), data.url, data.token).await;
        outgoing.remove(&t);
        if let Err(e) = res {
            t.set_status(if t.cancel.is_cancelled() {
                transfer::Status::Cancelled
            } else {
                transfer::Status::Failed
            });
            if let Err(err) = t
                .server
                .app
                .client
                .set_transfer_status(t.server.id(), false)
                .await
            {
                tracing::error!(server = %t.server.id(), subsystem = "transfer", error = %err, "failed to set transfer status");
            }
            t.server
                .events
                .publish_str(events::TRANSFER_STATUS, "failure");
            t.server.set_transferring(false);
            if t.cancel.is_cancelled() {
                tracing::debug!(server = %t.server.id(), "transfer canceled");
                t.send_message("Canceled.");
                return;
            }
            tracing::error!(server = %t.server.id(), error = %e, "failed to push archive to target");
            return;
        }
        t.set_status(transfer::Status::Completed);
        tracing::debug!(server = %t.server.id(), "transfer complete");
    });
    Ok(empty(StatusCode::ACCEPTED))
}

pub async fn delete_outgoing(
    State(state): State<AppState>,
    ServerExt(s): ServerExt,
) -> ApiResult<Response> {
    if !s.is_transferring() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "Server is not currently being transferred.",
        ));
    }
    let Some(t) = state.outgoing.get(s.id()) else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "Server is not currently being transferred.",
        ));
    };
    t.cancel();
    Ok(empty(StatusCode::ACCEPTED))
}

pub async fn delete_incoming(
    State(state): State<AppState>,
    Path(server): Path<String>,
) -> ApiResult<Response> {
    let Some(t) = state.incoming.get(&server) else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "Server is not currently being transferred.",
        ));
    };
    t.cancel();
    Ok(empty(StatusCode::ACCEPTED))
}

async fn complete_incoming(state: &AppState, t: &Arc<Transfer>, successful: bool) {
    state.incoming.remove(t);
    t.set_status(if successful {
        transfer::Status::Completed
    } else {
        transfer::Status::Failed
    });
    let s = &t.server;
    if !successful {
        s.events.publish_str(events::TRANSFER_STATUS, "failure");
        state.manager.remove_ptr(s);
        s.cleanup_for_destroy();
        if let Err(e) = s.env.destroy().await {
            tracing::warn!(server = %s.id(), error = %e, "failed to remove server environment");
        }
        let _ = std::fs::remove_dir_all(s.fs.path());
    }
    if let Err(e) = state
        .app
        .client
        .set_transfer_status(s.id(), successful)
        .await
    {
        tracing::error!(server = %s.id(), status = successful, error = %e, "failed to set transfer status on panel");
    }
    if successful {
        s.set_transferring(false);
        s.events.publish_str(events::TRANSFER_STATUS, "success");
    }
}

pub async fn post_incoming(
    State(state): State<AppState>,
    headers: HeaderMap,
    multipart: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> ApiResult<Response> {
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let mut parts = auth.splitn(2, ' ');
    let (scheme, token) = (parts.next().unwrap_or(""), parts.next());
    let Some(token) = token.filter(|_| scheme == "Bearer") else {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "The required authorization headers were not present in the request.",
        ));
    };
    let (_, secret) = state.app.config.token();
    let claims = tokens::parse(token, secret.as_bytes()).map_err(ApiError::internal)?;
    if !claims.has_scope(tokens::SCOPE_TRANSFER) || claims.transfer_denylisted() {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden."));
    }
    let uuid = claims
        .sub
        .as_deref()
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .map(|u| u.to_string())
        .ok_or_else(|| ApiError::internal("invalid transfer subject"))?;
    if state.incoming.get(&uuid).is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "A transfer is already in progress for this server.",
        ));
    }
    if state.manager.get(&uuid).is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "A server with this identifier already exists on this instance.",
        ));
    }
    let server: Arc<Server> = match state.app.client.get_server_configuration(&uuid).await {
        Ok(cfg) => match state
            .manager
            .init_server(&uuid, &cfg.settings, &cfg.process_configuration)
        {
            Ok(s) => s,
            Err(e) => {
                let _ = state.app.client.set_transfer_status(&uuid, false).await;
                return Err(ApiError::internal(e));
            }
        },
        Err(e) => {
            let _ = state.app.client.set_transfer_status(&uuid, false).await;
            return Err(ApiError::internal(e));
        }
    };
    server.set_transferring(true);
    if !state.manager.add_if_missing(server.clone()) {
        server.cleanup_for_destroy();
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "A server with this identifier already exists on this instance.",
        ));
    }
    let t = Transfer::new(server.clone());
    if !state.incoming.add(t.clone()) {
        state.manager.remove_ptr(&server);
        server.cleanup_for_destroy();
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "A transfer is already in progress for this server.",
        ));
    }

    let result = receive(&t, multipart).await;
    let ok = result.is_ok();
    complete_incoming(&state, &t, ok).await;
    result?;
    Ok(empty(StatusCode::OK))
}

async fn receive(
    t: &Arc<Transfer>,
    multipart: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> ApiResult<()> {
    let mut mp = multipart.map_err(|e| {
        ApiError::internal(format!(
            "invalid content type, expected \"multipart/form-data\": {e}"
        ))
    })?;
    let mut hasher = Some(Sha256::new());
    let mut digest: Option<Vec<u8>> = None;
    let (mut has_archive, mut has_checksum, mut verified) = (false, false, false);
    loop {
        let field = tokio::select! {
            f = mp.next_field() => f.map_err(ApiError::internal)?,
            _ = t.cancel.cancelled() => break,
        };
        let Some(mut field) = field else { break };
        match field.name() {
            Some("archive") => {
                t.server
                    .ensure_data_directory()
                    .await
                    .map_err(ApiError::internal)?;
                let (tx, rx) = tokio::sync::mpsc::channel::<bytes::Bytes>(16);
                let fs = t.server.fs.clone();
                let limit = t.server.app.config.get().system.transfers.download_limit;
                let extractor = tokio::task::spawn_blocking(move || {
                    crate::filesystem::archive::extract_transfer(
                        &fs,
                        transfer::ChannelReader::new(rx).with_limit_mib(limit),
                    )
                });
                let mut h = hasher.take().unwrap_or_default();
                let mut feed_err = None;
                loop {
                    let chunk = tokio::select! {
                        c = field.chunk() => c,
                        _ = t.cancel.cancelled() => { feed_err = Some(ApiError::internal("context canceled")); break; }
                    };
                    match chunk {
                        Ok(Some(c)) => {
                            h.update(&c);
                            if tx.send(c).await.is_err() {
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            feed_err = Some(ApiError::internal(e));
                            break;
                        }
                    }
                }
                drop(tx);
                let res = extractor.await.map_err(ApiError::internal)?;
                if let Some(e) = feed_err {
                    return Err(e);
                }
                res.map_err(ApiError::from)?;
                digest = Some(h.finalize().to_vec());
                has_archive = true;
            }
            Some("checksum") => {
                if !has_archive {
                    return Err(ApiError::internal(
                        "archive must be sent before the checksum",
                    ));
                }
                has_checksum = true;
                let v = field.bytes().await.map_err(ApiError::internal)?;
                let v = &v[..v.len().min(128)];
                let expected =
                    hex::decode(String::from_utf8_lossy(v).trim()).map_err(ApiError::internal)?;
                let actual = digest.clone().unwrap_or_default();
                if expected != actual {
                    return Err(ApiError::internal("checksums don't match"));
                }
                verified = true;
            }
            _ => continue,
        }
    }
    if !has_archive || !has_checksum {
        return Err(ApiError::internal("missing archive or checksum"));
    }
    if !verified {
        return Err(ApiError::internal("checksums don't match"));
    }
    t.server
        .create_environment()
        .await
        .map_err(ApiError::internal)?;
    Ok(())
}
