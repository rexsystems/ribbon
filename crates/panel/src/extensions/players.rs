//! Player manager. A running server gets console commands, a stopped one has its
//! JSON files edited, so both ways end up in the same place.

use std::time::Duration;

use axum::response::Response;
use md5::Digest;
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use super::node::Files;
use super::properties;
use super::{http, require, Ext};
use crate::api::client::common::{no_content, ok, ClientInput, Srv};
use crate::error::{ApiError, ApiResult};
use crate::models::Allocation;

const WHITELIST: &str = "/whitelist.json";
const OPS: &str = "/ops.json";
const BANS: &str = "/banned-players.json";
const IP_BANS: &str = "/banned-ips.json";
const CACHE: &str = "/usercache.json";

fn text(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

async fn read_list(files: &Files, name: &str) -> ApiResult<Vec<Value>> {
    Ok(match files.read_json(name).await? {
        Some(Value::Array(a)) => a,
        _ => vec![],
    })
}

pub async fn index(srv: Srv) -> ApiResult<Response> {
    srv.authorize("file.read-content")?;
    require(&srv, Ext::Players).await?;
    let files = Files::of(&srv);
    let (state, props, whitelist, ops, bans, ip_bans, cache) = tokio::try_join!(
        files.power_state(),
        files.read_text(properties::FILE),
        read_list(&files, WHITELIST),
        read_list(&files, OPS),
        read_list(&files, BANS),
        read_list(&files, IP_BANS),
        read_list(&files, CACHE),
    )?;
    let props = props.unwrap_or_default();
    let on = |key: &str, default: bool| {
        properties::get(&props, key)
            .map(|v| v.trim() == "true")
            .unwrap_or(default)
    };
    let online = if state == "running" {
        ping(&srv).await
    } else {
        None
    };
    let short = |list: &[Value], keys: &[&str]| -> Vec<Value> {
        list.iter()
            .map(|p| {
                Value::Object(
                    keys.iter()
                        .map(|k| (k.to_string(), p[*k].clone()))
                        .collect(),
                )
            })
            .collect()
    };
    Ok(ok(json!({
        "state": state,
        "online": online,
        "whitelist_enabled": on("white-list", false),
        "online_mode": on("online-mode", true),
        "whitelist": short(&whitelist, &["uuid", "name"]),
        "ops": short(&ops, &["uuid", "name", "level"]),
        "bans": short(&bans, &["uuid", "name", "reason", "created", "expires", "source"]),
        "ip_bans": short(&ip_bans, &["ip", "reason", "created", "expires", "source"]),
        "known": short(&cache, &["uuid", "name"]).into_iter().take(500).collect::<Vec<_>>(),
    })))
}

/// Java names, and the `.` or `*` prefix Floodgate puts before Bedrock ones.
fn valid_name(n: &str) -> bool {
    let rest = n.strip_prefix(['.', '*']).unwrap_or(n);
    !rest.is_empty()
        && rest.len() <= 16
        && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// One line of plain text: a line break would be a second console command.
fn clean_reason(r: &str) -> String {
    let one: String = r
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect();
    one.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn command_for(action: &str, name: &str, reason: &str) -> Option<String> {
    let with_reason = |c: &str| format!("{c} {name} {reason}").trim_end().to_string();
    Some(match action {
        "whitelist_add" => format!("whitelist add {name}"),
        "whitelist_remove" => format!("whitelist remove {name}"),
        "whitelist_on" => "whitelist on".into(),
        "whitelist_off" => "whitelist off".into(),
        "op" => format!("op {name}"),
        "deop" => format!("deop {name}"),
        "ban" => with_reason("ban"),
        "pardon" => format!("pardon {name}"),
        "ban_ip" => with_reason("ban-ip"),
        "pardon_ip" => format!("pardon-ip {name}"),
        "kick" => with_reason("kick"),
        _ => return None,
    })
}

/// Body: `{ "action", "name", "reason"? }`; `name` is an address for the IP actions.
pub async fn action(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    require(&srv, Ext::Players).await?;
    let action = input.str("action").unwrap_or_default();
    let name = input.str("name").unwrap_or_default();
    let reason = clean_reason(&input.str("reason").unwrap_or_default());
    let valid = match action.as_str() {
        "whitelist_on" | "whitelist_off" => true,
        "ban_ip" | "pardon_ip" => name.parse::<std::net::IpAddr>().is_ok(),
        _ => valid_name(&name),
    };
    let command = command_for(&action, &name, &reason)
        .ok_or_else(|| ApiError::field("action", "in", "Unknown action."))?;
    if !valid {
        let what = if action.ends_with("_ip") {
            "Enter a valid IP address."
        } else {
            "Player names have up to 16 letters, numbers and underscores."
        };
        return Err(ApiError::field("name", "regex", what));
    }
    let files = Files::of(&srv);
    match files.power_state().await?.as_str() {
        "running" => {
            srv.authorize("control.console")?;
            files.command(&[command]).await?;
        }
        "offline" => {
            srv.authorize("file.read-content")?;
            srv.authorize("file.create")?;
            if action == "kick" {
                return Err(ApiError::display("The server is offline, nobody to kick."));
            }
            edit_offline(&files, &action, &name, &reason).await?;
        }
        _ => {
            return Err(ApiError::conflict(
                "The server is starting or stopping. Try again in a moment.",
            ))
        }
    }
    srv.activity("server:extension.player-action")
        .prop("action", action)
        .prop("name", name)
        .log(&srv.state)
        .await;
    Ok(no_content())
}

async fn edit_offline(files: &Files, action: &str, name: &str, reason: &str) -> ApiResult<()> {
    let props = files.read_text(properties::FILE).await?.unwrap_or_default();
    if let Some(on) = action.strip_prefix("whitelist_o") {
        let value = if on == "n" { "true" } else { "false" };
        let out = properties::apply(&props, &[("white-list".into(), value.into())]);
        return files.write(properties::FILE, out).await;
    }
    let file = match action {
        "whitelist_add" | "whitelist_remove" => WHITELIST,
        "op" | "deop" => OPS,
        "ban" | "pardon" => BANS,
        _ => IP_BANS,
    };
    let mut list = read_list(files, file).await?;
    let key = if file == IP_BANS { "ip" } else { "name" };
    let is_it = |p: &Value| text(p, key).eq_ignore_ascii_case(name);
    if matches!(action, "whitelist_remove" | "deop" | "pardon" | "pardon_ip") {
        list.retain(|p| !is_it(p));
    } else if list.iter().any(is_it) {
        return Ok(());
    } else {
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S +0000");
        let reason = if reason.is_empty() {
            "Banned by an operator."
        } else {
            reason
        };
        let ban = json!({ "created": now.to_string(), "source": "Server", "expires": "forever", "reason": reason });
        let mut entry = match action {
            "whitelist_add" => json!({}),
            "op" => {
                let level = properties::get(&props, "op-permission-level")
                    .and_then(|v| v.trim().parse::<u8>().ok())
                    .filter(|l| (1..=4).contains(l))
                    .unwrap_or(4);
                json!({ "level": level, "bypassesPlayerLimit": false })
            }
            _ => ban,
        };
        if file == IP_BANS {
            entry["ip"] = json!(name);
        } else {
            let online_mode = properties::get(&props, "online-mode").as_deref() != Some("false");
            let (uuid, name) = profile(files, name, online_mode).await?;
            entry["uuid"] = json!(uuid);
            entry["name"] = json!(name);
        }
        list.push(entry);
    }
    let body = serde_json::to_string_pretty(&list).map_err(|e| ApiError::Internal(e.into()))?;
    files.write(file, body).await
}

/// UUID and exact name: from the server's own cache, then Mojang, or computed
/// when the server doesn't check accounts.
async fn profile(files: &Files, name: &str, online_mode: bool) -> ApiResult<(String, String)> {
    let cache = read_list(files, CACHE).await?;
    if let Some(p) = cache
        .iter()
        .find(|p| text(p, "name").eq_ignore_ascii_case(name))
    {
        return Ok((text(p, "uuid"), text(p, "name")));
    }
    if !online_mode {
        return Ok((offline_uuid(name), name.to_string()));
    }
    let unknown = || ApiError::display(format!("There is no Minecraft account named {name}."));
    if name.starts_with(['.', '*']) {
        return Err(ApiError::display(
            "Bedrock players can only be added while the server is running.",
        ));
    }
    let url = format!("https://api.mojang.com/users/profiles/minecraft/{name}");
    let v = http::get_json("Mojang", &url, Duration::from_secs(300))
        .await?
        .ok_or_else(unknown)?;
    let id = uuid::Uuid::parse_str(&text(&v, "id")).map_err(|_| unknown())?;
    Ok((id.to_string(), text(&v, "name")))
}

/// Java's `UUID.nameUUIDFromBytes("OfflinePlayer:" + name)`.
fn offline_uuid(name: &str) -> String {
    let mut b: [u8; 16] = md5::Md5::digest(format!("OfflinePlayer:{name}")).into();
    b[6] = (b[6] & 0x0f) | 0x30;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).to_string()
}

// ---------------------------------------------------------------- who is online

fn var_int(mut n: u32, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push((n as u8 & 0x7f) | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

async fn read_var_int<R: AsyncRead + Unpin>(r: &mut R) -> std::io::Result<usize> {
    let mut n = 0usize;
    for shift in 0..5 {
        let b = r.read_u8().await?;
        n |= ((b & 0x7f) as usize) << (7 * shift);
        if b & 0x80 == 0 {
            return Ok(n);
        }
    }
    Err(std::io::Error::other("bad length"))
}

fn status_request(host: &str, port: u16) -> Vec<u8> {
    let mut hello = vec![0x00];
    // Any protocol number works for a status request; -1 means "just asking".
    var_int(u32::MAX, &mut hello);
    var_int(host.len() as u32, &mut hello);
    hello.extend_from_slice(host.as_bytes());
    hello.extend_from_slice(&port.to_be_bytes());
    hello.push(0x01);
    let mut out = vec![];
    var_int(hello.len() as u32, &mut out);
    out.extend(hello);
    out.extend([0x01, 0x00]);
    out
}

async fn status(host: &str, port: u16) -> std::io::Result<Value> {
    let mut s = tokio::net::TcpStream::connect((host, port)).await?;
    s.write_all(&status_request(host, port)).await?;
    let mut r = tokio::io::BufReader::new(s);
    let _packet = read_var_int(&mut r).await?;
    let _id = read_var_int(&mut r).await?;
    let len = read_var_int(&mut r).await?;
    if len > 1 << 20 {
        return Err(std::io::Error::other("answer too long"));
    }
    let mut buf = vec![0; len];
    r.read_exact(&mut buf).await?;
    serde_json::from_slice(&buf).map_err(std::io::Error::other)
}

/// The same question the multiplayer menu asks. None when the game port can't be
/// reached from the panel, which isn't an error.
async fn ping(srv: &Srv) -> Option<Value> {
    let a: Allocation = sqlx::query_as("SELECT * FROM allocations WHERE id = ?")
        .bind(srv.server.allocation_id)
        .fetch_optional(&srv.state.db)
        .await
        .ok()??;
    let port = u16::try_from(a.port).ok()?;
    raw_status(&a.ip, port, &srv.node.fqdn)
        .await
        .map(|v| read_status(&v))
}

/// The whole answer: version, players, the message and the icon.
pub async fn raw_status(ip: &str, port: u16, node: &str) -> Option<Value> {
    let any = matches!(ip, "0.0.0.0" | "::");
    for host in [(!any).then_some(ip), Some(node)].into_iter().flatten() {
        let res = tokio::time::timeout(Duration::from_secs(2), status(host, port)).await;
        if let Ok(Ok(v)) = res {
            return Some(v);
        }
    }
    None
}

pub fn read_status(v: &Value) -> Value {
    let p = &v["players"];
    // Plugins put advertising lines in the sample, with names no player can have.
    let sample: Vec<Value> = p["sample"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| x["name"].as_str().is_some_and(valid_name))
        .take(100)
        .map(|x| json!({ "name": x["name"], "uuid": x["id"] }))
        .collect();
    json!({ "count": p["online"].as_u64().unwrap_or(0), "max": p["max"].as_u64().unwrap_or(0), "players": sample })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for n in [
            "Notch",
            "a",
            "x_1",
            ".Bedrock_1",
            "*Player",
            "ABCDEFGHIJKLMNOP",
        ] {
            assert!(valid_name(n), "{n}");
        }
        for n in [
            "",
            ".",
            "a b",
            "a\nstop",
            "@a",
            "ABCDEFGHIJKLMNOPQ",
            "a;b",
            "é",
        ] {
            assert!(!valid_name(n), "{n:?}");
        }
    }

    #[test]
    fn commands_stay_on_one_line() {
        let reason = clean_reason("  griefing\nop evil\r\tx  ");
        assert_eq!(reason, "griefing op evil x");
        assert_eq!(
            command_for("ban", "Bob", &reason).unwrap(),
            "ban Bob griefing op evil x"
        );
        assert_eq!(command_for("kick", "Bob", "").unwrap(), "kick Bob");
        assert!(command_for("stop", "x", "").is_none());
    }

    #[test]
    fn offline_ids() {
        // What a vanilla server in offline mode gives "Notch".
        assert_eq!(
            offline_uuid("Notch"),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
    }

    #[tokio::test]
    async fn status_packets() {
        let req = status_request("host", 25565);
        assert_eq!(req[0] as usize + 3, req.len());
        assert_eq!(&req[1..7], &[0x00, 0xff, 0xff, 0xff, 0xff, 0x0f]);
        let mut out = vec![];
        var_int(300, &mut out);
        assert_eq!(out, [0xac, 0x02]);
        assert_eq!(read_var_int(&mut out.as_slice()).await.unwrap(), 300);
        let s = read_status(&json!({ "players": { "online": 2, "max": 20,
            "sample": [{ "name": "Bob", "id": "x" }, { "name": "§aVisit our site", "id": "y" }] } }));
        assert_eq!(
            (s["count"].as_u64(), s["players"].as_array().unwrap().len()),
            (Some(2), 1)
        );
        assert_eq!(read_status(&json!({}))["count"], 0);
    }
}
