//! Requests to the project sites and version APIs: fixed hosts, timeouts,
//! size limits and a short in-memory cache. Users only ever send ids; every
//! URL is built here or taken from an API answer and checked against a host list.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use dashmap::DashMap;
use futures::StreamExt;
use once_cell::sync::Lazy;
use serde_json::Value;
use tokio::io::AsyncWriteExt;

use crate::error::{ApiError, ApiResult};

const JSON_LIMIT: usize = 12 << 20;
const CACHE_LIMIT: usize = 48 << 20;

static CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .user_agent(format!("rexsystems/ribbon/{}", ribbon_updater::VERSION))
        .connect_timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
        .build()
        .expect("http client")
});

struct Entry {
    at: Instant,
    ttl: Duration,
    size: usize,
    value: Arc<Value>,
}
static CACHE: Lazy<DashMap<String, Entry>> = Lazy::new(DashMap::new);

fn remember(key: &str, value: &Arc<Value>, size: usize, ttl: Duration) {
    let total: usize = CACHE.iter().map(|e| e.size).sum();
    if total + size > CACHE_LIMIT || CACHE.len() > 2000 {
        CACHE.retain(|_, e| e.at.elapsed() < e.ttl);
        if CACHE.iter().map(|e| e.size).sum::<usize>() + size > CACHE_LIMIT {
            CACHE.clear();
        }
    }
    CACHE.insert(
        key.to_string(),
        Entry {
            at: Instant::now(),
            ttl,
            size,
            value: value.clone(),
        },
    );
}

fn upstream(name: &str, what: &str) -> ApiError {
    ApiError::new(
        axum::http::StatusCode::BAD_GATEWAY,
        "ExtensionSourceException",
        format!("{name} {what}"),
    )
}

fn unreachable(name: &str) -> ApiError {
    upstream(name, "can't be reached right now. Try again in a moment.")
}

async fn read_limited(resp: reqwest::Response, limit: usize, name: &str) -> ApiResult<Bytes> {
    if resp.content_length().unwrap_or(0) > limit as u64 {
        return Err(upstream(name, "sent more data than expected."));
    }
    let mut out = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| unreachable(name))?;
        if out.len() + chunk.len() > limit {
            return Err(upstream(name, "sent more data than expected."));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out.into())
}

async fn send(name: &str, rb: reqwest::RequestBuilder) -> ApiResult<Option<reqwest::Response>> {
    let resp = rb
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| {
            tracing::warn!(source = name, error = %e, "extension request failed");
            unreachable(name)
        })?;
    match resp.status().as_u16() {
        200 => Ok(Some(resp)),
        204 | 404 | 410 => Ok(None),
        429 => Err(ApiError::too_many(format!(
            "{name} is limiting this panel's requests. Try again in a minute."
        ))),
        s => {
            tracing::warn!(source = name, status = s, "extension request refused");
            Err(upstream(
                name,
                &format!("answered with an error ({s}). Try again later."),
            ))
        }
    }
}

/// GET a JSON document, None when it doesn't exist.
pub async fn get_json(name: &str, url: &str, ttl: Duration) -> ApiResult<Option<Arc<Value>>> {
    if let Some(e) = CACHE.get(url).filter(|e| e.at.elapsed() < e.ttl) {
        return Ok(Some(e.value.clone()));
    }
    let Some(resp) = send(name, CLIENT.get(url)).await? else {
        return Ok(None);
    };
    let bytes = read_limited(resp, JSON_LIMIT, name).await?;
    let value: Arc<Value> = Arc::new(
        serde_json::from_slice(&bytes)
            .map_err(|_| upstream(name, "sent an answer Ribbon can't read."))?,
    );
    remember(url, &value, bytes.len(), ttl);
    Ok(Some(value))
}

pub async fn post_json(name: &str, url: &str, body: &Value) -> ApiResult<Value> {
    let Some(resp) = send(name, CLIENT.post(url).json(body)).await? else {
        return Ok(Value::Null);
    };
    let bytes = read_limited(resp, JSON_LIMIT, name).await?;
    serde_json::from_slice(&bytes).map_err(|_| upstream(name, "sent an answer Ribbon can't read."))
}

/// A small file kept in memory, with its content type.
pub async fn get_bytes(name: &str, url: &str, limit: usize) -> ApiResult<Option<(Bytes, String)>> {
    let Some(resp) = send(name, CLIENT.get(url)).await? else {
        return Ok(None);
    };
    let ctype = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    Ok(Some((read_limited(resp, limit, name).await?, ctype)))
}

/// Download to a temporary file, for archives the panel has to look into.
pub async fn download(name: &str, url: &str, limit: u64) -> ApiResult<tempfile::TempPath> {
    let resp = CLIENT
        .get(url)
        .timeout(Duration::from_secs(300))
        .send()
        .await
        .map_err(|_| unreachable(name))?;
    if resp.status().as_u16() != 200 {
        return Err(upstream(name, "didn't send the file."));
    }
    let too_big = || {
        ApiError::display(format!(
            "This file is too large to install from the panel (over {} MB).",
            limit >> 20
        ))
    };
    if resp.content_length().unwrap_or(0) > limit {
        return Err(too_big());
    }
    let io = |e: std::io::Error| ApiError::Internal(e.into());
    let (std_file, path) = tempfile::NamedTempFile::new().map_err(io)?.into_parts();
    let mut file = tokio::fs::File::from_std(std_file);
    let mut stream = resp.bytes_stream();
    let mut size = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| unreachable(name))?;
        size += chunk.len() as u64;
        if size > limit {
            return Err(too_big());
        }
        file.write_all(&chunk).await.map_err(io)?;
    }
    file.flush().await.map_err(io)?;
    Ok(path)
}

/// The daemon doesn't follow redirects (GitHub releases do redirect), so they
/// are followed here first, only to hosts from the list.
pub async fn resolve_redirects(url: &str, hosts: &[&str]) -> ApiResult<String> {
    let mut url = check_url(url, hosts)?;
    if url.starts_with("https://cdn.modrinth.com/") {
        return Ok(url);
    }
    for _ in 0..4 {
        let resp = CLIENT
            .head(&url)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|_| unreachable("The download host"))?;
        if !resp.status().is_redirection() {
            return Ok(url);
        }
        let next = resp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .and_then(|l| url::Url::parse(&url).ok()?.join(l).ok())
            .ok_or_else(|| unreachable("The download host"))?;
        url = check_url(next.as_str(), hosts)?;
    }
    Err(ApiError::display("A download redirects too many times."))
}

/// Accept a download URL only over https and from one of these hosts.
pub fn check_url(url: &str, hosts: &[&str]) -> ApiResult<String> {
    let bad = || ApiError::display("The source gave a download address Ribbon doesn't trust.");
    let u = url::Url::parse(url).map_err(|_| bad())?;
    let ok = u.scheme() == "https"
        && u.port().is_none()
        && u.username().is_empty()
        && u.password().is_none()
        && u.host_str().is_some_and(|h| hosts.contains(&h));
    if ok {
        Ok(u.to_string())
    } else {
        Err(bad())
    }
}

pub fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Ids and slugs that end up in a URL path.
pub fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+!@$()`'\"".contains(&b))
        && !s.contains("..")
}

/// A file name from an API made safe to write: no separators, no hidden or
/// special names, and one of the expected extensions. None if nothing usable is left.
pub fn safe_file_name(name: &str, extensions: &[&str]) -> Option<String> {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = last
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim().trim_start_matches('.').trim();
    let (stem, ext) = clean.rsplit_once('.')?;
    if stem.is_empty()
        || !extensions
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e.trim_start_matches('.')))
    {
        return None;
    }
    // ext4 allows 255 bytes; leave room for the temporary name.
    let mut stem = stem.to_string();
    while stem.len() + ext.len() > 200 {
        stem.pop();
    }
    Some(format!("{stem}.{ext}"))
}

/// A relative path from an archive or index. None when it could leave the server
/// folder or isn't a plain path.
pub fn safe_path(path: &str) -> Option<String> {
    if path.is_empty() || path.len() > 1000 || path.contains(['\\', '\0', ':']) {
        return None;
    }
    if path.starts_with('/') || path.chars().any(char::is_control) {
        return None;
    }
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty()
        || parts
            .iter()
            .any(|p| matches!(*p, "." | "..") || p.len() > 255)
    {
        return None;
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        let jar = |s| safe_file_name(s, &["jar"]);
        assert_eq!(
            jar("LuckPerms-5.5.jar").as_deref(),
            Some("LuckPerms-5.5.jar")
        );
        assert_eq!(jar("../../evil.jar").as_deref(), Some("evil.jar"));
        assert_eq!(jar("..\\..\\evil.jar").as_deref(), Some("evil.jar"));
        assert_eq!(jar("...hidden.jar").as_deref(), Some("hidden.jar"));
        assert_eq!(jar("a\n:b.JAR").as_deref(), Some("a__b.JAR"));
        assert_eq!(jar("Rex-1.0+b39.jar").as_deref(), Some("Rex-1.0+b39.jar"));
        for bad in ["", ".jar", "..", "plugin.zip", "plugin", "dir/", "x.jar/"] {
            assert_eq!(jar(bad), None, "{bad:?}");
        }
        assert!(jar(&format!("{}.jar", "é".repeat(300))).unwrap().len() <= 204);
    }

    #[test]
    fn paths() {
        assert_eq!(safe_path("mods/a.jar").as_deref(), Some("mods/a.jar"));
        assert_eq!(safe_path("config//x/").as_deref(), Some("config/x"));
        for bad in [
            "",
            "/etc/passwd",
            "../a",
            "a/../b",
            "a/./b",
            "C:/x",
            "a\\b",
            "/",
            "a\0b",
            "a\nb",
        ] {
            assert_eq!(safe_path(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn urls() {
        let h = &["cdn.modrinth.com"];
        assert!(check_url("https://cdn.modrinth.com/data/x/y.jar", h).is_ok());
        for bad in [
            "http://cdn.modrinth.com/x",
            "https://cdn.modrinth.com:8443/x",
            "https://cdn.modrinth.com@evil.example/x",
            "https://evil.example/cdn.modrinth.com",
            "https://cdn.modrinth.com.evil.example/x",
            "file:///etc/passwd",
            "nope",
        ] {
            assert!(check_url(bad, h).is_err(), "{bad}");
        }
    }

    #[test]
    fn ids() {
        assert!(valid_id("rex-stacker") && valid_id("mOFQcHQ1NB"));
        for bad in ["", "..", "a/b", "a?b", "a b", ".x", "a#", "a%2f"] {
            assert!(!valid_id(bad), "{bad:?}");
        }
    }
}
