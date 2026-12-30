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
    let max = env_int(
        &srv.state,
        "PTERODACTYL_FILES_MAX_EDIT_SIZE",
        1024 * 1024 * 4,
    );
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
    let body = resp.bytes().await.map_err(|_| {
        DaemonFailure {
            status: None,
            body: Value::Null,
            request_id: String::new(),
        }
        .into_api(true)
    })?;
    srv.activity("server:file.read")
        .prop("file", file)
        .log(&srv.state)
        .await;
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=UTF-8")], body).into_response())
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
    srv.activity("server:file.download")
        .prop("file", file)
        .log(&srv.state)
        .await;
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
    Ok(no_content())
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
    fn decode_paths() {
        assert_eq!(rawurldecode("/a%20b+c"), "/a b+c");
        assert_eq!(rawurldecode("%2Fsrv%2F"), "/srv/");
        assert_eq!(rawurldecode("bad%zz%"), "bad%zz%");
        assert_eq!(rawurldecode("x%4"), "x%4");
    }
}
