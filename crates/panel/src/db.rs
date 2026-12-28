//! Database access. Ribbon uses Pterodactyl's MySQL/MariaDB schema as is, so
//! an existing Pterodactyl database works without conversion.

use anyhow::{Context, Result};
use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions};
use sqlx::{ConnectOptions, Executor, MySqlPool};
use std::str::FromStr;
use std::time::Duration;

use crate::config::DbConfig;

pub type Db = MySqlPool;

const SCHEMA: &str = include_str!("../migrations/schema.sql");
const MIGRATION_NAMES: &str = include_str!("../migrations/pterodactyl-migrations.txt");

pub async fn connect(cfg: &DbConfig, max: u32) -> Result<Db> {
    let opts = MySqlConnectOptions::from_str(&cfg.url())?
        .charset("utf8mb4")
        .collation("utf8mb4_unicode_ci")
        .timezone(Some("+00:00".into()))
        .log_statements(tracing::log::LevelFilter::Trace)
        .log_slow_statements(tracing::log::LevelFilter::Warn, Duration::from_millis(500));
    let pool = MySqlPoolOptions::new()
        .max_connections(max)
        .min_connections(1)
        .acquire_timeout(Duration::from_secs(10))
        .idle_timeout(Duration::from_secs(300))
        .after_connect(|conn, _| {
            Box::pin(async move {
                // Pterodactyl stores timestamps in UTC; keep the session in UTC.
                conn.execute("SET time_zone = '+00:00'").await?;
                Ok(())
            })
        })
        .connect_with(opts)
        .await
        .with_context(|| {
            format!(
                "connecting to MySQL at {}:{}/{}",
                cfg.host, cfg.port, cfg.database
            )
        })?;
    Ok(pool)
}

pub async fn table_exists(db: &Db, name: &str) -> Result<bool> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE() AND table_name = ?")
        .bind(name)
        .fetch_one(db)
        .await?;
    Ok(n > 0)
}

/// Create the schema on an empty database, or check an existing Pterodactyl
/// database. Returns true if a fresh schema was created.
pub async fn migrate(db: &Db) -> Result<bool> {
    if table_exists(db, "users").await? && table_exists(db, "servers").await? {
        check_existing(db).await?;
        return Ok(false);
    }
    let mut conn = db.acquire().await?;
    conn.execute("SET FOREIGN_KEY_CHECKS=0").await?;
    for stmt in split_sql(SCHEMA) {
        conn.execute(stmt.as_str())
            .await
            .with_context(|| format!("creating schema: {}", &stmt[..stmt.len().min(80)]))?;
    }
    conn.execute("SET FOREIGN_KEY_CHECKS=1").await?;
    // Record Pterodactyl's migrations as applied, so the database stays usable by
    // Pterodactyl too (`php artisan migrate` sees nothing to do).
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM migrations")
        .fetch_one(&mut *conn)
        .await?;
    if count == 0 {
        for name in MIGRATION_NAMES.lines().filter(|l| !l.trim().is_empty()) {
            sqlx::query("INSERT INTO migrations (migration, batch) VALUES (?, 1)")
                .bind(name.trim())
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(true)
}

async fn check_existing(db: &Db) -> Result<()> {
    // Older Pterodactyl versions miss a few columns; tell the operator to update
    // Pterodactyl (or run its migrations) first rather than guessing.
    let needed = [
        ("activity_logs", "api_key_id"),
        ("servers", "installed_at"),
        ("eggs", "force_outgoing_ip"),
        ("api_keys", "expires_at"),
    ];
    for (table, column) in needed {
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM information_schema.columns WHERE table_schema = DATABASE() AND table_name = ? AND column_name = ?")
            .bind(table)
            .bind(column)
            .fetch_one(db)
            .await?;
        if n == 0 {
            anyhow::bail!("this database is from an older Pterodactyl version (missing {table}.{column}); update Pterodactyl to 1.11 or newer and run its migrations, then try again");
        }
    }
    Ok(())
}

fn split_sql(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for line in sql.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("--") {
            continue;
        }
        cur.push_str(line);
        cur.push('\n');
        if t.ends_with(';') {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

/// Read a value from the `settings` table (Laravel style keys like
/// `settings::app:name`).
pub async fn setting(db: &Db, key: &str) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT value FROM settings WHERE `key` = ?")
            .bind(format!("settings::{key}"))
            .fetch_optional(db)
            .await?,
    )
}

pub async fn set_setting(db: &Db, key: &str, value: Option<&str>) -> Result<()> {
    let k = format!("settings::{key}");
    match value {
        Some(v) => {
            sqlx::query("INSERT INTO settings (`key`, value) VALUES (?, ?) ON DUPLICATE KEY UPDATE value = VALUES(value)").bind(&k).bind(v).execute(db).await?;
        }
        None => {
            sqlx::query("DELETE FROM settings WHERE `key` = ?")
                .bind(&k)
                .execute(db)
                .await?;
        }
    }
    Ok(())
}
