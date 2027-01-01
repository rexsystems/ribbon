//! Power actions, pre-boot preparation (config file updates, chown) and crash handling.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Server, ServerError};
use crate::environment::ProcessState;
use crate::parser::{Parser, TemplateContext};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Start,
    Stop,
    Restart,
    Kill,
}

impl PowerAction {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "start" => Some(Self::Start),
            "stop" => Some(Self::Stop),
            "restart" => Some(Self::Restart),
            "kill" => Some(Self::Kill),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Kill => "kill",
        }
    }

    pub fn is_start(&self) -> bool {
        matches!(self, Self::Start | Self::Restart)
    }
}

#[derive(Debug)]
pub enum CrashError {
    TooFrequent,
    Other(anyhow::Error),
}

impl Server {
    /// Wings `HandlePowerAction`. `wait` is the number of seconds to wait for the power
    /// lock; 0 fails immediately when another action is running.
    pub async fn handle_power_action(
        self: &Arc<Self>,
        action: PowerAction,
        wait: u64,
    ) -> Result<(), ServerError> {
        if self.is_restoring() {
            return Err(ServerError::Restoring);
        }
        if self.is_transferring() {
            return Err(ServerError::Transferring);
        }
        if self.is_installing() {
            return Err(ServerError::Installing);
        }
        let _permit = if action != PowerAction::Kill {
            let permit = if wait > 0 {
                match tokio::time::timeout(
                    Duration::from_secs(wait),
                    self.power_lock.clone().acquire_owned(),
                )
                .await
                {
                    Ok(Ok(p)) => p,
                    Ok(Err(_)) => {
                        return Err(ServerError::Other(anyhow::anyhow!("locker: destroyed")))
                    }
                    Err(_) => return Err(ServerError::LockTimeout(wait)),
                }
            } else {
                match self.power_lock.clone().try_acquire_owned() {
                    Ok(p) => p,
                    Err(tokio::sync::TryAcquireError::Closed) => {
                        return Err(ServerError::Other(anyhow::anyhow!("locker: destroyed")))
                    }
                    Err(_) => return Err(ServerError::Locked),
                }
            };
            tracing::info!(server = %self.id(), action = action.as_str(), "acquired exclusive lock on power actions, processing event...");
            Some(permit)
        } else {
            match self.power_lock.clone().try_acquire_owned() {
                Ok(p) => Some(p),
                Err(tokio::sync::TryAcquireError::Closed) => {
                    return Err(ServerError::Other(anyhow::anyhow!("locker: destroyed")))
                }
                Err(_) => {
                    tracing::warn!(server = %self.id(), "failed to acquire exclusive lock, ignoring failure for termination event");
                    None
                }
            }
        };

        match action {
            PowerAction::Start => {
                if self.env.state() != ProcessState::Offline {
                    return Err(ServerError::IsRunning);
                }
                self.on_before_start().await?;
                self.env.start().await.map_err(ServerError::Other)
            }
            PowerAction::Stop | PowerAction::Restart => {
                self.env
                    .wait_for_stop(Duration::from_secs(600), true)
                    .await
                    .map_err(ServerError::Other)?;
                if action == PowerAction::Stop {
                    return Ok(());
                }
                self.on_before_start().await?;
                self.env.start().await.map_err(ServerError::Other)
            }
            PowerAction::Kill => self
                .env
                .terminate("SIGKILL")
                .await
                .map_err(ServerError::Other),
        }
    }

    async fn on_before_start(self: &Arc<Self>) -> Result<(), ServerError> {
        tracing::info!(server = %self.id(), "syncing server configuration with panel");
        self.sync().await.map_err(|e| {
            ServerError::Other(anyhow::anyhow!(
                "unable to sync server data from Panel instance: {e}"
            ))
        })?;
        if self.is_suspended() {
            return Err(ServerError::Suspended);
        }
        let fs = self.fs.clone();
        if self.disk_space() <= 0 {
            let _ = tokio::task::spawn_blocking(move || fs.has_space_available(true)).await;
        } else {
            self.publish_console(
                "Checking server disk space usage, this could take a few seconds...",
            );
            let ok = tokio::task::spawn_blocking(move || fs.has_space_available(false))
                .await
                .unwrap_or(true);
            if !ok {
                return Err(ServerError::Other(anyhow::anyhow!(
                    "filesystem: not enough disk space"
                )));
            }
        }
        self.publish_console("Updating process configuration files...");
        self.update_configuration_files().await;
        if self.app.config.get().system.check_permissions_on_boot {
            self.publish_console(
                "Ensuring file permissions are set correctly, this could take a few seconds...",
            );
            let fs = self.fs.clone();
            tokio::task::spawn_blocking(move || fs.chown("/"))
                .await
                .map_err(|e| ServerError::Other(e.into()))?
                .map_err(|e| {
                    ServerError::Other(anyhow::anyhow!(
                        "failed to chown root server directory during pre-boot process: {e}"
                    ))
                })?;
        }
        // Count what changed while the server was stopped (SFTP, an install, by hand).
        self.fs.mark_stale();
        tracing::info!(server = %self.id(), "completed server preflight, starting boot process...");
        Ok(())
    }

    /// Applies the egg's `config.files` replacements to the server's files.
    pub async fn update_configuration_files(self: &Arc<Self>) {
        let files = self.process_configuration().configs;
        if files.is_empty() {
            return;
        }
        let ctx = TemplateContext {
            docker_interface: self.app.config.get().docker.network.interface.clone(),
            vars: self.template_vars(),
        };
        let fs = self.fs.clone();
        let id = self.id().to_string();
        let _ = tokio::task::spawn_blocking(move || {
            for f in &files {
                if f.parser == "file" && fs.lstat(&f.file).is_err() {
                    tracing::debug!(file_name = %f.file, "skipping text configuration file that does not exist yet");
                    continue;
                }
                let res = (|| -> anyhow::Result<()> {
                    use std::io::{Read, Seek, Write};
                    let mut file = fs.touch(&f.file)?;
                    let meta = file.metadata()?;
                    if meta.len() > 64 * 1024 * 1024 {
                        anyhow::bail!("parser: refusing to parse configuration file: too large");
                    }
                    let mut data = Vec::new();
                    file.read_to_end(&mut data)?;
                    let out = Parser { file: f, ctx: &ctx }.parse(&data)?;
                    if out != data {
                        let delta = out.len() as i64 - data.len() as i64;
                        if delta > 0 && !fs.can_fit(delta) {
                            anyhow::bail!("filesystem: not enough disk space");
                        }
                        file.seek(std::io::SeekFrom::Start(0))?;
                        file.set_len(0)?;
                        file.write_all(&out)?;
                    }
                    Ok(())
                })();
                if let Err(e) = res {
                    tracing::error!(server = %id, file_name = %f.file, error = %e, "failed to parse and update server configuration file");
                }
                if let Err(e) = fs.chown(&f.file) {
                    tracing::warn!(server = %id, file_name = %f.file, error = %e, "failed to set the owner of configuration file");
                }
            }
        })
        .await;
    }

    /// Wings `handleServerCrash`.
    pub(crate) async fn handle_crash(self: &Arc<Self>) -> Result<(), CrashError> {
        if self.env.state() != ProcessState::Offline || !self.config().crash_detection_enabled {
            if !self.config().crash_detection_enabled {
                tracing::debug!(server = %self.id(), "server triggered crash detection but handler is disabled for server process");
                self.publish_console(
                    "Aborting automatic restart, crash detection is disabled for this instance.",
                );
            }
            return Ok(());
        }
        let (code, oom) = self.env.exit_state().await.map_err(|e| {
            CrashError::Other(anyhow::anyhow!(
                "failed to get exit state for server process: {e}"
            ))
        })?;
        let cfg = self.app.config.get();
        if code == 0 && !oom && !cfg.system.crash_detection.detect_clean_exit_as_crash {
            tracing::debug!(server = %self.id(), "server exited with successful exit code; system is configured to not detect this as a crash");
            return Ok(());
        }
        self.note_crash(code, oom);
        self.publish_console("---------- Detected server process in a crashed state! ----------");
        self.publish_console(&format!("Exit code: {code}"));
        self.publish_console(&format!("Out of memory: {oom}"));
        let timeout = cfg.system.crash_detection.timeout;
        {
            let last = *self.last_crash.lock();
            if timeout != 0 {
                if let Some(t) = last {
                    if t.elapsed() < Duration::from_secs(timeout.max(0) as u64) {
                        self.publish_console(&format!(
                            "Aborting automatic restart, last crash occurred less than {timeout} seconds ago."
                        ));
                        return Err(CrashError::TooFrequent);
                    }
                }
            }
        }
        *self.last_crash.lock() = Some(Instant::now());
        self.handle_power_action(PowerAction::Start, 0)
            .await
            .map_err(|e| {
                CrashError::Other(anyhow::anyhow!(
                    "failed to start server after crash detection: {e}"
                ))
            })
    }
}
