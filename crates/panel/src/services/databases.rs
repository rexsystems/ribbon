//! Per-server MySQL databases on database hosts (same naming and grants as Pterodactyl).

use anyhow::{Context, Result};
use rand::Rng;
use sqlx::mysql::{MySqlConnectOptions, MySqlConnection};
use sqlx::{ConnectOptions, Connection, Executor};

use crate::models::{Database, DatabaseHost};
use crate::state::AppState;

pub fn unique_name(name: &str, server_id: u32) -> String {
    let prefix = format!("s{server_id}_");
    let max = 48 - prefix.len();
    format!("{prefix}{}", name.chars().take(max).collect::<String>())
}

/// 24 characters with letters, digits and specials, like Pterodactyl's
/// `Utilities::randomStringWithSpecialCharacters`.
pub fn random_password() -> String {
    const CHARS: &[u8] =
        b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*()-_=+[]{}<>?";
    let mut rng = rand::rng();
    loop {
        let s: String = (0..24)
            .map(|_| CHARS[rng.random_range(0..CHARS.len())] as char)
            .collect();
        let has = |f: fn(char) -> bool| s.chars().any(f);
        if has(|c| c.is_ascii_lowercase())
            && has(|c| c.is_ascii_uppercase())
            && has(|c| c.is_ascii_digit())
            && has(|c| !c.is_ascii_alphanumeric())
        {
            return s;
        }
    }
}

fn quote_str(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn quote_ident(s: &str) -> String {
    format!("`{}`", s.replace('`', "``"))
}

fn account(user: &str, remote: &str) -> String {
    format!("{}@{}", quote_str(user), quote_str(remote))
}

pub async fn connect_host(state: &AppState, host: &DatabaseHost) -> Result<MySqlConnection> {
    let password = state
        .enc
        .decrypt(&host.password)
        .context("decrypting database host password")?;
    let opts = MySqlConnectOptions::new()
        .host(&host.host)
        .port(host.port as u16)
        .username(&host.username)
        .password(&password)
        .disable_statement_logging();
    let conn = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        MySqlConnection::connect_with(&opts),
    )
    .await
    .context("timed out connecting to the database host")??;
    Ok(conn)
}

async fn grants_use_wildcards(conn: &mut MySqlConnection) -> bool {
    let row: Option<(String, String)> =
        sqlx::query_as("SHOW GLOBAL VARIABLES LIKE 'partial\\_revokes'")
            .fetch_optional(&mut *conn)
            .await
            .ok()
            .flatten();
    row.map(|(_, v)| v != "ON").unwrap_or(true)
}

/// Create the database and user on the host and record them. Returns the new row id.
pub async fn create(
    state: &AppState,
    server_id: u32,
    host: &DatabaseHost,
    name: &str,
    remote: &str,
    max_connections: Option<i32>,
) -> Result<u32> {
    let user = format!("u{server_id}_{}", crate::crypto::random_string(10));
    let password = random_password();
    let mut conn = connect_host(state, host).await?;
    conn.execute(format!("CREATE DATABASE IF NOT EXISTS {}", quote_ident(name)).as_str())
        .await?;
    let mut stmt = format!(
        "CREATE USER {} IDENTIFIED BY {}",
        account(&user, remote),
        quote_str(&password)
    );
    if let Some(m) = max_connections.filter(|m| *m > 0) {
        stmt.push_str(&format!(" WITH MAX_USER_CONNECTIONS {m}"));
    }
    let result: Result<()> = async {
        conn.execute(stmt.as_str()).await?;
        let grant_name = if grants_use_wildcards(&mut conn).await { name.replace('\\', "\\\\").replace('_', "\\_").replace('%', "\\%") } else { name.to_string() };
        conn.execute(
            format!(
                "GRANT SELECT, INSERT, UPDATE, DELETE, CREATE, DROP, ALTER, REFERENCES, INDEX, LOCK TABLES, CREATE ROUTINE, ALTER ROUTINE, EXECUTE, CREATE TEMPORARY TABLES, CREATE VIEW, SHOW VIEW, EVENT, TRIGGER ON {}.* TO {}",
                quote_ident(&grant_name),
                account(&user, remote)
            )
            .as_str(),
        )
        .await?;
        conn.execute("FLUSH PRIVILEGES").await?;
        Ok(())
    }
    .await;
    if let Err(e) = result {
        let _ = conn
            .execute(format!("DROP DATABASE IF EXISTS {}", quote_ident(name)).as_str())
            .await;
        let _ = conn
            .execute(format!("DROP USER IF EXISTS {}", account(&user, remote)).as_str())
            .await;
        return Err(e);
    }
    let res = sqlx::query("INSERT INTO `databases` (server_id, database_host_id, `database`, username, remote, password, max_connections, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
        .bind(server_id)
        .bind(host.id)
        .bind(name)
        .bind(&user)
        .bind(remote)
        .bind(state.enc.encrypt(&password))
        .bind(max_connections.unwrap_or(0))
        .execute(&state.db)
        .await?;
    Ok(res.last_insert_id() as u32)
}

pub async fn rotate_password(state: &AppState, db: &Database) -> Result<()> {
    let host: DatabaseHost = sqlx::query_as("SELECT * FROM database_hosts WHERE id = ?")
        .bind(db.database_host_id)
        .fetch_one(&state.db)
        .await?;
    let password = random_password();
    let mut conn = connect_host(state, &host).await?;
    conn.execute(
        format!(
            "ALTER USER {} IDENTIFIED BY {}",
            account(&db.username, &db.remote),
            quote_str(&password)
        )
        .as_str(),
    )
    .await?;
    conn.execute("FLUSH PRIVILEGES").await?;
    sqlx::query("UPDATE `databases` SET password = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(state.enc.encrypt(&password))
        .bind(db.id)
        .execute(&state.db)
        .await?;
    Ok(())
}

pub async fn delete(state: &AppState, db: &Database) -> Result<()> {
    let host: Option<DatabaseHost> = sqlx::query_as("SELECT * FROM database_hosts WHERE id = ?")
        .bind(db.database_host_id)
        .fetch_optional(&state.db)
        .await?;
    if let Some(host) = host {
        let mut conn = connect_host(state, &host).await?;
        conn.execute(format!("DROP DATABASE IF EXISTS {}", quote_ident(&db.database)).as_str())
            .await?;
        conn.execute(format!("DROP USER IF EXISTS {}", account(&db.username, &db.remote)).as_str())
            .await?;
        conn.execute("FLUSH PRIVILEGES").await?;
    }
    sqlx::query("DELETE FROM `databases` WHERE id = ?")
        .bind(db.id)
        .execute(&state.db)
        .await?;
    Ok(())
}

/// Pick a host for a new client-created database: one linked to the server's
/// node first, otherwise any host (Pterodactyl's deployment logic).
#[allow(dead_code)]
pub async fn pick_host(state: &AppState, node_id: u32) -> Result<Option<DatabaseHost>> {
    let linked: Option<DatabaseHost> =
        sqlx::query_as("SELECT * FROM database_hosts WHERE node_id = ? ORDER BY RAND() LIMIT 1")
            .bind(node_id)
            .fetch_optional(&state.db)
            .await?;
    if linked.is_some() {
        return Ok(linked);
    }
    Ok(
        sqlx::query_as("SELECT * FROM database_hosts ORDER BY RAND() LIMIT 1")
            .fetch_optional(&state.db)
            .await?,
    )
}
