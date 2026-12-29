//! Node configuration. The on-disk format is the exact `config.yml` schema used by
//! Pterodactyl Wings so an existing file can be reused untouched. Unknown keys are
//! ignored and every default mirrors the Wings default.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

/// Where a new node keeps its configuration.
pub const DEFAULT_LOCATION: &str = "/etc/ribbon-wings/config.yml";
/// Where Wings, and nodes installed before Ribbon used its own names, keep it.
pub const LEGACY_LOCATION: &str = "/etc/pterodactyl/config.yml";

/// The configuration file when none is given: Ribbon's own, or Wings' on a
/// machine that has one, so existing nodes keep working with nothing moved.
pub fn default_location() -> std::path::PathBuf {
    let new = std::path::Path::new(DEFAULT_LOCATION);
    let old = std::path::Path::new(LEGACY_LOCATION);
    if !new.exists() && old.exists() {
        old.to_path_buf()
    } else {
        new.to_path_buf()
    }
}

/// The bridge interface for a Docker network: Wings' name for Wings' network,
/// Ribbon's for Ribbon's.
pub fn bridge_name(network: &str) -> &'static str {
    if network == "pterodactyl_nw" {
        "pterodactyl0"
    } else {
        "ribbon0"
    }
}

macro_rules! default_fn {
    ($name:ident, $ty:ty, $val:expr) => {
        fn $name() -> $ty {
            $val
        }
    };
}

default_fn!(d_true, bool, true);
default_fn!(d_app_name, String, "Ribbon".into());
default_fn!(d_api_host, String, "0.0.0.0".into());
default_fn!(d_api_port, u16, 8080);
default_fn!(d_upload_limit, i64, 100);
default_fn!(d_root_dir, String, "/var/lib/pterodactyl".into());
default_fn!(d_log_dir, String, "/var/log/pterodactyl".into());
default_fn!(d_data_dir, String, "/var/lib/pterodactyl/volumes".into());
default_fn!(
    d_archive_dir,
    String,
    "/var/lib/pterodactyl/archives".into()
);
default_fn!(d_backup_dir, String, "/var/lib/pterodactyl/backups".into());
default_fn!(d_tmp_dir, String, "/tmp/pterodactyl".into());
default_fn!(d_username, String, "pterodactyl".into());
default_fn!(d_passwd_dir, String, "/run/wings/etc".into());
default_fn!(d_machine_id_dir, String, "/run/wings/machine-id".into());
default_fn!(d_disk_check_interval, i64, 150);
default_fn!(d_activity_interval, u64, 60);
default_fn!(d_activity_count, usize, 100);
default_fn!(d_ws_log_count, usize, 150);
default_fn!(d_sftp_addr, String, "0.0.0.0".into());
default_fn!(d_sftp_port, u16, 2022);
default_fn!(d_crash_timeout, i64, 60);
default_fn!(d_compression, String, "best_speed".into());
default_fn!(d_openat, String, "auto".into());
default_fn!(d_throttle_lines, u64, 2000);
default_fn!(d_throttle_period, u64, 100);
default_fn!(d_rq_timeout, u64, 30);
default_fn!(d_rq_per_page, u32, 50);
default_fn!(d_iface, String, "172.18.0.1".into());
default_fn!(d_dns, Vec<String>, vec!["1.1.1.1".into(), "1.0.0.1".into()]);
default_fn!(d_net_name, String, "pterodactyl_nw".into());
default_fn!(d_driver, String, "bridge".into());
default_fn!(d_mtu, i64, 1500);
default_fn!(d_v4_subnet, String, "172.18.0.0/16".into());
default_fn!(d_v4_gw, String, "172.18.0.1".into());
default_fn!(d_v6_subnet, String, "fdba:17c8:6c94::/64".into());
default_fn!(d_v6_gw, String, "fdba:17c8:6c94::1011".into());
default_fn!(d_tmpfs, u64, 100);
default_fn!(d_pid_limit, i64, 512);
default_fn!(d_inst_mem, i64, 1024);
default_fn!(d_inst_cpu, i64, 100);
default_fn!(d_cpu_period, i64, 100_000);
default_fn!(d_burst_pct, i64, 100);
default_fn!(d_multiplier, f64, 1.05);
default_fn!(d_log_type, String, "local".into());
fn d_log_cfg() -> BTreeMap<String, String> {
    [
        ("max-size", "5m"),
        ("max-file", "1"),
        ("compress", "false"),
        ("mode", "non-blocking"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Configuration {
    pub debug: bool,
    #[serde(default = "d_app_name")]
    pub app_name: String,
    pub uuid: String,
    pub token_id: String,
    pub token: String,
    pub api: ApiConfiguration,
    pub system: SystemConfiguration,
    pub docker: DockerConfiguration,
    pub throttles: ConsoleThrottles,
    pub remote: String,
    pub remote_query: RemoteQueryConfiguration,
    pub allowed_mounts: Vec<String>,
    pub allowed_origins: Vec<String>,
    pub allow_cors_private_network: bool,
    pub ignore_panel_config_updates: bool,
}

impl Configuration {
    /// A new node's configuration, with Ribbon's folders, user and network.
    /// Keys missing from an existing file still get Wings' defaults (the serde
    /// defaults), so a Wings config.yml reads exactly as before.
    pub fn fresh() -> Self {
        let mut c = Self::default();
        let s = &mut c.system;
        s.root_directory = "/var/lib/ribbon-wings".into();
        s.log_directory = "/var/log/ribbon-wings".into();
        s.data = "/var/lib/ribbon-wings/volumes".into();
        s.archive_directory = "/var/lib/ribbon-wings/archives".into();
        s.backup_directory = "/var/lib/ribbon-wings/backups".into();
        s.tmp_directory = "/tmp/ribbon-wings".into();
        s.username = "ribbon".into();
        c.docker.network.name = "ribbon_nw".into();
        c.docker.network.network_mode = "ribbon_nw".into();
        c
    }
}

impl Default for Configuration {
    fn default() -> Self {
        Self {
            debug: false,
            app_name: d_app_name(),
            uuid: String::new(),
            token_id: String::new(),
            token: String::new(),
            api: Default::default(),
            system: Default::default(),
            docker: Default::default(),
            throttles: Default::default(),
            remote: String::new(),
            remote_query: Default::default(),
            allowed_mounts: vec![],
            allowed_origins: vec![],
            allow_cors_private_network: false,
            ignore_panel_config_updates: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SslConfiguration {
    pub enabled: bool,
    pub cert: String,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiConfiguration {
    pub host: String,
    pub port: u16,
    pub ssl: SslConfiguration,
    pub disable_remote_download: bool,
    pub remote_download_allowlist: Vec<String>,
    pub upload_limit: i64,
    pub trusted_proxies: Vec<String>,
}

impl Default for ApiConfiguration {
    fn default() -> Self {
        Self {
            host: d_api_host(),
            port: d_api_port(),
            ssl: Default::default(),
            disable_remote_download: false,
            remote_download_allowlist: vec![],
            upload_limit: d_upload_limit(),
            trusted_proxies: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteQueryConfiguration {
    pub timeout: u64,
    pub boot_servers_per_page: u32,
}

impl Default for RemoteQueryConfiguration {
    fn default() -> Self {
        Self {
            timeout: d_rq_timeout(),
            boot_servers_per_page: d_rq_per_page(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RootlessConfiguration {
    pub enabled: bool,
    pub container_uid: u32,
    pub container_gid: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct UserConfiguration {
    pub rootless: RootlessConfiguration,
    pub uid: u32,
    pub gid: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PasswdConfiguration {
    pub enabled: bool,
    pub directory: String,
}

impl Default for PasswdConfiguration {
    fn default() -> Self {
        Self {
            enabled: false,
            directory: d_passwd_dir(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MachineIdConfiguration {
    pub enabled: bool,
    pub directory: String,
}

impl Default for MachineIdConfiguration {
    fn default() -> Self {
        Self {
            enabled: true,
            directory: d_machine_id_dir(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SftpConfiguration {
    pub bind_address: String,
    pub bind_port: u16,
    pub read_only: bool,
    pub max_connections_per_user: usize,
    pub max_authenticating_connections_per_ip: usize,
}

impl Default for SftpConfiguration {
    fn default() -> Self {
        Self {
            bind_address: d_sftp_addr(),
            bind_port: d_sftp_port(),
            read_only: false,
            max_connections_per_user: 0,
            max_authenticating_connections_per_ip: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CrashDetection {
    pub enabled: bool,
    pub detect_clean_exit_as_crash: bool,
    pub timeout: i64,
}

impl Default for CrashDetection {
    fn default() -> Self {
        Self {
            enabled: true,
            detect_clean_exit_as_crash: true,
            timeout: d_crash_timeout(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Backups {
    pub write_limit: i64,
    pub compression_level: String,
    pub restore_host_allowlist: Vec<String>,
}

impl Default for Backups {
    fn default() -> Self {
        Self {
            write_limit: 0,
            compression_level: d_compression(),
            restore_host_allowlist: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Transfers {
    pub download_limit: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemConfiguration {
    pub root_directory: String,
    pub log_directory: String,
    pub data: String,
    pub archive_directory: String,
    pub backup_directory: String,
    pub tmp_directory: String,
    pub username: String,
    pub timezone: String,
    pub user: UserConfiguration,
    pub passwd: PasswdConfiguration,
    pub machine_id: MachineIdConfiguration,
    pub disk_check_interval: i64,
    pub activity_send_interval: u64,
    pub activity_send_count: usize,
    pub check_permissions_on_boot: bool,
    pub enable_log_rotate: bool,
    pub websocket_log_count: usize,
    pub sftp: SftpConfiguration,
    pub crash_detection: CrashDetection,
    pub backups: Backups,
    pub transfers: Transfers,
    pub openat_mode: String,
}

impl Default for SystemConfiguration {
    fn default() -> Self {
        Self {
            root_directory: d_root_dir(),
            log_directory: d_log_dir(),
            data: d_data_dir(),
            archive_directory: d_archive_dir(),
            backup_directory: d_backup_dir(),
            tmp_directory: d_tmp_dir(),
            username: d_username(),
            timezone: String::new(),
            user: Default::default(),
            passwd: Default::default(),
            machine_id: Default::default(),
            disk_check_interval: d_disk_check_interval(),
            activity_send_interval: d_activity_interval(),
            activity_send_count: d_activity_count(),
            check_permissions_on_boot: d_true(),
            enable_log_rotate: d_true(),
            websocket_log_count: d_ws_log_count(),
            sftp: Default::default(),
            crash_detection: Default::default(),
            backups: Default::default(),
            transfers: Default::default(),
            openat_mode: d_openat(),
        }
    }
}

impl SystemConfiguration {
    pub fn states_path(&self) -> PathBuf {
        Path::new(&self.root_directory).join("states.json")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ConsoleThrottles {
    pub enabled: bool,
    pub lines: u64,
    pub line_reset_interval: u64,
}

impl Default for ConsoleThrottles {
    fn default() -> Self {
        Self {
            enabled: true,
            lines: d_throttle_lines(),
            line_reset_interval: d_throttle_period(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InterfaceV4 {
    pub subnet: String,
    pub gateway: String,
}

impl Default for InterfaceV4 {
    fn default() -> Self {
        Self {
            subnet: d_v4_subnet(),
            gateway: d_v4_gw(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InterfaceV6 {
    pub subnet: String,
    pub gateway: String,
}

impl Default for InterfaceV6 {
    fn default() -> Self {
        Self {
            subnet: d_v6_subnet(),
            gateway: d_v6_gw(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct NetworkInterfaces {
    pub v4: InterfaceV4,
    pub v6: InterfaceV6,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DockerNetworkConfiguration {
    pub interface: String,
    pub dns: Vec<String>,
    pub name: String,
    pub ispn: bool,
    pub driver: String,
    pub network_mode: String,
    pub is_internal: bool,
    pub enable_icc: bool,
    pub network_mtu: i64,
    pub interfaces: NetworkInterfaces,
}

impl Default for DockerNetworkConfiguration {
    fn default() -> Self {
        Self {
            interface: d_iface(),
            dns: d_dns(),
            name: d_net_name(),
            ispn: false,
            driver: d_driver(),
            network_mode: d_net_name(),
            is_internal: false,
            enable_icc: true,
            network_mtu: d_mtu(),
            interfaces: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RegistryConfiguration {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InstallerLimits {
    pub memory: i64,
    pub cpu: i64,
}

impl Default for InstallerLimits {
    fn default() -> Self {
        Self {
            memory: d_inst_mem(),
            cpu: d_inst_cpu(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CpuBurst {
    pub enabled: bool,
    pub percent: i64,
}

impl Default for CpuBurst {
    fn default() -> Self {
        Self {
            enabled: true,
            percent: d_burst_pct(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Overhead {
    #[serde(rename = "override")]
    pub override_: bool,
    pub default_multiplier: f64,
    pub multipliers: BTreeMap<i64, f64>,
}

impl Default for Overhead {
    fn default() -> Self {
        Self {
            override_: false,
            default_multiplier: d_multiplier(),
            multipliers: BTreeMap::new(),
        }
    }
}

impl Overhead {
    /// Memory overhead multiplier applied to the container hard limit, identical to Wings.
    pub fn multiplier(&self, memory_limit: i64) -> f64 {
        if !self.override_ {
            return if memory_limit <= 2048 {
                1.15
            } else if memory_limit <= 4096 {
                1.10
            } else {
                1.05
            };
        }
        for (limit, m) in &self.multipliers {
            if memory_limit > *limit {
                continue;
            }
            return *m;
        }
        self.default_multiplier
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LogConfig {
    #[serde(rename = "type")]
    pub kind: String,
    pub config: BTreeMap<String, String>,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            kind: d_log_type(),
            config: d_log_cfg(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DockerConfiguration {
    pub network: DockerNetworkConfiguration,
    pub domainname: String,
    pub registries: HashMap<String, RegistryConfiguration>,
    pub tmpfs_size: u64,
    pub container_pid_limit: i64,
    pub installer_limits: InstallerLimits,
    pub cpu_period: i64,
    pub cpu_burst: CpuBurst,
    pub cpu_shares: i64,
    pub overhead: Overhead,
    pub use_performant_inspect: bool,
    pub userns_mode: String,
    pub log_config: LogConfig,
}

impl Default for DockerConfiguration {
    fn default() -> Self {
        Self {
            network: Default::default(),
            domainname: String::new(),
            registries: HashMap::new(),
            tmpfs_size: d_tmpfs(),
            container_pid_limit: d_pid_limit(),
            installer_limits: Default::default(),
            cpu_period: d_cpu_period(),
            cpu_burst: Default::default(),
            cpu_shares: 0,
            overhead: Default::default(),
            use_performant_inspect: true,
            userns_mode: String::new(),
            log_config: Default::default(),
        }
    }
}

impl DockerConfiguration {
    pub fn cpu_period_us(&self) -> i64 {
        self.cpu_period.clamp(1_000, 1_000_000)
    }

    /// Finds registry credentials for an image, preferring the most specific match
    /// (domain + longest path prefix), mirroring Wings' behaviour.
    pub fn registry_auth_for(&self, image: &str) -> Option<(String, RegistryConfiguration)> {
        let (img_domain, img_path) = split_image_reference(image)?;
        let mut best: Option<(usize, String, RegistryConfiguration)> = None;
        for (registry, creds) in &self.registries {
            let Some((domain, path)) = parse_registry_reference(registry) else {
                continue;
            };
            if domain != img_domain {
                continue;
            }
            if !path.is_empty() && img_path != path && !img_path.starts_with(&format!("{path}/")) {
                continue;
            }
            let score = domain.len() + path.len();
            if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
                best = Some((score, registry.clone(), creds.clone()));
            }
        }
        best.map(|(_, r, c)| (r, c))
    }
}

/// Splits an image reference into a normalized (domain, path) pair the same way the
/// docker reference library does (docker.io + library/ for official images).
pub fn split_image_reference(image: &str) -> Option<(String, String)> {
    let image = image.trim_start_matches('~');
    if image.is_empty() {
        return None;
    }
    // Strip digest and tag.
    let no_digest = image.split('@').next().unwrap_or(image);
    let (domain, remainder) = match no_digest.split_once('/') {
        Some((first, rest))
            if first.contains('.') || first.contains(':') || first == "localhost" =>
        {
            (first.to_lowercase(), rest.to_string())
        }
        _ => ("docker.io".to_string(), no_digest.to_string()),
    };
    let path_with_tag = remainder;
    let path = match path_with_tag.rsplit_once(':') {
        Some((p, tag)) if !tag.contains('/') => p.to_string(),
        _ => path_with_tag,
    };
    let path = if domain == "docker.io" && !path.contains('/') {
        format!("library/{path}")
    } else {
        path
    };
    Some((domain, path))
}

fn parse_registry_reference(registry: &str) -> Option<(String, String)> {
    let mut r = registry.trim().to_string();
    if r.is_empty() {
        return None;
    }
    if let Some((_, rest)) = r.split_once("://") {
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let path = path.trim_matches('/');
        r = if path.is_empty() || path == "v1" || path == "v2" {
            host.to_string()
        } else {
            format!("{host}/{path}")
        };
    }
    let r = r.trim_matches('/').to_string();
    if r.is_empty() {
        return None;
    }
    let has_path = r.contains('/');
    let reference = if has_path {
        r.clone()
    } else {
        format!("{r}/wings")
    };
    let (domain, path) = split_image_reference(&reference)?;
    let mut path = if has_path { path } else { String::new() };
    if domain == "docker.io" && (path == "v1" || path == "v2") {
        path.clear();
    }
    // A bare docker.io registry path gets "library/" prefixed by the normaliser only for
    // single component images; registries with an explicit path keep it.
    if has_path && domain == "docker.io" && path.starts_with("library/") && !r.contains("library") {
        path = path.trim_start_matches("library/").to_string();
    }
    Some((domain, path))
}

impl RegistryConfiguration {
    pub fn to_docker_credentials(&self) -> bollard::auth::DockerCredentials {
        bollard::auth::DockerCredentials {
            username: Some(self.username.clone()),
            password: Some(self.password.clone()),
            ..Default::default()
        }
    }
}

/// Subset of the configuration the panel is allowed to push via `POST /api/update`
/// and that `configure` writes, matching Wings' PanelConfiguration.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PanelConfiguration {
    pub debug: bool,
    pub uuid: String,
    pub token_id: String,
    pub token: String,
    pub api: PanelApi,
    pub system: PanelSystem,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PanelApi {
    pub host: String,
    pub port: u16,
    pub ssl: SslConfiguration,
    pub upload_limit: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PanelSystem {
    pub sftp: PanelSftp,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PanelSftp {
    pub bind_port: u16,
}

impl Configuration {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("could not read configuration file {}", path.display()))?;
        Self::parse(&raw)
    }

    pub fn parse(raw: &str) -> Result<Self> {
        if raw.trim().is_empty() {
            return Ok(Self::default());
        }
        let cfg: Configuration = serde_yaml::from_str(raw).context("invalid configuration file")?;
        Ok(cfg)
    }

    pub fn write_to(&self, path: &Path) -> Result<()> {
        let mut copy = self.clone();
        if DEBUG_VIA_FLAG.load(std::sync::atomic::Ordering::Relaxed) {
            copy.debug = false;
        }
        let out = serde_yaml::to_string(&copy)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let tmp = path.with_extension("yml.tmp");
        std::fs::write(&tmp, out)?;
        set_mode(&tmp, 0o600);
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn panel_configuration(&self) -> PanelConfiguration {
        PanelConfiguration {
            debug: self.debug,
            uuid: self.uuid.clone(),
            token_id: self.token_id.clone(),
            token: self.token.clone(),
            api: PanelApi {
                host: self.api.host.clone(),
                port: self.api.port,
                ssl: self.api.ssl.clone(),
                upload_limit: self.api.upload_limit,
            },
            system: PanelSystem {
                sftp: PanelSftp {
                    bind_port: self.system.sftp.bind_port,
                },
            },
        }
    }

    pub fn apply_panel_configuration(&mut self, p: PanelConfiguration) {
        self.debug = p.debug;
        self.uuid = p.uuid;
        self.token_id = p.token_id;
        self.token = p.token;
        self.api.host = p.api.host;
        self.api.port = p.api.port;
        self.api.ssl = p.api.ssl;
        self.api.upload_limit = p.api.upload_limit;
        self.system.sftp.bind_port = p.system.sftp.bind_port;
    }

    /// Resolves the effective node token (id + secret), honouring the `WINGS_TOKEN_ID` /
    /// `WINGS_TOKEN` environment overrides and `file://` / `$VAR` indirection like Wings.
    pub fn resolve_token(&self, remote: bool) -> Result<(String, String)> {
        let resolve = |name: &str, env: Option<String>, local: &str| -> Result<String> {
            if remote && (local.contains('$') || local.starts_with("file://")) {
                bail!("config: remote {name} cannot use token indirection");
            }
            if let Some(env) = env.filter(|v| !v.is_empty()) {
                let value = expand(&env)?;
                if remote && value != local {
                    bail!("config: remote {name} does not match environment override");
                }
                return Ok(value);
            }
            if remote {
                return Ok(local.to_string());
            }
            expand(local)
        };
        let id = resolve(
            "token ID",
            std::env::var("WINGS_TOKEN_ID").ok(),
            &self.token_id,
        )?;
        let token = resolve("token", std::env::var("WINGS_TOKEN").ok(), &self.token)?;
        Ok((id, token))
    }
}

/// Expands `$VAR` / `${VAR}` references and `file://` indirection.
pub fn expand(v: &str) -> Result<String> {
    let re =
        regex::Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}|\$([A-Za-z_][A-Za-z0-9_]*)").unwrap();
    let v = re
        .replace_all(v, |c: &regex::Captures| {
            let name = c.get(1).or_else(|| c.get(2)).unwrap().as_str();
            std::env::var(name).unwrap_or_default()
        })
        .to_string();
    if let Some(p) = v.strip_prefix("file://") {
        let b = std::fs::read_to_string(p).with_context(|| format!("could not read {p}"))?;
        return Ok(b.trim_end_matches('\n').trim_end_matches('\r').to_string());
    }
    Ok(v)
}

pub fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}

pub static DEBUG_VIA_FLAG: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Shared, hot-swappable configuration handle.
#[derive(Clone)]
pub struct SharedConfig {
    inner: Arc<RwLock<Arc<Configuration>>>,
    token: Arc<RwLock<(String, String)>>,
    path: Arc<PathBuf>,
}

impl SharedConfig {
    pub fn new(cfg: Configuration, token: (String, String), path: PathBuf) -> Self {
        Self {
            inner: Arc::new(RwLock::new(Arc::new(cfg))),
            token: Arc::new(RwLock::new(token)),
            path: Arc::new(path),
        }
    }

    pub fn get(&self) -> Arc<Configuration> {
        self.inner.read().clone()
    }

    pub fn update(&self, f: impl FnOnce(&mut Configuration)) {
        let mut guard = self.inner.write();
        let mut c = (**guard).clone();
        f(&mut c);
        *guard = Arc::new(c);
    }

    pub fn set(&self, cfg: Configuration) {
        *self.inner.write() = Arc::new(cfg);
    }

    /// Returns (token_id, token).
    pub fn token(&self) -> (String, String) {
        self.token.read().clone()
    }

    pub fn set_token(&self, token: (String, String)) {
        *self.token.write() = token;
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn persist(&self) -> Result<()> {
        self.get().write_to(&self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_nodes_get_ribbon_names_old_files_keep_wings_ones() {
        let c = Configuration::fresh();
        assert_eq!(c.system.root_directory, "/var/lib/ribbon-wings");
        assert_eq!(c.system.data, "/var/lib/ribbon-wings/volumes");
        assert_eq!(c.system.username, "ribbon");
        assert_eq!(c.docker.network.name, "ribbon_nw");
        assert_eq!(bridge_name(&c.docker.network.name), "ribbon0");
        // A Wings config.yml with keys left out reads exactly as Wings does.
        let old: Configuration = serde_yaml::from_str("uuid: x\ntoken_id: a\ntoken: b\n").unwrap();
        assert_eq!(old.system.root_directory, "/var/lib/pterodactyl");
        assert_eq!(old.system.username, "pterodactyl");
        assert_eq!(old.docker.network.name, "pterodactyl_nw");
        assert_eq!(bridge_name(&old.docker.network.name), "pterodactyl0");
    }

    #[test]
    fn parses_panel_generated_config() {
        let raw = include_str!("../tests/fixtures/panel-config.yml");
        let c = Configuration::parse(raw).unwrap();
        assert_eq!(c.uuid, "e6a6658c-c115-47cc-a6df-d6a10ce59b95");
        assert_eq!(c.token_id, "rDBwxpzvB8Cd854T");
        assert_eq!(c.api.port, 8080);
        assert_eq!(c.api.host, "0.0.0.0");
        assert!(!c.api.ssl.enabled);
        assert_eq!(
            c.api.ssl.cert,
            "/etc/letsencrypt/live/127.0.0.1/fullchain.pem"
        );
        assert_eq!(c.api.upload_limit, 100);
        assert_eq!(c.system.data, "/var/lib/pterodactyl/volumes");
        assert_eq!(c.system.sftp.bind_port, 2022);
        assert_eq!(c.remote, "http://127.0.0.1:8090");
        // Defaults identical to Wings.
        assert_eq!(c.app_name, "Ribbon");
        assert_eq!(c.system.root_directory, "/var/lib/pterodactyl");
        assert_eq!(c.system.log_directory, "/var/log/pterodactyl");
        assert_eq!(c.system.backup_directory, "/var/lib/pterodactyl/backups");
        assert_eq!(c.system.tmp_directory, "/tmp/pterodactyl");
        assert_eq!(c.system.sftp.bind_address, "0.0.0.0");
        assert_eq!(c.system.disk_check_interval, 150);
        assert_eq!(c.system.websocket_log_count, 150);
        assert!(c.system.crash_detection.enabled);
        assert_eq!(c.system.crash_detection.timeout, 60);
        assert_eq!(c.system.backups.compression_level, "best_speed");
        assert_eq!(c.docker.network.name, "pterodactyl_nw");
        assert_eq!(c.docker.network.network_mode, "pterodactyl_nw");
        assert_eq!(c.docker.network.interface, "172.18.0.1");
        assert_eq!(c.docker.network.interfaces.v4.subnet, "172.18.0.0/16");
        assert_eq!(c.docker.network.dns, vec!["1.1.1.1", "1.0.0.1"]);
        assert_eq!(c.docker.tmpfs_size, 100);
        assert_eq!(c.docker.container_pid_limit, 512);
        assert_eq!(c.docker.installer_limits.memory, 1024);
        assert_eq!(c.throttles.lines, 2000);
        assert_eq!(c.throttles.line_reset_interval, 100);
        assert_eq!(c.remote_query.boot_servers_per_page, 50);
    }

    #[test]
    fn parses_full_wings_config_and_ignores_unknown_keys() {
        let raw = r#"
debug: true
app_name: MyHost
uuid: abc
token_id: id
token: secret
some_future_key: 12
api:
  host: 127.0.0.1
  port: 9090
  ssl:
    enabled: true
    cert: /c
    key: /k
  disable_remote_download: true
  upload_limit: 250
  trusted_proxies: [10.0.0.1]
system:
  root_directory: /srv/ptero
  timezone: Europe/Bucharest
  user:
    uid: 988
    gid: 988
  sftp:
    bind_address: 127.0.0.1
    bind_port: 2222
    read_only: true
  crash_detection:
    enabled: false
    detect_clean_exit_as_crash: false
    timeout: 30
  backups:
    write_limit: 50
    compression_level: best_compression
docker:
  network:
    interface: 172.30.0.1
    dns: [8.8.8.8]
    name: custom_nw
    network_mode: custom_nw
    interfaces:
      v4:
        subnet: 172.30.0.0/16
        gateway: 172.30.0.1
  registries:
    ghcr.io:
      username: u
      password: p
  overhead:
    override: true
    default_multiplier: 1.2
    multipliers:
      1024: 1.5
      4096: 1.3
throttles:
  enabled: false
  lines: 10
  line_reset_interval: 50
remote: https://panel.example.com
allowed_origins: ["*"]
"#;
        let c = Configuration::parse(raw).unwrap();
        assert!(c.debug);
        assert_eq!(c.app_name, "MyHost");
        assert_eq!(c.api.port, 9090);
        assert!(c.api.ssl.enabled);
        assert!(c.api.disable_remote_download);
        assert_eq!(c.system.root_directory, "/srv/ptero");
        assert_eq!(c.system.data, "/var/lib/pterodactyl/volumes");
        assert_eq!(c.system.user.uid, 988);
        assert!(c.system.sftp.read_only);
        assert!(!c.system.crash_detection.enabled);
        assert_eq!(c.docker.network.interface, "172.30.0.1");
        assert_eq!(c.docker.network.interfaces.v6.subnet, "fdba:17c8:6c94::/64");
        assert_eq!(c.docker.overhead.multiplier(512), 1.5);
        assert_eq!(c.docker.overhead.multiplier(2048), 1.3);
        assert_eq!(c.docker.overhead.multiplier(8192), 1.2);
        assert!(!c.throttles.enabled);
        assert_eq!(c.allowed_origins, vec!["*"]);
        let (reg, creds) = c
            .docker
            .registry_auth_for("ghcr.io/pterodactyl/yolks:java_21")
            .unwrap();
        assert_eq!(reg, "ghcr.io");
        assert_eq!(creds.username, "u");
        assert!(c.docker.registry_auth_for("alpine:latest").is_none());
    }

    #[test]
    fn default_overhead_matches_wings() {
        let o = Overhead::default();
        assert_eq!(o.multiplier(1024), 1.15);
        assert_eq!(o.multiplier(2048), 1.15);
        assert_eq!(o.multiplier(4096), 1.10);
        assert_eq!(o.multiplier(8192), 1.05);
    }

    #[test]
    fn round_trips_through_yaml() {
        let c = Configuration::parse(include_str!("../tests/fixtures/panel-config.yml")).unwrap();
        let out = serde_yaml::to_string(&c).unwrap();
        let back = Configuration::parse(&out).unwrap();
        assert_eq!(back.token, c.token);
        assert_eq!(back.docker.log_config.config.get("max-size").unwrap(), "5m");
        assert!(out.contains("network_mode: pterodactyl_nw"));
        assert!(out.contains("override: false"));
    }

    #[test]
    fn image_reference_normalisation() {
        assert_eq!(
            split_image_reference("alpine").unwrap(),
            ("docker.io".into(), "library/alpine".into())
        );
        assert_eq!(
            split_image_reference("ghcr.io/pterodactyl/yolks:java_17").unwrap(),
            ("ghcr.io".into(), "pterodactyl/yolks".into())
        );
        assert_eq!(
            split_image_reference("localhost:5000/foo/bar:1").unwrap(),
            ("localhost:5000".into(), "foo/bar".into())
        );
    }
}
