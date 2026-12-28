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
    version,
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
        Cmd::Setup(s) => setup(s),
        Cmd::ImportPterodactyl { from, to, listen } => import_pterodactyl(&from, &to, &listen),
        cmd => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            rt.block_on(async move {
                let cfg = Config::load(&env_path)?;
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
