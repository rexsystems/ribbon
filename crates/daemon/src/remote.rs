//! HTTP client for the panel's `/api/remote` endpoints.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::SharedConfig;
use crate::VERSION;

#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error("Error response from Panel: {code}: {detail} (HTTP/{status})")]
    Request {
        status: u16,
        code: String,
        detail: String,
    },
    #[error("remote: {0}")]
    Transport(String),
    #[error("remote: Cloudflare answered with a bot check instead of the panel (HTTP/{0}). Turn off Bot Fight Mode for the panel's domain, or add an IP Access rule that allows this node's IP. See the Cloudflare Tunnel guide in the Ribbon docs.")]
    CloudflareChallenge(u16),
    #[error("remote: could not unmarshal response: {0}")]
    Decode(String),
}

/// Cloudflare marks the answers of its bot checks (Bot Fight Mode, managed
/// challenges) with `cf-mitigated: challenge`.
pub fn is_cloudflare_challenge(headers: &reqwest::header::HeaderMap) -> bool {
    headers
        .get("cf-mitigated")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("challenge"))
}

/// The challenge page itself, for proxies that drop the header.
pub fn looks_like_cloudflare_challenge(body: &str) -> bool {
    let head = &body[..body.len().min(16 * 1024)];
    head.contains("challenge-platform")
        || (head.contains("<title>Just a moment...</title>") && head.contains("cloudflare"))
}

impl RemoteError {
    pub fn status(&self) -> Option<u16> {
        match self {
            RemoteError::Request { status, .. } => Some(*status),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Pagination {
    #[serde(default)]
    pub current_page: u32,
    #[serde(default)]
    pub last_page: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawServerData {
    pub uuid: String,
    pub settings: Value,
    pub process_configuration: Value,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ServerConfigurationResponse {
    pub settings: Value,
    #[serde(default)]
    pub process_configuration: Value,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct InstallationScript {
    #[serde(default)]
    pub container_image: String,
    #[serde(default)]
    pub entrypoint: String,
    #[serde(default)]
    pub script: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SftpAuthRequest {
    #[serde(rename = "type")]
    pub kind: String,
    pub username: String,
    pub password: String,
    pub ip: String,
    pub session_id: String,
    pub client_version: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct SftpAuthResponse {
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct BackupRemoteUploadResponse {
    #[serde(default)]
    pub parts: Vec<String>,
    #[serde(default)]
    pub part_size: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BackupPart {
    pub etag: String,
    pub part_number: i64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct BackupRequest {
    pub checksum: String,
    pub checksum_type: String,
    pub size: i64,
    pub successful: bool,
    pub parts: Option<Vec<BackupPart>>,
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    config: SharedConfig,
    base: String,
}

impl Client {
    pub fn new(config: SharedConfig, insecure: bool) -> Self {
        let cfg = config.get();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(cfg.remote_query.timeout.max(1)))
            .danger_accept_invalid_certs(insecure)
            .build()
            .expect("failed to build http client");
        let base = format!("{}/api/remote", cfg.remote.trim_end_matches('/'));
        Self { http, config, base }
    }

    fn auth_header(&self) -> String {
        let (id, token) = self.config.token();
        format!("Bearer {id}.{token}")
    }

    /// Executes a request with Wings-like exponential backoff: 4xx errors are permanent,
    /// everything else is retried for up to 30 seconds (max interval 12s).
    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<reqwest::Response, RemoteError> {
        let started = Instant::now();
        let mut interval = Duration::from_millis(500);
        loop {
            let (id, _) = self.config.token();
            let mut req = self
                .http
                .request(method.clone(), format!("{}{}", self.base, path))
                .header(
                    "User-Agent",
                    format!("Pterodactyl Wings/v{VERSION} (id:{id})"),
                )
                .header("Accept", "application/vnd.pterodactyl.v1+json")
                .header("Content-Type", "application/json")
                .header("Authorization", self.auth_header());
            if !query.is_empty() {
                req = req.query(query);
            }
            if let Some(b) = body {
                req = req.body(serde_json::to_vec(b).unwrap_or_default());
            }
            tracing::debug!(method = %method, endpoint = %path, "making request to external HTTP endpoint");
            let err = match req.send().await {
                Ok(res) => {
                    let status = res.status();
                    if status.is_success() {
                        return Ok(res);
                    }
                    let code = status.as_u16();
                    let challenged = is_cloudflare_challenge(res.headers());
                    let text = res.text().await.unwrap_or_default();
                    if challenged || looks_like_cloudflare_challenge(&text) {
                        return Err(RemoteError::CloudflareChallenge(code));
                    }
                    let e = parse_error(code, &text);
                    if (400..500).contains(&code) {
                        return Err(e);
                    }
                    e
                }
                Err(e) => RemoteError::Transport(e.to_string()),
            };
            if started.elapsed() + interval > Duration::from_secs(30) {
                return Err(err);
            }
            tracing::debug!(error = %err, "panel request failed, retrying");
            tokio::time::sleep(interval).await;
            interval = (interval.mul_f64(1.5)).min(Duration::from_secs(12));
        }
    }

    async fn json<T: for<'de> Deserialize<'de>>(res: reqwest::Response) -> Result<T, RemoteError> {
        let bytes = res
            .bytes()
            .await
            .map_err(|e| RemoteError::Transport(e.to_string()))?;
        serde_json::from_slice(&bytes).map_err(|e| RemoteError::Decode(e.to_string()))
    }

    async fn get(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<reqwest::Response, RemoteError> {
        self.request(reqwest::Method::GET, path, query, None).await
    }

    async fn post(&self, path: &str, body: Value) -> Result<reqwest::Response, RemoteError> {
        self.request(reqwest::Method::POST, path, &[], Some(&body))
            .await
    }

    async fn servers_page(
        &self,
        page: u32,
        per_page: u32,
    ) -> Result<(Vec<RawServerData>, Pagination), RemoteError> {
        #[derive(Deserialize)]
        struct Resp {
            data: Vec<RawServerData>,
            #[serde(default)]
            meta: Pagination,
        }
        let res = self
            .get(
                "/servers",
                &[
                    ("page", page.to_string()),
                    ("per_page", per_page.to_string()),
                ],
            )
            .await?;
        let r: Resp = Self::json(res).await?;
        Ok((r.data, r.meta))
    }

    pub async fn get_servers(&self, per_page: u32) -> Result<Vec<RawServerData>, RemoteError> {
        let (mut servers, meta) = self.servers_page(0, per_page).await?;
        if meta.last_page > 1 {
            let mut set = tokio::task::JoinSet::new();
            for page in meta.current_page + 1..=meta.last_page {
                let c = self.clone();
                set.spawn(async move { c.servers_page(page, per_page).await });
            }
            while let Some(r) = set.join_next().await {
                let (mut s, _) = r.map_err(|e| RemoteError::Transport(e.to_string()))??;
                servers.append(&mut s);
            }
        }
        Ok(servers)
    }

    pub async fn reset_servers_state(&self) -> Result<(), RemoteError> {
        self.post("/servers/reset", Value::Null).await.map(|_| ())
    }

    pub async fn get_server_configuration(
        &self,
        uuid: &str,
    ) -> Result<ServerConfigurationResponse, RemoteError> {
        let res = self.get(&format!("/servers/{uuid}"), &[]).await?;
        Self::json(res).await
    }

    pub async fn get_installation_script(
        &self,
        uuid: &str,
    ) -> Result<InstallationScript, RemoteError> {
        let res = self.get(&format!("/servers/{uuid}/install"), &[]).await?;
        Self::json(res).await
    }

    pub async fn set_installation_status(
        &self,
        uuid: &str,
        successful: bool,
        reinstall: bool,
    ) -> Result<(), RemoteError> {
        self.post(
            &format!("/servers/{uuid}/install"),
            json!({"successful": successful, "reinstall": reinstall}),
        )
        .await
        .map(|_| ())
    }

    pub async fn set_archive_status(
        &self,
        uuid: &str,
        successful: bool,
    ) -> Result<(), RemoteError> {
        self.post(
            &format!("/servers/{uuid}/archive"),
            json!({"successful": successful}),
        )
        .await
        .map(|_| ())
    }

    pub async fn set_transfer_status(
        &self,
        uuid: &str,
        successful: bool,
    ) -> Result<(), RemoteError> {
        let state = if successful { "success" } else { "failure" };
        self.post(&format!("/servers/{uuid}/transfer/{state}"), Value::Null)
            .await
            .map(|_| ())
    }

    pub async fn validate_sftp_credentials(
        &self,
        req: &SftpAuthRequest,
    ) -> Result<SftpAuthResponse, RemoteError> {
        let res = self
            .post("/sftp/auth", serde_json::to_value(req).unwrap_or_default())
            .await?;
        Self::json(res).await
    }

    pub async fn get_backup_remote_upload_urls(
        &self,
        backup: &str,
        size: i64,
    ) -> Result<BackupRemoteUploadResponse, RemoteError> {
        let res = self
            .get(&format!("/backups/{backup}"), &[("size", size.to_string())])
            .await?;
        Self::json(res).await
    }

    pub async fn set_backup_status(
        &self,
        backup: &str,
        data: &BackupRequest,
    ) -> Result<(), RemoteError> {
        self.post(
            &format!("/backups/{backup}"),
            serde_json::to_value(data).unwrap_or_default(),
        )
        .await
        .map(|_| ())
    }

    pub async fn send_restoration_status(
        &self,
        backup: &str,
        successful: bool,
    ) -> Result<(), RemoteError> {
        self.post(
            &format!("/backups/{backup}/restore"),
            json!({"successful": successful}),
        )
        .await
        .map(|_| ())
    }

    pub async fn send_activity_logs(&self, activity: &[Value]) -> Result<(), RemoteError> {
        self.post("/activity", json!({ "data": activity }))
            .await
            .map(|_| ())
    }
}

fn parse_error(status: u16, body: &str) -> RemoteError {
    #[derive(Deserialize)]
    struct Errs {
        #[serde(default)]
        errors: Vec<Err>,
    }
    #[derive(Deserialize)]
    struct Err {
        #[serde(default)]
        code: String,
        #[serde(default)]
        detail: String,
    }
    if let Ok(e) = serde_json::from_str::<Errs>(body) {
        if let Some(first) = e.errors.into_iter().next() {
            return RemoteError::Request {
                status,
                code: first.code,
                detail: first.detail,
            };
        }
    }
    RemoteError::Request {
        status,
        code: "_MissingResponseCode".into(),
        detail: "No error response returned from API endpoint.".into(),
    }
}
