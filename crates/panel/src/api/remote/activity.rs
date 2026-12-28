//! `POST /activity`: batched activity events from the daemon (console
//! commands, SFTP actions, power actions...), stored as server activity.

use std::collections::HashMap;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use super::{php_json, Input, RemoteNode};
use crate::activity::{SERVER_CLASS, USER_CLASS};
use crate::api::application::rules::Validation;
use crate::error::ApiResult;
use crate::state::AppState;

/// Parse an RFC 3339 timestamp the way Pterodactyl does: fractional seconds
/// are only accepted (and dropped) before a trailing `Z`.
fn parse_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    let mut s = raw.to_string();
    if let Some(dot) = s.rfind('.') {
        let frac = &s[dot + 1..];
        if frac.len() > 1
            && frac.ends_with('Z')
            && frac[..frac.len() - 1].chars().all(|c| c.is_ascii_digit())
        {
            s = format!("{}Z", &s[..dot]);
        }
    }
    if s.contains('.') {
        return None;
    }
    DateTime::parse_from_rfc3339(&s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

fn non_empty_str(v: Option<&Value>) -> Option<&str> {
    match v {
        Some(Value::String(s)) if !s.is_empty() && s != "0" => Some(s.as_str()),
        _ => None,
    }
}

struct Entry {
    ip: String,
    event: String,
    properties: String,
    timestamp: DateTime<Utc>,
    actor: Option<u32>,
}

pub async fn process(
    State(state): State<AppState>,
    RemoteNode(node): RemoteNode,
    Input(input): Input,
) -> ApiResult<Response> {
    Validation::new(&input)
        .rules("data", "required|array")
        .rules("data.*", "array")
        .rules("data.*.user", "sometimes|nullable|uuid")
        .rules("data.*.server", "required|uuid")
        .rules("data.*.event", "required|string")
        .rules("data.*.metadata", "present|nullable|array")
        .rules("data.*.ip", "sometimes|nullable|ip")
        .rules("data.*.timestamp", "required|string")
        .run_sync()?;
    let items: Vec<&Value> = match &input["data"] {
        Value::Array(a) => a.iter().collect(),
        Value::Object(o) => o.values().collect(),
        _ => vec![],
    };

    let mut server_uuids: Vec<String> = items
        .iter()
        .filter_map(|d| d["server"].as_str().map(String::from))
        .collect();
    server_uuids.sort();
    server_uuids.dedup();
    let mut user_uuids: Vec<String> = items
        .iter()
        .filter_map(|d| non_empty_str(d.get("user")).map(String::from))
        .collect();
    user_uuids.sort();
    user_uuids.dedup();

    let mut servers: HashMap<String, u32> = HashMap::new();
    if !server_uuids.is_empty() {
        let sql = format!(
            "SELECT uuid, id FROM servers WHERE node_id = ? AND uuid IN ({})",
            vec!["?"; server_uuids.len()].join(", ")
        );
        let mut q = sqlx::query_as::<_, (String, u32)>(&sql).bind(node.id);
        for u in &server_uuids {
            q = q.bind(u);
        }
        servers.extend(q.fetch_all(&state.db).await?);
    }
    let mut users: HashMap<String, u32> = HashMap::new();
    if !user_uuids.is_empty() {
        let sql = format!(
            "SELECT uuid, id FROM users WHERE uuid IN ({})",
            vec!["?"; user_uuids.len()].join(", ")
        );
        let mut q = sqlx::query_as::<_, (String, u32)>(&sql);
        for u in &user_uuids {
            q = q.bind(u);
        }
        users.extend(q.fetch_all(&state.db).await?);
    }

    // Entries grouped by server, in order of first appearance.
    let mut groups: Vec<(u32, Vec<Entry>)> = Vec::new();
    for d in items {
        let Some(uuid) = d["server"].as_str() else {
            continue;
        };
        let Some(&server_id) = servers.get(uuid) else {
            continue;
        };
        let event = d["event"].as_str().unwrap_or_default();
        if !event.starts_with("server:") {
            continue;
        }
        let raw_ts = d["timestamp"].as_str().unwrap_or_default();
        let mut metadata = match d.get("metadata") {
            Some(Value::Object(m)) => Value::Object(m.clone()),
            Some(Value::Array(a)) if !a.is_empty() => Value::Array(a.clone()),
            _ => Value::Array(vec![]),
        };
        let timestamp = match parse_timestamp(raw_ts) {
            Some(t) => t,
            None => {
                tracing::warn!(
                    timestamp = raw_ts,
                    "unparseable activity timestamp from daemon"
                );
                let mut m = match metadata {
                    Value::Object(m) => m,
                    Value::Array(a) => a
                        .into_iter()
                        .enumerate()
                        .map(|(i, v)| (i.to_string(), v))
                        .collect(),
                    _ => Map::new(),
                };
                m.insert(
                    "original_timestamp".into(),
                    Value::String(raw_ts.to_string()),
                );
                metadata = Value::Object(m);
                Utc::now()
            }
        };
        // Empty JSON objects arrive in PHP as empty arrays and are stored as `[]`.
        if metadata.as_object().map(|m| m.is_empty()).unwrap_or(false) {
            metadata = Value::Array(vec![]);
        }
        let entry = Entry {
            ip: non_empty_str(d.get("ip"))
                .unwrap_or("127.0.0.1")
                .to_string(),
            event: event.to_string(),
            properties: php_json(&metadata),
            timestamp,
            actor: non_empty_str(d.get("user")).and_then(|u| users.get(u).copied()),
        };
        match groups.iter_mut().find(|(id, _)| *id == server_id) {
            Some((_, list)) => list.push(entry),
            None => groups.push((server_id, vec![entry])),
        }
    }

    if !groups.is_empty() {
        let mut tx = state.db.begin().await?;
        for (server_id, entries) in groups {
            let mut ids = Vec::with_capacity(entries.len());
            for e in entries {
                let res = sqlx::query("INSERT INTO activity_logs (event, ip, actor_type, actor_id, properties, timestamp) VALUES (?, ?, ?, ?, ?, ?)")
                    .bind(&e.event)
                    .bind(&e.ip)
                    .bind(e.actor.map(|_| USER_CLASS))
                    .bind(e.actor)
                    .bind(&e.properties)
                    .bind(e.timestamp.naive_utc())
                    .execute(&mut *tx)
                    .await?;
                ids.push(res.last_insert_id());
            }
            let sql = format!("INSERT INTO activity_log_subjects (activity_log_id, subject_id, subject_type) VALUES {}", vec!["(?, ?, ?)"; ids.len()].join(", "));
            let mut q = sqlx::query(&sql);
            for id in ids {
                q = q.bind(id).bind(server_id).bind(SERVER_CLASS);
            }
            q.execute(&mut *tx).await?;
        }
        tx.commit().await?;
    }
    Ok(StatusCode::OK.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps() {
        assert_eq!(
            parse_timestamp("2026-12-20T10:00:00.123456Z")
                .unwrap()
                .to_rfc3339(),
            "2026-12-20T10:00:00+00:00"
        );
        assert_eq!(
            parse_timestamp("2026-12-20T12:00:01+02:00")
                .unwrap()
                .to_rfc3339(),
            "2026-12-20T10:00:01+00:00"
        );
        assert!(parse_timestamp("2026-12-20T12:00:01.5+02:00").is_none());
        assert!(parse_timestamp("yesterday").is_none());
    }
}
