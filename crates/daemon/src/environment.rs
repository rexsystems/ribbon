//! Docker process environment for a single server (container lifecycle, console
//! attach, resource polling), equivalent to Wings' `environment/docker` package.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bollard::errors::Error as DockerError;
use bollard::models::{
    ContainerCreateBody, ContainerStatsResponse, ContainerUpdateBody, HostConfig,
    HostConfigLogConfig, Mount, MountType, PortBinding,
};
use bollard::query_parameters::{
    AttachContainerOptions, CreateContainerOptions, CreateImageOptions, KillContainerOptions,
    ListImagesOptions, LogsOptions, RemoveContainerOptions, StartContainerOptions, StatsOptions,
    StopContainerOptions, WaitContainerOptions,
};
use bollard::Docker;
use futures::StreamExt;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::config::{Configuration, SharedConfig};
use crate::events::LineSplitter;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ProcessState {
    Offline = 0,
    Starting = 1,
    Running = 2,
    Stopping = 3,
}

impl ProcessState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Stopping => "stopping",
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Starting,
            2 => Self::Running,
            3 => Self::Stopping,
            _ => Self::Offline,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NetworkStats {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Stats {
    pub memory_bytes: u64,
    pub memory_limit_bytes: u64,
    pub cpu_absolute: f64,
    pub network: NetworkStats,
    pub uptime: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MountSpec {
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DefaultMapping {
    #[serde(default)]
    pub ip: String,
    #[serde(default)]
    pub port: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Allocations {
    #[serde(default)]
    pub force_outgoing_ip: bool,
    #[serde(default)]
    pub default: DefaultMapping,
    #[serde(default, deserialize_with = "crate::util::null_default")]
    pub mappings: HashMap<String, Vec<i64>>,
}

impl Allocations {
    /// Docker port bindings with Wings' 127.0.0.1 → docker interface rewrite.
    pub fn docker_bindings(&self, cfg: &Configuration) -> HashMap<String, Vec<PortBinding>> {
        let net = &cfg.docker.network;
        let mut out: HashMap<String, Vec<PortBinding>> = HashMap::new();
        for (ip, ports) in &self.mappings {
            for port in ports {
                if !(1..=65535).contains(port) {
                    continue;
                }
                let host_ip = if ip == "127.0.0.1" {
                    if net.ispn {
                        continue;
                    }
                    net.interface.clone()
                } else {
                    ip.clone()
                };
                let b = PortBinding {
                    host_ip: Some(host_ip),
                    host_port: Some(port.to_string()),
                };
                out.entry(format!("{port}/tcp"))
                    .or_default()
                    .push(b.clone());
                out.entry(format!("{port}/udp")).or_default().push(b);
            }
        }
        out
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Limits {
    #[serde(default)]
    pub memory_limit: i64,
    #[serde(default)]
    pub swap: i64,
    #[serde(default)]
    pub io_weight: u16,
    #[serde(default)]
    pub cpu_limit: i64,
    #[serde(default)]
    pub disk_space: i64,
    #[serde(default, deserialize_with = "crate::util::null_default")]
    pub threads: String,
    #[serde(default)]
    pub oom_disabled: bool,
}

pub struct Resources {
    pub memory: i64,
    pub memory_reservation: i64,
    pub memory_swap: i64,
    pub oom_kill_disable: bool,
    pub pids_limit: i64,
    pub blkio_weight: Option<u16>,
    pub cpu_quota: Option<i64>,
    pub cpu_period: Option<i64>,
    pub cpu_shares: Option<i64>,
    pub cpuset_cpus: Option<String>,
}

impl Limits {
    pub fn bounded_memory_limit(&self, cfg: &Configuration) -> i64 {
        let m = cfg.docker.overhead.multiplier(self.memory_limit);
        (self.memory_limit as f64 * m * 1024.0 * 1024.0).round() as i64
    }

    pub fn converted_swap(&self, cfg: &Configuration) -> i64 {
        if self.swap < 0 {
            return -1;
        }
        self.swap * 1024 * 1024 + self.bounded_memory_limit(cfg)
    }

    pub fn resources(&self, cfg: &Configuration) -> Resources {
        let mut r = Resources {
            memory: self.bounded_memory_limit(cfg),
            memory_reservation: self.memory_limit * 1024 * 1024,
            memory_swap: self.converted_swap(cfg),
            // cgroup v2 can't turn the OOM killer off: Docker drops the option
            // with a warning, Podman refuses to start the container.
            oom_kill_disable: self.oom_disabled && !cgroup_v2(),
            pids_limit: cfg.docker.container_pid_limit,
            blkio_weight: if blkio_weight_supported() {
                Some(self.io_weight)
            } else {
                None
            },
            cpu_quota: None,
            cpu_period: None,
            cpu_shares: None,
            cpuset_cpus: None,
        };
        if self.cpu_limit > 0 {
            let period = cfg.docker.cpu_period_us();
            r.cpu_quota = Some(self.cpu_limit * period / 100);
            r.cpu_period = Some(period);
            r.cpu_shares = Some(cfg.docker.cpu_shares);
        }
        if !self.threads.is_empty() {
            r.cpuset_cpus = Some(self.threads.clone());
        }
        r
    }
}

impl Resources {
    fn apply(&self, h: &mut HostConfig) {
        h.memory = Some(self.memory);
        h.memory_reservation = Some(self.memory_reservation);
        h.memory_swap = Some(self.memory_swap);
        h.oom_kill_disable = Some(self.oom_kill_disable);
        h.pids_limit = Some(self.pids_limit);
        if let Some(w) = self.blkio_weight {
            if w > 0 {
                h.blkio_weight = Some(w);
            }
        }
        h.cpu_quota = self.cpu_quota;
        h.cpu_period = self.cpu_period;
        if let Some(s) = self.cpu_shares {
            if s > 0 {
                h.cpu_shares = Some(s);
            }
        }
        h.cpuset_cpus = self.cpuset_cpus.clone();
    }

    fn update_body(&self) -> ContainerUpdateBody {
        ContainerUpdateBody {
            memory: Some(self.memory),
            memory_reservation: Some(self.memory_reservation),
            memory_swap: Some(self.memory_swap),
            oom_kill_disable: Some(self.oom_kill_disable),
            pids_limit: Some(self.pids_limit),
            blkio_weight: self.blkio_weight.filter(|w| *w > 0),
            cpu_quota: self.cpu_quota.or(Some(0)),
            cpu_period: self.cpu_period.or(Some(0)),
            cpu_shares: self.cpu_shares.filter(|s| *s > 0),
            cpuset_cpus: Some(self.cpuset_cpus.clone().unwrap_or_default()),
            ..Default::default()
        }
    }
}

fn cgroup_v2() -> bool {
    std::fs::metadata("/sys/fs/cgroup/cgroup.controllers").is_ok()
}

fn blkio_weight_supported() -> bool {
    if !cgroup_v2() {
        return true;
    }
    [
        "/sys/fs/cgroup/system.slice/io.weight",
        "/sys/fs/cgroup/io.weight",
    ]
    .iter()
    .any(|p| std::fs::metadata(p).is_ok())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StopConfig {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, Default)]
pub struct EnvSettings {
    pub mounts: Vec<MountSpec>,
    pub allocations: Allocations,
    pub limits: Limits,
    pub labels: HashMap<String, String>,
    pub env_vars: Vec<String>,
    pub image: String,
    pub stop: StopConfig,
}

/// Events emitted by the environment to the owning server, processed in order.
#[derive(Debug)]
pub enum EnvEvent {
    State(ProcessState),
    Stats(Stats),
    Console(Vec<u8>),
    PullStarted,
    PullStatus(String),
    PullCompleted,
}

type Stdin = Pin<Box<dyn AsyncWrite + Send>>;

pub struct DockerEnvironment {
    pub id: String,
    docker: Docker,
    config: SharedConfig,
    state: AtomicU8,
    settings: RwLock<EnvSettings>,
    /// The console's input, with the id of the [`Link`] it belongs to.
    stdin: tokio::sync::Mutex<Option<(u64, Stdin)>>,
    link: Mutex<Option<Link>>,
    /// Counts the links, for their ids.
    links: AtomicU64,
    /// Counts the console streams opened, to notice when one was replaced.
    streams: AtomicU64,
    /// When the console of this run was lost, until it is back.
    lost: Mutex<Option<chrono::DateTime<chrono::Utc>>>,
    events: mpsc::UnboundedSender<EnvEvent>,
}

/// Who looks after the container's console: one task for each run of the container.
/// Only the newest link may touch the console or report the server as offline, so a
/// task left over from the previous run can't.
#[derive(Clone)]
struct Link {
    id: u64,
    token: CancellationToken,
    attached: bool,
}

type Output =
    Pin<Box<dyn futures::Stream<Item = Result<bollard::container::LogOutput, DockerError>> + Send>>;

pub fn is_not_found(e: &DockerError) -> bool {
    matches!(
        e,
        DockerError::DockerResponseServerError {
            status_code: 404,
            ..
        }
    )
}

impl DockerEnvironment {
    pub fn new(
        id: String,
        docker: Docker,
        config: SharedConfig,
        settings: EnvSettings,
        events: mpsc::UnboundedSender<EnvEvent>,
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            docker,
            config,
            state: AtomicU8::new(ProcessState::Offline as u8),
            settings: RwLock::new(settings),
            stdin: tokio::sync::Mutex::new(None),
            link: Mutex::new(None),
            links: AtomicU64::new(0),
            streams: AtomicU64::new(0),
            lost: Mutex::new(None),
            events,
        })
    }

    pub fn docker(&self) -> &Docker {
        &self.docker
    }

    pub fn state(&self) -> ProcessState {
        ProcessState::from_u8(self.state.load(Ordering::SeqCst))
    }

    pub fn set_state(&self, s: ProcessState) {
        let prev = self.state.swap(s as u8, Ordering::SeqCst);
        if prev != s as u8 {
            let _ = self.events.send(EnvEvent::State(s));
        }
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut EnvSettings)) {
        f(&mut self.settings.write());
    }

    pub fn settings(&self) -> EnvSettings {
        self.settings.read().clone()
    }

    pub fn is_attached(&self) -> bool {
        self.link.lock().as_ref().is_some_and(|l| l.attached)
    }

    /// Replaces whatever looked after the console until now.
    fn new_link(&self) -> Link {
        let link = Link {
            id: self.links.fetch_add(1, Ordering::SeqCst) + 1,
            token: CancellationToken::new(),
            attached: false,
        };
        if let Some(old) = self.link.lock().replace(link.clone()) {
            old.token.cancel();
        }
        link
    }

    /// Ends `link` because its container stopped, unless something newer took over.
    fn stopped(&self, link: &Link) {
        let mut current = self.link.lock();
        if current.as_ref().is_some_and(|l| l.id == link.id) {
            *current = None;
            link.token.cancel();
            // Under the lock: a start waits for it before it says "starting".
            self.set_state(ProcessState::Offline);
        }
    }

    pub async fn inspect(&self) -> Result<bollard::models::ContainerInspectResponse, DockerError> {
        self.docker.inspect_container(&self.id, None).await
    }

    pub async fn is_running(&self) -> Result<bool, DockerError> {
        let c = self.inspect().await?;
        Ok(c.state.and_then(|s| s.running).unwrap_or(false))
    }

    /// Returns (exit code, oom killed).
    pub async fn exit_state(&self) -> Result<(u32, bool), DockerError> {
        match self.inspect().await {
            Ok(c) => {
                let st = c.state.unwrap_or_default();
                Ok((
                    st.exit_code.unwrap_or(0) as u32,
                    st.oom_killed.unwrap_or(false),
                ))
            }
            Err(e) if is_not_found(&e) => Ok((1, false)),
            Err(e) => Err(e),
        }
    }

    pub async fn uptime(&self) -> i64 {
        let Ok(c) = self.inspect().await else {
            return 0;
        };
        let st = c.state.unwrap_or_default();
        if !st.running.unwrap_or(false) {
            return 0;
        }
        st.started_at
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
            .map(|t| (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_milliseconds())
            .unwrap_or(0)
    }

    /// Pulls the image unless it is a local `~image` reference, falling back to a local
    /// copy if the registry is unreachable.
    pub async fn ensure_image(&self, image: &str) -> anyhow::Result<()> {
        let _ = self.events.send(EnvEvent::PullStarted);
        let res = self.pull(image).await;
        let _ = self.events.send(EnvEvent::PullCompleted);
        res
    }

    async fn pull(&self, image: &str) -> anyhow::Result<()> {
        if image.starts_with('~') {
            return Ok(());
        }
        let status_tx = self.events.clone();
        pull_image(&self.docker, &self.config.get(), image, move |s| {
            let _ = status_tx.send(EnvEvent::PullStatus(s));
        })
        .await
    }

    pub async fn create(&self) -> anyhow::Result<()> {
        match self.inspect().await {
            Ok(_) => return Ok(()),
            Err(e) if is_not_found(&e) => {}
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "environment/docker: failed to inspect container: {e}"
                ))
            }
        }
        let s = self.settings();
        self.ensure_image(&s.image).await?;
        let cfg = self.config.get();
        let mut env = s.env_vars.clone();
        for v in env.iter_mut() {
            if v == "SERVER_IP=127.0.0.1" {
                *v = format!("SERVER_IP={}", cfg.docker.network.interface);
            }
        }
        let mut labels = s.labels.clone();
        labels.insert("Service".into(), "Pterodactyl".into());
        labels.insert("ContainerType".into(), "server_process".into());
        let bindings = s.allocations.docker_bindings(&cfg);
        let user = if cfg.system.user.rootless.enabled {
            format!(
                "{}:{}",
                cfg.system.user.rootless.container_uid, cfg.system.user.rootless.container_gid
            )
        } else {
            format!("{}:{}", cfg.system.user.uid, cfg.system.user.gid)
        };

        let mut network_mode = cfg.docker.network.network_mode.clone();
        if s.allocations.force_outgoing_ip {
            let name = format!("ip-{}", s.allocations.default.ip.replace(['.', ':'], "-"));
            network_mode = name.clone();
            if let Err(e) = self.docker.inspect_network(&name, None).await {
                if !is_not_found(&e) {
                    return Err(e.into());
                }
                self.docker
                    .create_network(bollard::models::NetworkCreateRequest {
                        name: name.clone(),
                        driver: Some("bridge".into()),
                        enable_ipv6: Some(false),
                        internal: Some(false),
                        attachable: Some(false),
                        ingress: Some(false),
                        config_only: Some(false),
                        options: Some(HashMap::from([
                            ("encryption".to_string(), "false".to_string()),
                            (
                                "com.docker.network.bridge.default_bridge".to_string(),
                                "false".to_string(),
                            ),
                            (
                                "com.docker.network.host_ipv4".to_string(),
                                s.allocations.default.ip.clone(),
                            ),
                        ])),
                        ..Default::default()
                    })
                    .await?;
            }
        }

        let mut host = HostConfig {
            port_bindings: Some(
                bindings
                    .iter()
                    .map(|(k, v)| (k.clone(), Some(v.clone())))
                    .collect(),
            ),
            mounts: Some(convert_mounts(&s.mounts)),
            tmpfs: Some(HashMap::from([(
                "/tmp".to_string(),
                format!("rw,exec,nosuid,size={}M", cfg.docker.tmpfs_size),
            )])),
            dns: Some(cfg.docker.network.dns.clone()),
            log_config: log_config(&cfg),
            security_opt: Some(vec!["no-new-privileges".into()]),
            readonly_rootfs: Some(true),
            cap_drop: Some(
                [
                    "setpcap",
                    "mknod",
                    "audit_write",
                    "net_raw",
                    "dac_override",
                    "fowner",
                    "fsetid",
                    "net_bind_service",
                    "sys_chroot",
                    "setfcap",
                ]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            ),
            network_mode: Some(network_mode),
            userns_mode: if cfg.docker.userns_mode.is_empty() {
                None
            } else {
                Some(cfg.docker.userns_mode.clone())
            },
            ..Default::default()
        };
        s.limits.resources(&cfg).apply(&mut host);

        let body = ContainerCreateBody {
            hostname: Some(self.id.clone()),
            domainname: Some(cfg.docker.domainname.clone()),
            user: Some(user),
            attach_stdin: Some(true),
            attach_stdout: Some(true),
            attach_stderr: Some(true),
            open_stdin: Some(true),
            tty: Some(true),
            exposed_ports: Some(bindings.keys().cloned().collect()),
            image: Some(s.image.trim_start_matches('~').to_string()),
            env: Some(env),
            labels: Some(labels),
            host_config: Some(host),
            ..Default::default()
        };
        self.docker
            .create_container(
                Some(CreateContainerOptions {
                    name: Some(self.id.clone()),
                    ..Default::default()
                }),
                body,
            )
            .await
            .map_err(|e| anyhow::anyhow!("environment/docker: failed to create container: {e}"))?;
        Ok(())
    }

    pub async fn destroy(&self) -> Result<(), DockerError> {
        self.set_state(ProcessState::Stopping);
        let res = self
            .docker
            .remove_container(
                &self.id,
                Some(RemoveContainerOptions {
                    v: true,
                    force: true,
                    link: false,
                }),
            )
            .await;
        self.set_state(ProcessState::Offline);
        match res {
            Err(e) if !is_not_found(&e) => Err(e),
            _ => Ok(()),
        }
    }

    pub async fn in_situ_update(&self) -> anyhow::Result<()> {
        match self.inspect().await {
            Ok(_) => {}
            Err(e) if is_not_found(&e) => return Ok(()),
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "environment/docker: could not inspect container: {e}"
                ))
            }
        }
        let cfg = self.config.get();
        let body = self.settings.read().limits.resources(&cfg).update_body();
        self.docker
            .update_container(&self.id, body)
            .await
            .map_err(|e| anyhow::anyhow!("environment/docker: could not update container: {e}"))?;
        Ok(())
    }

    pub async fn on_before_start(&self) -> anyhow::Result<()> {
        if let Err(e) = self
            .docker
            .remove_container(
                &self.id,
                Some(RemoveContainerOptions {
                    v: true,
                    ..Default::default()
                }),
            )
            .await
        {
            if !is_not_found(&e) {
                anyhow::bail!(
                    "environment/docker: failed to remove container during pre-boot: {e}"
                );
            }
        }
        self.create().await
    }

    pub async fn start(self: &Arc<Self>) -> anyhow::Result<()> {
        match self.inspect().await {
            Ok(c) => {
                if c.state.as_ref().and_then(|s| s.running).unwrap_or(false) {
                    self.set_state(ProcessState::Running);
                    return self.attach().await;
                }
                if let Some(p) = c.log_path.filter(|p| !p.is_empty()) {
                    if std::fs::metadata(&p).is_ok() {
                        let _ = std::fs::OpenOptions::new()
                            .write(true)
                            .open(&p)
                            .and_then(|f| f.set_len(0));
                    }
                }
            }
            Err(e) if is_not_found(&e) => {}
            Err(e) => anyhow::bail!("environment/docker: failed to inspect container: {e}"),
        }
        // Let the previous run's console finish: its last lines may still be on the way.
        for _ in 0..40 {
            if !self.is_attached() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let link = self.new_link();
        *self.lost.lock() = None;
        self.set_state(ProcessState::Starting);
        let res: anyhow::Result<()> = async {
            self.on_before_start().await.map_err(|e| {
                anyhow::anyhow!("environment/docker: failed to run pre-boot process: {e}")
            })?;
            tokio::time::timeout(Duration::from_secs(30), async {
                let output = self.open_console(&link).await.map_err(|e| {
                    anyhow::anyhow!("environment/docker: failed to attach to container: {e}")
                })?;
                if let Some(output) = output {
                    tokio::spawn(self.clone().run_console(link.clone(), output));
                }
                self.docker
                    .start_container(&self.id, None::<StartContainerOptions>)
                    .await
                    .map_err(|e| {
                        anyhow::anyhow!("environment/docker: failed to start container: {e}")
                    })?;
                Ok::<_, anyhow::Error>(())
            })
            .await
            .map_err(|_| anyhow::anyhow!("environment/docker: timed out starting container"))??;
            Ok(())
        }
        .await;
        if let Err(e) = &res {
            // Docker may have started it all the same, with the answer lost on the way.
            if self.running_within(DOCKER_TIMEOUT).await == Some(true) {
                tracing::warn!(container_id = %self.id, error = %e, "the container runs although starting it reported an error");
                return self.attach().await;
            }
            // The console of a container that never ran stays open: don't keep it.
            self.detach();
            self.set_state(ProcessState::Stopping);
            self.set_state(ProcessState::Offline);
        }
        res
    }

    /// Attaches to a container that already runs and streams its console and stats. When
    /// that fails it returns the error, but keeps trying for as long as it runs.
    pub async fn attach(self: &Arc<Self>) -> anyhow::Result<()> {
        if self.is_attached() {
            return Ok(());
        }
        let link = self.new_link();
        let me = self.clone();
        // A task of its own, so it goes on when the caller stops waiting.
        tokio::spawn(async move {
            match tokio::time::timeout(DOCKER_TIMEOUT, me.open_console(&link)).await {
                Ok(Ok(Some(output))) => {
                    me.replay().await;
                    if me.running_within(DOCKER_TIMEOUT).await == Some(false) {
                        me.stopped(&link);
                    } else {
                        tokio::spawn(me.run_console(link, output));
                    }
                    Ok(())
                }
                Ok(Ok(None)) => Ok(()),
                failed => {
                    tokio::spawn(me.clone().keep_console(link));
                    match failed {
                        Ok(Err(e)) => Err(e),
                        _ => anyhow::bail!(
                            "environment/docker: timed out attaching to the container"
                        ),
                    }
                }
            }
        })
        .await?
    }

    /// Opens the console for `link`. None when something newer took over meanwhile.
    async fn open_console(&self, link: &Link) -> anyhow::Result<Option<Output>> {
        let options = AttachContainerOptions {
            stdin: true,
            stdout: true,
            stderr: true,
            stream: true,
            logs: false,
            detach_keys: None,
        };
        let res = tokio::select! {
            _ = link.token.cancelled() => return Ok(None),
            r = self.docker.attach_container(&self.id, Some(options)) => r,
        }
        .map_err(|e| {
            anyhow::anyhow!("environment/docker: error while attaching to container: {e}")
        })?;
        let mut stdin = self.stdin.lock().await;
        let mut current = self.link.lock();
        match current.as_mut().filter(|l| l.id == link.id) {
            Some(l) => l.attached = true,
            None => return Ok(None),
        }
        *stdin = Some((link.id, res.input));
        self.streams.fetch_add(1, Ordering::SeqCst);
        Ok(Some(res.output))
    }

    /// Streams the console until the container stops or something newer takes over.
    async fn run_console(self: Arc<Self>, link: Link, output: Output) {
        if self.read_console(&link, output).await {
            self.keep_console(link).await;
        }
    }

    /// Passes on one stream until it ends. True when that wasn't asked for.
    async fn read_console(self: &Arc<Self>, link: &Link, mut output: Output) -> bool {
        let poll_token = link.token.child_token();
        {
            let me = self.clone();
            let poll_token = poll_token.clone();
            tokio::spawn(async move {
                me.poll_resources(poll_token).await;
            });
        }
        let mut splitter = LineSplitter::default();
        loop {
            let item = tokio::select! {
                _ = link.token.cancelled() => break,
                item = output.next() => item,
            };
            match item {
                Some(Ok(chunk)) => splitter.feed(&chunk.into_bytes(), |line| {
                    let _ = self.events.send(EnvEvent::Console(line));
                }),
                Some(Err(e)) => {
                    tracing::warn!(container_id = %self.id, error = %e, "error processing scanner line in console output");
                    break;
                }
                None => break,
            }
        }
        splitter.flush(|line| {
            let _ = self.events.send(EnvEvent::Console(line));
        });
        poll_token.cancel();
        if let Some(l) = self.link.lock().as_mut().filter(|l| l.id == link.id) {
            l.attached = false;
        }
        let mut stdin = self.stdin.lock().await;
        if stdin.as_ref().is_some_and(|(id, _)| *id == link.id) {
            *stdin = None;
        }
        if link.token.is_cancelled() {
            return false;
        }
        self.lost.lock().get_or_insert_with(chrono::Utc::now);
        true
    }

    /// Gets a lost console back, again and again, until the container stops or
    /// something newer takes over.
    ///
    /// Losing the stream says nothing about the game server, so this never stops it:
    /// it keeps trying, waiting longer each time, for as long as it runs.
    async fn keep_console(self: Arc<Self>, link: Link) {
        let mut count = 0u32;
        let mut last = Instant::now();
        loop {
            // None: Docker itself doesn't answer, so the container may well be running.
            let running = self.running_within(DOCKER_TIMEOUT).await;
            if link.token.is_cancelled() {
                return;
            }
            if running == Some(false) {
                break;
            }
            if last.elapsed() > Duration::from_secs(300) {
                count = 0;
            }
            last = Instant::now();
            count = count.saturating_add(1);
            let delay = reattach_delay(count);
            tracing::warn!(container_id = %self.id, attempt = count, ?delay, "lost the console of a running container, attaching again");
            if !delay.is_zero() {
                tokio::select! {
                    _ = link.token.cancelled() => return,
                    _ = tokio::time::sleep(delay) => {}
                    _ = self.exited() => {}
                }
                match self.running_within(DOCKER_TIMEOUT).await {
                    Some(true) => {}
                    Some(false) => break,
                    None => continue,
                }
            } else if running.is_none() {
                continue;
            }
            match tokio::time::timeout(DOCKER_TIMEOUT, self.open_console(&link)).await {
                Ok(Ok(Some(output))) => {
                    self.replay().await;
                    // Stopped in the meantime: that stream would stay open without
                    // ever saying so.
                    if self.running_within(DOCKER_TIMEOUT).await == Some(false) {
                        break;
                    }
                    if !self.read_console(&link, output).await {
                        return;
                    }
                }
                Ok(Ok(None)) => return,
                Ok(Err(e)) => {
                    tracing::error!(container_id = %self.id, error = %e, "failed to attach to running container")
                }
                Err(_) => {
                    tracing::error!(container_id = %self.id, "timed out attaching to running container")
                }
            }
        }
        self.stopped(&link);
    }

    /// Passes on what the server wrote while nobody was attached. The line that says
    /// it has started may be among it.
    async fn replay(&self) {
        let to = chrono::Utc::now();
        let Some(from) = self.lost.lock().take() else {
            return;
        };
        let read = async {
            let mut logs = self.docker.logs(
                &self.id,
                Some(LogsOptions {
                    stdout: true,
                    stderr: true,
                    timestamps: true,
                    since: from.timestamp() as i32,
                    tail: "1000".into(),
                    ..Default::default()
                }),
            );
            let mut splitter = LineSplitter::default();
            let mut lines = Vec::new();
            while let Some(chunk) = logs.next().await {
                splitter.feed(&chunk?.into_bytes(), |l| lines.push(l));
            }
            splitter.flush(|l| lines.push(l));
            Ok::<_, DockerError>(lines)
        };
        match tokio::time::timeout(Duration::from_secs(10), read).await {
            Ok(Ok(lines)) => {
                for line in lines.iter().filter_map(|l| line_between(l, from, to)) {
                    let _ = self.events.send(EnvEvent::Console(line));
                }
            }
            // The log driver may not support reading.
            Ok(Err(e)) => {
                tracing::debug!(container_id = %self.id, error = %e, "couldn't read the lines missed")
            }
            Err(_) => {
                tracing::debug!(container_id = %self.id, "timed out reading the lines missed")
            }
        }
    }

    /// Resolves once Docker says that the container ended, never on a lost connection.
    async fn exited(&self) {
        while !self.wait_exit().await {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// Waits for the container to end. False when the connection was lost instead.
    async fn wait_exit(&self) -> bool {
        let mut s = self.docker.wait_container(
            &self.id,
            Some(WaitContainerOptions {
                condition: "not-running".into(),
            }),
        );
        match s.next().await {
            Some(Ok(_)) | Some(Err(DockerError::DockerContainerWaitError { .. })) => true,
            Some(Err(e)) => is_not_found(&e),
            None => false,
        }
    }

    /// Whether the container runs, or None when Docker can't say.
    async fn running_within(&self, timeout: Duration) -> Option<bool> {
        match tokio::time::timeout(timeout, self.is_running()).await {
            Ok(Ok(running)) => Some(running),
            Ok(Err(e)) if is_not_found(&e) => Some(false),
            Ok(Err(_)) | Err(_) => None,
        }
    }

    async fn poll_resources(&self, token: CancellationToken) {
        if self.state() == ProcessState::Offline {
            // The container may still be in the process of starting; wait briefly.
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        tracing::debug!(container_id = %self.id, "starting resource polling for container");
        let stats = || {
            self.docker.stats(
                &self.id,
                Some(StatsOptions {
                    stream: true,
                    one_shot: false,
                }),
            )
        };
        let mut uptime = self.uptime().await;
        let mut stream = stats();
        loop {
            let item = tokio::select! {
                _ = token.cancelled() => break,
                i = stream.next() => i,
            };
            let Some(Ok(v)) = item else {
                // Only this connection was lost: the console tells when the server ends.
                tokio::select! {
                    _ = token.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
                if self.state() == ProcessState::Offline {
                    break;
                }
                uptime = self.uptime().await;
                stream = stats();
                continue;
            };
            if self.state() == ProcessState::Offline {
                break;
            }
            if uptime <= 0 {
                // Polling begins a moment before the container does.
                uptime = self.uptime().await;
            } else if let (Some(read), Some(pre)) = (&v.read, &v.preread) {
                if let (Ok(r), Ok(p)) = (
                    chrono::DateTime::parse_from_rfc3339(read),
                    chrono::DateTime::parse_from_rfc3339(pre),
                ) {
                    if p.timestamp() > 0 {
                        uptime += (r - p).num_milliseconds();
                    }
                }
            }
            let st = stats_from(&v, uptime);
            let _ = self.events.send(EnvEvent::Stats(st));
        }
        tracing::debug!(container_id = %self.id, "stopped resource polling for container");
    }

    pub async fn send_command(&self, c: &str) -> anyhow::Result<()> {
        if c.chars()
            .any(|r| ((r as u32) < 0x20 && r != '\t' && r != '\n' && r != '\r') || r as u32 == 0x7f)
        {
            anyhow::bail!("environment/docker: command contains control characters");
        }
        let stop = self.settings.read().stop.clone();
        let mut guard = self.stdin.lock().await;
        let Some((_, stdin)) = guard.as_mut().filter(|_| self.is_attached()) else {
            anyhow::bail!(
                "environment/docker: cannot send command to container: not attached to instance"
            );
        };
        let before = self.state();
        if stop.kind == "command" && c == stop.value {
            self.set_state(ProcessState::Stopping);
        }
        let line = format!("{c}\n");
        let res = tokio::time::timeout(Duration::from_secs(10), async {
            stdin.write_all(line.as_bytes()).await?;
            stdin.flush().await
        })
        .await;
        let error = match res {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(e)) => e.to_string(),
            Err(_) => "timeout".into(),
        };
        self.not_stopping(before);
        anyhow::bail!("environment/docker: could not write to container stream: {error}")
    }

    /// Back to `before` when a stop never reached the server, unless its state changed
    /// again since.
    fn not_stopping(&self, before: ProcessState) {
        let stopping = ProcessState::Stopping as u8;
        if before != ProcessState::Stopping
            && self
                .state
                .compare_exchange(stopping, before as u8, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            let _ = self.events.send(EnvEvent::State(before));
        }
    }

    pub async fn readlog(&self, lines: usize) -> anyhow::Result<Vec<String>> {
        let mut stream = self.docker.logs(
            &self.id,
            Some(LogsOptions {
                stdout: true,
                stderr: true,
                tail: lines.to_string(),
                ..Default::default()
            }),
        );
        let mut splitter = LineSplitter::default();
        let mut out = Vec::new();
        while let Some(item) = stream.next().await {
            let chunk = item?;
            splitter.feed(&chunk.into_bytes(), |l| {
                out.push(String::from_utf8_lossy(&l).to_string())
            });
        }
        splitter.flush(|l| out.push(String::from_utf8_lossy(&l).to_string()));
        Ok(out)
    }

    /// Stops the container using the egg's stop configuration. When that is a command,
    /// returns which console stream it was written to: it's lost if that one was.
    async fn stop(self: &Arc<Self>) -> anyhow::Result<Option<u64>> {
        let stop = self.settings.read().stop.clone();
        if stop.kind == "signal" {
            let signal = match stop.value.to_uppercase().as_str() {
                "SIGABRT" => "SIGABRT",
                "SIGINT" | "C" => "SIGINT",
                "SIGTERM" => "SIGTERM",
                "SIGKILL" => "SIGKILL",
                _ => {
                    tracing::info!("Unrecognised signal requested, defaulting to SIGKILL");
                    "SIGKILL"
                }
            };
            return self.signal(signal).await.map(|_| None);
        }
        if stop.kind == "command" {
            if !self.is_attached() && self.running_within(DOCKER_TIMEOUT).await == Some(true) {
                // Between two attempts to get the console back: try now.
                let _ = tokio::time::timeout(Duration::from_secs(5), self.attach()).await;
            }
            if self.is_attached() {
                let stream = self.streams.load(Ordering::SeqCst);
                match self.send_command(&stop.value).await {
                    Ok(()) => return Ok(Some(stream)),
                    Err(e) => {
                        tracing::warn!(container_id = %self.id, error = %e, "couldn't write the stop command, using native docker stop")
                    }
                }
            }
        }
        if stop.kind.is_empty() {
            tracing::warn!(container_id = %self.id, "no stop configuration detected for environment, using native docker stop");
        }
        let before = self.state();
        if before != ProcessState::Offline {
            self.set_state(ProcessState::Stopping);
        }
        match self
            .docker
            .stop_container(
                &self.id,
                Some(StopContainerOptions {
                    t: Some(-1),
                    signal: None,
                }),
            )
            .await
        {
            Ok(_) => Ok(None),
            // It answers once the container has ended, which can take longer.
            Err(DockerError::RequestTimeoutError) => Ok(None),
            Err(e) if is_not_found(&e) => {
                self.detach();
                self.set_state(ProcessState::Offline);
                Ok(None)
            }
            Err(e) => {
                self.not_stopping(before);
                anyhow::bail!("environment/docker: cannot stop container: {e}")
            }
        }
    }

    /// Waits until the container isn't running, whatever happens to the connection.
    /// `stopped` is what [`Self::stop`] returned.
    async fn wait_not_running(self: &Arc<Self>, mut stopped: Option<u64>) {
        loop {
            tokio::select! {
                ended = self.wait_exit() => {
                    if ended {
                        return;
                    }
                }
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
            if self.running_within(DOCKER_TIMEOUT).await == Some(false) {
                return;
            }
            // The stop command may have gone down with the console it was written to.
            if stopped.is_some_and(|s| s != self.streams.load(Ordering::SeqCst)) {
                tracing::info!(container_id = %self.id, "the console was lost while stopping, stopping again");
                if let Ok(again) = self.stop().await {
                    stopped = again;
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// Asks the server to stop. Docker not answering is tried again for a moment: that
    /// must not turn a stop into a kill.
    async fn stop_reliably(self: &Arc<Self>) -> anyhow::Result<Option<u64>> {
        let from = Instant::now();
        loop {
            match self.stop().await {
                Err(e) if from.elapsed() < Duration::from_secs(15) => {
                    tracing::warn!(container_id = %self.id, error = %e, "couldn't stop the container, trying again");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                res => return res,
            }
        }
    }

    /// Stops the container and waits for it to exit, killing it after `duration`
    /// when `terminate` is set.
    pub async fn wait_for_stop(
        self: &Arc<Self>,
        duration: Duration,
        terminate: bool,
    ) -> anyhow::Result<()> {
        let fut = async {
            let stopped = self.stop_reliably().await?;
            self.wait_not_running(stopped).await;
            Ok(())
        };
        match tokio::time::timeout(duration, fut).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                if terminate {
                    tracing::warn!(container_id = %self.id, error = %e, "container stop did not complete in time, terminating process...");
                    self.terminate("SIGKILL").await
                } else {
                    Err(e)
                }
            }
            Err(_) => {
                if terminate {
                    tracing::warn!(container_id = %self.id, duration = ?duration, "container stop did not complete in time, terminating process...");
                    self.terminate("SIGKILL").await
                } else {
                    anyhow::bail!("context deadline exceeded")
                }
            }
        }
    }

    pub async fn signal(&self, signal: &str) -> anyhow::Result<()> {
        let c = match self.inspect().await {
            Ok(c) => c,
            Err(e) if is_not_found(&e) => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if !c.state.and_then(|s| s.running).unwrap_or(false) {
            if self.state() != ProcessState::Offline {
                self.set_state(ProcessState::Stopping);
                self.set_state(ProcessState::Offline);
            }
            return Ok(());
        }
        let before = self.state();
        self.set_state(ProcessState::Stopping);
        match self
            .docker
            .kill_container(
                &self.id,
                Some(KillContainerOptions {
                    signal: signal.to_string(),
                }),
            )
            .await
        {
            Err(e) if !is_not_found(&e) => {
                self.not_stopping(before);
                Err(e.into())
            }
            _ => Ok(()),
        }
    }

    pub async fn terminate(&self, signal: &str) -> anyhow::Result<()> {
        self.signal(signal).await?;
        self.set_state(ProcessState::Offline);
        Ok(())
    }

    /// Detaches from the container without touching it (used on shutdown/deletion).
    pub fn detach(&self) {
        if let Some(l) = self.link.lock().take() {
            l.token.cancel();
        }
    }
}

/// How long Docker gets to answer before the connection counts as lost.
const DOCKER_TIMEOUT: Duration = Duration::from_secs(30);

/// A log line without its timestamp, if it was written after `from` and before `to`.
fn line_between(
    line: &[u8],
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
) -> Option<Vec<u8>> {
    let space = line.iter().position(|b| *b == b' ')?;
    let time = std::str::from_utf8(&line[..space]).ok()?;
    let time = chrono::DateTime::parse_from_rfc3339(time).ok()?;
    (time > from && time < to).then(|| line[space + 1..].to_vec())
}

/// How long to wait before attempt `count` (from 1) to get a console back: the
/// first three at once, then 1, 2, 4... seconds, at most 30.
fn reattach_delay(count: u32) -> Duration {
    match count {
        0..=3 => Duration::ZERO,
        n => Duration::from_secs(1 << (n - 4).min(5)).min(Duration::from_secs(30)),
    }
}

fn convert_mounts(m: &[MountSpec]) -> Vec<Mount> {
    m.iter()
        .map(|m| Mount {
            target: Some(m.target.clone()),
            source: Some(m.source.clone()),
            typ: Some(MountType::BIND),
            read_only: Some(m.read_only),
            ..Default::default()
        })
        .collect()
}

pub fn log_config(cfg: &Configuration) -> Option<HostConfigLogConfig> {
    if cfg.docker.log_config.kind.is_empty() {
        return None;
    }
    Some(HostConfigLogConfig {
        typ: Some(cfg.docker.log_config.kind.clone()),
        config: Some(cfg.docker.log_config.config.clone().into_iter().collect()),
    })
}

/// Pulls an image with registry credentials from the config; if the pull fails but
/// the image exists locally the error is ignored (Wings behaviour).
pub async fn pull_image(
    docker: &Docker,
    cfg: &Configuration,
    image: &str,
    mut on_status: impl FnMut(String),
) -> anyhow::Result<()> {
    let creds = cfg.docker.registry_auth_for(image).map(|(reg, c)| {
        tracing::debug!(registry = %reg, "using authentication for registry");
        c.to_docker_credentials()
    });
    let mut stream = docker.create_image(
        Some(CreateImageOptions {
            from_image: Some(image.to_string()),
            ..Default::default()
        }),
        None,
        creds,
    );
    let mut err = None;
    while let Some(item) = stream.next().await {
        match item {
            Ok(info) => {
                let status = info.status.unwrap_or_default();
                on_status(status);
            }
            Err(e) => {
                err = Some(e);
                break;
            }
        }
    }
    let Some(e) = err else {
        tracing::debug!(image, "completed docker image pull");
        return Ok(());
    };
    let images = docker.list_images(None::<ListImagesOptions>).await?;
    let wanted = normalize_tag(image);
    for img in images {
        if img
            .repo_tags
            .iter()
            .any(|t| *t == image || normalize_tag(t) == wanted)
        {
            tracing::warn!(image, error = %e, "unable to pull requested image from remote source, however the image exists locally");
            return Ok(());
        }
    }
    anyhow::bail!("environment/docker: failed to pull \"{image}\" image for server: {e}")
}

fn normalize_tag(t: &str) -> String {
    let last = t.rsplit('/').next().unwrap_or(t);
    if last.contains(':') || t.contains('@') {
        t.to_string()
    } else {
        format!("{t}:latest")
    }
}

fn stats_from(v: &ContainerStatsResponse, uptime: i64) -> Stats {
    let mem = v.memory_stats.clone().unwrap_or_default();
    let usage = mem.usage.unwrap_or(0);
    let stats = mem.stats.unwrap_or_default();
    let memory = if let Some(&inactive) = stats.get("total_inactive_file").filter(|v| **v < usage) {
        usage - inactive
    } else {
        let inactive = stats.get("inactive_file").copied().unwrap_or(0);
        if inactive < usage {
            usage - inactive
        } else {
            usage
        }
    };
    let cpu = v.cpu_stats.clone().unwrap_or_default();
    let pre = v.precpu_stats.clone().unwrap_or_default();
    let cpu_delta = cpu
        .cpu_usage
        .as_ref()
        .and_then(|u| u.total_usage)
        .unwrap_or(0) as f64
        - pre
            .cpu_usage
            .as_ref()
            .and_then(|u| u.total_usage)
            .unwrap_or(0) as f64;
    let sys_delta =
        cpu.system_cpu_usage.unwrap_or(0) as f64 - pre.system_cpu_usage.unwrap_or(0) as f64;
    let mut cpus = cpu.online_cpus.unwrap_or(0) as f64;
    if cpus == 0.0 {
        cpus = cpu
            .cpu_usage
            .as_ref()
            .and_then(|u| u.percpu_usage.as_ref())
            .map(|p| p.len() as f64)
            .unwrap_or(0.0);
    }
    let mut percent = 0.0;
    if sys_delta > 0.0 && cpu_delta > 0.0 {
        percent = cpu_delta / sys_delta * 100.0;
        if cpus > 0.0 {
            percent *= cpus;
        }
    }
    let mut net = NetworkStats::default();
    for n in v.networks.clone().unwrap_or_default().values() {
        net.rx_bytes += n.rx_bytes.unwrap_or(0);
        net.tx_bytes += n.tx_bytes.unwrap_or(0);
    }
    Stats {
        memory_bytes: memory,
        memory_limit_bytes: mem.limit.unwrap_or(0),
        cpu_absolute: (percent * 1000.0).round() / 1000.0,
        network: net,
        uptime,
    }
}

/// Creates the `pterodactyl_nw` network when missing and records the driver details.
fn network_request(
    nw: &crate::config::DockerNetworkConfiguration,
    ipv6: bool,
) -> bollard::models::NetworkCreateRequest {
    let mut ipam = vec![bollard::models::IpamConfig {
        subnet: Some(nw.interfaces.v4.subnet.clone()),
        gateway: Some(nw.interfaces.v4.gateway.clone()),
        ..Default::default()
    }];
    if ipv6 {
        ipam.push(bollard::models::IpamConfig {
            subnet: Some(nw.interfaces.v6.subnet.clone()),
            gateway: Some(nw.interfaces.v6.gateway.clone()),
            ..Default::default()
        });
    }
    let options = [
        ("encryption", "false".to_string()),
        (
            "com.docker.network.bridge.default_bridge",
            "false".to_string(),
        ),
        (
            "com.docker.network.bridge.enable_icc",
            nw.enable_icc.to_string(),
        ),
        (
            "com.docker.network.bridge.enable_ip_masquerade",
            "true".to_string(),
        ),
        (
            "com.docker.network.bridge.host_binding_ipv4",
            "0.0.0.0".to_string(),
        ),
        (
            "com.docker.network.bridge.name",
            crate::config::bridge_name(&nw.name).to_string(),
        ),
        ("com.docker.network.driver.mtu", nw.network_mtu.to_string()),
    ];
    bollard::models::NetworkCreateRequest {
        name: nw.name.clone(),
        driver: Some(nw.driver.clone()),
        enable_ipv6: Some(ipv6),
        internal: Some(nw.is_internal),
        ipam: Some(bollard::models::Ipam {
            config: Some(ipam),
            ..Default::default()
        }),
        options: Some(
            options
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        ),
        ..Default::default()
    }
}

const DEFAULT_SUBNET: &str = "172.18.0.0/16";

async fn create_network(
    docker: &Docker,
    nw: &crate::config::DockerNetworkConfiguration,
) -> Result<(), DockerError> {
    if let Err(e) = docker.create_network(network_request(nw, true)).await {
        // Hosts with IPv6 disabled in the kernel cannot create a dual-stack bridge.
        if !e.to_string().to_ascii_lowercase().contains("ipv6") {
            return Err(e);
        }
        tracing::warn!(error = %e, "could not create an IPv6 enabled network, falling back to IPv4 only");
        docker.create_network(network_request(nw, false)).await?;
    }
    Ok(())
}

pub async fn configure_docker(docker: &Docker, config: &SharedConfig) -> anyhow::Result<()> {
    let mut nw = config.get().docker.network.clone();
    let driver = match docker.inspect_network(&nw.name, None).await {
        Ok(n) => n.driver.unwrap_or_else(|| nw.driver.clone()),
        Err(e) if is_not_found(&e) => {
            tracing::info!(
                "creating missing {} interface, this could take a few seconds...",
                crate::config::bridge_name(&nw.name)
            );
            let mut result = create_network(docker, &nw).await;
            // Docker Compose hands out 172.18.0.0/16 first, so it's often taken.
            // Move over, unless someone chose the subnet themselves.
            if nw.interfaces.v4.subnet == DEFAULT_SUBNET {
                for n in 19..=31 {
                    if !matches!(&result, Err(e) if e.to_string().contains("overlaps")) {
                        break;
                    }
                    nw.interfaces.v4.subnet = format!("172.{n}.0.0/16");
                    nw.interfaces.v4.gateway = format!("172.{n}.0.1");
                    result = create_network(docker, &nw).await;
                }
            }
            result?;
            if nw.interfaces.v4.subnet != config.get().docker.network.interfaces.v4.subnet {
                tracing::warn!(subnet = %nw.interfaces.v4.subnet, "{DEFAULT_SUBNET} is in use by another network on this machine, using the next free one");
                config.update(|c| c.docker.network.interfaces.v4 = nw.interfaces.v4.clone());
            }
            if nw.driver != "host" && nw.driver != "overlay" && nw.driver != "weavemesh" {
                config.update(|c| {
                    c.docker.network.interface = c.docker.network.interfaces.v4.gateway.clone()
                });
            }
            nw.driver.clone()
        }
        Err(e) => return Err(e.into()),
    };
    config.update(|c| {
        c.docker.network.driver = driver.clone();
        match driver.as_str() {
            "host" => {
                c.docker.network.interface = "127.0.0.1".into();
                c.docker.network.ispn = false;
            }
            "overlay" | "weavemesh" => {
                c.docker.network.interface = String::new();
                c.docker.network.ispn = true;
            }
            _ => c.docker.network.ispn = false,
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reattach_waits_longer_each_time() {
        let secs: Vec<u64> = (1..=12).map(|n| reattach_delay(n).as_secs()).collect();
        assert_eq!(secs, [0, 0, 0, 1, 2, 4, 8, 16, 30, 30, 30, 30]);
        assert_eq!(reattach_delay(u32::MAX).as_secs(), 30);
    }

    /// A Docker that closes every console stream right away, as a proxy or a
    /// restarting Docker would. The container must be left alone.
    #[tokio::test]
    async fn losing_the_console_never_stops_the_server() {
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        use tokio::io::AsyncReadExt;

        #[derive(Default)]
        struct Fake {
            attaches: AtomicUsize,
            stops: AtomicUsize,
            exited: AtomicBool,
            broken: AtomicBool,
        }
        let fake = Arc::new(Fake::default());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let f = fake.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let f = f.clone();
                tokio::spawn(async move {
                    let mut req = Vec::new();
                    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                        let mut buf = [0u8; 4096];
                        match sock.read(&mut buf).await {
                            Ok(n) if n > 0 => req.extend_from_slice(&buf[..n]),
                            _ => return,
                        }
                    }
                    let line = String::from_utf8_lossy(&req);
                    let line = line.lines().next().unwrap_or_default().to_string();
                    let json = |status: &str, body: String| {
                        format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    };
                    let res = if line.contains("/attach?") {
                        f.attaches.fetch_add(1, Ordering::SeqCst);
                        "HTTP/1.1 101 UPGRADED\r\nContent-Type: application/vnd.docker.raw-stream\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\n".to_string()
                    } else if line.contains("/kill") || line.contains("/stop") {
                        f.stops.fetch_add(1, Ordering::SeqCst);
                        json("200 OK", "{}".into())
                    } else if f.broken.load(Ordering::SeqCst) {
                        json("500 Internal Server Error", r#"{"message":"busy"}"#.into())
                    } else if line.contains("/json") {
                        let running = !f.exited.load(Ordering::SeqCst);
                        json("200 OK", format!(r#"{{"State":{{"Running":{running}}}}}"#))
                    } else {
                        json("404 Not Found", r#"{"message":"no"}"#.into())
                    };
                    let _ = sock.write_all(res.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        let docker =
            Docker::connect_with_http(&format!("tcp://{addr}"), 5, bollard::API_DEFAULT_VERSION)
                .unwrap();
        let (tx, _events) = mpsc::unbounded_channel();
        let env = DockerEnvironment::new(
            "server".into(),
            docker,
            SharedConfig::new(
                Configuration::default(),
                Default::default(),
                "config.yml".into(),
            ),
            EnvSettings::default(),
            tx,
        );
        env.set_state(ProcessState::Running);
        env.attach().await.unwrap();

        let wait = |what: &'static str, done: Box<dyn Fn() -> bool>| async move {
            for _ in 0..200 {
                if done() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("never happened: {what}");
        };
        // More than the three times that used to end in a SIGKILL.
        let f = fake.clone();
        wait(
            "a fifth attempt",
            Box::new(move || f.attaches.load(Ordering::SeqCst) >= 5),
        )
        .await;
        assert_eq!(env.state(), ProcessState::Running);

        // Docker not answering is no reason to call the server offline either.
        fake.broken.store(true, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(env.state(), ProcessState::Running);
        assert_eq!(fake.stops.load(Ordering::SeqCst), 0);

        // The server really stopping still counts.
        fake.exited.store(true, Ordering::SeqCst);
        fake.broken.store(false, Ordering::SeqCst);
        let e = env.clone();
        wait(
            "offline",
            Box::new(move || e.state() == ProcessState::Offline),
        )
        .await;
        assert_eq!(fake.stops.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn resources_match_wings_math() {
        let cfg = Configuration::default();
        let l = Limits {
            memory_limit: 1024,
            swap: 0,
            io_weight: 500,
            cpu_limit: 150,
            disk_space: 0,
            threads: "0-1".into(),
            oom_disabled: true,
        };
        let r = l.resources(&cfg);
        assert_eq!(
            r.memory,
            (1024.0f64 * 1.15 * 1024.0 * 1024.0).round() as i64
        );
        assert_eq!(r.memory_reservation, 1024 * 1024 * 1024);
        assert_eq!(r.memory_swap, r.memory);
        assert_eq!(r.cpu_quota, Some(150_000));
        assert_eq!(r.cpu_period, Some(100_000));
        assert_eq!(r.pids_limit, 512);
        assert_eq!(r.cpuset_cpus.as_deref(), Some("0-1"));
        let unlimited_swap = Limits { swap: -1, ..l };
        assert_eq!(unlimited_swap.converted_swap(&cfg), -1);
    }

    #[test]
    fn port_bindings_rewrite_loopback() {
        let cfg = Configuration::default();
        let a = Allocations {
            force_outgoing_ip: false,
            default: DefaultMapping {
                ip: "127.0.0.1".into(),
                port: 25565,
            },
            mappings: HashMap::from([("127.0.0.1".to_string(), vec![25565, 0, 70000])]),
        };
        let b = a.docker_bindings(&cfg);
        assert_eq!(b.len(), 2);
        let tcp = &b["25565/tcp"][0];
        assert_eq!(tcp.host_ip.as_deref(), Some("172.18.0.1"));
        assert_eq!(tcp.host_port.as_deref(), Some("25565"));
    }
}

#[cfg(all(test, unix))]
#[path = "environment_docker_tests.rs"]
mod docker_tests;
