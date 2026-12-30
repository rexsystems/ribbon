//! `/servers/{server}/files/*`, proxied to the node daemon.

use std::time::Duration;

use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use reqwest::Method;
use serde_json::{json, Map, Value};

use super::common::*;
use super::transform;
use crate::api::application::rules::Validation;
use crate::error::ApiResult;
use crate::fractal::{item, list};

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// `%XX` decoding like PHP's `rawurldecode` (no `+` to space).
pub fn rawurldecode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (
                (b[i + 1] as char).to_digit(16),
                (b[i + 2] as char).to_digit(16),
            ) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn root_or_slash(input: &ClientInput) -> Value {
    input.get("root").cloned().unwrap_or(json!("/"))
}

fn root_raw(input: &ClientInput) -> Value {
    input.data.get("root").cloned().unwrap_or(Value::Null)
}

pub async fn list_dir(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    Validation::new(&input.data)
        .rules("directory", "sometimes|nullable|string")
        .run_sync()?;
    let dir = input.str("directory").unwrap_or_else(|| "/".into());
    let v = srv
        .daemon()
        .call(
            Method::GET,
            &format!(
                "/api/servers/{}/files/list-directory?directory={}",
                srv.server.uuid,
                enc(&dir)
            ),
            None,
        )
        .await?;
    let items = v.as_array().cloned().unwrap_or_default();
    Ok(ok(list(items.iter().map(transform::file_object).collect())))
}

pub async fn contents(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.read-content")?;
    Validation::new(&input.data)
        .rules("file", "required|string")
        .run_sync()?;
    let file = input.str("file").unwrap_or_default();
    let d = srv.daemon();
    let rb = d.request(
        Method::GET,
        &format!(
            "/api/servers/{}/files/contents?file={}",
            srv.server.uuid,
            enc(&file)
        ),
    )?;
    let resp = d.send(rb).await.map_err(|f| f.into_api(true))?;
    let max = max_edit_size(&srv);
    let length = resp
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);
    if max > 0 && length > max {
        return Err(display(
            "FileSizeTooLargeException",
            "The file you are attempting to open is too large to view in the file editor.",
        ));
    }
    let body = resp.bytes().await.map_err(|_| unreachable_node())?;
    srv.activity("server:file.read")
        .prop("file", file)
        .log(&srv.state)
        .await;
    let hash = content_hash(&body);
    Ok((
        [(header::CONTENT_TYPE, "text/plain; charset=UTF-8")],
        [(HASH_HEADER, hash)],
        body,
    )
        .into_response())
}

/// Ribbon only: which content was read or written, for `expect` in [`write`].
const HASH_HEADER: &str = "x-file-hash";

fn content_hash(body: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(body))
}

/// What a file is right now, as far as saving over it goes.
#[derive(Debug, PartialEq)]
enum Current {
    Missing,
    /// Larger than what the editor opens.
    Large,
    Hash(String),
}

/// `expect` is the hash of the content the editor started from, or `none` for a file
/// that shouldn't be there yet. Gives the reason not to save.
fn save_conflict(expect: &str, now: &Current) -> Option<&'static str> {
    match (expect, now) {
        ("none", Current::Missing) => None,
        ("none", _) => Some("There is already a file with this name."),
        (_, Current::Missing) => Some("This file was deleted since it was opened."),
        (hash, Current::Hash(h)) if h.eq_ignore_ascii_case(hash) => None,
        _ => Some("This file was changed on the server since it was opened."),
    }
}

async fn current_content(srv: &Srv, file: &str) -> ApiResult<Current> {
    let d = srv.daemon();
    let path = format!(
        "/api/servers/{}/files/contents?file={}",
        srv.server.uuid,
        enc(file)
    );
    let resp = match d.send(d.request(Method::GET, &path)?).await {
        Ok(r) => r,
        // Without a reason it's no answer about the file.
        Err(f) if f.status == Some(404) && f.body.get("error").is_some() => {
            return Ok(Current::Missing)
        }
        Err(f) => return Err(f.into_api(true)),
    };
    let max = max_edit_size(srv);
    if max > 0 && resp.content_length().is_some_and(|n| n > max as u64) {
        return Ok(Current::Large);
    }
    let body = resp.bytes().await.map_err(|_| unreachable_node())?;
    Ok(Current::Hash(content_hash(&body)))
}

fn unreachable_node() -> crate::error::ApiError {
    DaemonFailure {
        status: None,
        body: Value::Null,
        request_id: String::new(),
    }
    .into_api(true)
}

fn max_edit_size(srv: &Srv) -> i64 {
    env_int(
        &srv.state,
        "PTERODACTYL_FILES_MAX_EDIT_SIZE",
        1024 * 1024 * 4,
    )
}

fn signed(srv: &Srv, scope: &str, claims: Map<String, Value>, path: &str) -> ApiResult<String> {
    let token = crate::wings::node_token(&srv.state, &srv.node)?;
    let address = crate::wings::node_url(&srv.node);
    let mut jwt = crate::jwt::NodeJwt::new(
        &srv.state.config.app_url,
        &address,
        &format!("{}{}", srv.auth.user.id, srv.server.uuid),
        chrono::Duration::minutes(15),
    )
    .user(&srv.auth.user.uuid);
    for (k, v) in claims {
        jwt = jwt.claim(&k, v);
    }
    let jwt = jwt.scope(scope).sign(&token);
    Ok(format!("{address}{path}?token={jwt}"))
}

pub async fn download(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.read-content")?;
    Validation::new(&input.data)
        .rules("file", "required|string")
        .run_sync()?;
    let file = input.str("file").unwrap_or_default();
    let mut claims = Map::new();
    claims.insert("file_path".into(), json!(rawurldecode(&file)));
    claims.insert("server_uuid".into(), json!(srv.server.uuid));
    let url = signed(&srv, "file-download", claims, "/download/file")?;
    // Ribbon only: the page shows a picture, nobody takes the file along.
    let event = if input.boolean("view") {
        "server:file.read"
    } else {
        "server:file.download"
    };
    srv.activity(event).prop("file", file).log(&srv.state).await;
    Ok(ok(
        json!({ "object": "signed_url", "attributes": { "url": url } }),
    ))
}

pub async fn upload(srv: Srv) -> ApiResult<Response> {
    srv.authorize("file.create")?;
    let mut claims = Map::new();
    claims.insert("server_uuid".into(), json!(srv.server.uuid));
    let url = signed(&srv, "file-upload", claims, "/upload/file")?;
    Ok(ok(
        json!({ "object": "signed_url", "attributes": { "url": url } }),
    ))
}

pub async fn rename(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.update")?;
    Validation::new(&input.data)
        .rules("root", "required|nullable|string")
        .rules("files", "required|array")
        .rules("files.*", "array")
        .rules("files.*.to", "required|string")
        .rules("files.*.from", "required|string")
        .run_sync()?;
    let files = input.data.get("files").cloned().unwrap_or(json!([]));
    srv.daemon()
        .call(
            Method::PUT,
            &format!("/api/servers/{}/files/rename", srv.server.uuid),
            Some(&json!({ "root": root_or_slash(&input), "files": files })),
        )
        .await?;
    srv.activity("server:file.rename")
        .prop("directory", root_raw(&input))
        .prop("files", files)
        .log(&srv.state)
        .await;
    Ok(no_content())
}

pub async fn copy(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.create")?;
    Validation::new(&input.data)
        .rules("location", "required|string")
        .run_sync()?;
    let location = input.data.get("location").cloned().unwrap_or(Value::Null);
    let mut body = json!({ "location": location });
    if in_background(&input) {
        body["background"] = json!(true);
    }
    let answer = srv
        .daemon()
        .call(
            Method::POST,
            &format!("/api/servers/{}/files/copy", srv.server.uuid),
            Some(&body),
        )
        .await?;
    srv.activity("server:file.copy")
        .prop("file", location)
        .log(&srv.state)
        .await;
    if in_background(&input) && answer.get("identifier").is_some() {
        return Ok(started(&answer));
    }
    Ok(no_content())
}

pub async fn write(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.create")?;
    Validation::new(&input.data)
        .rules("file", "required|string")
        .run_sync()?;
    let file = input.str("file").unwrap_or_default();
    // Ribbon only: don't save over what someone else changed meanwhile.
    let expect = input.str("expect");
    if let Some(expect) = &expect {
        let now = current_content(&srv, &file).await?;
        if let Some(why) = save_conflict(expect, &now) {
            return Err(err(409, "FileChangedException", why));
        }
    }
    let d = srv.daemon();
    let rb = d
        .request(
            Method::POST,
            &format!(
                "/api/servers/{}/files/write?file={}",
                srv.server.uuid,
                enc(&file)
            ),
        )?
        .body(input.raw.clone());
    d.send(rb).await.map_err(|f| f.into_api(true))?;
    srv.activity("server:file.write")
        .prop("file", file)
        .log(&srv.state)
        .await;
    let hash = content_hash(&input.raw);
    Ok((StatusCode::NO_CONTENT, [(HASH_HEADER, hash)]).into_response())
}

/// Ribbon only: `"background": true` asks the node to answer right away. The answer
/// is then 202 with the operation's id, and `/files/operations` tells how far it is.
/// A node that doesn't know the word finishes first and answers as it always does.
fn in_background(input: &ClientInput) -> bool {
    input.data.get("background") == Some(&Value::Bool(true))
}

fn started(v: &Value) -> Response {
    let id = v.get("identifier").cloned().unwrap_or(Value::Null);
    let body = item("file_operation", json!({ "id": id }));
    (StatusCode::ACCEPTED, axum::Json(body)).into_response()
}

/// Ribbon only: what the node is compressing, extracting, downloading or copying for
/// this server, and what ended in the last minutes.
pub async fn operations(srv: Srv) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    let d = srv.daemon();
    let path = |p: &str| format!("/api/servers/{}/files/{p}", srv.server.uuid);
    let listed = match d.call_raw(Method::GET, &path("operations"), None).await {
        Ok(v) => v.get("operations").and_then(Value::as_array).cloned(),
        Err(f) if f.status == Some(404) => None,
        Err(f) => return Err(f.into_api(true)),
    };
    let (supported, data): (bool, Vec<Value>) = match listed {
        Some(ops) => (true, ops.iter().map(transform::file_operation).collect()),
        // Pterodactyl's Wings and older Ribbon nodes only tell about downloads.
        None => {
            let v = d.call_raw(Method::GET, &path("pull"), None).await;
            let v = v.unwrap_or(Value::Null);
            let downloads = v.get("downloads").and_then(Value::as_array);
            let data = downloads
                .map(|l| l.iter().map(transform::file_download).collect())
                .unwrap_or_default();
            (false, data)
        }
    };
    let mut res = list(data);
    res["meta"] = json!({ "supported": supported });
    Ok(ok(res))
}

pub async fn compress(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.archive")?;
    Validation::new(&input.data)
        .rules("root", "sometimes|nullable|string")
        .rules("files", "required|array")
        .rules("files.*", "string")
        .run_sync()?;
    let files = input.data.get("files").cloned().unwrap_or(json!([]));
    let d = srv.daemon();
    let mut body = json!({ "root": root_or_slash(&input), "files": files });
    if in_background(&input) {
        body["background"] = json!(true);
    }
    let rb = d
        .request(
            Method::POST,
            &format!("/api/servers/{}/files/compress", srv.server.uuid),
        )?
        .timeout(Duration::from_secs(900))
        .body(body.to_string());
    let resp = d.send(rb).await.map_err(|f| f.into_api(true))?;
    let accepted = resp.status() == StatusCode::ACCEPTED;
    let file: Value = resp.json().await.unwrap_or(Value::Null);
    srv.activity("server:file.compress")
        .prop("directory", root_raw(&input))
        .prop("files", files)
        .log(&srv.state)
        .await;
    if accepted {
        return Ok(started(&file));
    }
    Ok(ok(transform::file_object(&file)))
}

pub async fn decompress(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.create")?;
    Validation::new(&input.data)
        .rules("root", "sometimes|nullable|string")
        .rules("file", "required|string")
        .run_sync()?;
    let file = input.data.get("file").cloned().unwrap_or(Value::Null);
    let d = srv.daemon();
    let mut body = json!({ "root": root_or_slash(&input), "file": file });
    if in_background(&input) {
        body["background"] = json!(true);
    }
    let rb = d
        .request(
            Method::POST,
            &format!("/api/servers/{}/files/decompress", srv.server.uuid),
        )?
        .timeout(Duration::from_secs(900))
        .body(body.to_string());
    let resp = d.send(rb).await.map_err(|f| f.into_api(true))?;
    srv.activity("server:file.decompress")
        .prop("directory", root_raw(&input))
        .prop("files", file)
        .log(&srv.state)
        .await;
    if resp.status() == StatusCode::ACCEPTED {
        return Ok(started(&resp.json().await.unwrap_or(Value::Null)));
    }
    Ok(no_content())
}

pub async fn delete(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.delete")?;
    Validation::new(&input.data)
        .rules("root", "required|nullable|string")
        .rules("files", "required|array")
        .rules("files.*", "string")
        .run_sync()?;
    let files = input.data.get("files").cloned().unwrap_or(json!([]));
    srv.daemon()
        .call(
            Method::POST,
            &format!("/api/servers/{}/files/delete", srv.server.uuid),
            Some(&json!({ "root": root_or_slash(&input), "files": files })),
        )
        .await?;
    srv.activity("server:file.delete")
        .prop("directory", root_raw(&input))
        .prop("files", files)
        .log(&srv.state)
        .await;
    Ok(no_content())
}

// ------------------------------------------------- trash and search (Ribbon only)

/// Pterodactyl's Wings and older Ribbon nodes don't know the route at all, while a
/// file that isn't there comes with a reason.
fn unknown_route(f: &DaemonFailure) -> bool {
    matches!(f.status, Some(404 | 405)) && f.body.get("error").is_none()
}

async fn ribbon_call(
    srv: &Srv,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> ApiResult<Option<Value>> {
    let d = srv.daemon();
    let path = format!("/api/servers/{}/files/{path}", srv.server.uuid);
    let mut rb = d.request(method, &path)?.timeout(Duration::from_secs(28));
    if let Some(b) = body {
        rb = rb.body(b.to_string());
    }
    match d.send(rb).await {
        Ok(r) => Ok(Some(r.json().await.unwrap_or(Value::Null))),
        Err(f) if unknown_route(&f) => Ok(None),
        Err(f) => Err(f.into_api(true)),
    }
}

fn needs_update() -> crate::error::ApiError {
    err(
        400,
        "NodeTooOldException",
        "The node of this server is too old for this. Update ribbon-wings there first.",
    )
}

/// What was deleted in the last week and can be brought back.
pub async fn trash(srv: Srv) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    let v = ribbon_call(&srv, Method::GET, "trash", None).await?;
    let supported = v.is_some();
    let v = v.unwrap_or(Value::Null);
    let entries = v.get("entries").and_then(Value::as_array);
    let data = entries
        .map(|l| l.iter().map(|e| item("trash_entry", e.clone())).collect())
        .unwrap_or_default();
    let mut res = list(data);
    res["meta"] = json!({ "supported": supported, "size": v.get("size"), "days": v.get("days") });
    Ok(ok(res))
}

/// Like `delete`, but into the trash. Never deletes for good instead.
pub async fn trash_put(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.delete")?;
    Validation::new(&input.data)
        .rules("root", "required|nullable|string")
        .rules("files", "required|array")
        .rules("files.*", "string")
        .run_sync()?;
    let files = input.data.get("files").cloned().unwrap_or(json!([]));
    let body = json!({ "root": root_or_slash(&input), "files": files });
    ribbon_call(&srv, Method::POST, "trash", Some(&body))
        .await?
        .ok_or_else(needs_update)?;
    srv.activity("server:file.trash")
        .prop("directory", root_raw(&input))
        .prop("files", files)
        .log(&srv.state)
        .await;
    Ok(no_content())
}

pub async fn trash_restore(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.create")?;
    Validation::new(&input.data)
        .rules("entries", "required|array")
        .rules("entries.*", "string")
        .run_sync()?;
    let body = json!({ "entries": input.data.get("entries") });
    let v = ribbon_call(&srv, Method::POST, "trash/restore", Some(&body))
        .await?
        .ok_or_else(needs_update)?;
    let restored = v.get("restored").cloned().unwrap_or(json!([]));
    srv.activity("server:file.trash-restore")
        .prop("files", restored.clone())
        .log(&srv.state)
        .await;
    Ok(ok(
        json!({ "object": "restored_files", "attributes": { "files": restored } }),
    ))
}

/// `entries` for good, or everything with `"all": true`.
pub async fn trash_delete(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.delete")?;
    let all = input.data.get("all") == Some(&Value::Bool(true));
    if !all {
        Validation::new(&input.data)
            .rules("entries", "required|array")
            .rules("entries.*", "string")
            .run_sync()?;
    }
    let entries = input.data.get("entries").cloned().unwrap_or(json!([]));
    let body = json!({ "entries": entries, "all": all });
    ribbon_call(&srv, Method::POST, "trash/delete", Some(&body))
        .await?
        .ok_or_else(needs_update)?;
    srv.activity("server:file.trash-delete")
        .prop("all", all)
        .log(&srv.state)
        .await;
    Ok(no_content())
}

/// File names, and with `text` what is in the files.
pub async fn search(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    let text = input.boolean("text");
    if text {
        srv.authorize("file.read-content")?;
    }
    Validation::new(&input.data)
        .rules("directory", "sometimes|nullable|string")
        .rules("query", "required|string|max:200")
        .run_sync()?;
    let query = input.str("query").unwrap_or_default();
    let directory = input.str("directory").unwrap_or_else(|| "/".into());
    let body = json!({
        "directory": directory,
        "query": query,
        "case_sensitive": input.boolean("case_sensitive"),
        "text": text,
    });
    let found = ribbon_call(&srv, Method::POST, "search", Some(&body))
        .await?
        .ok_or_else(needs_update)?;
    if text {
        srv.activity("server:file.search")
            .prop("directory", directory)
            .prop("name", query)
            .log(&srv.state)
            .await;
    }
    Ok(ok(json!({ "object": "file_search", "attributes": found })))
}

pub async fn create_folder(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.create")?;
    Validation::new(&input.data)
        .rules("root", "sometimes|nullable|string")
        .rules("name", "required|string")
        .run_sync()?;
    let name = input.data.get("name").cloned().unwrap_or(Value::Null);
    srv.daemon()
        .call(
            Method::POST,
            &format!("/api/servers/{}/files/create-directory", srv.server.uuid),
            Some(&json!({ "name": name, "path": root_or_slash(&input) })),
        )
        .await?;
    srv.activity("server:file.create-directory")
        .prop("name", name)
        .prop("directory", root_raw(&input))
        .log(&srv.state)
        .await;
    Ok(no_content())
}

pub async fn chmod(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.update")?;
    Validation::new(&input.data)
        .rules("root", "required|nullable|string")
        .rules("files", "required|array")
        .rules("files.*.file", "required|string")
        .rules("files.*.mode", "required|numeric")
        .run_sync()?;
    let files = input.data.get("files").cloned().unwrap_or(json!([]));
    srv.daemon()
        .call(
            Method::POST,
            &format!("/api/servers/{}/files/chmod", srv.server.uuid),
            Some(&json!({ "root": root_or_slash(&input), "files": files })),
        )
        .await?;
    Ok(no_content())
}

pub async fn pull(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    resource_limit(&srv.state, &srv.server, "filepull")?;
    srv.authorize("file.create")?;
    Validation::new(&input.data)
        .rules("url", "required|string|url")
        .rules("directory", "nullable|string")
        .rules("filename", "nullable|string")
        .rules("use_header", "boolean")
        .rules("foreground", "boolean")
        .run_sync()?;
    let mut body = Map::new();
    body.insert(
        "url".into(),
        input.data.get("url").cloned().unwrap_or(Value::Null),
    );
    body.insert(
        "root".into(),
        input.get("directory").cloned().unwrap_or(json!("/")),
    );
    for (from, to) in [
        ("filename", "file_name"),
        ("use_header", "use_header"),
        ("foreground", "foreground"),
    ] {
        if let Some(v) = input.get(from) {
            body.insert(to.into(), v.clone());
        }
    }
    let answer = srv
        .daemon()
        .call(
            Method::POST,
            &format!("/api/servers/{}/files/pull", srv.server.uuid),
            Some(&Value::Object(body)),
        )
        .await?;
    srv.activity("server:file.pull")
        .prop(
            "directory",
            input.data.get("directory").cloned().unwrap_or(Value::Null),
        )
        .prop("url", input.data.get("url").cloned().unwrap_or(Value::Null))
        .log(&srv.state)
        .await;
    if in_background(&input) && answer.get("identifier").is_some() {
        return Ok(started(&answer));
    }
    Ok(no_content())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_over_a_change_is_refused() {
        let opened = content_hash(b"motd=hi");
        let same = Current::Hash(content_hash(b"motd=hi"));
        let other = Current::Hash(content_hash(b"motd=hello"));
        assert_eq!(save_conflict(&opened, &same), None);
        assert!(save_conflict(&opened, &other).unwrap().contains("changed"));
        assert!(save_conflict(&opened, &Current::Large)
            .unwrap()
            .contains("changed"));
        assert!(save_conflict(&opened, &Current::Missing)
            .unwrap()
            .contains("deleted"));
        // A new file: only when there is none.
        assert_eq!(save_conflict("none", &Current::Missing), None);
        assert!(save_conflict("none", &same).unwrap().contains("already"));
        assert!(save_conflict("none", &Current::Large).is_some());
        // Nothing that isn't the hash passes for it.
        assert!(save_conflict("", &same).is_some() && save_conflict("x", &same).is_some());
    }

    #[test]
    fn an_old_node_is_not_a_missing_file() {
        let f = |status, body| DaemonFailure {
            status,
            body,
            request_id: String::new(),
        };
        assert!(unknown_route(&f(Some(404), Value::Null)));
        assert!(!unknown_route(&f(
            Some(404),
            json!({ "error": "not found" })
        )));
        assert!(!unknown_route(&f(None, Value::Null)));
        assert!(!unknown_route(&f(Some(500), Value::Null)));
    }

    #[test]
    fn decode_paths() {
        assert_eq!(rawurldecode("/a%20b+c"), "/a b+c");
        assert_eq!(rawurldecode("%2Fsrv%2F"), "/srv/");
        assert_eq!(rawurldecode("bad%zz%"), "bad%zz%");
        assert_eq!(rawurldecode("x%4"), "x%4");
    }
}
