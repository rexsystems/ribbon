//! Server transfers between nodes. The source node streams a tar.gz of the server
//! (multipart field `archive`, followed by a `checksum` field with its sha256) to the
//! destination node's `POST /api/transfers` using the panel-issued JWT.

use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::events;
use crate::filesystem::archive::{self, ArchiveOptions, CompressionLevel, Progress};
use crate::operations::{self, Kind};
use crate::server::Server;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pending,
    Processing,
    Cancelling,
    Cancelled,
    Failed,
    Completed,
}

impl Status {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Processing => "processing",
            Self::Cancelling => "cancelling",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
            Self::Completed => "completed",
        }
    }
}

pub struct Transfer {
    pub server: Arc<Server>,
    pub cancel: CancellationToken,
    status: Mutex<Status>,
}

impl Transfer {
    pub fn new(server: Arc<Server>) -> Arc<Self> {
        Arc::new(Self {
            server,
            cancel: CancellationToken::new(),
            status: Mutex::new(Status::Pending),
        })
    }

    pub fn status(&self) -> Status {
        *self.status.lock()
    }

    pub fn set_status(&self, s: Status) {
        *self.status.lock() = s;
        self.server
            .events
            .publish_str(events::TRANSFER_STATUS, s.as_str());
    }

    pub fn cancel(&self) {
        let s = self.status();
        if matches!(
            s,
            Status::Cancelling | Status::Cancelled | Status::Completed | Status::Failed
        ) {
            return;
        }
        self.set_status(Status::Cancelling);
        self.cancel.cancel();
    }

    pub fn send_message(&self, msg: &str) {
        let now = chrono::Local::now().format("%a, %d %b %Y %H:%M:%S %Z");
        self.server.events.publish_str(
            events::TRANSFER_LOGS,
            format!("\x1b[33m\x1b[1m{now} [Transfer System] [Source Node]:\x1b[39m {msg}\x1b[0m"),
        );
    }
}

#[derive(Default)]
pub struct Registry {
    map: Mutex<HashMap<String, Arc<Transfer>>>,
}

impl Registry {
    pub fn get(&self, id: &str) -> Option<Arc<Transfer>> {
        self.map.lock().get(id).cloned()
    }

    pub fn add(&self, t: Arc<Transfer>) -> bool {
        let mut m = self.map.lock();
        if m.contains_key(t.server.id()) {
            return false;
        }
        m.insert(t.server.id().to_string(), t);
        true
    }

    pub fn remove(&self, t: &Arc<Transfer>) {
        let mut m = self.map.lock();
        if m.get(t.server.id())
            .map(|x| Arc::ptr_eq(x, t))
            .unwrap_or(false)
        {
            m.remove(t.server.id());
        }
    }
}

pub fn format_bytes(b: u64) -> String {
    if b < 1024 {
        return format!("{b} B");
    }
    let mut div = 1024u64;
    let mut exp = 0usize;
    let mut n = b / 1024;
    while n >= 1024 {
        div *= 1024;
        exp += 1;
        n /= 1024;
    }
    format!(
        "{:.1} {}iB",
        b as f64 / div as f64,
        "KMGTPE".as_bytes()[exp] as char
    )
}

pub fn progress_bar(current: u64, total: u64, width: usize) -> String {
    let pct = if total == 0 {
        0.0
    } else {
        current as f64 / total as f64 * 100.0
    };
    let ticks = ((pct / (100.0 / width as f64)) as i64).clamp(0, width as i64) as usize;
    format!(
        "[{}{}] {} / {}",
        "=".repeat(ticks),
        " ".repeat(width - ticks),
        format_bytes(current),
        format_bytes(total)
    )
}

/// Source side: streams the archive to the destination node.
pub async fn push_archive_to_target(
    t: Arc<Transfer>,
    url: String,
    token: String,
) -> anyhow::Result<()> {
    let id = uuid::Uuid::new_v4().to_string();
    let op = operations::begin(t.server.id(), id, Kind::Transfer, "/", &[]);
    let res = push_archive(t.clone(), url, token, &op.progress).await;
    op.finish(match &res {
        Ok(()) => Ok(None),
        Err(_) if t.cancel.is_cancelled() => Err("It was cancelled.".to_string()),
        // Only admins see this one, and it is about their own nodes.
        Err(e) => Err(format!("{e:#}").chars().take(400).collect()),
    });
    res
}

async fn push_archive(
    t: Arc<Transfer>,
    url: String,
    token: String,
    progress: &Arc<Progress>,
) -> anyhow::Result<()> {
    t.send_message("Preparing to stream server data to destination...");
    t.set_status(Status::Processing);
    let fs = t.server.fs.clone();
    let total = {
        let fs = fs.clone();
        tokio::task::spawn_blocking(move || fs.disk_usage(true))
            .await
            .unwrap_or(0)
            .max(0) as u64
    };
    t.send_message("Streaming archive to destination...");

    progress.stage("sending", total);
    let done = CancellationToken::new();
    {
        let t = t.clone();
        let progress = progress.clone();
        let done = done.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(5));
            tick.tick().await;
            loop {
                tokio::select! {
                    _ = done.cancelled() => break,
                    _ = t.cancel.cancelled() => break,
                    _ = tick.tick() => t.send_message(&format!("Uploading {}", progress_bar(progress.done.load(Ordering::Relaxed), total, 25))),
                }
            }
        });
    }

    let boundary = format!("{:032x}", rand::random::<u128>());
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(16);
    let cancelled = Arc::new(AtomicBool::new(false));
    {
        let cancelled = cancelled.clone();
        let tc = t.cancel.clone();
        tokio::spawn(async move {
            tc.cancelled().await;
            cancelled.store(true, Ordering::Relaxed);
        });
    }
    let header = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"archive\"; filename=\"archive.tar.gz\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    );
    let producer = {
        let fs = fs.clone();
        let progress = progress.clone();
        let cancelled = cancelled.clone();
        let boundary = boundary.clone();
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let _ = tx.blocking_send(Ok(Bytes::from(header)));
            let mut w = HashingChannelWriter {
                tx: tx.clone(),
                hasher: Sha256::new(),
                buf: Vec::with_capacity(256 * 1024),
            };
            let opts = ArchiveOptions {
                base_dir: "/".into(),
                files: vec![],
                ignore: None,
                skip_denylisted: false,
                compression: CompressionLevel::BestSpeed,
            };
            let w =
                archive::stream_archive(&fs, &opts, &mut w, Some(&cancelled), Some(&progress.done))
                    .map_err(|e| anyhow::anyhow!("failed to stream archive to pipe: {e}"))?;
            use std::io::Write;
            w.flush()?;
            // What is left is up to the other node.
            progress.stage("finishing", 0);
            let sum = hex::encode(std::mem::take(&mut w.hasher).finalize());
            let trailer = format!(
                "\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"checksum\"\r\n\r\n{sum}\r\n--{boundary}--\r\n"
            );
            tx.blocking_send(Ok(Bytes::from(trailer)))
                .map_err(|_| anyhow::anyhow!("failed to stream checksum"))?;
            Ok(())
        })
    };

    let body = reqwest::Body::wrap_stream(tokio_stream_from(rx));
    let client = reqwest::Client::builder().build()?;
    let req = client
        .post(&url)
        .header("Authorization", token)
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body);
    let res = tokio::select! {
        r = req.send() => r,
        _ = t.cancel.cancelled() => {
            done.cancel();
            return Err(anyhow::anyhow!("context canceled"));
        }
    };
    let produced = producer.await;
    done.cancel();
    let res =
        res.map_err(|e| anyhow::anyhow!("error while sending archive to destination: {e}"))?;
    if t.cancel.is_cancelled() {
        anyhow::bail!("context canceled");
    }
    match produced {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e),
        Err(e) => return Err(e.into()),
    }
    t.send_message("Finished streaming archive to destination.");
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if status.as_u16() != 200 {
        anyhow::bail!(
            "unexpected status code from destination: {}: {}",
            status.as_u16(),
            text
        );
    }
    Ok(())
}

struct HashingChannelWriter {
    tx: mpsc::Sender<Result<Bytes, std::io::Error>>,
    hasher: Sha256,
    buf: Vec<u8>,
}

impl std::io::Write for HashingChannelWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.hasher.update(data);
        self.buf.extend_from_slice(data);
        if self.buf.len() >= 256 * 1024 {
            self.flush()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = Bytes::from(std::mem::take(&mut self.buf));
        self.tx
            .blocking_send(Ok(chunk))
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "destination closed"))
    }
}

fn tokio_stream_from(
    mut rx: mpsc::Receiver<Result<Bytes, std::io::Error>>,
) -> impl futures::Stream<Item = Result<Bytes, std::io::Error>> {
    futures::stream::poll_fn(move |cx| rx.poll_recv(cx))
}

/// Blocking reader fed from an async channel (used to extract incoming transfers).
/// With a limit set (`system.transfers.download_limit`, MiB/s) it paces reads so
/// the incoming archive is consumed no faster than that, like Wings' rate limiter.
pub struct ChannelReader {
    rx: mpsc::Receiver<Bytes>,
    cur: Bytes,
    limit: Option<u64>,
    started: std::time::Instant,
    total: u64,
}

impl ChannelReader {
    pub fn new(rx: mpsc::Receiver<Bytes>) -> Self {
        Self {
            rx,
            cur: Bytes::new(),
            limit: None,
            started: std::time::Instant::now(),
            total: 0,
        }
    }

    /// Limit in MiB per second; 0 or less means unlimited.
    pub fn with_limit_mib(mut self, mib_per_sec: i64) -> Self {
        self.limit = (mib_per_sec > 0).then(|| mib_per_sec as u64 * 1024 * 1024);
        self
    }

    fn pace(&mut self, n: usize) {
        let Some(limit) = self.limit else { return };
        self.total += n as u64;
        let due = std::time::Duration::from_secs_f64(self.total as f64 / limit as f64);
        let elapsed = self.started.elapsed();
        if due > elapsed {
            std::thread::sleep(due - elapsed);
        }
    }
}

impl Read for ChannelReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.cur.is_empty() {
            match self.rx.blocking_recv() {
                Some(b) => self.cur = b,
                None => return Ok(0),
            }
        }
        let mut n = buf.len().min(self.cur.len());
        if let Some(limit) = self.limit {
            // Hand out at most a tenth of a second's worth per read so pacing stays smooth.
            n = n.min((limit / 10).max(1) as usize);
        }
        buf[..n].copy_from_slice(&self.cur[..n]);
        self.cur = self.cur.slice(n..);
        self.pace(n);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_reader_respects_download_limit() {
        let (tx, rx) = mpsc::channel::<Bytes>(4);
        tx.try_send(Bytes::from(vec![0u8; 1536 * 1024])).unwrap();
        drop(tx);
        let mut r = ChannelReader::new(rx).with_limit_mib(1);
        let start = std::time::Instant::now();
        let mut out = Vec::new();
        r.read_to_end(&mut out).unwrap();
        assert_eq!(out.len(), 1536 * 1024);
        // 1.5 MiB at 1 MiB/s takes about 1.5 s.
        assert!(start.elapsed() >= std::time::Duration::from_millis(1300));
    }

    #[test]
    fn progress_formatting_matches_wings() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KiB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(progress_bar(50, 100, 10), "[=====     ] 50 B / 100 B");
        assert_eq!(progress_bar(500, 100, 4), "[====] 500 B / 100 B");
    }
}
