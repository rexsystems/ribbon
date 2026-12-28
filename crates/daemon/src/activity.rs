//! Activity log buffering and batched delivery to the panel (`POST /api/remote/activity`).
//! SFTP events are grouped per user/server/ip/event/minute like Wings' sftp cron.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::remote;

pub const CONSOLE_COMMAND: &str = "server:console.command";
pub const SFTP_WRITE: &str = "server:sftp.write";
pub const SFTP_CREATE: &str = "server:sftp.create";
pub const SFTP_CREATE_DIRECTORY: &str = "server:sftp.create-directory";
pub const SFTP_RENAME: &str = "server:sftp.rename";
pub const SFTP_DELETE: &str = "server:sftp.delete";
pub const FILE_UPLOADED: &str = "server:file.uploaded";
pub const POWER_PREFIX: &str = "server:power.";

const MAX_STORED: usize = 100_000;
const MAX_FILES_PER_EVENT: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Activity {
    pub user: Option<String>,
    pub server: String,
    pub event: String,
    pub metadata: Map<String, Value>,
    pub ip: String,
    pub timestamp: DateTime<Utc>,
}

impl Activity {
    pub fn new(
        server: &str,
        user: Option<&str>,
        ip: &str,
        event: &str,
        metadata: Map<String, Value>,
    ) -> Self {
        Self {
            user: user.filter(|u| !u.is_empty()).map(|s| s.to_string()),
            server: server.to_string(),
            event: event.to_string(),
            metadata,
            ip: crate::util::strip_port(ip),
            timestamp: Utc::now(),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "user": self.user,
            "server": self.server,
            "event": self.event,
            "metadata": self.metadata,
            "ip": self.ip,
            "timestamp": self.timestamp.to_rfc3339_opts(SecondsFormat::Nanos, true),
        })
    }
}

#[derive(Clone)]
pub struct ActivityStore {
    inner: Arc<Mutex<Vec<Activity>>>,
    path: Arc<PathBuf>,
}

impl ActivityStore {
    pub fn new(path: PathBuf) -> Self {
        let mut items = Vec::new();
        if let Ok(raw) = std::fs::read_to_string(&path) {
            for line in raw.lines() {
                if let Ok(a) = serde_json::from_str::<Activity>(line) {
                    items.push(a);
                }
            }
            let _ = std::fs::remove_file(&path);
        }
        Self {
            inner: Arc::new(Mutex::new(items)),
            path: Arc::new(path),
        }
    }

    pub fn push(&self, a: Activity) {
        let mut v = self.inner.lock();
        v.push(a);
        if v.len() > MAX_STORED {
            let excess = v.len() - MAX_STORED;
            v.drain(0..excess);
        }
    }

    pub fn len(&self) -> usize {
        self.inner.lock().len()
    }

    /// Writes undelivered activity to disk so it survives a restart.
    pub fn persist(&self) {
        let v = self.inner.lock();
        if v.is_empty() {
            return;
        }
        let mut out = String::new();
        for a in v.iter() {
            if let Ok(s) = serde_json::to_string(a) {
                out.push_str(&s);
                out.push('\n');
            }
        }
        let _ = std::fs::write(&*self.path, out);
    }

    fn take(&self) -> Vec<Activity> {
        std::mem::take(&mut *self.inner.lock())
    }

    fn requeue(&self, mut items: Vec<Activity>) {
        let mut v = self.inner.lock();
        items.append(&mut v);
        *v = items;
    }

    /// Sends everything that is queued in batches of `batch` events.
    pub async fn flush(&self, client: &remote::Client, batch: usize) {
        let items = self.take();
        if items.is_empty() {
            return;
        }
        let (sftp, other): (Vec<_>, Vec<_>) = items
            .into_iter()
            .filter(|a| a.ip.parse::<std::net::IpAddr>().is_ok())
            .partition(|a| a.event.starts_with("server:sftp."));
        let mut failed: Vec<Activity> = Vec::new();
        for chunk in other.chunks(batch.max(1)) {
            let payload: Vec<Value> = chunk.iter().map(|a| a.to_json()).collect();
            if let Err(e) = client.send_activity_logs(&payload).await {
                tracing::warn!(error = %e, "cron: failed to send activity events to Panel");
                failed.extend_from_slice(chunk);
            }
        }
        let grouped = group_sftp(&sftp);
        for chunk in grouped.chunks(batch.max(1)) {
            let payload: Vec<Value> = chunk.iter().map(|(a, _)| a.to_json()).collect();
            if let Err(e) = client.send_activity_logs(&payload).await {
                tracing::warn!(error = %e, "failed to send sftp activity logs to Panel");
                for (_, originals) in chunk {
                    failed.extend(originals.iter().map(|i| sftp[*i].clone()));
                }
            }
        }
        if !failed.is_empty() {
            self.requeue(failed);
        }
    }

    pub fn spawn_cron(
        self,
        client: remote::Client,
        interval: u64,
        batch: usize,
        cancel: tokio_util::sync::CancellationToken,
    ) {
        tokio::spawn(async move {
            let mut t = tokio::time::interval(Duration::from_secs(interval.max(1)));
            t.tick().await;
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = t.tick() => self.flush(&client, batch).await,
                }
            }
        });
    }
}

/// (user, server, ip, event, minute, overflow part) used to merge SFTP events.
type GroupKey = (String, String, String, String, String, usize);

fn group_sftp(items: &[Activity]) -> Vec<(Activity, Vec<usize>)> {
    let mut groups: BTreeMap<GroupKey, (Activity, Vec<usize>, usize)> = BTreeMap::new();
    for (idx, a) in items.iter().enumerate() {
        let minute = a.timestamp.format("%Y-%m-%d_%H:%M").to_string();
        let mut part = 0;
        loop {
            let key = (
                a.user.clone().unwrap_or_default(),
                a.server.clone(),
                a.ip.clone(),
                a.event.clone(),
                minute.clone(),
                part,
            );
            let entry = groups.entry(key).or_insert_with(|| {
                let mut g = a.clone();
                g.metadata = Map::from_iter([("files".to_string(), Value::Array(vec![]))]);
                (g, vec![], 0)
            });
            if entry.2 >= MAX_FILES_PER_EVENT {
                part += 1;
                continue;
            }
            entry.1.push(idx);
            if a.timestamp < entry.0.timestamp {
                entry.0.timestamp = a.timestamp;
            }
            if let Some(Value::Array(files)) = a.metadata.get("files") {
                if let Some(Value::Array(list)) = entry.0.metadata.get_mut("files") {
                    list.extend(files.iter().cloned());
                }
                entry.2 += files.len();
            }
            break;
        }
    }
    groups.into_values().map(|(a, ids, _)| (a, ids)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sftp_events_are_grouped() {
        let mut a = Activity::new("s", Some("u"), "1.2.3.4:5000", SFTP_WRITE, Map::new());
        a.metadata.insert("files".into(), json!(["/a"]));
        let mut b = a.clone();
        b.metadata.insert("files".into(), json!(["/b"]));
        let c = Activity::new(
            "s",
            Some("u"),
            "1.2.3.4",
            SFTP_DELETE,
            Map::from_iter([("files".into(), json!(["/c"]))]),
        );
        let g = group_sftp(&[a, b, c]);
        assert_eq!(g.len(), 2);
        let write = g.iter().find(|(x, _)| x.event == SFTP_WRITE).unwrap();
        assert_eq!(write.0.metadata["files"], json!(["/a", "/b"]));
        assert_eq!(write.0.ip, "1.2.3.4");
        let j = write.0.to_json();
        assert_eq!(j["user"], "u");
        assert!(j["timestamp"].as_str().unwrap().ends_with('Z'));
    }
}
