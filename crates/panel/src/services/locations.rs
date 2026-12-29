//! The "Default" location a new panel starts with, so Admin > Locations isn't
//! empty and a node can be added right away.

use crate::db::{self, Db};

/// Marker in the `settings` table: set once the default location was handled,
/// whether it was created or the panel already had locations. A location the
/// admin deletes later is never brought back.
const MARKER: &str = "ribbon:default_location";

pub const DEFAULT_SHORT: &str = "Default";

/// Whether to create the default location now.
pub fn should_create(existing_locations: i64, marker: Option<&str>) -> bool {
    marker.is_none() && existing_locations == 0
}

/// Create the default location on a panel that never had one. Returns true if
/// it was created.
pub async fn ensure_default(db: &Db) -> anyhow::Result<bool> {
    let marker = db::setting(db, MARKER).await?;
    if marker.is_some() {
        return Ok(false);
    }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM locations")
        .fetch_one(db)
        .await?;
    let create = should_create(count, marker.as_deref());
    if create {
        sqlx::query("INSERT INTO locations (short, `long`, created_at, updated_at) VALUES (?, NULL, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
            .bind(DEFAULT_SHORT)
            .execute(db)
            .await?;
    }
    db::set_setting(
        db,
        MARKER,
        Some(if create { "created" } else { "existing" }),
    )
    .await?;
    Ok(create)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_on_a_panel_that_never_had_one() {
        // Fresh install, or an existing Ribbon panel updated with no locations.
        assert!(should_create(0, None));
        // Migrated Pterodactyl panel or shared database: locations already exist.
        assert!(!should_create(3, None));
        // Created before and later deleted by an admin: don't bring it back.
        assert!(!should_create(0, Some("created")));
        // Handled before while locations existed, all deleted since.
        assert!(!should_create(0, Some("existing")));
    }

    /// Against a real database: `RIBBON_TEST_DATABASE_URL=mysql://root:root@127.0.0.1/x cargo test`.
    #[tokio::test]
    async fn database_cases() {
        let Ok(url) = std::env::var("RIBBON_TEST_DATABASE_URL") else {
            return;
        };
        let pool = sqlx::mysql::MySqlPoolOptions::new()
            .connect(&url)
            .await
            .unwrap();
        for sql in [
            "DROP TABLE IF EXISTS locations",
            "DROP TABLE IF EXISTS settings",
            "CREATE TABLE locations (id INT UNSIGNED AUTO_INCREMENT PRIMARY KEY, short VARCHAR(191) NOT NULL UNIQUE, `long` TEXT NULL, created_at TIMESTAMP NULL, updated_at TIMESTAMP NULL)",
            "CREATE TABLE settings (id INT UNSIGNED AUTO_INCREMENT PRIMARY KEY, `key` VARCHAR(191) NOT NULL UNIQUE, value TEXT NOT NULL)",
        ] {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }
        let count = |p: Db| async move {
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM locations")
                .fetch_one(&p)
                .await
                .unwrap()
        };
        // Fresh panel: created once, restarts add nothing.
        assert!(ensure_default(&pool).await.unwrap());
        assert!(!ensure_default(&pool).await.unwrap());
        assert_eq!(count(pool.clone()).await, 1);
        // Admin deletes it: it stays deleted.
        sqlx::query("DELETE FROM locations")
            .execute(&pool)
            .await
            .unwrap();
        assert!(!ensure_default(&pool).await.unwrap());
        assert_eq!(count(pool.clone()).await, 0);
        // Panel that already had locations (migrated from Pterodactyl).
        sqlx::query("DELETE FROM settings")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO locations (short) VALUES ('eu-west')")
            .execute(&pool)
            .await
            .unwrap();
        assert!(!ensure_default(&pool).await.unwrap());
        sqlx::query("DELETE FROM locations")
            .execute(&pool)
            .await
            .unwrap();
        assert!(!ensure_default(&pool).await.unwrap());
        assert_eq!(count(pool.clone()).await, 0);
    }
}
