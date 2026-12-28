//! ribbon-wings — the Ribbon node daemon, a drop-in replacement for Pterodactyl Wings.

mod activity;
mod backup;
mod config;
mod downloader;
mod environment;
mod events;
mod filesystem;
mod logging;
mod parser;
mod remote;
mod router;
mod server;
mod sftp;
mod system_info;
mod tokens;
mod transfer;
mod util;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use tokio_util::sync::CancellationToken;

use crate::config::{Configuration, SharedConfig};
use crate::environment::ProcessState;
use crate::server::manager::Manager;
use crate::server::power::PowerAction;

/// Version reported to the panel.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Daemon-wide services shared by every server.
pub struct App {
    pub config: SharedConfig,
    pub client: remote::Client,
    pub docker: bollard::Docker,
    pub activity: activity::ActivityStore,
}

#[derive(Parser)]
#[command(
    name = "ribbon-wings",
    version,
    about = "Ribbon node daemon (Pterodactyl Wings compatible)"
)]
struct Cli {
    /// Location of the configuration file.
    #[arg(long, global = true, default_value = config::DEFAULT_LOCATION)]
    config: PathBuf,
    /// Run in debug mode.
    #[arg(long, global = true)]
    debug: bool,
    /// Ignore certificate verification errors when calling the panel.
    #[arg(long, global = true)]
    ignore_certificate_errors: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Fetch this node's configuration from the panel and write it to disk.
    Configure {
        /// The base URL of the panel.
        #[arg(short = 'p', long)]
        panel_url: Option<String>,
        /// An application API key with node read access.
        #[arg(short = 't', long)]
        token: Option<String>,
        /// The node ID on the panel.
        #[arg(short = 'n', long)]
        node: Option<String>,
        /// Where to write the configuration (defaults to --config).
        #[arg(short = 'c', long)]
        config_path: Option<PathBuf>,
        /// Overwrite an existing configuration without asking.
        #[arg(long = "override")]
        overwrite: bool,
        /// Skip TLS certificate verification when talking to the panel.
        #[arg(long)]
        allow_insecure: bool,
    },
    /// Print diagnostic information about this node.
    Diagnostics,
    /// Print the version and exit.
    Version,
}

fn main() {
    let cli = Cli::parse();
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("ribbon-wings")
        .build()
        .expect("failed to build tokio runtime");
    let code = rt.block_on(async move {
        let res = match cli.command {
            Some(Command::Version) => {
                println!("ribbon-wings v{VERSION}");
                Ok(())
            }
            Some(Command::Configure {
                panel_url,
                token,
                node,
                config_path,
                overwrite,
                allow_insecure,
            }) => {
                let target = config_path.unwrap_or_else(|| cli.config.clone());
                configure(panel_url, token, node, &target, overwrite, allow_insecure).await
            }
            Some(Command::Diagnostics) => diagnostics(&cli.config).await,
            None => run(cli.config, cli.debug, cli.ignore_certificate_errors).await,
        };
        match res {
            Ok(()) => 0,
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "fatal error");
                eprintln!("ribbon-wings: {e:#}");
                1
            }
        }
    });
    rt.shutdown_timeout(Duration::from_secs(2));
    std::process::exit(code);
}

fn missing_config(path: &Path) -> anyhow::Error {
    eprintln!(
        "\nError: configuration file not found\n\nribbon-wings could not find its configuration file and cannot finish booting.\nCopy the node configuration from the panel to the path below, or run\n`ribbon-wings configure`.\n\n    {}\n",
        path.display()
    );
    anyhow::anyhow!("configuration file not found")
}

async fn run(config_path: PathBuf, debug_flag: bool, insecure: bool) -> anyhow::Result<()> {
    // Tokens issued before this instant are rejected, so pin it as early as possible.
    let _ = *tokens::BOOT_TIME;
    let config_path = if config_path.is_absolute() {
        config_path
    } else {
        std::env::current_dir()?.join(config_path)
    };
    if !config_path.exists() {
        return Err(missing_config(&config_path));
    }
    let mut cfg = Configuration::load(&config_path)?;
    if debug_flag && !cfg.debug {
        cfg.debug = true;
        config::DEBUG_VIA_FLAG.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let log_file = logging::init(cfg.debug, Some(&cfg.system.log_directory));
    tracing::info!(version = VERSION, "starting ribbon-wings");
    tracing::debug!("running in debug mode");
    tracing::info!(config_file = %config_path.display(), "loaded configuration from file");
    if insecure {
        tracing::warn!(
            "certificate verification for panel requests is disabled (--ignore-certificate-errors)"
        );
    }
    let token = cfg.resolve_token(false)?;
    let shared = SharedConfig::new(cfg, token, config_path.clone());

    configure_timezone(&shared);
    tracing::info!(timezone = %shared.get().system.timezone, "configured system timezone");
    configure_directories(&shared).context("failed to configure system directories")?;
    ensure_system_user(&shared).context("failed to set up the system user")?;
    configure_passwd(&shared).context("failed to write container passwd files")?;
    {
        let c = shared.get();
        tracing::info!(username = %c.system.username, uid = c.system.user.uid, gid = c.system.user.gid, "configured system user");
    }
    if let Err(e) = enable_log_rotation(&shared) {
        tracing::warn!(error = %e, "failed to configure log rotation");
    }

    let client = remote::Client::new(shared.clone(), insecure);
    let docker =
        bollard::Docker::connect_with_defaults().context("could not create docker client")?;
    let activity_store = activity::ActivityStore::new(
        PathBuf::from(&shared.get().system.root_directory).join("activity.jsonl"),
    );
    let app = Arc::new(App {
        config: shared.clone(),
        client: client.clone(),
        docker: docker.clone(),
        activity: activity_store.clone(),
    });

    let manager = Manager::new(app.clone());
    manager
        .load_from_panel()
        .await
        .context("failed to load server configurations from the panel")?;
    environment::configure_docker(&docker, &shared)
        .await
        .context("failed to configure docker environment")?;
    if let Err(e) = shared.persist() {
        tracing::error!(error = %e, "failed to write configuration to disk");
    }

    let states = manager.read_states().unwrap_or_else(|e| {
        tracing::error!(error = %e, "failed to read cached server states; assuming all servers are offline");
        HashMap::new()
    });

    let shutdown = CancellationToken::new();
    spawn_state_persister(manager.clone(), shutdown.clone());
    restore_servers(&manager, &states).await;

    {
        let c = shared.get();
        activity_store.clone().spawn_cron(
            client.clone(),
            c.system.activity_send_interval,
            c.system.activity_send_count,
            shutdown.clone(),
        );
    }
    {
        let manager = manager.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            if let Err(e) = sftp::SftpServer::run(manager).await {
                tracing::error!(error = %format!("{e:#}"), "failed to start the sftp server");
                shutdown.cancel();
            }
        });
    }
    {
        let client = client.clone();
        tokio::spawn(async move {
            tracing::info!("marking installing/restoring servers as normal on the panel");
            if let Err(e) = client.reset_servers_state().await {
                tracing::error!(error = %e, "failed to reset server states on the panel");
            }
        });
    }
    spawn_signal_handler(shutdown.clone(), log_file);

    let state = router::AppState {
        app: app.clone(),
        manager: manager.clone(),
        incoming: Arc::new(transfer::Registry::default()),
        outgoing: Arc::new(transfer::Registry::default()),
    };
    let api = shared.get().api.clone();
    let service = router::router(state).into_make_service_with_connect_info::<SocketAddr>();
    let addr = parse_listen(&api.host, api.port)?;
    if api.ssl.enabled {
        let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(&api.ssl.cert, &api.ssl.key)
            .await
            .context("failed to load TLS certificate for the API")?;
        let handle = axum_server::Handle::new();
        {
            let handle = handle.clone();
            let shutdown = shutdown.clone();
            tokio::spawn(async move {
                shutdown.cancelled().await;
                handle.graceful_shutdown(Some(Duration::from_secs(10)));
            });
        }
        tracing::info!(%addr, "api listening (https)");
        axum_server::bind_rustls(addr, tls)
            .handle(handle)
            .serve(service)
            .await?;
    } else {
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .with_context(|| format!("failed to bind api on {addr}"))?;
        tracing::info!(%addr, "api listening (http)");
        let s = shutdown.clone();
        axum::serve(listener, service)
            .with_graceful_shutdown(async move { s.cancelled().await })
            .await?;
    }

    tracing::info!("shutting down");
    if let Err(e) = manager.persist_states() {
        tracing::warn!(error = %e, "failed to persist server states");
    }
    activity_store.persist();
    for s in manager.all() {
        s.env.detach();
    }
    Ok(())
}

fn parse_listen(host: &str, port: u16) -> anyhow::Result<SocketAddr> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let ip: std::net::IpAddr = if host.is_empty() {
        std::net::Ipv4Addr::UNSPECIFIED.into()
    } else {
        host.parse()
            .with_context(|| format!("invalid api.host {host:?}"))?
    };
    Ok(SocketAddr::new(ip, port))
}

fn spawn_state_persister(manager: Arc<Manager>, shutdown: CancellationToken) {
    tokio::spawn(async move {
        let mut t = tokio::time::interval(Duration::from_secs(60));
        t.tick().await;
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = t.tick() => {
                    if let Err(e) = manager.persist_states() {
                        tracing::warn!(error = %e, "failed to persist server states");
                    }
                }
            }
        }
    });
}

fn spawn_signal_handler(shutdown: CancellationToken, log_file: Option<logging::ReopenableFile>) {
    tokio::spawn(async move {
        use tokio::signal::unix::{signal, SignalKind};
        let (Ok(mut term), Ok(mut int), Ok(mut hup)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
            signal(SignalKind::hangup()),
        ) else {
            tracing::error!("failed to install signal handlers");
            return;
        };
        loop {
            tokio::select! {
                _ = term.recv() => break,
                _ = int.recv() => break,
                _ = hup.recv() => {
                    if let Some(f) = &log_file {
                        f.reopen();
                        tracing::info!("reopened log file");
                    }
                }
                _ = shutdown.cancelled() => return,
            }
        }
        tracing::info!("received shutdown signal");
        shutdown.cancel();
    });
}

/// Creates environments for every server and returns each to its previous state.
async fn restore_servers(manager: &Arc<Manager>, states: &HashMap<String, String>) {
    let limit = Arc::new(tokio::sync::Semaphore::new(4));
    let mut set = tokio::task::JoinSet::new();
    for s in manager.all() {
        if let Err(e) = s.create_environment().await {
            tracing::error!(server = %s.id(), error = %e, "could not create environment for server");
            continue;
        }
        let previous = states.get(s.id()).cloned().unwrap_or_default();
        let limit = limit.clone();
        set.spawn(async move {
            let _permit = limit.acquire().await;
            let running = tokio::time::timeout(Duration::from_secs(30), s.env.is_running())
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or(false);
            if running {
                tracing::info!(server = %s.id(), "server is running, re-attaching to process");
                s.env.set_state(ProcessState::Running);
                if let Err(e) = s.env.attach().await {
                    tracing::warn!(server = %s.id(), error = %e, "failed to attach to running server");
                }
            } else if previous == "running" || previous == "starting" {
                tracing::info!(server = %s.id(), "returning server to its previous running state");
                if let Err(e) = s.handle_power_action(PowerAction::Start, 0).await {
                    tracing::warn!(server = %s.id(), error = %e, "failed to start server");
                }
            } else {
                s.env.set_state(ProcessState::Offline);
            }
            if matches!(s.env.state(), ProcessState::Starting | ProcessState::Running) {
                if let Err(e) = s.sync().await {
                    tracing::error!(server = %s.id(), error = %e, "failed to re-sync server configuration");
                }
            }
        });
    }
    while set.join_next().await.is_some() {}
}

fn configure_timezone(cfg: &SharedConfig) {
    let mut tz = cfg.get().system.timezone.clone();
    if tz.is_empty() {
        tz = std::env::var("TZ").unwrap_or_default();
    }
    if tz.is_empty() {
        tz = std::fs::read_to_string("/etc/timezone").unwrap_or_default();
    }
    if tz.trim().is_empty() {
        tz = std::fs::read_link("/etc/localtime")
            .ok()
            .and_then(|p| {
                p.to_string_lossy()
                    .split_once("zoneinfo/")
                    .map(|(_, z)| z.to_string())
            })
            .unwrap_or_default();
    }
    let tz: String = tz
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '/' | '-' | '+'))
        .collect();
    let tz = if tz.is_empty() { "UTC".to_string() } else { tz };
    cfg.update(|c| c.system.timezone = tz);
}

fn configure_directories(cfg: &SharedConfig) -> anyhow::Result<()> {
    let c = cfg.get();
    std::fs::create_dir_all(&c.system.root_directory)?;
    std::fs::create_dir_all(&c.system.data)?;
    let data = std::fs::canonicalize(&c.system.data)?
        .to_string_lossy()
        .to_string();
    if data != c.system.data {
        tracing::info!(path = %data, "resolved data directory symlink");
        cfg.update(|x| x.system.data = data.clone());
    }
    for d in [
        &c.system.tmp_directory,
        &c.system.archive_directory,
        &c.system.backup_directory,
        &c.system.log_directory,
    ] {
        std::fs::create_dir_all(d).with_context(|| format!("creating {d}"))?;
    }
    config::set_mode(Path::new(&data), 0o700);
    if c.system.passwd.enabled {
        std::fs::create_dir_all(&c.system.passwd.directory)?;
        config::set_mode(Path::new(&c.system.passwd.directory), 0o755);
    }
    if c.system.machine_id.enabled {
        std::fs::create_dir_all(&c.system.machine_id.directory)?;
        config::set_mode(Path::new(&c.system.machine_id.directory), 0o755);
    }
    Ok(())
}

fn lookup_user(name: &str) -> Option<(u32, u32)> {
    let raw = std::fs::read_to_string("/etc/passwd").ok()?;
    raw.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        if f.len() >= 4 && f[0] == name {
            Some((f[2].parse().ok()?, f[3].parse().ok()?))
        } else {
            None
        }
    })
}

fn ensure_system_user(cfg: &SharedConfig) -> anyhow::Result<()> {
    let c = cfg.get();
    let release = system_info::os_release();
    let distro = release.get("ID").cloned().unwrap_or_default();
    if distro == "distroless" {
        let name = std::env::var("WINGS_USERNAME").unwrap_or_else(|_| "pterodactyl".into());
        let uid = std::env::var("WINGS_UID")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(988);
        let gid = std::env::var("WINGS_GID")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(988);
        cfg.update(|x| {
            x.system.username = name;
            x.system.user.uid = uid;
            x.system.user.gid = gid;
        });
        return Ok(());
    }
    if c.system.user.rootless.enabled {
        tracing::info!("rootless mode is enabled, skipping user creation");
        let uid = rustix::process::getuid().as_raw();
        let gid = rustix::process::getgid().as_raw();
        let name = std::env::var("USER").unwrap_or_else(|_| uid.to_string());
        cfg.update(|x| {
            x.system.username = name;
            x.system.user.uid = uid;
            x.system.user.gid = gid;
        });
        return Ok(());
    }
    let username = c.system.username.clone();
    let (uid, gid) = match lookup_user(&username) {
        Some(v) => v,
        None => {
            tracing::info!(username = %username, "creating system user");
            let ok = if distro.starts_with("alpine") {
                let _ = std::process::Command::new("addgroup")
                    .args(["-S", &username])
                    .status();
                std::process::Command::new("adduser")
                    .args([
                        "-S",
                        "-D",
                        "-H",
                        "-G",
                        &username,
                        "-s",
                        "/sbin/nologin",
                        &username,
                    ])
                    .status()
            } else {
                std::process::Command::new("useradd")
                    .args([
                        "--system",
                        "--no-create-home",
                        "--shell",
                        "/usr/sbin/nologin",
                        &username,
                    ])
                    .status()
            }
            .map(|s| s.success())
            .unwrap_or(false);
            if !ok {
                anyhow::bail!("could not create system user {username}");
            }
            lookup_user(&username).context("system user not found after creating it")?
        }
    };
    cfg.update(|x| {
        x.system.user.uid = uid;
        x.system.user.gid = gid;
    });
    Ok(())
}

fn configure_passwd(cfg: &SharedConfig) -> anyhow::Result<()> {
    let c = cfg.get();
    if !c.system.passwd.enabled {
        return Ok(());
    }
    let dir = Path::new(&c.system.passwd.directory);
    let (uid, gid) = (c.system.user.uid, c.system.user.gid);
    let group = format!("root:x:0:\ncontainer:x:{gid}:\nnogroup:x:65534:");
    let passwd = format!(
        "root:x:0:0::/root:/bin/sh\ncontainer:x:{uid}:{gid}::/home/container:/bin/sh\nnobody:x:65534:65534::/var/empty:/bin/sh\n"
    );
    for (name, body) in [("group", group), ("passwd", passwd)] {
        let p = dir.join(name);
        std::fs::write(&p, body)?;
        config::set_mode(&p, 0o644);
    }
    Ok(())
}

fn enable_log_rotation(cfg: &SharedConfig) -> anyhow::Result<()> {
    let c = cfg.get();
    if !c.system.enable_log_rotate {
        return Ok(());
    }
    let dir = Path::new("/etc/logrotate.d");
    if !dir.is_dir() || dir.join("wings").exists() {
        return Ok(());
    }
    tracing::info!("adding logrotate configuration for the daemon log");
    std::fs::write(
        dir.join("wings"),
        format!(
            "{}/wings.log {{\n    size 10M\n    compress\n    delaycompress\n    dateext\n    maxage 7\n    missingok\n    notifempty\n    postrotate\n        /usr/bin/systemctl kill -s HUP wings.service >/dev/null 2>&1 || true\n    endscript\n}}\n",
            c.system.log_directory
        ),
    )?;
    Ok(())
}

fn prompt(label: &str) -> anyhow::Result<String> {
    use std::io::{BufRead, Write};
    print!("{label}");
    std::io::stdout().flush()?;
    let mut s = String::new();
    std::io::stdin().lock().read_line(&mut s)?;
    Ok(s.trim().to_string())
}

async fn configure(
    panel_url: Option<String>,
    token: Option<String>,
    node: Option<String>,
    target: &Path,
    overwrite: bool,
    allow_insecure: bool,
) -> anyhow::Result<()> {
    if target.exists() && !overwrite {
        let a = prompt("Override existing configuration file? [y/N]: ")?;
        if !matches!(a.to_ascii_lowercase().as_str(), "y" | "yes") {
            anyhow::bail!("a configuration file already exists for this node");
        }
    }
    let panel_url = match panel_url {
        Some(p) => p,
        None => prompt("Panel URL: ")?,
    };
    let parsed = url::Url::parse(&panel_url).context("invalid panel URL")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        anyhow::bail!("panel URL must be http or https");
    }
    let token = match token {
        Some(t) => t,
        None => prompt("API token: ")?,
    };
    if token.is_empty() {
        anyhow::bail!("an API token is required");
    }
    let node = match node {
        Some(n) => n,
        None => prompt("Node ID: ")?,
    };
    if node.is_empty() || !node.chars().all(|c| c.is_ascii_digit()) {
        anyhow::bail!("node ID must be numeric");
    }

    let base = panel_url.trim_end_matches('/').to_string();
    let url = format!("{base}/api/application/nodes/{node}/configuration");
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .danger_accept_invalid_certs(allow_insecure)
        .build()?;
    let res = http
        .get(&url)
        .header("Accept", "application/vnd.pterodactyl.v1+json")
        .header("Content-Type", "application/json")
        .bearer_auth(&token)
        .send()
        .await
        .context("failed to fetch configuration from the panel")?;
    let status = res.status();
    let body = res.bytes().await?;
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        anyhow::bail!("the panel rejected the API token");
    }
    if !status.is_success() {
        anyhow::bail!(
            "panel returned {status}: {}",
            String::from_utf8_lossy(&body[..body.len().min(2048)])
        );
    }
    let incoming: serde_json::Value =
        serde_json::from_slice(&body).context("panel returned invalid JSON")?;

    let mut cfg = if target.exists() {
        Configuration::load(target)?
    } else {
        Configuration::default()
    };
    let mut merged = serde_json::to_value(cfg.panel_configuration())?;
    merge_json(&mut merged, incoming.clone());
    let p: config::PanelConfiguration = serde_json::from_value(merged)?;
    cfg.apply_panel_configuration(p);
    if let Some(m) = incoming.get("allowed_mounts").and_then(|v| v.as_array()) {
        cfg.allowed_mounts = m
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
    }
    cfg.remote = base;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    cfg.write_to(target)?;
    println!(
        "Successfully configured ribbon-wings at {}",
        target.display()
    );
    Ok(())
}

fn merge_json(dst: &mut serde_json::Value, src: serde_json::Value) {
    use serde_json::Value;
    match (dst, src) {
        (Value::Object(d), Value::Object(s)) => {
            for (k, v) in s {
                match d.get_mut(&k) {
                    Some(e) if e.is_object() && v.is_object() => merge_json(e, v),
                    _ => {
                        d.insert(k, v);
                    }
                }
            }
        }
        (d, s) => *d = s,
    }
}

async fn diagnostics(config_path: &Path) -> anyhow::Result<()> {
    println!("ribbon-wings v{VERSION}");
    println!("  kernel:       {}", system_info::kernel_version());
    println!("  architecture: {}", system_info::go_arch());
    println!("  cpu threads:  {}", system_info::cpu_threads());
    let release = system_info::os_release();
    println!(
        "  os:           {}",
        release
            .get("PRETTY_NAME")
            .cloned()
            .unwrap_or_else(|| "unknown".into())
    );
    match bollard::Docker::connect_with_defaults() {
        Ok(d) => match system_info::gather(&d).await {
            Ok(v) => println!("  docker:       {}", v["docker"]),
            Err(e) => println!("  docker:       unavailable ({e})"),
        },
        Err(e) => println!("  docker:       unavailable ({e})"),
    }
    match Configuration::load(config_path) {
        Ok(c) => {
            println!("  config:       {}", config_path.display());
            println!("  panel:        {}", c.remote);
            println!(
                "  api:          {}:{} (tls: {})",
                c.api.host, c.api.port, c.api.ssl.enabled
            );
            println!(
                "  sftp:         {}:{}",
                c.system.sftp.bind_address, c.system.sftp.bind_port
            );
            println!("  data:         {}", c.system.data);
            println!(
                "  network:      {} ({})",
                c.docker.network.name, c.docker.network.interface
            );
        }
        Err(e) => println!("  config:       unreadable ({e:#})"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_overrides_nested() {
        let mut a = serde_json::json!({"api": {"port": 8080, "host": "0.0.0.0"}, "x": 1});
        merge_json(&mut a, serde_json::json!({"api": {"port": 9090}, "y": 2}));
        assert_eq!(a["api"]["port"], 9090);
        assert_eq!(a["api"]["host"], "0.0.0.0");
        assert_eq!(a["y"], 2);
    }

    #[test]
    fn listen_address() {
        assert_eq!(
            parse_listen("0.0.0.0", 8080).unwrap().to_string(),
            "0.0.0.0:8080"
        );
        assert_eq!(parse_listen("::", 8080).unwrap().to_string(), "[::]:8080");
        assert_eq!(parse_listen("[::1]", 1).unwrap().to_string(), "[::1]:1");
    }
}
