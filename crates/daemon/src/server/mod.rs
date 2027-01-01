//! A single game server: configuration from the panel, its Docker environment and
//! filesystem, event bus, power/install/backup logic.

pub mod install;
pub mod listeners;
pub mod manager;
pub mod power;
pub mod problems;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use parking_lot::{Mutex, RwLock};
use regex::bytes::Regex;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::activity::Activity;
use crate::environment::{
    Allocations, DockerEnvironment, EnvSettings, Limits, MountSpec, ProcessState, Stats, StopConfig,
};
use crate::events::{self, Bus, Sink};
use crate::filesystem::Filesystem;
use crate::parser::ConfigurationFile;
use crate::App;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Meta {
    #[serde(default, deserialize_with = "crate::util::null_default")]
    pub name: String,
    #[serde(default, deserialize_with = "crate::util::null_default")]
    pub description: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EggConfiguration {
    #[serde(default, deserialize_with = "crate::util::null_default")]
    pub id: String,
    #[serde(default, deserialize_with = "crate::util::null_default")]
    pub file_denylist: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContainerConfig {
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        deserialize_with = "crate::util::null_default"
    )]
    pub image: String,
}

/// Server settings exactly as sent by the panel (`settings` in the remote API).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerConfig {
    #[serde(default)]
    pub uuid: String,
    #[serde(default)]
    pub meta: Meta,
    #[serde(default)]
    pub suspended: bool,
    #[serde(default, deserialize_with = "crate::util::null_default")]
    pub invocation: String,
    #[serde(default)]
    pub skip_egg_scripts: bool,
    #[serde(
        default,
        rename = "environment",
        deserialize_with = "crate::util::null_default"
    )]
    pub env_vars: Map<String, Value>,
    #[serde(default)]
    pub labels: Option<HashMap<String, String>>,
    #[serde(default)]
    pub allocations: Allocations,
    #[serde(default)]
    pub build: Limits,
    #[serde(default)]
    pub crash_detection_enabled: bool,
    #[serde(default)]
    pub mounts: Option<Vec<MountSpec>>,
    #[serde(default)]
    pub egg: EggConfiguration,
    #[serde(default)]
    pub container: ContainerConfig,
}

impl ServerConfig {
    /// Wings `Variables.Get`: stringifies an environment value like Go would.
    pub fn env_get(&self, key: &str) -> String {
        match self.env_vars.get(key) {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(Value::Bool(b)) => b.to_string(),
            // JSON numbers decode to float64 in Go and are rendered with %f.
            Some(Value::Number(n)) => format!("{:.6}", n.as_f64().unwrap_or(0.0)),
            Some(other) => {
                tracing::warn!(key, "failed to marshal environment variable into string");
                let _ = other;
                String::new()
            }
        }
    }
}

/// `startup.done` matcher: plain substring or `regex:` prefixed pattern.
#[derive(Debug, Clone)]
pub struct OutputMatcher {
    raw: String,
    literal: Vec<u8>,
    re: Option<Regex>,
}

impl OutputMatcher {
    pub fn new(raw: &str) -> Self {
        let mut m = Self {
            raw: raw.to_string(),
            literal: raw.as_bytes().to_vec(),
            re: None,
        };
        if let Some(pattern) = raw.strip_prefix("regex:").filter(|p| !p.is_empty()) {
            match Regex::new(pattern) {
                Ok(r) => m.re = Some(r),
                Err(e) => {
                    tracing::warn!(raw, error = %e, "failed to compile output line marked as being regex, matching it as text");
                    m.literal = pattern.as_bytes().to_vec();
                }
            }
        }
        m
    }

    pub fn matches(&self, line: &[u8]) -> bool {
        match &self.re {
            Some(r) => r.is_match(line),
            None => {
                if self.literal.is_empty() {
                    return true;
                }
                line.windows(self.literal.len())
                    .any(|w| w == self.literal.as_slice())
            }
        }
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }
}

#[derive(Debug, Clone, Default)]
pub struct StartupConfig {
    pub done: Vec<OutputMatcher>,
    pub strip_ansi: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ProcessConfiguration {
    pub startup: StartupConfig,
    pub stop: StopConfig,
    pub configs: Vec<ConfigurationFile>,
}

impl<'de> Deserialize<'de> for ProcessConfiguration {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize, Default)]
        struct RawStartup {
            #[serde(default)]
            done: Option<DoneField>,
            #[serde(default)]
            strip_ansi: Option<bool>,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum DoneField {
            One(String),
            Many(Vec<String>),
        }
        #[derive(Deserialize, Default)]
        struct Raw {
            #[serde(default)]
            startup: Option<RawStartup>,
            #[serde(default)]
            stop: Option<StopConfig>,
            #[serde(default)]
            configs: Option<Vec<ConfigurationFile>>,
        }
        let r = Option::<Raw>::deserialize(d)?.unwrap_or_default();
        let startup = r.startup.unwrap_or_default();
        let done = match startup.done {
            Some(DoneField::One(s)) => vec![s],
            Some(DoneField::Many(v)) => v,
            None => vec![],
        };
        Ok(Self {
            startup: StartupConfig {
                done: done.iter().map(|s| OutputMatcher::new(s)).collect(),
                strip_ansi: startup.strip_ansi.unwrap_or(false),
            },
            stop: r.stop.unwrap_or_default(),
            configs: r.configs.unwrap_or_default(),
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("server is currently being installed")]
    Installing,
    #[error("server is currently being transferred")]
    Transferring,
    #[error("server is currently being restored")]
    Restoring,
    #[error("server is suspended")]
    Suspended,
    #[error("server is running")]
    IsRunning,
    #[error(
        "another power action is currently being processed for this server, please try again later"
    )]
    Locked,
    #[error("could not acquire lock on power action after {0} seconds")]
    LockTimeout(u64),
    #[error("server: the server does not exist on the panel")]
    DoesNotExist,
    #[error("{0}")]
    Other(#[from] anyhow::Error),
}

/// Connected websockets for a server, used for limits and per-user cancellation.
#[derive(Default)]
pub struct WebsocketBag {
    conns: Mutex<HashMap<uuid::Uuid, (String, CancellationToken)>>,
}

impl WebsocketBag {
    pub fn len(&self) -> usize {
        self.conns.lock().len()
    }

    pub fn try_push(
        &self,
        id: uuid::Uuid,
        user: String,
        token: CancellationToken,
        max: usize,
    ) -> bool {
        let mut c = self.conns.lock();
        if c.len() >= max {
            return false;
        }
        c.insert(id, (user, token));
        true
    }

    pub fn remove(&self, id: &uuid::Uuid) {
        self.conns.lock().remove(id);
    }

    pub fn cancel_all(&self) {
        for (_, (_, t)) in self.conns.lock().drain() {
            t.cancel();
        }
    }

    pub fn cancel_user(&self, user: &str) {
        let mut c = self.conns.lock();
        c.retain(|_, (u, t)| {
            if u == user {
                t.cancel();
                false
            } else {
                true
            }
        });
    }
}

/// Active SFTP sessions per user so they can be terminated (suspension, deauthorize).
#[derive(Default)]
pub struct SftpBag {
    users: Mutex<HashMap<String, CancellationToken>>,
}

impl SftpBag {
    pub fn context(&self, user: &str) -> CancellationToken {
        self.users
            .lock()
            .entry(user.to_string())
            .or_default()
            .clone()
    }

    pub fn cancel(&self, user: &str) {
        if let Some(t) = self.users.lock().remove(user) {
            t.cancel();
        }
    }

    pub fn cancel_all(&self) {
        for (_, t) in self.users.lock().drain() {
            t.cancel();
        }
    }
}

/// Console throttling (`throttles` in config): N lines per period.
pub struct ConsoleThrottle {
    enabled: bool,
    limit: u64,
    period: std::time::Duration,
    state: Mutex<(u64, Instant, bool)>,
}

impl ConsoleThrottle {
    pub fn new(enabled: bool, lines: u64, period_ms: u64) -> Self {
        Self {
            enabled,
            limit: lines,
            period: std::time::Duration::from_millis(period_ms),
            state: Mutex::new((0, Instant::now(), false)),
        }
    }

    /// Returns (allowed, first_strike).
    pub fn allow(&self) -> (bool, bool) {
        if !self.enabled {
            return (true, false);
        }
        let mut s = self.state.lock();
        let now = Instant::now();
        if now.duration_since(s.1) > self.period {
            s.0 = 0;
            s.1 = now;
        }
        if s.0 + 1 > self.limit {
            let first = !s.2;
            s.2 = true;
            return (false, first);
        }
        s.0 += 1;
        s.2 = false;
        (true, false)
    }

    pub fn reset(&self) {
        let mut s = self.state.lock();
        *s = (0, Instant::now(), false);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ResourceUsage {
    #[serde(flatten)]
    pub stats: Stats,
    pub state: String,
    pub disk_bytes: i64,
}

pub struct Server {
    pub app: Arc<App>,
    uuid: String,
    cfg: RwLock<ServerConfig>,
    proc_cfg: RwLock<ProcessConfiguration>,
    pub fs: Arc<Filesystem>,
    pub env: Arc<DockerEnvironment>,
    pub events: Bus,
    pub log_sink: Sink,
    pub install_sink: Sink,
    installing: AtomicBool,
    transferring: AtomicBool,
    restoring: AtomicBool,
    pub(crate) power_lock: Arc<Semaphore>,
    pub(crate) last_crash: Mutex<Option<Instant>>,
    pub problems: problems::Problems,
    resources: Mutex<(Stats, ProcessState)>,
    pub(crate) throttle: ConsoleThrottle,
    pub(crate) disk_limiter_triggered: AtomicBool,
    pub websockets: WebsocketBag,
    pub sftp: SftpBag,
    cancel: CancellationToken,
}

impl Server {
    pub fn id(&self) -> &str {
        &self.uuid
    }

    pub fn config(&self) -> ServerConfig {
        self.cfg.read().clone()
    }

    pub fn process_configuration(&self) -> ProcessConfiguration {
        self.proc_cfg.read().clone()
    }

    pub fn context(&self) -> &CancellationToken {
        &self.cancel
    }

    pub fn is_suspended(&self) -> bool {
        self.cfg.read().suspended
    }

    pub fn set_suspended(&self, v: bool) {
        self.cfg.write().suspended = v;
    }

    pub fn disk_space(&self) -> i64 {
        self.cfg.read().build.disk_space * 1024 * 1024
    }

    pub fn is_installing(&self) -> bool {
        self.installing.load(Ordering::SeqCst)
    }

    pub fn is_transferring(&self) -> bool {
        self.transferring.load(Ordering::SeqCst)
    }

    pub fn is_restoring(&self) -> bool {
        self.restoring.load(Ordering::SeqCst)
    }

    pub fn is_protected(&self) -> bool {
        self.is_installing() || self.is_transferring() || self.is_restoring()
    }

    pub(crate) fn try_set_installing(&self) -> bool {
        let ok = self
            .installing
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok();
        if ok {
            self.sftp.cancel_all();
        }
        ok
    }

    pub(crate) fn clear_installing(&self) {
        self.installing.store(false, Ordering::SeqCst);
    }

    pub fn set_transferring(&self, v: bool) {
        self.transferring.store(v, Ordering::SeqCst);
        if v {
            self.sftp.cancel_all();
        }
    }

    pub fn start_transferring(&self) -> bool {
        if self.is_installing() || self.is_restoring() {
            return false;
        }
        let ok = self
            .transferring
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok();
        if ok {
            self.sftp.cancel_all();
        }
        ok
    }

    pub fn set_restoring(&self, v: bool) {
        self.restoring.store(v, Ordering::SeqCst);
        if v {
            self.sftp.cancel_all();
        }
    }

    pub fn executing_power_action(&self) -> bool {
        self.power_lock.available_permits() == 0
    }

    pub fn proc(&self) -> ResourceUsage {
        let r = self.resources.lock();
        ResourceUsage {
            stats: r.0.clone(),
            state: r.1.as_str().to_string(),
            disk_bytes: self.fs.cached_usage(),
        }
    }

    pub(crate) fn update_stats(&self, st: Stats) {
        self.resources.lock().0 = st;
    }

    pub fn publish_console(&self, msg: &str) {
        let app_name = self.app.config.get().app_name.clone();
        self.events.publish_str(
            events::CONSOLE_OUTPUT,
            events::daemon_message(&app_name, msg),
        );
    }

    pub fn api_response(&self) -> Value {
        let mut v = json!({
            "state": self.env.state().as_str(),
            "is_suspended": self.is_suspended(),
            "utilization": self.proc(),
            "configuration": self.config(),
        });
        // Ribbon's own, and only there when something is wrong.
        let problems = self.problems.list();
        if !problems.is_empty() {
            v["problems"] = json!(problems);
        }
        v
    }

    /// Wings `GetEnvironmentVariables`.
    pub fn environment_variables(&self) -> Vec<String> {
        let tz = self.app.config.get().system.timezone.clone();
        container_environment(&self.config(), &tz)
    }

    /// Values for `{{server.*}}` / `{{env.*}}` placeholders the panel may leave in egg
    /// config files (Pterodactyl resolves them itself; other panels may not).
    pub fn template_vars(&self) -> HashMap<String, String> {
        let cfg = self.config();
        let mut m = HashMap::new();
        let ip = cfg.allocations.default.ip.clone();
        let port = cfg.allocations.default.port.to_string();
        m.insert("server.build.default.ip".into(), ip.clone());
        m.insert("server.build.default.port".into(), port.clone());
        m.insert(
            "server.build.memory".into(),
            cfg.build.memory_limit.to_string(),
        );
        m.insert("server.build.env.SERVER_IP".into(), ip.clone());
        m.insert("server.build.env.SERVER_PORT".into(), port.clone());
        m.insert(
            "server.build.env.SERVER_MEMORY".into(),
            cfg.build.memory_limit.to_string(),
        );
        m.insert("env.SERVER_IP".into(), ip);
        m.insert("env.SERVER_PORT".into(), port);
        m.insert(
            "env.SERVER_MEMORY".into(),
            cfg.build.memory_limit.to_string(),
        );
        for k in cfg.env_vars.keys() {
            let v = cfg.env_get(k);
            m.insert(format!("env.{k}"), v.clone());
            m.insert(format!("server.build.env.{k}"), v);
        }
        m
    }

    /// Wings `Mounts()`: the data volume, passwd/machine-id helpers and allowed custom mounts.
    pub fn mounts(&self) -> Vec<MountSpec> {
        let cfg = self.app.config.get();
        let mut m = vec![MountSpec {
            target: "/home/container".into(),
            source: self.fs.path().to_string_lossy().to_string(),
            read_only: false,
        }];
        if cfg.system.passwd.enabled {
            m.push(MountSpec {
                source: format!("{}/group", cfg.system.passwd.directory),
                target: "/etc/group".into(),
                read_only: true,
            });
            m.push(MountSpec {
                source: format!("{}/passwd", cfg.system.passwd.directory),
                target: "/etc/passwd".into(),
                read_only: true,
            });
        }
        if cfg.system.machine_id.enabled {
            m.push(MountSpec {
                source: format!("{}/{}", cfg.system.machine_id.directory, self.uuid),
                target: "/etc/machine-id".into(),
                read_only: true,
            });
        }
        m.extend(self.custom_mounts());
        m
    }

    fn custom_mounts(&self) -> Vec<MountSpec> {
        let mounts = self.config().mounts.unwrap_or_default();
        if mounts.is_empty() {
            return vec![];
        }
        let cfg = self.app.config.get();
        let uid = cfg.system.user.uid;
        let allowed: Vec<String> = cfg
            .allowed_mounts
            .iter()
            .filter_map(|a| match resolve_mount_path(a, uid) {
                Ok(r) if r == "/" && clean_path(a) != "/" => {
                    tracing::warn!(allowed_mount = %a, "ignoring allowed mount point, it resolves to the root directory");
                    None
                }
                Ok(r) => Some(r),
                Err(e) => {
                    tracing::warn!(allowed_mount = %a, error = %e, "ignoring allowed mount point");
                    None
                }
            })
            .collect();
        let mut out = vec![];
        for m in mounts {
            let target = clean_path(&m.target);
            let resolved = match resolve_mount_path(&m.source, uid) {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(source_path = %m.source, error = %e, "skipping custom server mount");
                    self.publish_console(&format!(
                        "Skipped the mount for {target}, ask an administrator to check the Wings logs."
                    ));
                    continue;
                }
            };
            let ok = allowed
                .iter()
                .any(|a| resolved == *a || a == "/" || resolved.starts_with(&format!("{a}/")));
            if ok {
                out.push(MountSpec {
                    source: resolved,
                    target,
                    read_only: m.read_only,
                });
            } else {
                tracing::warn!(source_path = %m.source, "skipping custom server mount, not in list of allowed mount points");
                self.publish_console(&format!(
                    "Skipped the mount for {target}, ask an administrator to check the Wings logs."
                ));
            }
        }
        out
    }

    /// Applies a configuration payload from the panel.
    pub fn sync_with_configuration(&self, settings: &Value, process: &Value) -> anyhow::Result<()> {
        let mut c: ServerConfig = serde_json::from_value(settings.clone())
            .map_err(|e| anyhow::anyhow!("server: invalid configuration from Panel: {e}"))?;
        if settings.get("crash_detection_enabled").is_none() {
            c.crash_detection_enabled = self.app.config.get().system.crash_detection.enabled;
        }
        if !crate::util::is_valid_uuid(&c.uuid) {
            anyhow::bail!(
                "server: configuration returned by the Panel contains an invalid server uuid"
            );
        }
        if c.uuid != self.uuid {
            anyhow::bail!("server: configuration returned by the Panel is for a different server");
        }
        let p: ProcessConfiguration = serde_json::from_value(process.clone()).map_err(|e| {
            anyhow::anyhow!("server: invalid process configuration from Panel: {e}")
        })?;
        self.fs.set_denylist(&c.egg.file_denylist);
        *self.cfg.write() = c;
        *self.proc_cfg.write() = p;
        Ok(())
    }

    /// Re-fetches configuration from the panel and pushes it into the environment.
    pub async fn sync(self: &Arc<Self>) -> Result<(), ServerError> {
        let cfg = match self.app.client.get_server_configuration(&self.uuid).await {
            Ok(c) => c,
            Err(e) if e.status() == Some(404) => return Err(ServerError::DoesNotExist),
            Err(e) => return Err(ServerError::Other(e.into())),
        };
        self.sync_with_configuration(&cfg.settings, &cfg.process_configuration)?;
        self.fs.set_disk_limit(self.disk_space());
        self.sync_with_environment().await;
        if self.is_suspended() {
            self.websockets.cancel_all();
            self.sftp.cancel_all();
        }
        Ok(())
    }

    pub fn env_settings(&self) -> EnvSettings {
        let cfg = self.config();
        EnvSettings {
            mounts: self.mounts(),
            allocations: cfg.allocations.clone(),
            limits: cfg.build.clone(),
            labels: cfg.labels.clone().unwrap_or_default(),
            env_vars: self.environment_variables(),
            image: cfg.container.image.clone(),
            stop: self.process_configuration().stop,
        }
    }

    /// Wings `SyncWithEnvironment`.
    pub async fn sync_with_environment(self: &Arc<Self>) {
        let settings = self.env_settings();
        self.env.update_settings(|s| *s = settings);
        if !self.is_suspended() {
            if let Err(e) = self.env.in_situ_update().await {
                tracing::warn!(server = %self.uuid, error = %e, "failed to perform on-the-fly update of the server environment");
            }
        } else if self.env.state() != ProcessState::Offline {
            tracing::info!(server = %self.uuid, "server suspended with running process state, terminating now");
            let me = self.clone();
            tokio::spawn(async move {
                if let Err(e) = me
                    .env
                    .wait_for_stop(std::time::Duration::from_secs(60), true)
                    .await
                {
                    tracing::warn!(server = %me.uuid, error = %e, "failed to terminate server environment after suspension");
                }
            });
        }
    }

    pub async fn ensure_data_directory(&self) -> anyhow::Result<()> {
        let p = self.fs.path();
        if std::fs::symlink_metadata(p).is_err() {
            std::fs::create_dir_all(p)?;
            crate::config::set_mode(p, 0o700);
        }
        if let Err(e) = self.fs.chown("/") {
            tracing::warn!(server = %self.uuid, error = %e, "server: failed to chown server data directory");
        }
        Ok(())
    }

    /// Wings `CreateEnvironment`.
    pub async fn create_environment(&self) -> anyhow::Result<()> {
        self.ensure_data_directory().await?;
        let cfg = self.app.config.get();
        if cfg.system.machine_id.enabled {
            let p = std::path::Path::new(&cfg.system.machine_id.directory).join(&self.uuid);
            let id = format!("{}\n", self.uuid.replace('-', ""));
            if let Err(e) = std::fs::write(&p, id) {
                anyhow::bail!(
                    "failed to write machine-id (at '{}') for server '{}': {e}",
                    p.display(),
                    self.uuid
                );
            }
            crate::config::set_mode(&p, 0o644);
        }
        self.env.create().await
    }

    pub fn new_activity(
        &self,
        user: Option<&str>,
        ip: &str,
        event: &str,
        metadata: Map<String, Value>,
    ) {
        self.app
            .activity
            .push(Activity::new(&self.uuid, user, ip, event, metadata));
    }

    pub async fn read_logfile(&self, n: usize) -> anyhow::Result<Vec<String>> {
        self.env.readlog(n).await
    }

    /// Tears down listeners and websocket/SFTP sessions (Wings `CleanupForDestroy`).
    pub fn cleanup_for_destroy(&self) {
        self.cancel.cancel();
        self.websockets.cancel_all();
        self.sftp.cancel_all();
        self.power_lock.close();
        self.env.detach();
    }
}

fn clean_path(p: &str) -> String {
    let abs = p.starts_with('/');
    let mut parts: Vec<&str> = vec![];
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            o => parts.push(o),
        }
    }
    let joined = parts.join("/");
    if abs {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".into()
    } else {
        joined
    }
}

/// Resolves symlinks of a mount source (also for not-yet-existing tails) and refuses
/// parents that the container user owns or that are group/world writable.
fn resolve_mount_path(p: &str, container_uid: u32) -> anyhow::Result<String> {
    let p = clean_path(p);
    if !p.starts_with('/') {
        anyhow::bail!("path is not absolute");
    }
    let resolved = match std::fs::canonicalize(&p) {
        Ok(r) => r.to_string_lossy().to_string(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut existing = std::path::PathBuf::from(&p);
            let mut missing = std::path::PathBuf::new();
            loop {
                let name = existing.file_name().map(|n| n.to_os_string());
                if !existing.pop() {
                    break existing.to_string_lossy().to_string();
                }
                if let Some(n) = name {
                    missing = std::path::Path::new(&n).join(&missing);
                }
                match std::fs::canonicalize(&existing) {
                    Ok(r) => {
                        break r
                            .join(&missing)
                            .to_string_lossy()
                            .trim_end_matches('/')
                            .to_string()
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Err(e) => return Err(e.into()),
    };
    for v in [&p, &resolved] {
        check_mount_parents(v, container_uid)?;
    }
    Ok(resolved)
}

fn check_mount_parents(p: &str, container_uid: u32) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let euid = rustix::process::geteuid().as_raw();
    let mut d = std::path::Path::new(p).parent();
    while let Some(dir) = d {
        if let Ok(st) = std::fs::symlink_metadata(dir) {
            if st.is_dir() {
                if container_uid != euid && st.uid() == container_uid {
                    anyhow::bail!("{} is owned by the user servers run as", dir.display());
                }
                if st.mode() & 0o022 != 0 {
                    anyhow::bail!(
                        "{} is writable by users other than its owner",
                        dir.display()
                    );
                }
            }
        }
        if dir == std::path::Path::new("/") {
            break;
        }
        d = dir.parent();
    }
    Ok(())
}

pub(crate) struct NewServerParts {
    pub uuid: String,
    pub fs: Arc<Filesystem>,
    pub env: Arc<DockerEnvironment>,
}

impl Server {
    pub(crate) fn assemble(app: Arc<App>, parts: NewServerParts) -> Self {
        let t = app.config.get().throttles.clone();
        Self {
            app,
            uuid: parts.uuid,
            cfg: RwLock::new(ServerConfig::default()),
            proc_cfg: RwLock::new(ProcessConfiguration::default()),
            fs: parts.fs,
            env: parts.env,
            events: Bus::new(),
            log_sink: Sink::new(),
            install_sink: Sink::new(),
            installing: AtomicBool::new(false),
            transferring: AtomicBool::new(false),
            restoring: AtomicBool::new(false),
            power_lock: Arc::new(Semaphore::new(1)),
            last_crash: Mutex::new(None),
            problems: Default::default(),
            resources: Mutex::new((Stats::default(), ProcessState::Offline)),
            throttle: ConsoleThrottle::new(t.enabled, t.lines, t.line_reset_interval),
            disk_limiter_triggered: AtomicBool::new(false),
            websockets: WebsocketBag::default(),
            sftp: SftpBag::default(),
            cancel: CancellationToken::new(),
        }
    }

    pub(crate) fn set_resource_state(&self, st: ProcessState) -> ProcessState {
        let mut r = self.resources.lock();
        let prev = r.1;
        r.1 = st;
        prev
    }

    pub(crate) fn reset_resources(&self) {
        let mut r = self.resources.lock();
        r.0.memory_bytes = 0;
        r.0.cpu_absolute = 0.0;
        r.0.uptime = 0;
        r.0.network = Default::default();
    }
}

/// The environment passed to a server container, in Wings' order: fixed variables first,
/// then the egg variables (upper-cased, sorted, never overriding the fixed ones).
pub fn container_environment(cfg: &ServerConfig, tz: &str) -> Vec<String> {
    let mut out = vec![
        format!("TZ={tz}"),
        format!("STARTUP={}", cfg.invocation),
        format!("SERVER_MEMORY={}", cfg.build.memory_limit),
        format!("SERVER_IP={}", cfg.allocations.default.ip),
        format!("SERVER_PORT={}", cfg.allocations.default.port),
    ];
    let mut keys: Vec<&String> = cfg.env_vars.keys().collect();
    keys.sort();
    for k in keys {
        let upper = k.to_uppercase();
        if out.iter().any(|e| e.starts_with(&format!("{upper}="))) {
            continue;
        }
        out.push(format!("{upper}={}", cfg.env_get(k)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_panel_settings_payload() {
        let settings = json!({
            "uuid": "0ad0a6e5-1a9c-4b5f-9c55-1f2b6a0b3c4d",
            "meta": {"name": "Test", "description": null},
            "suspended": false,
            "environment": {"SERVER_JARFILE": "server.jar", "P_SERVER_LOCATION": "home", "P_SERVER_ALLOCATION_LIMIT": 0, "BOOL": true, "NIL": null},
            "invocation": "java -Xms128M -Xmx{{SERVER_MEMORY}}M -jar {{SERVER_JARFILE}}",
            "skip_egg_scripts": false,
            "build": {"memory_limit": 1024, "swap": 0, "io_weight": 500, "cpu_limit": 0, "threads": null, "disk_space": 2048, "oom_disabled": true},
            "container": {"image": "ghcr.io/pterodactyl/yolks:java_21", "oom_disabled": true, "requires_rebuild": false},
            "allocations": {"force_outgoing_ip": false, "default": {"ip": "127.0.0.1", "port": 25565}, "mappings": {"127.0.0.1": [25565, 25566]}},
            "mounts": [],
            "egg": {"id": "e0f2", "file_denylist": []}
        });
        let c: ServerConfig = serde_json::from_value(settings).unwrap();
        assert_eq!(c.build.memory_limit, 1024);
        assert_eq!(c.build.threads, "");
        assert_eq!(c.env_get("SERVER_JARFILE"), "server.jar");
        assert_eq!(c.env_get("P_SERVER_ALLOCATION_LIMIT"), "0.000000");
        assert_eq!(c.env_get("BOOL"), "true");
        assert_eq!(c.env_get("NIL"), "");
        let back = serde_json::to_value(&c).unwrap();
        assert_eq!(
            back["container"],
            json!({"image": "ghcr.io/pterodactyl/yolks:java_21"})
        );
        assert_eq!(back["environment"]["SERVER_JARFILE"], "server.jar");
        assert!(back.get("crash_detection_enabled").is_some());
    }

    /// What the yolk entrypoint does with `STARTUP`: `{{VAR}}` becomes `${VAR}` and is
    /// expanded from the container environment.
    fn render_like_entrypoint(env: &[String]) -> String {
        let vars: HashMap<&str, &str> = env.iter().filter_map(|e| e.split_once('=')).collect();
        let startup = vars["STARTUP"];
        let re = regex::Regex::new(r"\{\{([A-Za-z0-9_]+)\}\}").unwrap();
        re.replace_all(startup, |c: &regex::Captures| {
            vars.get(&c[1]).copied().unwrap_or("").to_string()
        })
        .into_owned()
    }

    #[test]
    fn startup_variables_resolve_from_container_environment() {
        let c: ServerConfig = serde_json::from_value(json!({
            "uuid": "0ad0a6e5-1a9c-4b5f-9c55-1f2b6a0b3c4d",
            "environment": {"server_jarfile": "paper.jar", "SERVER_PORT": "1", "MAX_PLAYERS": 20},
            "invocation": "java -Xmx{{SERVER_MEMORY}}M -jar {{SERVER_JARFILE}} --port {{SERVER_PORT}} --max {{MAX_PLAYERS}}",
            "build": {"memory_limit": 2048},
            "allocations": {"default": {"ip": "0.0.0.0", "port": 25565}, "mappings": {}}
        }))
        .unwrap();
        let env = container_environment(&c, "Europe/Bucharest");
        assert_eq!(&env[..2], ["TZ=Europe/Bucharest", "STARTUP=java -Xmx{{SERVER_MEMORY}}M -jar {{SERVER_JARFILE}} --port {{SERVER_PORT}} --max {{MAX_PLAYERS}}"]);
        assert!(env.contains(&"SERVER_PORT=25565".to_string()));
        assert!(
            !env.contains(&"SERVER_PORT=1".to_string()),
            "egg variables never override fixed ones"
        );
        assert!(env.contains(&"SERVER_JARFILE=paper.jar".to_string()));
        assert!(
            env.contains(&"MAX_PLAYERS=20.000000".to_string()),
            "numbers are formatted like Go's %f"
        );
        assert_eq!(
            render_like_entrypoint(&env),
            "java -Xmx2048M -jar paper.jar --port 25565 --max 20.000000"
        );
    }

    #[test]
    fn process_configuration_done_forms() {
        let p: ProcessConfiguration = serde_json::from_value(json!({
            "startup": {"done": ["Done (", "regex:^Started \\d+"], "user_interaction": [], "strip_ansi": false},
            "stop": {"type": "command", "value": "stop"},
            "configs": []
        }))
        .unwrap();
        assert_eq!(p.startup.done.len(), 2);
        assert!(p.startup.done[0].matches(b"[12:00] Done (3.2s)! For help"));
        assert!(p.startup.done[1].matches(b"Started 42 things"));
        assert!(!p.startup.done[1].matches(b"Not Started 42"));
        assert_eq!(p.stop.kind, "command");
        let single: ProcessConfiguration = serde_json::from_value(
            json!({"startup": {"done": "ready"}, "stop": {"type": "signal", "value": "SIGINT"}}),
        )
        .unwrap();
        assert_eq!(single.startup.done.len(), 1);
        let bad = OutputMatcher::new("regex:([");
        assert!(bad.matches(b"xx(["));
        let empty: ProcessConfiguration = serde_json::from_value(Value::Null).unwrap();
        assert!(empty.startup.done.is_empty());
    }

    #[test]
    fn throttle_counts_lines() {
        let t = ConsoleThrottle::new(true, 3, 10_000);
        assert_eq!(t.allow(), (true, false));
        assert_eq!(t.allow(), (true, false));
        assert_eq!(t.allow(), (true, false));
        assert_eq!(t.allow(), (false, true));
        assert_eq!(t.allow(), (false, false));
        t.reset();
        assert_eq!(t.allow(), (true, false));
    }
}
