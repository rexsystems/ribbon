//! Ribbon: the panel's look (Admin > Theme studio) and the images it uses.
//!
//! The look is one JSON document in `settings`; the web UI turns it into CSS
//! and checks every value itself, so the panel only stores it. Images are files
//! in the data directory, named after their content.

use std::path::PathBuf;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::common::*;
use crate::auth::{Auth, KEY_TYPE_APPLICATION};
use crate::db::{set_setting, setting};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

const SETTING: &str = "ribbon:look";
/// `settings.value` is a TEXT column (64 KiB).
const MAX_LOOK: usize = 60 * 1024;
pub const MAX_IMAGE: usize = 8 * 1024 * 1024;
/// An uploaded image nobody published yet is kept this long.
const UNUSED_FOR: Duration = Duration::from_secs(24 * 3600);

/// The published look, or null for the default one.
pub async fn current(state: &AppState) -> ApiResult<Value> {
    Ok(setting(&state.db, SETTING)
        .await?
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null))
}

fn dir(state: &AppState) -> PathBuf {
    crate::update::data_dir(state).join("theme")
}

fn may_write(auth: &Auth) -> ApiResult<()> {
    admin_only(auth)?;
    // Same rule as the panel settings: an application key needs write access.
    if auth
        .api_key()
        .is_some_and(|k| k.key_type == KEY_TYPE_APPLICATION && k.r_users & 2 == 0)
    {
        return Err(ApiError::forbidden());
    }
    Ok(())
}

pub async fn get(State(st): State<AppState>, auth: Auth) -> ApiResult<Response> {
    admin_only(&auth)?;
    Ok(ok(json!({ "look": current(&st).await? })))
}

pub async fn put(State(st): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Response> {
    may_write(&auth)?;
    let body: Value = serde_json::from_slice(&body)
        .map_err(|e| display_err("BadJsonFormatException", format!("Not valid JSON: {e}.")))?;
    let text = match body.get("look") {
        Some(Value::Null) => None,
        Some(look @ Value::Object(_)) => Some(look.to_string()),
        _ => {
            return Err(display_err(
                "InvalidLook",
                "`look` must be an object or null.",
            ))
        }
    };
    if text.as_ref().is_some_and(|t| t.len() > MAX_LOOK) {
        return Err(display_err(
            "LookTooLarge",
            "This theme is too large to save. Shorten the custom CSS.",
        ));
    }
    set_setting(&st.db, SETTING, text.as_deref()).await?;
    remove_unused(dir(&st), text.unwrap_or_default()).await;
    Ok(ok(json!({ "look": current(&st).await? })))
}

async fn remove_unused(dir: PathBuf, look: String) {
    let _ = tokio::task::spawn_blocking(move || {
        for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let old = f
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > UNUSED_FOR);
            if old && content_type(&name).is_some() && !look.contains(&name) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    })
    .await;
}

/// The image type, from the content rather than what the browser claims.
fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    if b.starts_with(b"\xff\xd8\xff") {
        return Some("jpg");
    }
    if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        return Some("webp");
    }
    if b.len() > 12 && &b[4..8] == b"ftyp" && matches!(&b[8..12], b"avif" | b"avis") {
        return Some("avif");
    }
    let head = String::from_utf8_lossy(&b[..b.len().min(1024)]).to_ascii_lowercase();
    let head = head.trim_start_matches('\u{feff}').trim_start();
    if head.starts_with("<svg") || (head.starts_with("<?xml") && head.contains("<svg")) {
        return Some("svg");
    }
    None
}

/// The type of a stored image, or None if this isn't a name we give out.
fn content_type(name: &str) -> Option<&'static str> {
    let (hash, ext) = name.split_once('.')?;
    if hash.len() != 32 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(match ext {
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}

pub async fn upload(State(st): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Response> {
    may_write(&auth)?;
    let ext = sniff(&body).ok_or_else(|| {
        display_err(
            "UnsupportedImage",
            "Upload a PNG, JPEG, WebP, AVIF, GIF or SVG image.",
        )
    })?;
    let name = format!("{}.{ext}", &hex::encode(Sha256::digest(&body))[..32]);
    let dir = dir(&st);
    let path = dir.join(&name);
    let write = async {
        tokio::fs::create_dir_all(&dir).await?;
        tokio::fs::write(&path, &body).await
    };
    if let Err(e) = write.await {
        tracing::warn!(error = %e, path = %path.display(), "could not store a theme image");
        return Err(display_err(
            "ImageNotStored",
            format!(
                "The panel can't write to {}: {e}. Use an image link instead, or set RIBBON_DATA_DIR to a folder it can write to.",
                dir.display()
            ),
        ));
    }
    Ok(created(
        json!({ "url": format!("/api/ribbon/theme/{name}") }),
    ))
}

/// Public: the sign-in page shows these too.
pub async fn image(State(st): State<AppState>, Path(name): Path<String>) -> Response {
    let Some(mime) = content_type(&name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(data) = tokio::fs::read(dir(&st).join(&name)).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
        // An SVG opened on its own must not run scripts on the panel's origin.
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; img-src data:; sandbox",
        )
        .body(Body::from(data))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_types() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(sniff(b"\0\0\0\x20ftypavif\0\0"), Some("avif"));
        assert_eq!(sniff(b"  <svg xmlns=\"x\"></svg>"), Some("svg"));
        assert_eq!(sniff(b"<?xml version=\"1.0\"?><svg/>"), Some("svg"));
        assert_eq!(sniff(b"<html><svg></svg></html>"), None);
        assert_eq!(sniff(b""), None);
    }

    #[test]
    fn only_our_names() {
        let h = "0123456789abcdef0123456789abcdef";
        assert_eq!(content_type(&format!("{h}.png")), Some("image/png"));
        for bad in [
            "../../etc/passwd",
            "x.png",
            &format!("{h}.html"),
            &format!("{h}.png/.."),
            h,
        ] {
            assert_eq!(content_type(bad), None, "{bad}");
        }
    }
}
