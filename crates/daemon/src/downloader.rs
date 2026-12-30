//! Remote file downloads into a server (`/files/pull`), refusing internal addresses
//! unless allow-listed, like Wings' downloader.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use parking_lot::Mutex;
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::operations::{self, Kind, Operation};
use crate::server::Server;

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("downloader: destination resolves to internal network location")]
    InternalResolution,
    #[error("downloader: invalid IP address")]
    InvalidIp,
    #[error("downloader: download request failed: {0}")]
    Failed(String),
    #[error("downloader: got bad response status from endpoint: {0}")]
    Status(reqwest::StatusCode),
    #[error("downloader: request is missing ContentLength")]
    NoLength,
    #[error("context canceled")]
    Cancelled,
    #[error("downloader: failed to write file to server directory: {0}")]
    Write(crate::filesystem::FsError),
    #[error(transparent)]
    Fs(#[from] crate::filesystem::FsError),
}

impl DownloadError {
    pub fn is_download_error(&self) -> bool {
        matches!(
            self,
            Self::InternalResolution | Self::InvalidIp | Self::Failed(_)
        )
    }

    /// Why it failed, for the person who asked for the file.
    fn reason(&self) -> String {
        match self {
            Self::InternalResolution | Self::InvalidIp => {
                "The address doesn't lead to a place the node may download from.".into()
            }
            Self::Failed(_) => "The node couldn't connect to that address.".into(),
            Self::Status(s) if s.is_redirection() => format!(
                "The address only leads on to another one ({s}). Use the file's final address."
            ),
            Self::Status(s) => format!("The address answered with {s}."),
            Self::NoLength => {
                "The address doesn't say how big the file is, so the node can't download it.".into()
            }
            Self::Cancelled => "The download was cancelled.".into(),
            Self::Write(e) | Self::Fs(e) => match e.message() {
                Some(m) => m.into(),
                None => "The download broke off before the end.".into(),
            },
        }
    }
}

pub struct Download {
    pub id: String,
    pub server: String,
    directory: String,
    url: reqwest::Url,
    file_name: String,
    use_header: bool,
    progress: Mutex<f64>,
    path: Mutex<String>,
    cancel: CancellationToken,
    operation: Arc<Operation>,
}

#[derive(Serialize)]
struct DownloadJson {
    #[serde(rename = "Identifier")]
    identifier: String,
    #[serde(rename = "Progress")]
    progress: f64,
}

impl Download {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(DownloadJson {
            identifier: self.id.clone(),
            progress: *self.progress.lock(),
        })
        .unwrap_or_default()
    }

    pub fn path(&self) -> String {
        format!(
            "{}/{}",
            self.directory.trim_end_matches('/'),
            self.path.lock()
        )
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
        REGISTRY.remove(&self.id);
    }
}

#[derive(Default)]
struct Registry {
    downloads: Mutex<HashMap<String, Arc<Download>>>,
}

impl Registry {
    fn remove(&self, id: &str) {
        self.downloads.lock().remove(id);
    }
}

static REGISTRY: std::sync::LazyLock<Registry> = std::sync::LazyLock::new(Registry::default);

pub fn by_server(server: &str) -> Vec<Arc<Download>> {
    REGISTRY
        .downloads
        .lock()
        .values()
        .filter(|d| d.server == server)
        .cloned()
        .collect()
}

pub fn by_id(id: &str) -> Option<Arc<Download>> {
    REGISTRY.downloads.lock().get(id).cloned()
}

pub fn new(
    server: &Server,
    directory: String,
    url: reqwest::Url,
    file_name: String,
    use_header: bool,
) -> Arc<Download> {
    let id = uuid::Uuid::new_v4().to_string();
    let name = if file_name.is_empty() {
        last_segment(&url)
    } else {
        file_name.clone()
    };
    let operation = operations::begin(server.id(), id.clone(), Kind::Pull, &directory, &[name]);
    let dl = Arc::new(Download {
        id,
        server: server.id().to_string(),
        directory,
        url,
        file_name,
        use_header,
        progress: Mutex::new(0.0),
        path: Mutex::new(String::new()),
        cancel: CancellationToken::new(),
        operation,
    });
    REGISTRY.downloads.lock().insert(dl.id.clone(), dl.clone());
    dl
}

/// DNS resolver that refuses internal addresses unless explicitly allowed.
struct GuardedResolver {
    allow: Vec<String>,
}

impl reqwest::dns::Resolve for GuardedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        let allow = self.allow.clone();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|_| {
                    Box::new(DownloadError::InvalidIp) as Box<dyn std::error::Error + Send + Sync>
                })?
                .collect();
            if addrs.is_empty() {
                return Err(
                    Box::new(DownloadError::InvalidIp) as Box<dyn std::error::Error + Send + Sync>
                );
            }
            for a in &addrs {
                if is_blocked(&allow, &host, a.ip()) {
                    return Err(Box::new(DownloadError::InternalResolution)
                        as Box<dyn std::error::Error + Send + Sync>);
                }
            }
            Ok(Box::new(addrs.into_iter()) as Box<dyn Iterator<Item = SocketAddr> + Send>)
        })
    }
}

fn is_blocked(allow: &[String], host: &str, ip: IpAddr) -> bool {
    crate::util::is_internal_ip(ip) && !crate::util::is_allowed(allow, host, ip)
}

/// Builds an HTTP client that refuses internal destinations (literal IPs are checked
/// directly since they bypass DNS resolution).
/// HTTP client that refuses to connect to internal addresses (unless allow-listed).
/// `timeout` bounds the whole request; `None` only bounds connecting, for large downloads.
pub fn guarded_client(allow: Vec<String>, timeout: Option<Duration>) -> reqwest::Client {
    let mut b = reqwest::Client::builder()
        .dns_resolver(Arc::new(GuardedResolver { allow }))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(30));
    if let Some(t) = timeout {
        b = b.timeout(t);
    }
    b.build().expect("http client")
}

pub fn check_literal_host(allow: &[String], url: &reqwest::Url) -> Result<(), DownloadError> {
    if let Some(host) = url.host() {
        let ip: Option<IpAddr> = match host {
            url::Host::Ipv4(v4) => Some(IpAddr::V4(v4)),
            url::Host::Ipv6(v6) => Some(IpAddr::V6(v6)),
            url::Host::Domain(_) => None,
        };
        if let Some(ip) = ip {
            if is_blocked(allow, &ip.to_string(), ip) {
                return Err(DownloadError::InternalResolution);
            }
        }
    }
    Ok(())
}

pub async fn execute(dl: Arc<Download>, server: Arc<Server>) -> Result<(), DownloadError> {
    // Dropped too when the request that waits for the file goes away halfway.
    struct Ending(Arc<Download>);
    impl Drop for Ending {
        fn drop(&mut self) {
            self.0.cancel();
            self.0
                .operation
                .finish(Err(DownloadError::Cancelled.reason()));
        }
    }
    let ending = Ending(dl);
    let dl = &ending.0;
    let res = execute_inner(dl, &server).await;
    dl.operation.finish(match &res {
        Ok(()) => Ok(Some(dl.path.lock().clone())),
        Err(e) => Err(e.reason()),
    });
    res
}

fn last_segment(url: &reqwest::Url) -> String {
    url.path().rsplit('/').next().unwrap_or("").to_string()
}

async fn execute_inner(dl: &Arc<Download>, server: &Arc<Server>) -> Result<(), DownloadError> {
    let allow = server
        .app
        .config
        .get()
        .api
        .remote_download_allowlist
        .clone();
    check_literal_host(&allow, &dl.url)?;
    let client = guarded_client(allow, Some(Duration::from_secs(12 * 3600)));
    let res = tokio::select! {
        r = client.get(dl.url.clone()).header("User-Agent", "Pterodactyl Panel (https://pterodactyl.io)").send() => r,
        _ = dl.cancel.cancelled() => return Err(DownloadError::Cancelled),
    };
    let res = res.map_err(|e| {
        let mut src: Option<&dyn std::error::Error> = Some(&e);
        while let Some(s) = src {
            if let Some(d) = s.downcast_ref::<DownloadError>() {
                return match d {
                    DownloadError::InternalResolution => DownloadError::InternalResolution,
                    _ => DownloadError::InvalidIp,
                };
            }
            src = s.source();
        }
        DownloadError::Failed(e.to_string())
    })?;
    if res.status().as_u16() != 200 {
        return Err(DownloadError::Status(res.status()));
    }
    let len = res.content_length().unwrap_or(0) as i64;
    if len < 1 {
        return Err(DownloadError::NoLength);
    }
    let mut name = String::new();
    if dl.use_header {
        if let Some(cd) = res
            .headers()
            .get("Content-Disposition")
            .and_then(|v| v.to_str().ok())
        {
            if let Some(f) = parse_content_disposition_filename(cd) {
                let base = f.rsplit('/').next().unwrap_or("").to_string();
                if !base.is_empty() && base != "." && base != ".." {
                    name = base;
                }
            }
        }
    }
    if name.is_empty() {
        name = if !dl.file_name.is_empty() {
            dl.file_name.clone()
        } else {
            last_segment(&dl.url)
        };
    }
    dl.operation.rename(&name);
    dl.operation.progress.start(len as u64, false);
    *dl.path.lock() = name;
    let p = dl.path();
    server.fs.is_ignored(&[&p])?;
    let progress = dl.clone();
    let mut seen = 0u64;
    let stream = res.bytes_stream().map(move |c| {
        if let Ok(b) = &c {
            seen += b.len() as u64;
            *progress.progress.lock() = seen as f64 / len as f64;
            progress
                .operation
                .progress
                .done
                .store(seen, Ordering::Relaxed);
        }
        c.map_err(std::io::Error::other)
    });
    let reader = tokio_util::io::StreamReader::new(stream);
    tokio::select! {
        r = server.fs.write_async(&p, reader, len, 0o644) => r.map_err(DownloadError::Write)?,
        _ = dl.cancel.cancelled() => return Err(DownloadError::Cancelled),
    }
    Ok(())
}

fn parse_content_disposition_filename(v: &str) -> Option<String> {
    for part in v.split(';') {
        let part = part.trim();
        if let Some(rest) = part.strip_prefix("filename=") {
            return Some(rest.trim_matches('"').to_string());
        }
    }
    None
}
