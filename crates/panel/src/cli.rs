//! Command line interface.

use std::io::Write;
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
struct Setup {
    #[arg(long, default_value = "/etc/ribbon/.env")]
    path: PathBuf,
    #[arg(long)]
    url: String,
    #[arg(long, default_value = "127.0.0.1:8100")]
    listen: String,
    #[arg(long, default_value = "UTC")]
    timezone: String,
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
    #[arg(long, default_value = "Ribbon")]
    name: String,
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
    config::update_env_file(
        &s.path,
        &[
            ("APP_NAME", s.name),
            ("APP_KEY", key),
            ("APP_URL", s.url.trim_end_matches('/').to_string()),
            ("APP_TIMEZONE", s.timezone),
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

fn import_pterodactyl(from: &Path, to: &Path, listen: &str) -> Result<()> {
    let src = from.join(".env");
    let text =
        std::fs::read_to_string(&src).with_context(|| format!("reading {}", src.display()))?;
    let env = config::parse_env(&text);
    if env.get("APP_KEY").map(|k| k.is_empty()).unwrap_or(true) {
        bail!("{} has no APP_KEY", src.display());
    }
    let keys = [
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
    ];
    let mut values: Vec<(&str, String)> = keys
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
        "Copied APP_KEY, APP_URL, database and mail settings from {} to {}.",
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
    fn listen_specs() {
        assert_eq!(resolve_listen("0.0.0.0:9000").unwrap(), "0.0.0.0:9000");
        let a = resolve_listen("auto").unwrap();
        assert!(a.starts_with("127.0.0.1:"));
        assert!(resolve_listen("nonsense").is_err());
    }
}
