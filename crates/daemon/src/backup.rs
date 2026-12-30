//! Server backups: the local ("wings") adapter stores `{backup_directory}/{uuid}.tar.gz`,
//! the S3 adapter uploads the archive using presigned multipart URLs from the panel.

use std::io::{Read, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use futures::TryStreamExt;
use serde_json::json;
use sha1::{Digest, Sha1};

use crate::events;
use crate::filesystem::archive::{
    self, ArchiveOptions, CompressionLevel, Counted, Progress, RateLimitedReader, RateLimitedWriter,
};
use crate::filesystem::ignore::{self, Matcher};
use crate::operations::{self, Kind};
use crate::remote::{BackupPart, BackupRequest};
use crate::server::Server;
use crate::App;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adapter {
    Local,
    S3,
}

impl Adapter {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "wings" => Some(Self::Local),
            "s3" => Some(Self::S3),
            _ => None,
        }
    }
}

pub fn backup_path(app: &App, uuid: &str) -> PathBuf {
    PathBuf::from(&app.config.get().system.backup_directory).join(format!("{uuid}.tar.gz"))
}

/// Finds a local backup archive (Wings `LocateLocal`).
pub fn locate_local(app: &App, uuid: &str) -> std::io::Result<(PathBuf, std::fs::Metadata)> {
    let p = backup_path(app, uuid);
    let m = std::fs::metadata(&p)?;
    if m.is_dir() {
        return Err(std::io::Error::other("invalid archive, is directory"));
    }
    Ok((p, m))
}

struct Details {
    checksum: String,
    size: i64,
    parts: Option<Vec<BackupPart>>,
}

fn sha1_file(p: &std::path::Path, progress: &Progress) -> std::io::Result<(String, i64)> {
    let mut f = std::fs::File::open(p)?;
    progress.stage("checksum", f.metadata()?.len());
    let mut h = Sha1::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut size = 0i64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        size += n as i64;
        progress.add(n as u64);
    }
    Ok((hex::encode(h.finalize()), size))
}

/// Reads `.pteroignore` from the server root when the panel sent no ignore list.
fn server_wide_ignore(server: &Server) -> String {
    match server.fs.file(".pteroignore") {
        Ok((mut f, st)) => {
            if st.info.is_symlink() || st.info.size > ignore::MAX_IGNORE_LENGTH as i64 {
                return String::new();
            }
            let mut s = String::new();
            if f.read_to_string(&mut s).is_err() {
                return String::new();
            }
            if let Err(e) = ignore::validate(&s) {
                tracing::warn!(server = %server.id(), error = %e, "failed to get server-wide ignored files");
                return String::new();
            }
            s
        }
        Err(_) => String::new(),
    }
}

fn generate_archive(
    server: &Server,
    path: &std::path::Path,
    ignore: &str,
    progress: &Progress,
) -> anyhow::Result<()> {
    let cfg = server.app.config.get();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    crate::config::set_mode(path, 0o600);
    let limit = (cfg.system.backups.write_limit.max(0) as u64) * 1024 * 1024;
    let opts = ArchiveOptions {
        base_dir: "/".into(),
        files: vec![],
        ignore: if ignore.is_empty() {
            None
        } else {
            Some(Matcher::from_str(ignore))
        },
        skip_denylisted: false,
        compression: CompressionLevel::from_config(&cfg.system.backups.compression_level),
    };
    let w = RateLimitedWriter::new(std::io::BufWriter::new(file), limit);
    // Only for the progress: without a total the backup is made all the same.
    let total = archive::archive_size(&server.fs, &opts).unwrap_or(0);
    progress.stage("archiving", total);
    let w = archive::stream_archive(&server.fs, &opts, w, None, Some(&progress.done))?;
    use std::io::Write;
    w.into_inner().flush()?;
    Ok(())
}

/// `len` bytes of a file from `offset` on, read while they are sent. A part can be
/// as big as the whole backup.
async fn part_body(
    path: &std::path::Path,
    offset: u64,
    len: u64,
    progress: &Arc<Progress>,
) -> std::io::Result<reqwest::Body> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut f = tokio::fs::File::open(path).await?;
    f.seek(SeekFrom::Start(offset)).await?;
    let progress = progress.clone();
    let stream = tokio_util::io::ReaderStream::with_capacity(f.take(len), 256 * 1024)
        .inspect_ok(move |b| progress.add(b.len() as u64));
    Ok(reqwest::Body::wrap_stream(stream))
}

async fn upload_s3(
    app: &App,
    uuid: &str,
    path: &std::path::Path,
    size: i64,
    progress: &Arc<Progress>,
) -> anyhow::Result<Vec<BackupPart>> {
    progress.stage("uploading", size.max(0) as u64);
    let urls = app.client.get_backup_remote_upload_urls(uuid, size).await?;
    tracing::info!(
        backup = uuid,
        parts = urls.parts.len(),
        "attempting to upload backup to s3 endpoint..."
    );
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(7200))
        .build()?;
    let mut parts = Vec::new();
    for (i, url) in urls.parts.iter().enumerate() {
        let part_size = if i + 1 < urls.parts.len() {
            urls.part_size
        } else {
            size - i as i64 * urls.part_size
        };
        let offset = i as i64 * urls.part_size;
        let mut attempt = 0u32;
        let etag = loop {
            // A part that is sent again counts again from its start.
            progress.done.store(offset.max(0) as u64, Ordering::Relaxed);
            let len = part_size.max(0) as u64;
            let body = part_body(path, offset.max(0) as u64, len, progress).await?;
            let res = http
                .put(url)
                .header("Content-Length", part_size.to_string())
                .header("Content-Type", "application/x-gzip")
                .body(body)
                .send()
                .await;
            match res {
                Ok(r) if r.status().as_u16() == 200 => {
                    break r
                        .headers()
                        .get("ETag")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                }
                Ok(r) if r.status().as_u16() < 500 => {
                    anyhow::bail!(
                        "backup: failed to put S3 object: [HTTP/{}] {}",
                        r.status().as_u16(),
                        r.status()
                    )
                }
                other => {
                    attempt += 1;
                    if attempt > 6 {
                        match other {
                            Ok(r) => anyhow::bail!(
                                "backup: failed to put S3 object: [HTTP/{}]",
                                r.status().as_u16()
                            ),
                            Err(e) => anyhow::bail!("backup: S3 HTTP request failed: {e}"),
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(500 * 2u64.pow(attempt))).await;
                }
            }
        };
        parts.push(BackupPart {
            etag,
            part_number: i as i64 + 1,
        });
        tracing::info!(
            backup = uuid,
            part_id = i + 1,
            "successfully uploaded backup part"
        );
    }
    Ok(parts)
}

/// Wings `Server.Backup`.
pub async fn run_backup(
    server: Arc<Server>,
    adapter: Adapter,
    uuid: String,
    ignore: String,
) -> anyhow::Result<()> {
    let id = uuid::Uuid::new_v4().to_string();
    let files = [uuid.clone()];
    let op = operations::begin(server.id(), id, Kind::Backup, "/", &files);
    let res = make_backup(server, adapter, uuid, ignore, &op.progress).await;
    op.finish(match &res {
        Ok(()) => Ok(None),
        Err(e) => Err(operations::reason_of(Kind::Backup, e)),
    });
    res
}

async fn make_backup(
    server: Arc<Server>,
    adapter: Adapter,
    uuid: String,
    ignore: String,
    progress: &Arc<Progress>,
) -> anyhow::Result<()> {
    let app = server.app.clone();
    let ignore = if ignore.is_empty() {
        server_wide_ignore(&server)
    } else {
        ignore
    };
    let path = backup_path(&app, &uuid);
    tracing::info!(backup = %uuid, path = %path.display(), "creating backup for server");
    let gen = {
        let s = server.clone();
        let p = path.clone();
        let progress = progress.clone();
        tokio::task::spawn_blocking(move || -> anyhow::Result<(String, i64)> {
            generate_archive(&s, &p, &ignore, &progress)?;
            Ok(sha1_file(&p, &progress)?)
        })
        .await?
    };
    let result: anyhow::Result<Details> = async {
        let (checksum, size) = gen?;
        tracing::info!(backup = %uuid, "created backup successfully");
        let parts = if adapter == Adapter::S3 {
            let r = upload_s3(&app, &uuid, &path, size, progress).await;
            let _ = std::fs::remove_file(&path);
            Some(r?)
        } else {
            None
        };
        Ok(Details {
            checksum,
            size,
            parts,
        })
    }
    .await;

    match result {
        Ok(d) => {
            let req = BackupRequest {
                checksum: d.checksum.clone(),
                checksum_type: "sha1".into(),
                size: d.size,
                successful: true,
                parts: d.parts,
            };
            if let Err(e) = app.client.set_backup_status(&uuid, &req).await {
                if adapter == Adapter::Local {
                    let _ = std::fs::remove_file(&path);
                }
                tracing::info!(backup = %uuid, error = %e, "failed to notify panel of successful backup state");
                return Err(e.into());
            }
            tracing::info!(backup = %uuid, "notified panel of successful backup state");
            server.events.publish_json(
                &format!("{}:{}", events::BACKUP_COMPLETED, uuid),
                json!({
                    "uuid": uuid,
                    "is_successful": true,
                    "checksum": d.checksum,
                    "checksum_type": "sha1",
                    "file_size": d.size,
                }),
            );
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            let req = BackupRequest {
                checksum: String::new(),
                checksum_type: String::new(),
                size: 0,
                successful: false,
                parts: None,
            };
            match app.client.set_backup_status(&uuid, &req).await {
                Ok(()) => tracing::info!(backup = %uuid, "notified panel of failed backup state"),
                Err(err) => {
                    tracing::warn!(backup = %uuid, error = %err, "failed to notify panel of failed backup state")
                }
            }
            server.events.publish_json(
                &format!("{}:{}", events::BACKUP_COMPLETED, uuid),
                json!({
                    "uuid": uuid,
                    "is_successful": false,
                    "checksum": "",
                    "checksum_type": "sha1",
                    "file_size": 0,
                }),
            );
            Err(e.context("backup: error while generating server backup"))
        }
    }
}

/// An S3 download and how long it is (0 when it doesn't say).
pub type Remote = (Box<dyn Read + Send>, u64);

/// Wings `RestoreBackup`; `remote` is the S3 download body when not restoring locally.
pub async fn restore(
    server: Arc<Server>,
    uuid: String,
    truncate: bool,
    remote: Option<Remote>,
) -> anyhow::Result<()> {
    let id = uuid::Uuid::new_v4().to_string();
    let files = [uuid.clone()];
    let op = operations::begin(server.id(), id, Kind::Restore, "/", &files);
    let res = restore_files(server, uuid, truncate, remote, &op.progress).await;
    op.finish(match &res {
        Ok(()) => Ok(None),
        Err(e) => Err(operations::reason_of(Kind::Restore, e)),
    });
    res
}

async fn restore_files(
    server: Arc<Server>,
    uuid: String,
    truncate: bool,
    remote: Option<Remote>,
    progress: &Arc<Progress>,
) -> anyhow::Result<()> {
    let backup_id = uuid.clone();
    let res: anyhow::Result<()> = async {
        if server.env.state() != crate::environment::ProcessState::Offline {
            progress.stage("stopping", 0);
            server
                .env
                .wait_for_stop(Duration::from_secs(120), false)
                .await
                .map_err(|e| {
                    anyhow::anyhow!(
                        "server/backup: restore: failed to wait for container stop: {e}"
                    )
                })?;
        }
        if truncate {
            tracing::info!(server = %server.id(), "deleting server files before restoring backup");
            progress.stage("deleting", 0);
            let fs = server.fs.clone();
            tokio::task::spawn_blocking(move || fs.truncate_root())
                .await?
                .map_err(|e| {
                    anyhow::anyhow!("server/backup: restore: failed to delete server files: {e}")
                })?;
        }
        let app = server.app.clone();
        let limit = (app.config.get().system.backups.write_limit.max(0) as u64) * 1024 * 1024;
        let s = server.clone();
        let progress = progress.clone();
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let (input, size): Remote = match remote {
                Some(r) => r,
                None => {
                    let f = std::fs::File::open(backup_path(&app, &uuid))?;
                    let size = f.metadata()?.len();
                    (Box::new(f), size)
                }
            };
            progress.stage("restoring", size);
            let input = RateLimitedReader::new(Counted::new(input, progress), limit);
            let events = s.events.clone();
            archive::restore_tar_gz(&s.fs, input, |f| {
                events.publish_str(events::DAEMON_MESSAGE, format!("(restoring): {f}"));
            })?;
            Ok(())
        })
        .await??;
        Ok(())
    }
    .await;
    if let Err(e) = server
        .app
        .client
        .send_restoration_status(&backup_id, res.is_ok())
        .await
    {
        tracing::error!(backup = %backup_id, error = %e, "failed to notify Panel of backup restoration status");
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// S3 refuses a part without its length, so a streamed one has to carry it.
    #[tokio::test]
    async fn a_part_is_sent_with_its_length_and_counted() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("b.tar.gz");
        let data: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/part", listener.local_addr().unwrap());
        let (offset, len) = (100_000usize, 500_000usize);
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut got = Vec::new();
            let mut buf = vec![0u8; 65536];
            loop {
                let n = s.read(&mut buf).await.unwrap();
                got.extend_from_slice(&buf[..n]);
                let head = got.windows(4).position(|w| w == b"\r\n\r\n");
                if n == 0 || head.is_some_and(|h| got.len() >= h + 4 + len) {
                    break;
                }
            }
            s.write_all(b"HTTP/1.1 200 OK\r\nETag: x\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
            got
        });
        let progress = Arc::new(Progress::default());
        let body = part_body(&path, offset as u64, len as u64, &progress)
            .await
            .unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let res = client
            .put(&url)
            .header("Content-Length", len.to_string())
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), 200);
        let got = server.await.unwrap();
        let at = got.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&got[..at]).to_lowercase();
        assert!(head.contains(&format!("content-length: {len}")), "{head}");
        assert!(!head.contains("transfer-encoding"), "{head}");
        assert!(got[at + 4..] == data[offset..offset + len]);
        assert_eq!(progress.done.load(Ordering::Relaxed), len as u64);
    }

    #[test]
    fn checksum_counts_what_it_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("b");
        std::fs::write(&path, b"abc").unwrap();
        let p = Progress::default();
        let (sum, size) = sha1_file(&path, &p).unwrap();
        assert_eq!(sum, "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!((size, p.done.load(Ordering::Relaxed)), (3, 3));
    }
}
