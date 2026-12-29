//! Egg installation process: runs the install script in a throwaway container with the
//! server files mounted at `/mnt/server`, streams output and reports back to the panel.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bollard::models::{ContainerCreateBody, HostConfig, Mount, MountType};
use bollard::query_parameters::{
    CreateContainerOptions, LogsOptions, RemoveContainerOptions, StartContainerOptions,
    WaitContainerOptions,
};
use futures::StreamExt;

use super::Server;
use crate::environment::{is_not_found, log_config, pull_image, ProcessState};
use crate::events::{self, LineSplitter};

const INSTALLER_PID_LIMIT: i64 = 4096;

impl Server {
    pub async fn install(self: &Arc<Self>) -> anyhow::Result<()> {
        self.install_inner(false).await
    }

    pub async fn reinstall(self: &Arc<Self>) -> anyhow::Result<()> {
        if self.env.state() != ProcessState::Offline {
            tracing::debug!(server = %self.id(), "waiting for server instance to enter a stopped state");
            self.env
                .wait_for_stop(Duration::from_secs(10), true)
                .await
                .map_err(|e| anyhow::anyhow!("install: failed to stop running environment: {e}"))?;
        }
        tracing::info!(server = %self.id(), "syncing server state with remote source before executing re-installation process");
        self.sync()
            .await
            .map_err(|e| anyhow::anyhow!("install: failed to sync server state with Panel: {e}"))?;
        self.install_inner(true).await
    }

    async fn install_inner(self: &Arc<Self>, reinstall: bool) -> anyhow::Result<()> {
        let mut result = Ok(());
        if !self.config().skip_egg_scripts {
            self.events.publish_str(events::INSTALL_STARTED, "");
            result = self.internal_install().await;
        } else {
            tracing::info!(server = %self.id(), "server configured to skip running installation scripts for this egg, not executing process");
        }
        let ok = result.is_ok();
        tracing::debug!(server = %self.id(), was_successful = ok, "notifying panel of server install state");
        if let Err(e) = self
            .app
            .client
            .set_installation_status(self.id(), ok, reinstall)
            .await
        {
            tracing::warn!(server = %self.id(), was_successful = ok, error = %e, "failed to notify panel of server install state");
        }
        self.env.set_state(ProcessState::Offline);
        self.events.publish_str(events::INSTALL_COMPLETED, "");
        result
    }

    async fn internal_install(self: &Arc<Self>) -> anyhow::Result<()> {
        let script = self.app.client.get_installation_script(self.id()).await?;
        if !self.try_set_installing() {
            anyhow::bail!("install: cannot obtain installation lock");
        }
        tracing::info!(server = %self.id(), "beginning installation process for server");
        let res = self.run_installer(&script).await;
        self.clear_installing();
        // The installer wrote files the cached disk usage doesn't know about.
        self.fs.mark_stale();
        if res.is_ok() {
            tracing::info!(server = %self.id(), "completed installation process for server");
        }
        res
    }

    fn installer_name(&self) -> String {
        format!("{}_installer", self.id())
    }

    async fn remove_installer(&self) -> anyhow::Result<()> {
        match self
            .env
            .docker()
            .remove_container(
                &self.installer_name(),
                Some(RemoveContainerOptions {
                    v: true,
                    force: true,
                    link: false,
                }),
            )
            .await
        {
            Err(e) if !is_not_found(&e) => Err(e.into()),
            _ => Ok(()),
        }
    }

    async fn run_installer(
        self: &Arc<Self>,
        script: &crate::remote::InstallationScript,
    ) -> anyhow::Result<()> {
        let cfg = self.app.config.get();
        let tmp_dir = std::path::Path::new(&cfg.system.tmp_directory).join(self.id());
        // BeforeExecute: write the script, pull the image, clear any old container.
        std::fs::create_dir_all(&tmp_dir).map_err(|e| {
            anyhow::anyhow!("could not create temporary directory for install process: {e}")
        })?;
        crate::config::set_mode(&tmp_dir, 0o700);
        let script_path = tmp_dir.join("install.sh");
        std::fs::write(&script_path, script.script.replace("\r\n", "\n")).map_err(|e| {
            anyhow::anyhow!("failed to write server installation script to disk before mount: {e}")
        })?;
        crate::config::set_mode(&script_path, 0o644);
        let docker = self.env.docker().clone();
        pull_image(&docker, &cfg, &script.container_image, |s| {
            tracing::debug!("{s}")
        })
        .await
        .map_err(|e| {
            anyhow::anyhow!("failed to pull updated installation container image for server: {e}")
        })?;
        self.remove_installer().await.map_err(|e| {
            anyhow::anyhow!("failed to remove existing install container for server: {e}")
        })?;

        let res = self.execute_installer(script, &tmp_dir).await;
        let _ = std::fs::remove_dir_all(&tmp_dir);
        match res {
            Ok(id) => {
                if let Err(e) = self.after_install(&id, script).await {
                    tracing::warn!(server = %self.id(), error = %e, "failed to complete after-execute step of installation process");
                }
                Ok(())
            }
            Err(e) => {
                let _ = self.remove_installer().await;
                Err(e)
            }
        }
    }

    async fn execute_installer(
        self: &Arc<Self>,
        script: &crate::remote::InstallationScript,
        tmp_dir: &std::path::Path,
    ) -> anyhow::Result<String> {
        let cfg = self.app.config.get();
        self.ensure_data_directory().await?;
        let mut limits = self.config().build;
        let il = &cfg.docker.installer_limits;
        if limits.memory_limit < il.memory {
            limits.memory_limit = il.memory;
        }
        if il.cpu == 0 {
            limits.cpu_limit = 0;
        } else if limits.cpu_limit != 0 && limits.cpu_limit < il.cpu {
            limits.cpu_limit = il.cpu;
        }
        let r = limits.resources(&cfg);
        let mut host = HostConfig {
            mounts: Some(vec![
                Mount {
                    target: Some("/mnt/server".into()),
                    source: Some(self.fs.path().to_string_lossy().to_string()),
                    typ: Some(MountType::BIND),
                    read_only: Some(false),
                    ..Default::default()
                },
                Mount {
                    target: Some("/mnt/install".into()),
                    source: Some(tmp_dir.to_string_lossy().to_string()),
                    typ: Some(MountType::BIND),
                    read_only: Some(true),
                    ..Default::default()
                },
            ]),
            tmpfs: Some(HashMap::from([(
                "/tmp".to_string(),
                format!("rw,exec,nosuid,size={}M", cfg.docker.tmpfs_size),
            )])),
            dns: Some(cfg.docker.network.dns.clone()),
            log_config: log_config(&cfg),
            network_mode: Some(cfg.docker.network.network_mode.clone()),
            userns_mode: if cfg.docker.userns_mode.is_empty() {
                None
            } else {
                Some(cfg.docker.userns_mode.clone())
            },
            security_opt: Some(vec!["no-new-privileges".into()]),
            cap_drop: Some(
                ["setpcap", "mknod", "audit_write", "net_raw", "sys_chroot"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            ),
            memory: Some(r.memory),
            memory_reservation: Some(r.memory_reservation),
            memory_swap: Some(r.memory_swap),
            oom_kill_disable: Some(r.oom_kill_disable),
            pids_limit: Some(cfg.docker.container_pid_limit.max(INSTALLER_PID_LIMIT)),
            cpu_quota: r.cpu_quota,
            cpu_period: r.cpu_period,
            cpuset_cpus: r.cpuset_cpus.clone(),
            ..Default::default()
        };
        if let Some(w) = r.blkio_weight.filter(|w| *w > 0) {
            host.blkio_weight = Some(w);
        }
        let body = ContainerCreateBody {
            hostname: Some("installer".into()),
            attach_stdout: Some(true),
            attach_stderr: Some(true),
            attach_stdin: Some(true),
            open_stdin: Some(true),
            tty: Some(true),
            cmd: Some(vec![
                script.entrypoint.clone(),
                "/mnt/install/install.sh".into(),
            ]),
            image: Some(script.container_image.clone()),
            env: Some(self.environment_variables()),
            labels: Some(HashMap::from([
                ("Service".to_string(), "Pterodactyl".to_string()),
                ("ContainerType".to_string(), "server_installer".to_string()),
            ])),
            host_config: Some(host),
            ..Default::default()
        };
        tracing::info!(server = %self.id(), install_script = %tmp_dir.join("install.sh").display(), "creating install container for server process");
        let docker = self.env.docker().clone();
        let created = docker
            .create_container(
                Some(CreateContainerOptions {
                    name: Some(self.installer_name()),
                    ..Default::default()
                }),
                body,
            )
            .await?;
        tracing::info!(server = %self.id(), container_id = %created.id, "running installation script for server in container");
        docker
            .start_container(&created.id, None::<StartContainerOptions>)
            .await?;
        {
            let me = self.clone();
            let id = created.id.clone();
            let docker = docker.clone();
            tokio::spawn(async move {
                me.events.publish_str(
                    events::DAEMON_MESSAGE,
                    "Starting installation process, this could take a few minutes...",
                );
                let mut stream = docker.logs(
                    &id,
                    Some(LogsOptions {
                        follow: true,
                        stdout: true,
                        stderr: true,
                        ..Default::default()
                    }),
                );
                let mut splitter = LineSplitter::default();
                while let Some(Ok(chunk)) = stream.next().await {
                    splitter.feed(&chunk.into_bytes(), |l| me.install_sink.push(&l));
                }
                splitter.flush(|l| me.install_sink.push(&l));
            });
        }
        let mut wait = docker.wait_container(
            &created.id,
            Some(WaitContainerOptions {
                condition: "not-running".into(),
            }),
        );
        let cancel = self.context().clone();
        tokio::select! {
            r = wait.next() => match r {
                Some(Ok(_)) | None => {
                    self.events.publish_str(events::DAEMON_MESSAGE, "Installation process completed.");
                }
                Some(Err(bollard::errors::Error::DockerContainerWaitError { .. })) => {}
                Some(Err(e)) => return Err(e.into()),
            },
            _ = cancel.cancelled() => anyhow::bail!("context canceled"),
        }
        Ok(created.id)
    }

    async fn after_install(
        &self,
        container_id: &str,
        script: &crate::remote::InstallationScript,
    ) -> anyhow::Result<()> {
        let cfg = self.app.config.get();
        let docker = self.env.docker().clone();
        let log_dir = std::path::Path::new(&cfg.system.log_directory).join("install");
        let _ = std::fs::create_dir_all(&log_dir);
        let path = log_dir.join(format!("{}.log", self.id()));
        let mut out = String::new();
        out.push_str(
            "Ribbon Server Installation Log\n\n|\n| Details\n| ------------------------------\n",
        );
        out.push_str(&format!("  Server UUID:          {}\n", self.id()));
        out.push_str(&format!(
            "  Container Image:      {}\n",
            script.container_image
        ));
        out.push_str(&format!(
            "  Container Entrypoint: {}\n\n",
            script.entrypoint
        ));
        out.push_str("|\n| Environment Variables\n| ------------------------------\n");
        for v in self.environment_variables() {
            out.push_str(&format!("  {v}\n"));
        }
        out.push_str("\n|\n| Script Output\n| ------------------------------\n");
        let mut stream = docker.logs(
            container_id,
            Some(LogsOptions {
                stdout: true,
                stderr: true,
                follow: false,
                ..Default::default()
            }),
        );
        let mut body = Vec::new();
        while let Some(item) = stream.next().await {
            match item {
                Ok(c) => body.extend_from_slice(&c.into_bytes()),
                Err(e) if is_not_found(&e) => break,
                Err(e) => {
                    let _ = self.remove_installer().await;
                    return Err(e.into());
                }
            }
        }
        let mut bytes = out.into_bytes();
        bytes.extend_from_slice(&body);
        let res = std::fs::write(&path, bytes);
        crate::config::set_mode(&path, 0o600);
        if let Err(e) = self.remove_installer().await {
            tracing::warn!(server = %self.id(), error = %e, "failed to remove installation container");
        }
        res.map_err(Into::into)
    }
}
