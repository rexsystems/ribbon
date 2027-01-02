//! Command line interface.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use base64::Engine;
use clap::{Args, Parser, Subcommand};

use crate::config::{self, Config};
use crate::crypto;
use crate::state::AppState;

#[derive(Parser)]
#[command(
    name = "ribbon",
    version = ribbon_updater::VERSION,
    about = "Ribbon: a fast, lightweight game server panel compatible with the Pterodactyl API"
)]
struct Cli {
    /// Path to the .env file (default: /etc/ribbon/.env, ./.env, /var/www/pterodactyl/.env).
    #[arg(long, global = true, env = "RIBBON_ENV")]
    env: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the panel web server (default).
    Serve,
    /// Create the database schema on an empty database (or check an existing
    /// Pterodactyl database) and add the default nests and eggs.
    Migrate {
        /// Skip adding the default nests and eggs.
        #[arg(long)]
        no_seed: bool,
    },
    /// Write a new APP_KEY to the env file.
    #[command(name = "key:generate")]
    KeyGenerate {
        /// Replace an existing key. Data encrypted with the old key becomes unreadable.
        #[arg(long)]
        force: bool,
    },
    /// Create a user.
    #[command(name = "user:make")]
    UserMake(UserMake),
    /// Add this machine as a node, with ports for game servers (used by the
    /// installer). Run again, it updates the node's address instead.
    #[command(name = "node:make")]
    NodeMake(NodeMake),
    /// Let users create databases for their game servers, in MariaDB on this
    /// machine: installs it if needed, makes an account, sets the firewall and
    /// adds it to the panel. Asks who may connect; run again to change that. Run
    /// as root on the machine that has the panel and the node.
    #[command(name = "database-host:setup")]
    DatabaseHostSetup {
        /// Who may connect, instead of asking: `local` (the panel and the game
        /// servers here), IP addresses with commas between (those too), or
        /// `public` (opens the port to the internet).
        #[arg(long, value_name = "WHO")]
        access: Option<String>,
    },
    /// Add a MySQL/MariaDB server that is already set up, with an account that
    /// exists there. `database-host:setup` does everything by itself.
    #[command(name = "database-host:make")]
    DatabaseHostMake(DatabaseHostMake),
    /// Write the env file (used by the installer).
    Setup(Setup),
    /// Take over an existing Pterodactyl install: copies APP_KEY, APP_URL,
    /// database and mail settings from its .env so Ribbon uses the same data.
    #[command(name = "import-pterodactyl")]
    ImportPterodactyl {
        /// Pterodactyl directory (containing .env).
        #[arg(long, default_value = "/var/www/pterodactyl")]
        from: PathBuf,
        /// Where to write Ribbon's env file.
        #[arg(long, default_value = "/etc/ribbon/.env")]
        to: PathBuf,
        /// Address Ribbon listens on.
        #[arg(long, default_value = "127.0.0.1:8100")]
        listen: String,
    },
    /// Print the configuration and check the database connection.
    Check,
    /// Update the panel to the newest release (download, verify, swap, restart).
    Update(Update),
    /// Show or change the address the panel listens on. `--local` puts it on
    /// 127.0.0.1 and a free port, for Cloudflare Tunnel or another proxy on this machine.
    Listen {
        /// Address to listen on, for example 127.0.0.1:8100 or 0.0.0.0:8100.
        /// `auto` picks a free port on 127.0.0.1; `HOST:auto` a free port on HOST.
        address: Option<String>,
        /// Shortcut for 127.0.0.1 and a free port (or --port).
        #[arg(long, conflicts_with = "address")]
        local: bool,
        /// Port to use with --local.
        #[arg(long, requires = "local")]
        port: Option<u16>,
        /// Also set APP_URL (the address people open in the browser).
        #[arg(long)]
        url: Option<String>,
    },
    /// Set a value in the env file, for example `ribbon env:set APP_TIMEZONE Europe/Bucharest`.
    #[command(name = "env:set")]
    EnvSet { key: String, value: String },
}

#[derive(Args)]
struct Update {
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
    /// Don't restart the ribbon systemd service afterwards.
    #[arg(long)]
    no_restart: bool,
    /// Process an update requested from the admin area (used by ribbon-update.service).
    #[arg(long, value_name = "DIR", hide = true)]
    from_request: Option<PathBuf>,
}

#[derive(Args)]
struct UserMake {
    #[arg(long)]
    email: String,
    #[arg(long)]
    username: String,
    #[arg(long)]
    password: Option<String>,
    #[arg(long, default_value = "")]
    first: String,
    #[arg(long, default_value = "")]
    last: String,
    #[arg(long)]
    admin: bool,
}

#[derive(Args)]
struct NodeMake {
    #[arg(long)]
    name: String,
    /// Address the panel and browsers use for the node.
    #[arg(long)]
    fqdn: String,
    #[arg(long, default_value = "https", value_parser = ["http", "https"])]
    scheme: String,
    /// Port the panel and browsers use.
    #[arg(long, default_value_t = 8080)]
    daemon_port: u16,
    /// Behind a tunnel or proxy on this machine: the port ribbon-wings gets on 127.0.0.1.
    #[arg(long)]
    local_port: Option<u16>,
    #[arg(long, default_value_t = 2022)]
    sftp_port: u16,
    /// Memory for game servers, in MiB.
    #[arg(long, value_parser = clap::value_parser!(i64).range(1..))]
    memory: i64,
    /// Disk space for game servers, in MiB.
    #[arg(long, value_parser = clap::value_parser!(i64).range(1..))]
    disk: i64,
    /// IP address game servers listen on.
    #[arg(long, requires = "ports")]
    ip: Option<String>,
    /// Address shown to players instead of the IP.
    #[arg(long, requires = "ip")]
    alias: Option<String>,
    /// Ports for game servers, for example 25565-25600,27015.
    #[arg(long, value_delimiter = ',', requires = "ip")]
    ports: Vec<String>,
    /// The node this machine already is (uuid in its config.yml); fails if the
    /// panel doesn't have it.
    #[arg(long)]
    uuid: Option<String>,
    /// Write the node's configuration here, for `ribbon-wings configure --from`.
    #[arg(long, value_name = "FILE")]
    config_out: Option<PathBuf>,
}

#[derive(Args)]
struct DatabaseHostMake {
    #[arg(long)]
    name: String,
    /// Address the panel and game servers connect to.
    #[arg(long)]
    host: String,
    #[arg(long, default_value_t = 3306)]
    port: u16,
    /// Account that may create databases and users.
    #[arg(long)]
    username: String,
    #[arg(long, env = "RIBBON_DATABASE_HOST_PASSWORD", hide_env_values = true)]
    password: String,
    /// Node whose servers use this host (its address in the panel, or its uuid); all nodes if left out.
    #[arg(long)]
    node: Option<String>,
    /// Save it without connecting first.
    #[arg(long)]
    no_test: bool,
    /// Change this database host instead of adding one (used by database-host:setup).
    #[arg(long, hide = true)]
    id: Option<u32>,
}

#[derive(Args)]
struct Setup {
    #[arg(long, default_value = "/etc/ribbon/.env")]
    path: PathBuf,
    #[arg(long)]
    url: String,
    #[arg(long, default_value = "127.0.0.1:8100")]
    listen: String,
    /// Without it: the one already in the env file, else UTC.
    #[arg(long)]
    timezone: Option<String>,
    #[arg(long, default_value = "127.0.0.1")]
    db_host: String,
    #[arg(long, default_value_t = 3306)]
    db_port: u16,
    #[arg(long, default_value = "panel")]
    db_name: String,
    #[arg(long, default_value = "ribbon")]
    db_user: String,
    #[arg(long, env = "RIBBON_DB_PASSWORD")]
    db_password: String,
    /// Without it: the one already in the env file, else Ribbon.
    #[arg(long)]
    name: Option<String>,
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("RUST_LOG")
                .unwrap_or_else(|_| "ribbon=info,tower_http=warn,sqlx=warn".into()),
        )
        .with_target(false)
        .init();
    let env_path = config::find_env_path(cli.env.as_deref());
    match cli.cmd.unwrap_or(Cmd::Serve) {
        Cmd::KeyGenerate { force } => key_generate(&env_path, force),
        Cmd::Update(u) => update(&env_path, u),
        Cmd::Listen {
            address,
            local,
            port,
            url,
        } => listen(&env_path, address, local, port, url),
        Cmd::EnvSet { key, value } => {
            if !key
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                || key.is_empty()
            {
                bail!("{key} isn't a valid env key (use A-Z, 0-9 and _)");
            }
            if key == "APP_KEY" {
                bail!("use `ribbon key:generate` to change APP_KEY");
            }
            config::update_env_file(&env_path, &[(key.as_str(), value)])?;
            println!(
                "Set {key} in {}. Restart ribbon to apply it.",
                env_path.display()
            );
            Ok(())
        }
        Cmd::Setup(mut s) => {
            s.listen = resolve_listen(&s.listen)?;
            setup(s)
        }
        Cmd::ImportPterodactyl { from, to, listen } => {
            import_pterodactyl(&from, &to, &resolve_listen(&listen)?)
        }
        cmd => {
            if matches!(cmd, Cmd::DatabaseHostSetup { .. }) {
                can_set_up_this_machine()?;
            }
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            rt.block_on(async move {
                let cfg = Config::load(&env_path)?;
                crate::tz::init(&cfg.app_timezone);
                let pool_size = cfg.raw.get("DB_POOL").and_then(|v| v.parse().ok()).unwrap_or(16);
                let db = crate::db::connect(&cfg.db, pool_size).await?;
                match cmd {
                    Cmd::Serve => {
                        crate::db::migrate(&db).await?;
                        crate::services::eggs::seed_defaults(&db).await?;
                        match crate::services::eggs::repair(&db).await {
                            Ok(0) => {}
                            Ok(n) => tracing::info!("gave {n} Lilac servers an image they can start in"),
                            Err(e) => tracing::warn!(error = %e, "could not check the Lilac egg's image"),
                        }
                        match crate::services::eggs::repair_scripts(&db).await {
                            Ok(0) => {}
                            Ok(n) => tracing::info!("gave {n} eggs an install script that can download again"),
                            Err(e) => tracing::warn!(error = %e, "could not check the eggs' install scripts"),
                        }
                        let state = AppState::new(cfg, db)?;
                        crate::server::serve(state).await
                    }
                    Cmd::Migrate { no_seed } => {
                        let fresh = crate::db::migrate(&db).await?;
                        println!("{}", if fresh { "Created the database schema." } else { "The database schema is already in place." });
                        if !no_seed {
                            let n = crate::services::eggs::seed_defaults(&db).await?;
                            if n > 0 {
                                println!("Added the default nests and {n} eggs.");
                            }
                        }
                        Ok(())
                    }
                    Cmd::UserMake(u) => user_make(&db, u).await,
                    Cmd::NodeMake(n) => node_make(&AppState::new(cfg, db)?, n).await,
                    Cmd::DatabaseHostMake(h) => database_host_make(&AppState::new(cfg, db)?, h).await,
                    Cmd::DatabaseHostSetup { access } => {
                        database_host_setup(&AppState::new(cfg, db)?, &env_path, access).await
                    }
                    Cmd::Check => {
                        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users").fetch_one(&db).await.unwrap_or(-1);
                        println!("env file: {}\nAPP_URL: {}\nlisten: {}\ndatabase: {}@{}:{}/{} ({} users)", cfg.path.display(), cfg.app_url, cfg.listen, cfg.db.username, cfg.db.host, cfg.db.port, cfg.db.database, n);
                        Ok(())
                    }
                    _ => unreachable!(),
                }
            })
        }
    }
}

/// Expands `auto`, `local` and `HOST:auto` into a concrete address with a free port.
pub fn resolve_listen(spec: &str) -> Result<String> {
    let spec = spec.trim();
    let (host, port) = match spec {
        "auto" | "local" | "" => ("127.0.0.1", "auto"),
        _ => match spec.rsplit_once(':') {
            Some((h, p)) => (h, p),
            None => bail!("listen address must be HOST:PORT, HOST:auto or auto, not {spec}"),
        },
    };
    if port != "auto" {
        let addr = format!("{host}:{port}");
        addr.parse::<std::net::SocketAddr>()
            .with_context(|| format!("{addr} isn't a valid address"))?;
        return Ok(addr);
    }
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let ip: std::net::IpAddr = host
        .parse()
        .with_context(|| format!("{host} isn't an IP address"))?;
    let port = free_port(ip, None)?;
    Ok(std::net::SocketAddr::new(ip, port).to_string())
}

/// A port nothing listens on: `preferred`, else 8100, else a free one in
/// 8101-8999, else whatever the system hands out.
fn free_port(ip: std::net::IpAddr, preferred: Option<u16>) -> Result<u16> {
    let free = |p: u16| std::net::TcpListener::bind((ip, p)).is_ok();
    if let Some(p) = preferred {
        if free(p) {
            return Ok(p);
        }
        bail!("port {p} on {ip} is already in use");
    }
    if free(8100) {
        return Ok(8100);
    }
    let start = 8101 + (rand::random::<u16>() % 899);
    for i in 0..899u16 {
        let p = 8101 + (start - 8101 + i) % 899;
        if free(p) {
            return Ok(p);
        }
    }
    Ok(std::net::TcpListener::bind((ip, 0))?.local_addr()?.port())
}

fn listen(
    env_path: &Path,
    address: Option<String>,
    local: bool,
    port: Option<u16>,
    url: Option<String>,
) -> Result<()> {
    let current = std::fs::read_to_string(env_path)
        .ok()
        .map(|t| config::parse_env(&t))
        .and_then(|m| m.get("RIBBON_LISTEN").cloned())
        .unwrap_or_else(|| "127.0.0.1:8100".into());
    let new = if local {
        let ip = std::net::IpAddr::from([127, 0, 0, 1]);
        format!("127.0.0.1:{}", free_port(ip, port)?)
    } else if let Some(a) = address {
        resolve_listen(&a)?
    } else {
        if url.is_none() {
            println!("{current}");
            return Ok(());
        }
        current.clone()
    };
    let mut values = vec![("RIBBON_LISTEN", new.clone())];
    if let Some(u) = &url {
        let parsed = url::Url::parse(u)
            .context("--url must be a full URL like https://panel.example.com")?;
        if !matches!(parsed.scheme(), "http" | "https") {
            bail!("--url must start with http:// or https://");
        }
        values.push(("APP_URL", u.trim_end_matches('/').to_string()));
    }
    config::update_env_file(env_path, &values)?;
    println!(
        "The panel now listens on {new}{}.",
        url.map(|u| format!(" and APP_URL is {u}"))
            .unwrap_or_default()
    );
    println!("Restart it to apply: systemctl restart ribbon (as root)");
    Ok(())
}

fn update(env_path: &Path, u: Update) -> Result<()> {
    // The env file may be unreadable for the user running a plain check; that's fine.
    let env = std::fs::read_to_string(env_path)
        .ok()
        .map(|t| config::parse_env(&t))
        .unwrap_or_default();
    let pick = |k: &str| {
        std::env::var(k)
            .ok()
            .or_else(|| env.get(k).cloned())
            .filter(|v| !v.is_empty())
    };
    let mut target = u.target.clone();
    let mut yes = u.yes;
    let status_dir = u.from_request.clone();
    if let Some(dir) = &u.from_request {
        let req = dir.join("request");
        let Ok(text) = std::fs::read_to_string(&req) else {
            println!("No update request in {}", dir.display());
            return Ok(());
        };
        let _ = std::fs::remove_file(&req);
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        target = v.get("version").and_then(|v| v.as_str()).map(String::from);
        if let Some(t) = &target {
            if ribbon_updater::parse_version(t).is_none() {
                ribbon_updater::Status::write(
                    dir,
                    "failed",
                    "The requested version isn't valid.",
                    None,
                );
                bail!("invalid version in the update request: {t:?}");
            }
        }
        yes = true;
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(ribbon_updater::run_cli(ribbon_updater::CliOptions {
        program: "ribbon",
        check_only: u.check,
        version: target,
        yes,
        force: u.force,
        restart: !u.no_restart,
        repo: pick("RIBBON_UPDATE_REPO"),
        token: pick("RIBBON_UPDATE_TOKEN").or_else(|| std::env::var("GITHUB_TOKEN").ok()),
        status_dir,
    }))
}

fn new_app_key() -> String {
    format!(
        "base64:{}",
        base64::engine::general_purpose::STANDARD.encode(crypto::random_bytes(32))
    )
}

fn key_generate(path: &Path, force: bool) -> Result<()> {
    let existing = std::fs::read_to_string(path)
        .ok()
        .map(|t| config::parse_env(&t))
        .and_then(|m| m.get("APP_KEY").cloned())
        .unwrap_or_default();
    if !existing.is_empty() && !force {
        bail!("{} already has an APP_KEY. Changing it makes all encrypted data (node tokens, API keys, 2FA) unreadable. Use --force if you really mean it.", path.display());
    }
    config::update_env_file(path, &[("APP_KEY", new_app_key())])?;
    println!("Wrote a new APP_KEY to {}", path.display());
    Ok(())
}

fn setup(s: Setup) -> Result<()> {
    let existing = std::fs::read_to_string(&s.path)
        .ok()
        .map(|t| config::parse_env(&t))
        .unwrap_or_default();
    let key = existing
        .get("APP_KEY")
        .cloned()
        .filter(|k| !k.is_empty())
        .unwrap_or_else(new_app_key);
    let or_kept = |given: Option<String>, key: &str, default: &str| {
        given
            .or_else(|| existing.get(key).filter(|v| !v.is_empty()).cloned())
            .unwrap_or_else(|| default.into())
    };
    config::update_env_file(
        &s.path,
        &[
            ("APP_NAME", or_kept(s.name, "APP_NAME", "Ribbon")),
            ("APP_KEY", key),
            ("APP_URL", s.url.trim_end_matches('/').to_string()),
            ("APP_TIMEZONE", or_kept(s.timezone, "APP_TIMEZONE", "UTC")),
            ("RIBBON_LISTEN", s.listen),
            ("DB_CONNECTION", "mysql".into()),
            ("DB_HOST", s.db_host),
            ("DB_PORT", s.db_port.to_string()),
            ("DB_DATABASE", s.db_name),
            ("DB_USERNAME", s.db_user),
            ("DB_PASSWORD", s.db_password),
            (
                "MAIL_MAILER",
                existing
                    .get("MAIL_MAILER")
                    .cloned()
                    .unwrap_or_else(|| "log".into()),
            ),
        ],
    )?;
    println!("Wrote {}", s.path.display());
    Ok(())
}

/// What Ribbon takes over from Pterodactyl's .env: every setting of Pterodactyl's it
/// reads itself. A test keeps the list complete.
const IMPORTED: &[&str] = &[
    "APP_KEY",
    "APP_URL",
    "APP_TIMEZONE",
    "APP_LOCALE",
    "DB_HOST",
    "DB_PORT",
    "DB_DATABASE",
    "DB_USERNAME",
    "DB_PASSWORD",
    "DB_SOCKET",
    "MAIL_MAILER",
    "MAIL_DRIVER",
    "MAIL_HOST",
    "MAIL_PORT",
    "MAIL_USERNAME",
    "MAIL_PASSWORD",
    "MAIL_ENCRYPTION",
    "MAIL_FROM_ADDRESS",
    "MAIL_FROM_NAME",
    "TRUSTED_PROXIES",
    // Client API ids (servers' databases, backups...) are hashids: a
    // different salt would change every id API clients have stored.
    "HASHIDS_SALT",
    "HASHIDS_LENGTH",
    "HASHIDS_ALPHABET",
    "APP_API_CLIENT_RATELIMIT",
    "APP_API_APPLICATION_RATELIMIT",
    "APP_BACKUP_DRIVER",
    "BACKUP_THROTTLE_LIMIT",
    "BACKUP_THROTTLE_PERIOD",
    "BACKUP_MAX_PART_SIZE",
    "BACKUP_PRESIGNED_URL_LIFESPAN",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_DEFAULT_REGION",
    "AWS_BACKUPS_BUCKET",
    "AWS_ENDPOINT",
    "AWS_USE_PATH_STYLE_ENDPOINT",
    "AWS_BACKUPS_STORAGE_CLASS",
    "RECAPTCHA_ENABLED",
    "RECAPTCHA_WEBSITE_KEY",
    "RECAPTCHA_SECRET_KEY",
    "APP_2FA_REQUIRED",
    "APP_2FA_WINDOW",
    "APP_ACTIVITY_HIDE_ADMIN",
    "APP_ENVIRONMENT_ONLY",
    "APP_SERVICE_AUTHOR",
    "GUZZLE_TIMEOUT",
    "PTERODACTYL_CLIENT_ALLOCATIONS_ENABLED",
    "PTERODACTYL_CLIENT_ALLOCATIONS_RANGE_START",
    "PTERODACTYL_CLIENT_ALLOCATIONS_RANGE_END",
    "PTERODACTYL_CLIENT_DATABASES_ENABLED",
    "PTERODACTYL_CLIENT_DATABASES_ALLOW_RANDOM",
    "PTERODACTYL_FILES_MAX_EDIT_SIZE",
    "PTERODACTYL_PER_SCHEDULE_TASK_LIMIT",
    "PTERODACTYL_SEND_INSTALL_NOTIFICATION",
    "PTERODACTYL_SEND_REINSTALL_NOTIFICATION",
];

fn import_pterodactyl(from: &Path, to: &Path, listen: &str) -> Result<()> {
    let src = from.join(".env");
    let text =
        std::fs::read_to_string(&src).with_context(|| format!("reading {}", src.display()))?;
    let env = config::parse_env(&text);
    if env.get("APP_KEY").map(|k| k.is_empty()).unwrap_or(true) {
        bail!("{} has no APP_KEY", src.display());
    }
    let mut values: Vec<(&str, String)> = IMPORTED
        .iter()
        .filter_map(|k| env.get(*k).map(|v| (*k, v.clone())))
        .collect();
    values.push(("RIBBON_LISTEN", listen.to_string()));
    values.push((
        "APP_NAME",
        env.get("APP_NAME")
            .cloned()
            .unwrap_or_else(|| "Ribbon".into()),
    ));
    config::update_env_file(to, &values)?;
    println!(
        "Copied APP_KEY, APP_URL, the database, mail and other settings Ribbon uses from {} to {}.",
        src.display(),
        to.display()
    );
    println!("Ribbon now reads the same database. Point your web server at {listen} instead of PHP-FPM, then start ribbon.");
    Ok(())
}

async fn user_make(db: &crate::db::Db, u: UserMake) -> Result<()> {
    let password = match u.password {
        Some(p) => p,
        None => {
            print!("Password: ");
            std::io::stdout().flush()?;
            let mut s = String::new();
            std::io::stdin().read_line(&mut s)?;
            s.trim_end_matches(['\r', '\n']).to_string()
        }
    };
    if password.len() < 8 {
        bail!("The password must be at least 8 characters.");
    }
    let uuid = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO users (uuid, username, email, name_first, name_last, password, language, root_admin, use_totp, gravatar, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, 'en', ?, 0, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&uuid)
    .bind(u.username.to_lowercase())
    .bind(u.email.to_lowercase())
    .bind(&u.first)
    .bind(&u.last)
    .bind(crypto::hash_password(&password))
    .bind(u.admin as u8)
    .execute(db)
    .await
    .context("creating the user (is the username or email taken?)")?;
    println!(
        "Created user {} ({uuid}){}",
        u.username,
        if u.admin { " as a root admin" } else { "" }
    );
    Ok(())
}

async fn node_make(state: &AppState, n: NodeMake) -> Result<()> {
    use crate::services::nodes;
    let say = |e: crate::error::ApiError| anyhow::anyhow!("{}", e.message());
    // Before anything is written.
    nodes::parse_ports(&n.ports).map_err(say)?;
    let fqdn = n.fqdn.trim().to_lowercase();
    if n.scheme == "https" && fqdn.parse::<std::net::IpAddr>().is_ok() {
        bail!("a node on https needs a domain name, not an IP address");
    }
    let (node, created) = nodes::make_local(
        state,
        n.uuid.as_deref(),
        &nodes::LocalNode {
            name: n.name,
            fqdn,
            scheme: n.scheme,
            daemon_port: n.daemon_port,
            local_port: n.local_port,
            sftp_port: n.sftp_port,
            memory: n.memory,
            disk: n.disk,
        },
    )
    .await?;
    if let Some(ip) = &n.ip {
        nodes::assign_allocations(state, node.id, ip, &n.ports, n.alias.as_deref())
            .await
            .map_err(say)?;
    }
    if let Some(path) = &n.config_out {
        let config = nodes::configuration_for(state, &node).await.map_err(say)?;
        write_private(path, &serde_json::to_string_pretty(&config)?)?;
    }
    println!(
        "{} node {} ({}, {})",
        if created { "Created" } else { "Updated" },
        node.id,
        node.name,
        node.fqdn
    );
    Ok(())
}

/// The file holds the node's token: only its owner may read it.
fn write_private(path: &Path, text: &str) -> Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .with_context(|| format!("writing {}", path.display()))
}

/// The installer has the steps for MariaDB, its firewall and its account, and
/// takes them back when one fails. This runs only that part of it.
const INSTALLER: &str = include_str!("../../../installer/install.sh");

fn can_set_up_this_machine() -> Result<()> {
    if std::env::var_os("RIBBON_IN_CONTAINER").is_some() {
        bail!("The panel runs in a container, and this command sets up MariaDB on the machine itself. Add a database host by hand in Admin > Database hosts.");
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() != 0) {
            bail!("Run this as root: sudo ribbon database-host:setup");
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        bail!("This command only works on Linux.")
    }
}

/// The uuid in this machine's node configuration.
fn local_node_uuid() -> Option<String> {
    let text = [
        "/etc/ribbon-wings/config.yml",
        "/etc/pterodactyl/config.yml",
    ]
    .iter()
    .find_map(|p| std::fs::read_to_string(p).ok())?;
    yaml_uuid(&text)
}

fn yaml_uuid(text: &str) -> Option<String> {
    let v = text.lines().find_map(|l| l.strip_prefix("uuid:"))?;
    let v = v.trim().trim_matches(['"', '\'']);
    (!v.is_empty()).then(|| v.to_string())
}

/// Database hosts set up before v0.2.2 have a firewall service that doesn't notice when
/// its table is gone. Running the setup again is enough to bring it up to date.
fn refresh_database_firewall() -> Result<()> {
    if !Path::new("/etc/ribbon/mariadb.nft").exists()
        || Path::new("/etc/systemd/system/ribbon-mariadb-firewall-check.timer").exists()
    {
        return Ok(());
    }
    let mut child = std::process::Command::new("bash")
        .args(["-s", "--", "--database-host"])
        .env("RIBBON_SETUP_REFRESH", "1")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .context("starting bash")?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(INSTALLER.as_bytes());
    }
    if !child.wait()?.success() {
        bail!("The firewall service for MariaDB wasn't updated. The reason is above.");
    }
    Ok(())
}

async fn database_host_setup(
    state: &AppState,
    env_path: &Path,
    access: Option<String>,
) -> Result<()> {
    let Some(uuid) = local_node_uuid() else {
        bail!("There's no node on this machine, and databases belong next to the game servers. On the node's machine, as root:\n\n  curl -sSL https://github.com/rexsystems/ribbon/releases/latest/download/install.sh | bash -s -- --database-host --panel-ip IP_OF_THIS_MACHINE\n\nIt prints what to enter in Admin > Database hosts.");
    };
    let node: Option<(u32, String)> =
        sqlx::query_as("SELECT id, name FROM nodes WHERE uuid = ? LIMIT 1")
            .bind(&uuid)
            .fetch_optional(&state.db)
            .await?;
    let Some((node_id, node_name)) = node else {
        bail!(
            "The node on this machine belongs to another panel. Run this on that panel's machine."
        );
    };
    let ask = access.is_none() && std::io::stdin().is_terminal();
    // Run again: another choice of who may connect, or a new password for an account
    // that stopped working. With neither, nothing to do.
    let ours: Vec<crate::models::DatabaseHost> = sqlx::query_as(
        "SELECT * FROM database_hosts WHERE node_id = ? AND (username = 'ribbon_host' OR username LIKE 'ribbon\\_host\\_%') ORDER BY id",
    )
    .bind(node_id)
    .fetch_all(&state.db)
    .await?;
    // The host to change, and whether it works.
    let mut found = None;
    for h in ours {
        if crate::services::databases::connect_host(state, &h)
            .await
            .is_ok()
        {
            found = Some((h, true));
            break;
        }
        // Only one that is on this machine.
        if std::net::TcpListener::bind((h.host.as_str(), 0)).is_ok() {
            found.get_or_insert((h, false));
        }
    }
    if let Some((h, true)) = &found {
        println!(
            "{node_name} already has a database host that works: {} ({}:{}).",
            h.name, h.host, h.port
        );
        if access.is_none() && !ask {
            refresh_database_firewall()?;
            println!("Nothing was changed. To change who may connect, add --access local, --access public or --access with IP addresses.");
            return Ok(());
        }
    }
    let mut cmd = std::process::Command::new("bash");
    cmd.args(["-s", "--", "--database-host"])
        .env("RIBBON_SETUP_BIN", std::env::current_exe()?)
        .env("RIBBON_SETUP_ENV", std::path::absolute(env_path)?)
        .env("RIBBON_SETUP_NODE", &uuid)
        // Where root's .my.cnf is, also under sudo.
        .env("HOME", "/root")
        .stdin(std::process::Stdio::piped());
    if let Some(who) = access {
        cmd.args(["--database-access", &who]);
    }
    if ask {
        cmd.env("RIBBON_SETUP_ASK", "1");
    }
    if let Some((h, works)) = found {
        cmd.env("RIBBON_SETUP_USER", h.username)
            .env("RIBBON_SETUP_HOST_ID", h.id.to_string())
            .env("RIBBON_SETUP_WORKING", if works { "1" } else { "0" });
    }
    let mut child = cmd.spawn().context("starting bash")?;
    if let Some(mut stdin) = child.stdin.take() {
        // It may stop before it has read everything; its exit code tells.
        let _ = stdin.write_all(INSTALLER.as_bytes());
    }
    if !child.wait()?.success() {
        bail!("The database host wasn't set up. The reason is above.");
    }
    Ok(())
}

/// What to do about an account that MySQL turned down, which its own message doesn't say.
fn refused_account(e: &anyhow::Error, username: &str) -> Option<String> {
    let said = e.chain().find_map(|c| {
        c.downcast_ref::<sqlx::Error>()?
            .as_database_error()?
            .try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>()
    })?;
    // Access denied (MariaDB also has 1698); this machine isn't allowed to connect.
    matches!(said.number(), 1045 | 1130 | 1698).then(|| format!(
        "{}\n\nMariaDB turned down {username}: that account doesn't exist there, has another password, or isn't allowed from this machine. This command only adds an account that already works.\n\nTo have the account made and added to the panel for you, run: ribbon database-host:setup",
        said.message()
    ))
}

async fn database_host_make(state: &AppState, h: DatabaseHostMake) -> Result<()> {
    if h.host
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_unspecified())
    {
        bail!("{} isn't an address game servers can connect to, it only means \"listen everywhere\". Use the address of the machine MariaDB is on, or let Ribbon find it and set everything up: ribbon database-host:setup", h.host);
    }
    let node_id: Option<u32> = match &h.node {
        Some(fqdn) => Some(
            sqlx::query_scalar(
                "SELECT id FROM nodes WHERE fqdn = ? OR uuid = ? ORDER BY id LIMIT 1",
            )
            .bind(fqdn.to_lowercase())
            .bind(fqdn)
            .fetch_optional(&state.db)
            .await?
            .with_context(|| format!("no node with the address {fqdn}"))?,
        ),
        None => None,
    };
    let mut host = crate::models::DatabaseHost {
        id: 0,
        name: h.name,
        host: h.host,
        port: h.port.into(),
        username: h.username,
        password: state.enc.encrypt(&h.password),
        max_databases: None,
        node_id,
        created_at: None,
        updated_at: None,
    };
    if !h.no_test {
        if let Err(e) = crate::services::databases::connect_host(state, &host).await {
            if let Some(help) = refused_account(&e, &host.username) {
                bail!(help);
            }
            return Err(e.context(format!("connecting to {}:{}", host.host, host.port)));
        }
    }
    // Run again: a new password for the same host, not a second entry.
    let existing: Option<u32> = if h.id.is_some() {
        h.id
    } else {
        sqlx::query_scalar(
            "SELECT id FROM database_hosts WHERE host = ? AND port = ? AND username = ?",
        )
        .bind(&host.host)
        .bind(host.port)
        .bind(&host.username)
        .fetch_optional(&state.db)
        .await?
    };
    if let Some(id) = existing {
        host.id = id;
        sqlx::query("UPDATE database_hosts SET host = ?, port = ?, username = ?, password = ?, node_id = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
            .bind(&host.host)
            .bind(host.port)
            .bind(&host.username)
            .bind(&host.password)
            .bind(host.node_id)
            .bind(id)
            .execute(&state.db)
            .await?;
    } else {
        host.id = sqlx::query("INSERT INTO database_hosts (name, host, port, username, password, max_databases, node_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, NULL, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
            .bind(&host.name)
            .bind(&host.host)
            .bind(host.port)
            .bind(&host.username)
            .bind(&host.password)
            .bind(host.node_id)
            .execute(&state.db)
            .await?
            .last_insert_id() as u32;
    }
    println!(
        "{} database host {} ({}, {}:{})",
        if existing.is_some() {
            "Updated"
        } else {
            "Created"
        },
        host.id,
        host.name,
        host.host,
        host.port
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_copies_hashids_and_backup_settings() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join(".env"),
            "APP_KEY=base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\nAPP_URL=https://p.example.com\nHASHIDS_SALT=pepper\nHASHIDS_LENGTH=10\nAPP_BACKUP_DRIVER=s3\nAWS_BACKUPS_BUCKET=b\nUNRELATED=x\n",
        )
        .unwrap();
        let to = d.path().join("ribbon.env");
        import_pterodactyl(d.path(), &to, "127.0.0.1:8100").unwrap();
        let env = config::parse_env(&std::fs::read_to_string(&to).unwrap());
        assert_eq!(env["HASHIDS_SALT"], "pepper");
        assert_eq!(env["HASHIDS_LENGTH"], "10");
        assert_eq!(env["APP_BACKUP_DRIVER"], "s3");
        assert_eq!(env["AWS_BACKUPS_BUCKET"], "b");
        assert_eq!(env["RIBBON_LISTEN"], "127.0.0.1:8100");
        assert!(!env.contains_key("UNRELATED"));
    }

    #[test]
    fn import_keeps_forced_two_factor() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join(".env"),
            "APP_KEY=base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\nAPP_2FA_REQUIRED=2\n",
        )
        .unwrap();
        let to = d.path().join("ribbon.env");
        import_pterodactyl(d.path(), &to, "127.0.0.1:8100").unwrap();
        let env = config::parse_env(&std::fs::read_to_string(&to).unwrap());
        assert_eq!(env["APP_2FA_REQUIRED"], "2");
    }

    /// A setting of Pterodactyl's that Ribbon reads but doesn't take over is lost in the
    /// move without a word.
    #[test]
    fn import_takes_every_setting_ribbon_reads() {
        fn sources(dir: &Path, out: &mut String) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    sources(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("cli.rs") {
                    out.push_str(&std::fs::read_to_string(&p).unwrap());
                }
            }
        }
        let mut text = String::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut text,
        );
        let name = regex::Regex::new(
            r#""((?:APP|PTERODACTYL|BACKUP|AWS|MAIL|DB|RECAPTCHA|HASHIDS|GUZZLE|TRUSTED)_[A-Z0-9_]+)""#,
        )
        .unwrap();
        // The name is copied too, with Ribbon's own as the default.
        let missing: std::collections::BTreeSet<&str> = name
            .captures_iter(&text)
            .map(|c| c.get(1).unwrap().as_str())
            .filter(|k| !IMPORTED.contains(k) && *k != "APP_NAME")
            .collect();
        assert!(missing.is_empty(), "add to IMPORTED: {missing:?}");
    }

    #[test]
    fn setup_again_keeps_what_it_is_not_told() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join(".env");
        let run = |name: Option<&str>| {
            setup(Setup {
                path: path.clone(),
                url: "https://p.example.com".into(),
                listen: "127.0.0.1:8100".into(),
                timezone: None,
                db_host: "127.0.0.1".into(),
                db_port: 3306,
                db_name: "panel".into(),
                db_user: "ribbon".into(),
                db_password: "x".into(),
                name: name.map(String::from),
            })
            .unwrap();
            config::parse_env(&std::fs::read_to_string(&path).unwrap())
        };
        let first = run(None);
        assert_eq!(
            (&*first["APP_NAME"], &*first["APP_TIMEZONE"]),
            ("Ribbon", "UTC")
        );
        config::update_env_file(&path, &[("APP_TIMEZONE", "Europe/Bucharest".into())]).unwrap();
        run(Some("My Games"));
        let last = run(None);
        assert_eq!(last["APP_NAME"], "My Games");
        assert_eq!(last["APP_TIMEZONE"], "Europe/Bucharest");
        assert_eq!(last["APP_KEY"], first["APP_KEY"]);
    }

    #[test]
    fn node_uuid_from_its_config() {
        assert_eq!(
            yaml_uuid("debug: false\nuuid: 'ab-12'\ntoken_id: x\n").as_deref(),
            Some("ab-12")
        );
        assert_eq!(yaml_uuid("app:\n  uuid: no\nuuid:\n"), None);
    }

    #[test]
    fn listen_specs() {
        assert_eq!(resolve_listen("0.0.0.0:9000").unwrap(), "0.0.0.0:9000");
        let a = resolve_listen("auto").unwrap();
        assert!(a.starts_with("127.0.0.1:"));
        assert!(resolve_listen("nonsense").is_err());
    }
}
