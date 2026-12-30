//! ribbon-wings — the Ribbon node daemon, a drop-in replacement for Pterodactyl Wings.

mod acme;
mod activity;
mod backup;
mod config;
mod downloader;
mod environment;
mod events;
mod filesystem;
mod logging;
mod operations;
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
pub const VERSION: &str = ribbon_updater::VERSION;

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
    version = ribbon_updater::VERSION,
    about = "Ribbon Wings, the node daemon of the Ribbon game server panel (works with Pterodactyl panels too)"
)]
struct Cli {
    /// Location of the configuration file.
    /// Default: /etc/ribbon-wings/config.yml, or /etc/pterodactyl/config.yml on a
    /// machine that has only that one (a Wings node or an older install).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Run in debug mode.
    #[arg(long, global = true)]
    debug: bool,
    /// Ignore certificate verification errors when calling the panel.
    #[arg(long, global = true)]
    ignore_certificate_errors: bool,
    /// Get a certificate from Let's Encrypt automatically (needs --tls-hostname and port 80).
    #[arg(long)]
    auto_tls: bool,
    /// Public hostname of this node for --auto-tls.
    #[arg(long, requires = "auto_tls")]
    tls_hostname: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum ServiceAction {
    /// Write /etc/systemd/system/ribbon-wings.service, enable it and start it.
    Install {
        /// Write and enable the unit without starting it now.
        #[arg(long)]
        no_start: bool,
    },
    /// Show whether the service is installed and running.
    Status,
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
        /// Listen on this address instead of the panel's daemon port, e.g.
        /// 127.0.0.1:8080 behind Cloudflare Tunnel or a reverse proxy on the
        /// same machine. Also sets ignore_panel_config_updates, so saving the
        /// node in the panel doesn't move it back.
        #[arg(long, value_name = "HOST:PORT")]
        listen: Option<String>,
        /// Read the configuration from this file (`ribbon node:make --config-out`)
        /// instead of asking the panel, for a node on the panel's own machine.
        #[arg(long, value_name = "FILE", conflicts_with_all = ["panel_url", "token", "node"])]
        from: Option<PathBuf>,
    },
    /// Print diagnostic information about this node and optionally upload it
    /// to a hastebin server to share it (like Wings' `diagnostics`).
    Diagnostics {
        /// Upload the report without asking.
        #[arg(long)]
        upload: bool,
        /// Don't upload and don't ask.
        #[arg(long, conflicts_with = "upload")]
        no_upload: bool,
        /// Hastebin server used for uploads.
        #[arg(long, default_value = "https://ptero.co")]
        hastebin_url: String,
        /// Number of log lines to include.
        #[arg(long, default_value_t = 200)]
        log_lines: usize,
        /// Keep the panel URL, API and SFTP addresses in the report (removed by default).
        #[arg(long)]
        include_endpoints: bool,
    },
    /// Print the version and exit.
    Version,
    /// Install ribbon-wings as a systemd service (ribbon-wings.service) and
    /// start it, so it keeps running after you log out and starts on boot.
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
    /// Update ribbon-wings to the newest release (download, verify, swap, restart).
    /// Servers keep running in Docker while the daemon restarts.
    Update {
        /// Only check, don't install.
        #[arg(long)]
        check: bool,
        /// Install this release instead of the newest one (e.g. v0.1.4).
        #[arg(long = "version", value_name = "TAG")]
        target: Option<String>,
        /// Don't ask for confirmation.
        #[arg(short, long)]
        yes: bool,
        /// Reinstall the same version or allow a downgrade.
        #[arg(long)]
        force: bool,
        /// Don't restart the ribbon-wings systemd service afterwards.
        #[arg(long)]
        no_restart: bool,
        /// Repository to update from (default rexsystems/ribbon, or RIBBON_UPDATE_REPO).
        #[arg(long, env = "RIBBON_UPDATE_REPO")]
        repo: Option<String>,
        /// GitHub token, only needed while the repository is private.
        #[arg(long, env = "RIBBON_UPDATE_TOKEN", hide_env_values = true)]
        token: Option<String>,
    },
}

fn main() {
    let mut cli = Cli::parse();
    let config_file = cli.config.take().unwrap_or_else(config::default_location);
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
            Some(Command::Service { action }) => service(action, &config_file),
            Some(Command::Update {
                check,
                target,
                yes,
                force,
                no_restart,
                repo,
                token,
            }) => {
                ribbon_updater::run_cli(ribbon_updater::CliOptions {
                    program: "ribbon-wings",
                    check_only: check,
                    version: target,
                    yes,
                    force,
                    restart: !no_restart,
                    repo,
                    token: token.or_else(|| std::env::var("GITHUB_TOKEN").ok()),
                    status_dir: None,
                })
                .await
            }
            Some(Command::Configure {
                panel_url,
                token,
                node,
                config_path,
                overwrite,
                allow_insecure,
                listen,
                from,
            }) => {
                let target = config_path.unwrap_or_else(|| config_file.clone());
                match listen.as_deref().map(parse_listen_flag).transpose() {
                    Ok(listen) => match from {
                        Some(file) => configure_from(&file, &target, overwrite, listen),
                        None => {
                            configure(
                                panel_url,
                                token,
                                node,
                                &target,
                                overwrite,
                                allow_insecure,
                                listen,
                            )
                            .await
                        }
                    },
                    Err(e) => Err(e),
                }
            }
            Some(Command::Diagnostics {
                upload,
                no_upload,
                hastebin_url,
                log_lines,
                include_endpoints,
            }) => {
                diagnostics(
                    &config_file,
                    DiagnosticsOpts {
                        upload: if upload {
                            Some(true)
                        } else if no_upload {
                            Some(false)
                        } else {
                            None
                        },
                        hastebin_url,
                        log_lines,
                        include_endpoints,
                    },
                )
                .await
            }
            None => {
                let auto_tls = match (cli.auto_tls, cli.tls_hostname) {
                    (true, Some(h)) if !h.trim().is_empty() => Some(h),
                    (true, _) => {
                        eprintln!("ribbon-wings: --auto-tls needs --tls-hostname");
                        return 1;
                    }
                    _ => None,
                };
                run(
                    config_file,
                    cli.debug,
                    cli.ignore_certificate_errors,
                    auto_tls,
                )
                .await
            }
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

async fn run(
    config_path: PathBuf,
    debug_flag: bool,
    insecure: bool,
    auto_tls: Option<String>,
) -> anyhow::Result<()> {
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
    check_openat_mode(&shared.get().system.openat_mode)?;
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
    filesystem::trash::spawn_cleaner(manager.clone(), shutdown.clone());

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
    let auto_tls = auto_tls.map(|h| acme::AutoTls::new(&h, &shared.get().system.root_directory));
    if let Some(a) = &auto_tls {
        a.spawn_challenge_server(api.port).await?;
        if !a.is_fresh() {
            a.obtain()
                .await
                .context("failed to get a certificate from Let's Encrypt")?;
        }
    }
    if api.ssl.enabled || auto_tls.is_some() {
        let (cert, key) = match &auto_tls {
            Some(a) => (a.cert_path(), a.key_path()),
            None => (PathBuf::from(&api.ssl.cert), PathBuf::from(&api.ssl.key)),
        };
        let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(&cert, &key)
            .await
            .context("failed to load TLS certificate for the API")?;
        if let Some(a) = auto_tls {
            a.spawn_renewal(tls.clone());
        }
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

/// `system.openat_mode`: `auto` (default) uses openat2 with RESOLVE_BENEATH when the
/// kernel offers it and falls back to checked component-by-component opens when it
/// doesn't (cap-std does this per call); `openat2` refuses to start without it;
/// `openat` is accepted and relies on that same automatic fallback.
fn check_openat_mode(mode: &str) -> anyhow::Result<()> {
    match mode {
        "" | "auto" => Ok(()),
        "openat2" => {
            let probe = rustix::fs::openat2(
                rustix::fs::CWD,
                "/",
                rustix::fs::OFlags::RDONLY
                    | rustix::fs::OFlags::DIRECTORY
                    | rustix::fs::OFlags::CLOEXEC,
                rustix::fs::Mode::empty(),
                rustix::fs::ResolveFlags::BENEATH,
            );
            match probe {
                Ok(_) => {
                    tracing::info!("openat_mode is openat2: kernel support confirmed");
                    Ok(())
                }
                Err(e) => anyhow::bail!(
                    "system.openat_mode is set to openat2, but this kernel or sandbox doesn't allow openat2 ({e}); set it to auto or openat"
                ),
            }
        }
        "openat" => {
            tracing::info!("openat_mode is openat: paths are resolved with openat2 when the kernel allows it and checked openat otherwise");
            Ok(())
        }
        other => {
            tracing::warn!(mode = other, "unknown system.openat_mode, using auto");
            Ok(())
        }
    }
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

fn confirm_override(target: &Path, overwrite: bool) -> anyhow::Result<()> {
    if target.exists() && !overwrite {
        let a = prompt("Override existing configuration file? [y/N]: ")?;
        if !matches!(a.to_ascii_lowercase().as_str(), "y" | "yes") {
            anyhow::bail!("a configuration file already exists for this node");
        }
    }
    Ok(())
}

fn configure_from(
    file: &Path,
    target: &Path,
    overwrite: bool,
    listen: Option<(String, u16)>,
) -> anyhow::Result<()> {
    confirm_override(target, overwrite)?;
    let text = std::fs::read(file).with_context(|| format!("couldn't read {}", file.display()))?;
    let incoming: serde_json::Value = serde_json::from_slice(&text)
        .with_context(|| format!("{} isn't a node configuration", file.display()))?;
    let remote = incoming
        .get("remote")
        .and_then(|v| v.as_str())
        .filter(|r| !r.is_empty())
        .ok_or_else(|| anyhow::anyhow!("{} has no panel address", file.display()))?
        .trim_end_matches('/')
        .to_string();
    write_configuration(incoming, remote, target, listen)
}

async fn configure(
    panel_url: Option<String>,
    token: Option<String>,
    node: Option<String>,
    target: &Path,
    overwrite: bool,
    allow_insecure: bool,
    listen: Option<(String, u16)>,
) -> anyhow::Result<()> {
    confirm_override(target, overwrite)?;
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
    let challenged = remote::is_cloudflare_challenge(res.headers());
    let body = res.bytes().await?;
    if challenged || remote::looks_like_cloudflare_challenge(&String::from_utf8_lossy(&body)) {
        anyhow::bail!(
            "Cloudflare answered with a bot check instead of the panel (HTTP {status}). \
             Turn off Bot Fight Mode for the panel's domain, or add an IP Access rule that \
             allows this machine's IP, then run this again. See the Cloudflare Tunnel guide \
             in the Ribbon docs."
        );
    }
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
    write_configuration(incoming, base, target, listen)
}

/// Merge what the panel has for this node into the configuration file.
fn write_configuration(
    incoming: serde_json::Value,
    remote: String,
    target: &Path,
    listen: Option<(String, u16)>,
) -> anyhow::Result<()> {
    let mut cfg = if target.exists() {
        Configuration::load(target)?
    } else {
        Configuration::fresh()
    };
    // The panel gives a local address itself for nodes with a tunnel or proxy
    // on the same machine (Cloudflare Tunnel option in the node's settings).
    let incoming_api = (
        incoming
            .pointer("/api/host")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        incoming
            .pointer("/api/port")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u16,
    );
    let panel_local = matches!(incoming_api.0.as_str(), "127.0.0.1" | "::1");
    // A node set to a local address by hand keeps it unless asked otherwise.
    let kept = (cfg.ignore_panel_config_updates && listen.is_none() && !panel_local)
        .then(|| (cfg.api.host.clone(), cfg.api.port));
    let mut merged = serde_json::to_value(cfg.panel_configuration())?;
    merge_json(&mut merged, incoming.clone());
    let p: config::PanelConfiguration = serde_json::from_value(merged)?;
    cfg.apply_panel_configuration(p);
    if let Some((host, port)) = listen.or(kept) {
        // Only needed when the panel doesn't know this address.
        if (host.as_str(), port) != (incoming_api.0.as_str(), incoming_api.1) {
            cfg.ignore_panel_config_updates = true;
        }
        cfg.api.host = host;
        cfg.api.port = port;
    }
    // Wings applies the panel's whole document, including the node's data directory.
    if let Some(d) = incoming
        .pointer("/system/data")
        .and_then(|v| v.as_str())
        .filter(|d| !d.is_empty())
    {
        cfg.system.data = d.to_string();
    }
    if let Some(m) = incoming.get("allowed_mounts").and_then(|v| v.as_array()) {
        cfg.allowed_mounts = m
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
    }
    cfg.remote = remote;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    cfg.write_to(target)?;
    println!(
        "Successfully configured ribbon-wings at {}",
        target.display()
    );
    match unit_state() {
        UnitState::NoSystemd => {}
        UnitState::Missing => println!(
            "\nribbon-wings isn't installed as a service yet, so nothing runs it. To start it now\n\
             and on every boot, run:\n\n    ribbon-wings service install\n"
        ),
        UnitState::Active => println!(
            "\nRestart the daemon to use the new configuration:\n\n    systemctl restart ribbon-wings\n"
        ),
        UnitState::Inactive => println!(
            "\nThe ribbon-wings service is installed but not running. Start it with:\n\n    systemctl enable --now ribbon-wings\n"
        ),
    }
    Ok(())
}

const UNIT_PATH: &str = "/etc/systemd/system/ribbon-wings.service";

enum UnitState {
    NoSystemd,
    Missing,
    Inactive,
    Active,
}

fn systemctl(args: &[&str]) -> Option<std::process::Output> {
    std::process::Command::new("systemctl")
        .args(args)
        .output()
        .ok()
}

fn has_systemd() -> bool {
    Path::new("/run/systemd/system").is_dir() && systemctl(&["--version"]).is_some()
}

fn unit_state() -> UnitState {
    if !has_systemd() {
        return UnitState::NoSystemd;
    }
    let known = systemctl(&["cat", "ribbon-wings.service"]).is_some_and(|o| o.status.success());
    if !known {
        return UnitState::Missing;
    }
    if systemctl(&["is-active", "--quiet", "ribbon-wings"]).is_some_and(|o| o.status.success()) {
        UnitState::Active
    } else {
        UnitState::Inactive
    }
}

/// The unit the installer writes. Docker from the distribution or docker.com has
/// docker.service; Docker from elsewhere (snap) doesn't, and then the unit can't
/// require it.
fn unit_text(exe: &Path, config: &Path, docker_unit: bool) -> String {
    let mut exec = exe.display().to_string();
    if config != config::default_location() {
        exec.push_str(&format!(" --config {}", config.display()));
    }
    let workdir = config
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "/".into());
    let (after, requires) = if docker_unit {
        (
            "After=docker.service network-online.target",
            "Requires=docker.service\nPartOf=docker.service\n",
        )
    } else {
        ("After=network-online.target", "")
    };
    format!(
        "[Unit]\nDescription=Ribbon Wings node daemon (Ribbon)\n{after}\nWants=network-online.target\n{requires}\n[Service]\nUser=root\nWorkingDirectory={workdir}\nLimitNOFILE=4096\nPIDFile=/var/run/wings/daemon.pid\nExecStart={exec}\nRestart=on-failure\nStartLimitInterval=180\nStartLimitBurst=30\nRestartSec=5s\n\n[Install]\nWantedBy=multi-user.target\n"
    )
}

fn service(action: ServiceAction, config_path: &Path) -> anyhow::Result<()> {
    if !has_systemd() {
        anyhow::bail!("systemd isn't running on this machine: start ribbon-wings with your own service manager");
    }
    match action {
        ServiceAction::Status => {
            match unit_state() {
                UnitState::Missing => println!("ribbon-wings.service is not installed. Run: ribbon-wings service install"),
                UnitState::Inactive => println!("ribbon-wings.service is installed but not running. Run: systemctl enable --now ribbon-wings"),
                UnitState::Active => println!("ribbon-wings.service is running."),
                UnitState::NoSystemd => {}
            }
            Ok(())
        }
        ServiceAction::Install { no_start } => {
            if !config_path.exists() {
                anyhow::bail!(
                    "{} doesn't exist yet: run `ribbon-wings configure` first (the command is on the node's Configuration tab in the panel)",
                    config_path.display()
                );
            }
            if unsafe { libc::geteuid() } != 0 {
                anyhow::bail!("run this as root");
            }
            let exe = std::env::current_exe()?.canonicalize()?;
            let docker_unit =
                systemctl(&["cat", "docker.service"]).is_some_and(|o| o.status.success());
            if !docker_unit {
                eprintln!("note: there is no docker.service on this machine, so the unit won't wait for Docker. Make sure Docker Engine (not Podman) is installed and running.");
            }
            std::fs::create_dir_all("/var/run/wings").ok();
            std::fs::write(UNIT_PATH, unit_text(&exe, config_path, docker_unit))?;
            systemctl(&["daemon-reload"]);
            let args: &[&str] = if no_start {
                &["enable", "ribbon-wings"]
            } else {
                &["enable", "--now", "ribbon-wings"]
            };
            let out = systemctl(args).ok_or_else(|| anyhow::anyhow!("couldn't run systemctl"))?;
            if !out.status.success() {
                anyhow::bail!(
                    "systemctl {} failed: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            if no_start {
                println!("Installed {UNIT_PATH}. Start it with: systemctl start ribbon-wings");
            } else {
                println!("Installed and started ribbon-wings.service. Logs: journalctl -u ribbon-wings -f");
            }
            Ok(())
        }
    }
}

/// `127.0.0.1:8080`, `[::1]:8080` or a bare port (meaning 127.0.0.1).
fn parse_listen_flag(s: &str) -> anyhow::Result<(String, u16)> {
    let s = s.trim();
    if let Ok(port) = s.parse::<u16>() {
        return Ok(("127.0.0.1".into(), port));
    }
    let (host, port) = s
        .rsplit_once(':')
        .ok_or_else(|| anyhow::anyhow!("--listen must look like 127.0.0.1:8080"))?;
    let port: u16 = port
        .parse()
        .map_err(|_| anyhow::anyhow!("--listen has an invalid port: {port}"))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.parse::<std::net::IpAddr>()
        .map_err(|_| anyhow::anyhow!("--listen needs an IP address, not {host}"))?;
    Ok((host.to_string(), port))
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

struct DiagnosticsOpts {
    upload: Option<bool>,
    hastebin_url: String,
    log_lines: usize,
    include_endpoints: bool,
}

async fn diagnostics(config_path: &Path, opts: DiagnosticsOpts) -> anyhow::Result<()> {
    use std::fmt::Write as _;
    let mut r = String::new();
    let redact = |v: &str| {
        if opts.include_endpoints {
            v.to_string()
        } else {
            "{redacted}".to_string()
        }
    };
    let _ = writeln!(r, "ribbon-wings v{VERSION}");
    let _ = writeln!(r, "  kernel:       {}", system_info::kernel_version());
    let _ = writeln!(r, "  architecture: {}", system_info::go_arch());
    let _ = writeln!(r, "  cpu threads:  {}", system_info::cpu_threads());
    let release = system_info::os_release();
    let _ = writeln!(
        r,
        "  os:           {}",
        release
            .get("PRETTY_NAME")
            .cloned()
            .unwrap_or_else(|| "unknown".into())
    );
    match bollard::Docker::connect_with_defaults() {
        Ok(d) => match system_info::gather(&d).await {
            Ok(v) => {
                let _ = writeln!(r, "  docker:       {}", v["docker"]);
            }
            Err(e) => {
                let _ = writeln!(r, "  docker:       unavailable ({e})");
            }
        },
        Err(e) => {
            let _ = writeln!(r, "  docker:       unavailable ({e})");
        }
    }
    let mut log_dir = None;
    match Configuration::load(config_path) {
        Ok(c) => {
            let _ = writeln!(r, "  config:       {}", config_path.display());
            let _ = writeln!(r, "  panel:        {}", redact(&c.remote));
            let _ = writeln!(
                r,
                "  api:          {}:{} (tls: {})",
                redact(&c.api.host),
                c.api.port,
                c.api.ssl.enabled
            );
            let _ = writeln!(
                r,
                "  sftp:         {}:{}",
                redact(&c.system.sftp.bind_address),
                c.system.sftp.bind_port
            );
            let _ = writeln!(r, "  data:         {}", c.system.data);
            let _ = writeln!(
                r,
                "  network:      {} ({})",
                c.docker.network.name, c.docker.network.interface
            );
            log_dir = Some(c.system.log_directory.clone());
        }
        Err(e) => {
            let _ = writeln!(r, "  config:       unreadable ({e:#})");
        }
    }
    if opts.log_lines > 0 {
        let path = PathBuf::from(log_dir.unwrap_or_else(|| "/var/log/pterodactyl".into()))
            .join("wings.log");
        let _ = writeln!(r, "\nlast {} lines of {}:", opts.log_lines, path.display());
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let lines: Vec<&str> = text.lines().collect();
                for l in &lines[lines.len().saturating_sub(opts.log_lines)..] {
                    let _ = writeln!(r, "{l}");
                }
            }
            Err(e) => {
                let _ = writeln!(r, "  (unreadable: {e})");
            }
        }
    }
    print!("{r}");

    let upload = match opts.upload {
        Some(u) => u,
        None => {
            use std::io::IsTerminal;
            if !std::io::stdin().is_terminal() {
                false
            } else {
                let a = prompt(&format!(
                    "\nUpload this report to {} to share it? [y/N]: ",
                    opts.hastebin_url
                ))?;
                matches!(a.to_ascii_lowercase().as_str(), "y" | "yes")
            }
        }
    };
    if upload {
        let url = upload_report(&opts.hastebin_url, r).await?;
        println!("\nUploaded: {url}");
    }
    Ok(())
}

/// Posts the report to a hastebin-compatible server and returns its link.
async fn upload_report(base: &str, text: String) -> anyhow::Result<String> {
    let base = base.trim_end_matches('/');
    let res = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?
        .post(format!("{base}/documents"))
        .header("Content-Type", "text/plain")
        .body(text)
        .send()
        .await
        .context("failed to upload the report")?;
    if !res.status().is_success() {
        anyhow::bail!("upload failed: {}", res.status());
    }
    let v: serde_json::Value = res.json().await.context("unexpected upload response")?;
    let key = v["key"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("upload response has no key"))?;
    Ok(format!("{base}/{key}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listen_addresses() {
        assert_eq!(
            parse_listen_flag("8080").unwrap(),
            ("127.0.0.1".into(), 8080)
        );
        assert_eq!(
            parse_listen_flag("127.0.0.1:9000").unwrap(),
            ("127.0.0.1".into(), 9000)
        );
        assert_eq!(
            parse_listen_flag("[::1]:8080").unwrap(),
            ("::1".into(), 8080)
        );
        assert!(parse_listen_flag("node.example.com:8080").is_err());
        assert!(parse_listen_flag("127.0.0.1:99999").is_err());
    }

    #[test]
    fn cloudflare_challenge_detection() {
        let mut h = reqwest::header::HeaderMap::new();
        assert!(!remote::is_cloudflare_challenge(&h));
        h.insert("cf-mitigated", "challenge".parse().unwrap());
        assert!(remote::is_cloudflare_challenge(&h));
        let page = "<!DOCTYPE html><html><head><title>Just a moment...</title></head><body><script src=\"/cdn-cgi/challenge-platform/h/b/orchestrate/chl_page/v1\"></script></body></html>";
        assert!(remote::looks_like_cloudflare_challenge(page));
        assert!(!remote::looks_like_cloudflare_challenge("{\"errors\":[]}"));
    }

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
