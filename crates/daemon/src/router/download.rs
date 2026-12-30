//! JWT authenticated download/upload endpoints (no bearer token).

use axum::body::Body;
use axum::extract::{Multipart, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::Response;
use futures::TryStreamExt;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::files::go_quote;
use super::{empty, ApiError, ApiResult, AppState, ClientIp};
use crate::activity;
use crate::filesystem::FsError;
use crate::tokens::{self, Claims};

#[derive(Deserialize)]
pub struct TokenQuery {
    #[serde(default)]
    token: String,
    #[serde(default)]
    directory: String,
}

fn parse_token(state: &AppState, token: &str) -> ApiResult<Claims> {
    let (_, secret) = state.app.config.token();
    tokens::parse(token, secret.as_bytes()).map_err(ApiError::internal)
}

fn not_found_resource() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "The requested resource was not found on this server.",
    )
}

fn attachment(file: std::fs::File, size: u64, name: &str) -> Response {
    let stream = tokio_util::io::ReaderStream::new(tokio::fs::File::from_std(file));
    let mut res = Response::new(Body::from_stream(stream));
    let h = res.headers_mut();
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename={}", go_quote(name))) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    res
}

pub async fn get_backup(
    State(state): State<AppState>,
    Query(q): Query<TokenQuery>,
) -> ApiResult<Response> {
    let c = parse_token(&state, &q.token)?;
    if state.manager.get(&c.server_uuid).is_none()
        || c.denylisted()
        || !c.is_unique_request()
        || !c.has_scope(tokens::SCOPE_BACKUP_DOWNLOAD)
    {
        return Err(not_found_resource());
    }
    let Some(id) = crate::util::canonical_uuid(&c.backup_uuid) else {
        return Err(ApiError::internal("invalid backup uuid"));
    };
    let (p, m) = match crate::backup::locate_local(&state.app, &id) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "The requested backup was not found on this server.",
            ))
        }
        Err(e) => return Err(ApiError::internal(e)),
    };
    let f = std::fs::File::open(&p).map_err(ApiError::internal)?;
    Ok(attachment(f, m.len(), &format!("{id}.tar.gz")))
}

pub async fn get_file(
    State(state): State<AppState>,
    Query(q): Query<TokenQuery>,
) -> ApiResult<Response> {
    let c = parse_token(&state, &q.token)?;
    let server = state.manager.get(&c.server_uuid);
    let Some(s) = server.filter(|_| {
        !c.denylisted() && c.is_unique_request() && c.has_scope(tokens::SCOPE_FILE_DOWNLOAD)
    }) else {
        return Err(not_found_resource());
    };
    s.fs.is_ignored(&[&c.file_path])?;
    let (f, st) = s.fs.file(&c.file_path)?;
    if st.info.is_dir() {
        return Err(not_found_resource());
    }
    Ok(attachment(f, st.info.size.max(0) as u64, &st.info.name))
}

pub async fn post_upload(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Query(q): Query<TokenQuery>,
    multipart: Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> ApiResult<Response> {
    let c = parse_token(&state, &q.token)?;
    let server = state.manager.get(&c.server_uuid);
    let Some(s) = server.filter(|_| {
        !c.denylisted() && c.is_unique_request() && c.has_scope(tokens::SCOPE_FILE_UPLOAD)
    }) else {
        return Err(not_found_resource());
    };
    let Ok(mut mp) = multipart else {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "Failed to get multipart form data from request.",
        ));
    };
    let limit_mb = state.app.config.get().api.upload_limit;
    let limit = limit_mb * 1024 * 1024;
    let mut found = false;
    // Files of a folder that is uploaded whole ("world/region/r.0.0.mca") are one line
    // in the activity log for each request, not hundreds.
    let mut folders = std::collections::BTreeSet::new();
    let log = |file: String| {
        let mut meta = Map::new();
        meta.insert("file".into(), Value::String(file));
        meta.insert("directory".into(), Value::String(clean_dir(&q.directory)));
        s.new_activity(Some(&c.user_uuid), &ip, activity::FILE_UPLOADED, meta);
    };
    loop {
        let field = match mp.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(_) => {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "Failed to get multipart form data from request.",
                ))
            }
        };
        if field.name() != Some("files") {
            continue;
        }
        let Some(name) = field
            .file_name()
            .map(|n| n.to_string())
            .filter(|n| !n.is_empty())
        else {
            continue;
        };
        found = true;
        let p = format!("{}/{}", q.directory.trim_end_matches('/'), name);
        s.fs.is_ignored(&[&p])?;
        let stream = field.map_err(std::io::Error::other);
        let reader = tokio_util::io::StreamReader::new(stream);
        use tokio::io::AsyncReadExt;
        let limited = reader.take(limit as u64 + 1);
        let n =
            s.fs.write_from_async(&p, limited)
                .await
                .map_err(|e: FsError| ApiError::from(e))?;
        if n > limit {
            let _ = s.fs.delete(&p);
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                format!(
                    "File {name} is larger than the maximum file upload size of {limit_mb} MB."
                ),
            ));
        }
        match name.trim_start_matches('/').split_once('/') {
            Some((folder, _)) => {
                folders.insert(format!("{folder}/"));
            }
            None => log(name),
        }
    }
    folders.into_iter().for_each(log);
    if !found {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "No files were found on the request body.",
        ));
    }
    Ok(empty(StatusCode::OK))
}

/// Go `filepath.Clean`.
fn clean_dir(p: &str) -> String {
    let abs = p.starts_with('/');
    let mut parts: Vec<&str> = vec![];
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                if parts.last().map(|l| *l != "..").unwrap_or(false) {
                    parts.pop();
                } else if !abs {
                    parts.push("..");
                }
            }
            o => parts.push(o),
        }
    }
    let j = parts.join("/");
    match (abs, j.is_empty()) {
        (true, _) => format!("/{j}"),
        (false, true) => ".".into(),
        (false, false) => j,
    }
}
