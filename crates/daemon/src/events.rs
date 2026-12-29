//! Per-server event bus and output sinks.

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::broadcast;

pub const DAEMON_MESSAGE: &str = "daemon message";
pub const INSTALL_OUTPUT: &str = "install output";
pub const INSTALL_STARTED: &str = "install started";
pub const INSTALL_COMPLETED: &str = "install completed";
pub const CONSOLE_OUTPUT: &str = "console output";
pub const STATUS: &str = "status";
pub const STATS: &str = "stats";
pub const BACKUP_RESTORE_COMPLETED: &str = "backup restore completed";
pub const BACKUP_COMPLETED: &str = "backup completed";
pub const TRANSFER_LOGS: &str = "transfer logs";
pub const TRANSFER_STATUS: &str = "transfer status";
pub const DELETED: &str = "deleted";

#[derive(Debug, Clone)]
pub enum EventData {
    Str(String),
    Json(Value),
    None,
}

#[derive(Debug, Clone)]
pub struct Event {
    pub topic: String,
    pub data: EventData,
}

impl Event {
    /// Websocket argument rendering: strings as-is, everything else JSON encoded.
    pub fn arg(&self) -> String {
        match &self.data {
            EventData::Str(s) => s.clone(),
            EventData::Json(v) => v.to_string(),
            EventData::None => "null".into(),
        }
    }
}

#[derive(Clone)]
pub struct Bus {
    tx: broadcast::Sender<Event>,
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(1024);
        Self { tx }
    }

    pub fn publish_str(&self, topic: &str, data: impl Into<String>) {
        let _ = self.tx.send(Event {
            topic: topic.to_string(),
            data: EventData::Str(data.into()),
        });
    }

    pub fn publish_json(&self, topic: &str, data: Value) {
        let _ = self.tx.send(Event {
            topic: topic.to_string(),
            data: EventData::Json(data),
        });
    }

    pub fn publish_none(&self, topic: &str) {
        let _ = self.tx.send(Event {
            topic: topic.to_string(),
            data: EventData::None,
        });
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

/// Fan-out of raw output lines (console or install output).
#[derive(Clone)]
pub struct Sink {
    tx: broadcast::Sender<Arc<str>>,
}

impl Default for Sink {
    fn default() -> Self {
        Self::new()
    }
}

impl Sink {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(2048);
        Self { tx }
    }

    pub fn push(&self, line: &[u8]) {
        if self.tx.receiver_count() == 0 {
            return;
        }
        let _ = self
            .tx
            .send(Arc::from(String::from_utf8_lossy(line).as_ref()));
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<str>> {
        self.tx.subscribe()
    }
}

/// Mimics `colorstring.Color("[yellow][bold][Name Daemon]:[default] msg")`.
pub fn daemon_message(app_name: &str, msg: &str) -> String {
    // Wings' default name, still in most config.yml files, reads as Ribbon; a
    // name someone chose stays.
    let name = if app_name.is_empty() || app_name == "Pterodactyl" {
        "Ribbon"
    } else {
        app_name
    };
    format!("\x1b[33m\x1b[1m[{name} Daemon]:\x1b[39m {msg}\x1b[0m")
}

/// Splits a byte stream into lines like Wings' ScanReader: lines are split on `\n`,
/// a trailing `\r` is dropped, " \r" becomes "\r\n", empty lines are skipped and
/// lines are capped at 64 KiB.
#[derive(Default)]
pub struct LineSplitter {
    buf: Vec<u8>,
}

const MAX_LINE: usize = 64 * 1024;

impl LineSplitter {
    pub fn feed(&mut self, data: &[u8], mut emit: impl FnMut(Vec<u8>)) {
        for &b in data {
            if b == b'\n' {
                let line = std::mem::take(&mut self.buf);
                if let Some(l) = Self::finish(line) {
                    emit(l);
                }
            } else if self.buf.len() < MAX_LINE + 1 {
                self.buf.push(b);
            }
        }
    }

    pub fn flush(&mut self, mut emit: impl FnMut(Vec<u8>)) {
        let line = std::mem::take(&mut self.buf);
        if let Some(l) = Self::finish(line) {
            emit(l);
        }
    }

    fn finish(mut line: Vec<u8>) -> Option<Vec<u8>> {
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        line.truncate(MAX_LINE);
        if line.is_empty() {
            return None;
        }
        if line.windows(2).any(|w| w == b" \r") {
            let mut out = Vec::with_capacity(line.len() + 4);
            let mut i = 0;
            while i < line.len() {
                if i + 1 < line.len() && line[i] == b' ' && line[i + 1] == b'\r' {
                    out.extend_from_slice(b"\r\n");
                    i += 2;
                } else {
                    out.push(line[i]);
                    i += 1;
                }
            }
            line = out;
        }
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitter_behaves_like_scanreader() {
        let mut s = LineSplitter::default();
        let mut out = vec![];
        s.feed(b"hello\r\nwor", |l| out.push(l));
        s.feed(b"ld\n\n\nprogress 1 \r2\n", |l| out.push(l));
        s.feed(b"tail", |l| out.push(l));
        s.flush(|l| out.push(l));
        assert_eq!(
            out,
            vec![
                b"hello".to_vec(),
                b"world".to_vec(),
                b"progress 1\r\n2".to_vec(),
                b"tail".to_vec()
            ]
        );
    }

    #[test]
    fn daemon_message_format() {
        assert_eq!(
            daemon_message("Pterodactyl", "hi"),
            "\x1b[33m\x1b[1m[Ribbon Daemon]:\x1b[39m hi\x1b[0m"
        );
    }
}
