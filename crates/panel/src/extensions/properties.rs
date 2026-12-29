//! `server.properties` as a form. Comments, order and unknown keys are kept.

use axum::response::Response;
use serde_json::{json, Value};

use super::minecraft;
use super::node::Files;
use super::{require, Ext};
use crate::api::client::common::{no_content, ok, ClientInput, Srv};
use crate::error::{as_str, ApiError, ApiResult};

pub const FILE: &str = "/server.properties";

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('f') => out.push('\x0c'),
            Some('u') => {
                let hex: String = it.by_ref().take(4).collect();
                let unit = u32::from_str_radix(&hex, 16).ok();
                // Characters outside the BMP are written as two escapes.
                let ch = match unit {
                    Some(hi) if (0xd800..0xdc00).contains(&hi) => {
                        let rest: String = it.clone().take(6).collect();
                        let lo = rest
                            .strip_prefix("\\u")
                            .and_then(|h| u32::from_str_radix(h, 16).ok())
                            .filter(|lo| (0xdc00..0xe000).contains(lo));
                        lo.and_then(|lo| {
                            it.nth(5);
                            char::from_u32(0x10000 + ((hi - 0xd800) << 10) + (lo - 0xdc00))
                        })
                    }
                    Some(u) => char::from_u32(u),
                    None => None,
                };
                out.push(ch.unwrap_or('\u{fffd}'));
            }
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}

/// Like Java's `Properties.store`: everything outside ASCII as `\uXXXX`, which
/// every Minecraft version reads.
fn escape(s: &str, key: bool) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\t' => out.push_str("\\t"),
            ' ' if key || i == 0 => out.push_str("\\ "),
            ':' | '=' => {
                out.push('\\');
                out.push(c);
            }
            '#' | '!' if key && i == 0 => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_ascii() => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{u:04X}"));
                }
            }
        }
    }
    out
}

/// Split a line into raw key and raw value, None for comments and blank lines.
fn split(line: &str) -> Option<(&str, &str)> {
    let t = line.trim_start();
    if t.is_empty() || t.starts_with(['#', '!']) {
        return None;
    }
    let mut escaped = false;
    for (i, c) in t.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if matches!(c, '=' | ':') || c.is_whitespace() {
            let rest = t[i..].trim_start();
            let rest = rest.strip_prefix(['=', ':']).unwrap_or(rest);
            return Some((&t[..i], rest.trim_start()));
        }
    }
    Some((t, ""))
}

pub fn parse(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(split)
        .map(|(k, v)| (unescape(k), unescape(v)))
        .collect()
}

pub fn get(text: &str, key: &str) -> Option<String> {
    parse(text)
        .into_iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// Change values in place; new keys go to the end.
pub fn apply(text: &str, changes: &[(String, String)]) -> String {
    let mut left: Vec<&(String, String)> = changes.iter().collect();
    let mut out = String::new();
    for line in text.lines() {
        let key = split(line).map(|(k, _)| unescape(k));
        match key.and_then(|k| changes.iter().find(|(c, _)| *c == k)) {
            Some((k, v)) => {
                left.retain(|(c, _)| c != k);
                out.push_str(&format!("{}={}", escape(k, true), escape(v, false)));
            }
            None => out.push_str(line),
        }
        out.push('\n');
    }
    for (k, v) in left {
        out.push_str(&format!("{}={}\n", escape(k, true), escape(v, false)));
    }
    out
}

/// Keys the egg rewrites before every start, so editing them here does nothing.
fn managed_keys(config_files: Option<&str>) -> Vec<String> {
    let Some(v) = config_files.and_then(|c| serde_json::from_str::<Value>(c).ok()) else {
        return vec![];
    };
    v.get("server.properties")
        .and_then(|f| f.get("find"))
        .and_then(Value::as_object)
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default()
}

async fn managed(srv: &Srv) -> ApiResult<Vec<String>> {
    let (egg, _) = minecraft::egg_of(&srv.state, &srv.server).await?;
    let own = managed_keys(egg.config_files.as_deref());
    if own.is_empty() {
        if let Some(parent) = egg.config_from {
            let files: Option<Option<String>> =
                sqlx::query_scalar("SELECT config_files FROM eggs WHERE id = ?")
                    .bind(parent)
                    .fetch_optional(&srv.state.db)
                    .await?;
            return Ok(managed_keys(files.flatten().as_deref()));
        }
    }
    Ok(own)
}

pub async fn index(srv: Srv) -> ApiResult<Response> {
    srv.authorize("file.read-content")?;
    require(&srv, Ext::Properties).await?;
    let text = Files::of(&srv).read_text(FILE).await?;
    let entries: Vec<Value> = parse(text.as_deref().unwrap_or(""))
        .into_iter()
        .map(|(k, v)| json!({ "key": k, "value": v }))
        .collect();
    Ok(ok(json!({
        "exists": text.is_some(),
        "entries": entries,
        "managed": managed(&srv).await?,
    })))
}

/// Body: `{ "values": { "max-players": "50" } }`, only what changed.
pub async fn update(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.read-content")?;
    srv.authorize("file.create")?;
    require(&srv, Ext::Properties).await?;
    let managed = managed(&srv).await?;
    // From the raw body: the shared input turns empty strings into null, and an
    // empty value is a normal thing to save here.
    let body: Value = serde_json::from_slice(&input.raw).unwrap_or_default();
    let mut changes = vec![];
    for (k, v) in body
        .get("values")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let v = as_str(v).unwrap_or_default();
        let bad = |why: &str| ApiError::field(k, "string", why);
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        if k.is_empty() || k.len() > 100 || !k.chars().all(plain) {
            return Err(bad("This isn't a valid property name."));
        }
        if v.len() > 10_000
            || v.chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err(bad("This value can't be saved."));
        }
        if managed.contains(k) {
            return Err(bad("The panel sets this one by itself."));
        }
        changes.push((k.clone(), v));
    }
    if changes.is_empty() {
        return Ok(no_content());
    }
    let files = Files::of(&srv);
    let text = files.read_text(FILE).await?.unwrap_or_default();
    files.write(FILE, apply(&text, &changes)).await?;
    let keys: Vec<&String> = changes.iter().map(|(k, _)| k).collect();
    srv.activity("server:extension.properties-update")
        .prop("file", "server.properties")
        .prop("files", json!(keys))
        .log(&srv.state)
        .await;
    Ok(no_content())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "#Minecraft server properties\n#Tue Dec 29\nallow-flight=false\nmotd=\\u00A7aHello\\: world\\nLine 2\ngenerator-settings={}\nlevel-type=minecraft\\:normal\nresource-pack=\n";

    #[test]
    fn reads() {
        let p = parse(SAMPLE);
        assert_eq!(p.len(), 5);
        assert_eq!(p[1], ("motd".into(), "§aHello: world\nLine 2".into()));
        assert_eq!(
            get(SAMPLE, "level-type").as_deref(),
            Some("minecraft:normal")
        );
        assert_eq!(get(SAMPLE, "resource-pack").as_deref(), Some(""));
        assert_eq!(get("a : b", "a").as_deref(), Some("b"));
        assert_eq!(get("a b c", "a").as_deref(), Some("b c"));
        assert_eq!(get("smile=\\uD83D\\uDE00", "smile").as_deref(), Some("😀"));
    }

    #[test]
    fn keeps_the_rest() {
        let out = apply(
            SAMPLE,
            &[
                ("allow-flight".into(), "true".into()),
                ("motd".into(), "§bNew é 😀\nB=1".into()),
                ("max-players".into(), "50".into()),
            ],
        );
        assert!(out.starts_with("#Minecraft server properties\n#Tue Dec 29\nallow-flight=true\n"));
        assert!(out.contains("motd=\\u00A7bNew \\u00E9 \\uD83D\\uDE00\\nB\\=1\n"));
        assert!(out.contains("level-type=minecraft\\:normal\n"));
        assert!(out.ends_with("max-players=50\n"));
        assert_eq!(get(&out, "motd").as_deref(), Some("§bNew é 😀\nB=1"));
        // A value can't smuggle in a second line.
        let out = apply("a=1\n", &[("a".into(), "x\nrcon.password=y".into())]);
        assert_eq!(out.lines().count(), 1);
    }

    #[test]
    fn egg_managed_keys() {
        let egg = r#"{"server.properties":{"parser":"properties","find":{"server-ip":"0.0.0.0","server-port":"x"}}}"#;
        assert_eq!(managed_keys(Some(egg)), ["server-ip", "server-port"]);
        assert!(managed_keys(Some("{}")).is_empty() && managed_keys(None).is_empty());
    }
}
