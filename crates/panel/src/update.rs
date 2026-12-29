//! Update checks for the admin area, and update requests that the root
//! `ribbon-update.service` carries out (the panel itself runs unprivileged and
//! can't replace its own binary).
//!
//! Requesting an update writes `{RIBBON_DATA_DIR}/update/request`;
//! `ribbon-update.path` (installed by the installer) sees it and runs
//! `ribbon update --from-request {dir}` as root, which reports its progress in
//! `{dir}/status.json`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use parking_lot::RwLock;
use ribbon_updater::{Check, Status, Updater};

use crate::state::AppState;

#[derive(Default)]
pub struct UpdateState {
    pub last: RwLock<Option<Check>>,
}

pub fn data_dir(state: &AppState) -> PathBuf {
    PathBuf::from(
        state
            .config
            .raw
            .get("RIBBON_DATA_DIR")
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| "/var/lib/ribbon".into()),
    )
}

pub fn update_dir(state: &AppState) -> PathBuf {
    data_dir(state).join("update")
}

fn env(state: &AppState, key: &str) -> Option<String> {
    state.config.raw.get(key).filter(|v| !v.is_empty()).cloned()
}

pub fn updater(state: &AppState) -> anyhow::Result<Updater> {
    Updater::new(
        env(state, "RIBBON_UPDATE_REPO").as_deref(),
        env(state, "RIBBON_UPDATE_TOKEN").as_deref(),
    )
}

pub fn repo(state: &AppState) -> String {
    env(state, "RIBBON_UPDATE_REPO").unwrap_or_else(|| ribbon_updater::DEFAULT_REPO.into())
}

pub async fn check_now(state: &AppState) -> Check {
    let check = match updater(state) {
        Ok(u) => match u.latest().await {
            Ok(r) => Check::from_release(&r),
            Err(e) => Check::failed(&e),
        },
        Err(e) => Check::failed(&e),
    };
    *state.updates.last.write() = Some(check.clone());
    check
}

/// Checks for a new release at start and every 6 hours, unless
/// RIBBON_UPDATE_CHECK=false.
pub fn spawn_checker(state: AppState) {
    let enabled = env(&state, "RIBBON_UPDATE_CHECK")
        .map(|v| {
            !matches!(
                v.to_ascii_lowercase().as_str(),
                "false" | "0" | "off" | "no"
            )
        })
        .unwrap_or(true);
    if !enabled {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        loop {
            let c = check_now(&state).await;
            match (&c.error, c.update_available) {
                (Some(e), _) => tracing::debug!(error = %e, "update check failed"),
                (None, true) => tracing::info!(
                    current = %c.current,
                    latest = ?c.latest,
                    "a new Ribbon release is available: run `ribbon update` as root or use Admin > Updates"
                ),
                _ => {}
            }
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        }
    });
}

/// Whether the one-click update from the admin area can work here, and why not.
pub fn self_update(state: &AppState) -> (bool, String) {
    if !cfg!(target_os = "linux") {
        return (false, "One-click updates need Linux with systemd.".into());
    }
    if std::env::var_os("RIBBON_IN_CONTAINER").is_some() {
        return (
            false,
            "The panel runs in a container: pull the new image instead.".into(),
        );
    }
    let units = [
        "/etc/systemd/system/ribbon-update.path",
        "/lib/systemd/system/ribbon-update.path",
        "/usr/lib/systemd/system/ribbon-update.path",
    ];
    if !units.iter().any(|p| Path::new(p).exists()) {
        return (
            false,
            "The ribbon-update service isn't installed. Run the update in a terminal, or rerun the installer to add it.".into(),
        );
    }
    let dir = update_dir(state);
    let probe = dir.join(".write-test");
    if std::fs::write(&probe, b"").is_err() {
        return (
            false,
            format!("The panel can't write to {}.", dir.display()),
        );
    }
    let _ = std::fs::remove_file(probe);
    (true, String::new())
}

pub fn status(state: &AppState) -> Option<Status> {
    Status::read(&update_dir(state))
}

/// Queues an update for ribbon-update.service.
pub fn request(state: &AppState, version: Option<&str>) -> anyhow::Result<()> {
    let dir = update_dir(state);
    std::fs::create_dir_all(&dir)?;
    Status::write(&dir, "queued", "Waiting for the update service", version);
    let body = serde_json::json!({ "version": version, "requested_at": chrono::Utc::now() });
    let tmp = dir.join(".request.tmp");
    std::fs::write(&tmp, serde_json::to_vec(&body)?)?;
    std::fs::rename(tmp, dir.join("request"))?;
    Ok(())
}
