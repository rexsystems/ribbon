//! `/servers/{server}/backups` and the backup service used by schedules.

use axum::extract::OriginalUri;
use axum::response::Response;
use chrono::Utc;
use hmac::{Hmac, Mac};
use reqwest::Method;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::common::*;
use super::transform;
use crate::activity::BACKUP_CLASS;
use crate::api::application::rules::Validation;
use crate::error::{ApiError, ApiResult};
use crate::models::{Backup, Node, Server, User};
use crate::state::AppState;

pub fn default_adapter(state: &AppState) -> String {
    env_value(state, "APP_BACKUP_DRIVER").unwrap_or_else(|| "wings".into())
}

// ---------------------------------------------------------------- S3

struct S3 {
    region: String,
    key: String,
    secret: String,
    bucket: String,
    endpoint: Option<String>,
    path_style: bool,
}

fn s3(state: &AppState) -> ApiResult<S3> {
    let get = |k: &str| env_value(state, k);
    Ok(S3 {
        region: get("AWS_DEFAULT_REGION").unwrap_or_else(|| "us-east-1".into()),
        key: get("AWS_ACCESS_KEY_ID").unwrap_or_default(),
        secret: get("AWS_SECRET_ACCESS_KEY").unwrap_or_default(),
        bucket: get("AWS_BACKUPS_BUCKET")
            .ok_or_else(|| ApiError::Internal(anyhow::anyhow!("AWS_BACKUPS_BUCKET is not set")))?,
        endpoint: get("AWS_ENDPOINT"),
        path_style: env_bool(state, "AWS_USE_PATH_STYLE_ENDPOINT", false),
    })
}

fn aws_encode(s: &str, keep_slash: bool) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b'/' if keep_slash => out.push('/'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("hmac");
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}

impl S3 {
    /// SigV4 presigned URL for an object.
    fn presign(&self, method: &str, object: &str, expires: i64) -> String {
        let (host, path) = match &self.endpoint {
            Some(e) => {
                let base = e.trim_end_matches('/');
                let (scheme, rest) = base.split_once("://").unwrap_or(("https", base));
                if self.path_style {
                    (
                        format!("{scheme}://{rest}"),
                        format!("/{}/{}", self.bucket, object),
                    )
                } else {
                    (
                        format!("{scheme}://{}.{rest}", self.bucket),
                        format!("/{object}"),
                    )
                }
            }
            None => {
                if self.path_style {
                    (
                        format!("https://s3.{}.amazonaws.com", self.region),
                        format!("/{}/{}", self.bucket, object),
                    )
                } else {
                    (
                        format!("https://{}.s3.{}.amazonaws.com", self.bucket, self.region),
                        format!("/{object}"),
                    )
                }
            }
        };
        let host_only = host
            .split_once("://")
            .map(|(_, h)| h)
            .unwrap_or(&host)
            .to_string();
        let now = Utc::now();
        let date = now.format("%Y%m%d").to_string();
        let stamp = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let mut params = [
            (
                "X-Amz-Algorithm".to_string(),
                "AWS4-HMAC-SHA256".to_string(),
            ),
            (
                "X-Amz-Credential".to_string(),
                format!("{}/{scope}", self.key),
            ),
            ("X-Amz-Date".to_string(), stamp.clone()),
            ("X-Amz-Expires".to_string(), expires.to_string()),
            ("X-Amz-SignedHeaders".to_string(), "host".to_string()),
        ];
        params.sort();
        let query = params
            .iter()
            .map(|(k, v)| format!("{}={}", aws_encode(k, false), aws_encode(v, false)))
            .collect::<Vec<_>>()
            .join("&");
        let canonical_path = aws_encode(&path, true);
        let canonical = format!(
            "{method}\n{canonical_path}\n{query}\nhost:{host_only}\n\nhost\nUNSIGNED-PAYLOAD"
        );
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",
            hex::encode(Sha256::digest(canonical.as_bytes()))
        );
        let k = hmac(format!("AWS4{}", self.secret).as_bytes(), &date);
        let k = hmac(&k, &self.region);
        let k = hmac(&k, "s3");
        let k = hmac(&k, "aws4_request");
        let sig = hex::encode(hmac(&k, &to_sign));
        format!("{host}{canonical_path}?{query}&X-Amz-Signature={sig}")
    }
}

fn object_key(server: &Server, b: &Backup) -> String {
    format!("{}/{}.tar.gz", server.uuid, b.uuid)
}

/// `DownloadLinkService`.
pub fn download_link(
    state: &AppState,
    server: &Server,
    node: &Node,
    b: &Backup,
    user: &User,
) -> ApiResult<String> {
    if b.disk == "s3" {
        return Ok(s3(state)?.presign("GET", &object_key(server, b), 300));
    }
    let token = crate::wings::node_token(state, node)?;
    let address = crate::wings::node_url(node);
    let jwt = crate::jwt::NodeJwt::new(
        &state.config.app_url,
        &address,
        &format!("{}{}", user.id, server.uuid),
        chrono::Duration::minutes(15),
    )
    .user(&user.uuid)
    .claim("backup_uuid", json!(b.uuid))
    .claim("server_uuid", json!(server.uuid))
    .scope("backup-download")
    .sign(&token);
    Ok(format!("{address}/download/backup?token={jwt}"))
}

// ---------------------------------------------------------------- services

/// `DeleteBackupService`.
pub async fn delete_backup(
    state: &AppState,
    server: &Server,
    node: &Node,
    b: &Backup,
) -> ApiResult<()> {
    if b.is_locked != 0 && b.is_successful && b.completed_at.is_some() {
        return Err(display(
            "BackupLockedException",
            "Cannot delete a backup that is marked as locked.",
        ));
    }
    if b.disk == "s3" {
        let mut tx = state.db.begin().await?;
        sqlx::query("UPDATE backups SET deleted_at = UTC_TIMESTAMP(), updated_at = UTC_TIMESTAMP() WHERE id = ?").bind(b.id).execute(&mut *tx).await?;
        let url = s3(state)?.presign("DELETE", &object_key(server, b), 300);
        let resp = state
            .http
            .delete(url)
            .send()
            .await
            .map_err(|e| ApiError::Internal(e.into()))?;
        if !resp.status().is_success() && resp.status().as_u16() != 404 {
            return Err(ApiError::Internal(anyhow::anyhow!(
                "S3 delete failed with status {}",
                resp.status()
            )));
        }
        tx.commit().await?;
        return Ok(());
    }
    let d = Daemon { state, node };
    if let Err(f) = d
        .call_raw(
            Method::DELETE,
            &format!("/api/servers/{}/backup/{}", server.uuid, b.uuid),
            None,
        )
        .await
    {
        if f.status != Some(404) {
            return Err(f.into_api(true));
        }
    }
    sqlx::query("UPDATE backups SET deleted_at = UTC_TIMESTAMP(), updated_at = UTC_TIMESTAMP() WHERE id = ?").bind(b.id).execute(&state.db).await?;
    Ok(())
}

/// `InitiateBackupService::handle`.
pub async fn initiate_backup(
    state: &AppState,
    server: &Server,
    node: &Node,
    name: Option<String>,
    ignored: Vec<String>,
    locked: bool,
    override_limit: bool,
) -> ApiResult<Backup> {
    let _turn = one_at_a_time(Making::Backup(server.id)).await;
    let limit = env_int(state, "BACKUP_THROTTLE_LIMIT", 2);
    let period = env_int(state, "BACKUP_THROTTLE_PERIOD", 600);
    if period > 0 {
        let recent: Vec<Backup> = sqlx::query_as("SELECT * FROM backups WHERE server_id = ? AND (completed_at IS NULL OR is_successful = 1) AND created_at >= DATE_SUB(UTC_TIMESTAMP(), INTERVAL ? SECOND)").bind(server.id).bind(period).fetch_all(&state.db).await?;
        if recent.len() as i64 >= limit {
            return Err(err(
                429,
                "TooManyRequestsHttpException",
                format!(
                    "Only {limit} backups may be generated within a {period} second span of time."
                ),
            ));
        }
    }
    let successful: Vec<Backup> = sqlx::query_as("SELECT * FROM backups WHERE server_id = ? AND deleted_at IS NULL AND (completed_at IS NULL OR is_successful = 1) ORDER BY created_at").bind(server.id).fetch_all(&state.db).await?;
    let blimit = server.backup_limit as i64;
    if blimit == 0 || successful.len() as i64 >= blimit {
        let too_many = || {
            display("TooManyBackupsException", format!("Cannot create a new backup, this server has reached its limit of {blimit} backups."))
        };
        if !override_limit || blimit <= 0 {
            return Err(too_many());
        }
        let Some(oldest) = successful.iter().find(|b| b.is_locked == 0) else {
            return Err(too_many());
        };
        delete_backup(state, server, node, oldest).await?;
    }
    let uuid = uuid::Uuid::new_v4().to_string();
    let name = name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("Backup at {}", Utc::now().format("%Y-%m-%d %H:%M:%S")));
    let ignored: Vec<String> = ignored.into_iter().filter(|s| !s.is_empty()).collect();
    let adapter = default_adapter(state);
    let mut tx = state.db.begin().await?;
    let res = sqlx::query("INSERT INTO backups (server_id, uuid, is_successful, is_locked, name, ignored_files, disk, bytes, created_at, updated_at) VALUES (?, ?, 0, ?, ?, ?, ?, 0, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
        .bind(server.id)
        .bind(&uuid)
        .bind(locked)
        .bind(&name)
        .bind(serde_json::to_string(&ignored).unwrap_or_else(|_| "[]".into()))
        .bind(&adapter)
        .execute(&mut *tx)
        .await?;
    let d = Daemon { state, node };
    d.call(
        Method::POST,
        &format!("/api/servers/{}/backup", server.uuid),
        Some(&json!({ "adapter": adapter, "uuid": uuid, "ignore": ignored.join("\n") })),
    )
    .await?;
    tx.commit().await?;
    Ok(sqlx::query_as("SELECT * FROM backups WHERE id = ?")
        .bind(res.last_insert_id())
        .fetch_one(&state.db)
        .await?)
}

// ---------------------------------------------------------------- endpoints

pub async fn index(srv: Srv, OriginalUri(uri): OriginalUri) -> ApiResult<Response> {
    srv.authorize("backup.read")?;
    let q = query_map(&uri);
    let per = match q.get("per_page") {
        None => 20,
        Some(_) => per_page(&q, 20, 50),
    }
    .min(50);
    let page = current_page(&q);
    let st = &srv.state;
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM backups WHERE server_id = ? AND deleted_at IS NULL",
    )
    .bind(srv.server.id)
    .fetch_one(&st.db)
    .await?;
    let rows: Vec<Backup> = sqlx::query_as(&format!("SELECT * FROM backups WHERE server_id = ? AND deleted_at IS NULL ORDER BY id LIMIT {} OFFSET {}", per.max(0), ((page - 1) * per).max(0))).bind(srv.server.id).fetch_all(&st.db).await?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM backups WHERE server_id = ? AND deleted_at IS NULL AND (completed_at IS NULL OR is_successful = 1)").bind(srv.server.id).fetch_one(&st.db).await?;
    let path = uri.path().to_string();
    let bare: axum::http::Uri = path.parse().unwrap_or_default();
    let mut out = paginate(
        st,
        rows.iter().map(transform::backup).collect(),
        total,
        page,
        per,
        &path,
        &bare,
    );
    let pagination = out["meta"]["pagination"].take();
    out["meta"] = json!({ "backup_count": count, "pagination": pagination });
    Ok(ok(out))
}

pub async fn store(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("backup.create")?;
    Validation::new(&input.data)
        .rules("name", "nullable|string|max:191")
        .rules("is_locked", "nullable|boolean")
        .rules("ignored", "nullable|string")
        .run_sync()?;
    let ignored: Vec<String> = input
        .str("ignored")
        .unwrap_or_default()
        .split('\n')
        .map(String::from)
        .collect();
    let locked = srv.can("backup.delete") && input.boolean("is_locked");
    let b = initiate_backup(
        &srv.state,
        &srv.server,
        &srv.node,
        input.str("name"),
        ignored,
        locked,
        false,
    )
    .await?;
    srv.activity("server:backup.start")
        .subject(BACKUP_CLASS, b.id)
        .prop("name", b.name.clone())
        .prop("locked", input.boolean("is_locked"))
        .log(&srv.state)
        .await;
    Ok(ok(transform::backup(&b)))
}

/// Ribbon only: how far the backups being made and a restore are.
pub async fn progress(srv: Srv) -> ApiResult<Response> {
    srv.authorize("backup.read")?;
    let path = format!("/api/servers/{}/progress", srv.server.uuid);
    let (supported, data) = match srv.daemon().call_raw(Method::GET, &path, None).await {
        Ok(v) => {
            let ops = v.get("operations").and_then(Value::as_array);
            let ops = ops.map(|l| l.iter().filter_map(transform::backup_operation).collect());
            (true, ops.unwrap_or_default())
        }
        // Pterodactyl's Wings and older Ribbon nodes can't tell.
        Err(f) if f.status == Some(404) => (false, vec![]),
        Err(f) => return Err(f.into_api(true)),
    };
    let mut res = crate::fractal::list(data);
    res["meta"] = json!({ "supported": supported });
    Ok(ok(res))
}

pub async fn view(srv: Srv) -> ApiResult<Response> {
    srv.authorize("backup.read")?;
    let b = srv.backup.as_ref().ok_or_else(model_not_found)?;
    Ok(ok(transform::backup(b)))
}

pub async fn download(srv: Srv) -> ApiResult<Response> {
    srv.authorize("backup.download")?;
    let b = srv.backup.as_ref().ok_or_else(model_not_found)?;
    if b.disk != "s3" && b.disk != "wings" {
        return Err(bad_request(
            "The backup requested references an unknown disk driver type and cannot be downloaded.",
        ));
    }
    let url = download_link(&srv.state, &srv.server, &srv.node, b, &srv.auth.user)?;
    srv.activity("server:backup.download")
        .subject(BACKUP_CLASS, b.id)
        .prop("name", b.name.clone())
        .log(&srv.state)
        .await;
    Ok(ok(
        json!({ "object": "signed_url", "attributes": { "url": url } }),
    ))
}

pub async fn toggle_lock(srv: Srv) -> ApiResult<Response> {
    srv.authorize("backup.delete")?;
    let b = srv.backup.clone().ok_or_else(model_not_found)?;
    let event = if b.is_locked != 0 {
        "server:backup.unlock"
    } else {
        "server:backup.lock"
    };
    sqlx::query("UPDATE backups SET is_locked = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(b.is_locked == 0)
        .bind(b.id)
        .execute(&srv.state.db)
        .await?;
    srv.activity(event)
        .subject(BACKUP_CLASS, b.id)
        .prop("name", b.name.clone())
        .log(&srv.state)
        .await;
    let fresh: Backup = sqlx::query_as("SELECT * FROM backups WHERE id = ?")
        .bind(b.id)
        .fetch_one(&srv.state.db)
        .await?;
    Ok(ok(transform::backup(&fresh)))
}

pub async fn restore(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    resource_limit(&srv.state, &srv.server, "backup")?;
    srv.authorize("backup.restore")?;
    Validation::new(&input.data)
        .rules("truncate", "required|boolean")
        .run_sync()?;
    let b = srv.backup.clone().ok_or_else(model_not_found)?;
    if srv.server.status.is_some() {
        return Err(bad_request(
            "This server is not currently in a state that allows for a backup to be restored.",
        ));
    }
    if !b.is_successful || b.completed_at.is_none() {
        return Err(bad_request(
            "This backup cannot be restored at this time: not completed or failed.",
        ));
    }
    let st = &srv.state;
    let url = if b.disk == "s3" {
        Some(download_link(
            st,
            &srv.server,
            &srv.node,
            &b,
            &srv.auth.user,
        )?)
    } else {
        None
    };
    let truncate = input.boolean("truncate");
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "UPDATE servers SET status = 'restoring_backup', updated_at = UTC_TIMESTAMP() WHERE id = ?",
    )
    .bind(srv.server.id)
    .execute(&mut *tx)
    .await?;
    srv.daemon()
        .call(Method::POST, &format!("/api/servers/{}/backup/{}/restore", srv.server.uuid, b.uuid), Some(&json!({ "adapter": b.disk, "truncate_directory": truncate, "download_url": url.unwrap_or_default() })))
        .await?;
    tx.commit().await?;
    srv.activity("server:backup.restore")
        .subject(BACKUP_CLASS, b.id)
        .prop("name", b.name.clone())
        .prop(
            "truncate",
            input.data.get("truncate").cloned().unwrap_or(Value::Null),
        )
        .log(st)
        .await;
    Ok(no_content())
}

pub async fn delete(srv: Srv) -> ApiResult<Response> {
    srv.authorize("backup.delete")?;
    let b = srv.backup.clone().ok_or_else(model_not_found)?;
    delete_backup(&srv.state, &srv.server, &srv.node, &b).await?;
    srv.activity("server:backup.delete")
        .subject(BACKUP_CLASS, b.id)
        .prop("name", b.name.clone())
        .prop("failed", !b.is_successful)
        .log(&srv.state)
        .await;
    Ok(no_content())
}
