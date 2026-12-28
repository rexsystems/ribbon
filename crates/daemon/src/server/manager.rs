//! Collection of servers on this node plus boot-time loading and state persistence.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;
use serde_json::Value;
use tokio::sync::mpsc;

use super::{listeners, NewServerParts, Server};
use crate::environment::DockerEnvironment;
use crate::filesystem::Filesystem;
use crate::App;

pub struct Manager {
    pub app: Arc<App>,
    servers: RwLock<Vec<Arc<Server>>>,
}

impl Manager {
    pub fn new(app: Arc<App>) -> Arc<Self> {
        Arc::new(Self {
            app,
            servers: RwLock::new(Vec::new()),
        })
    }

    pub fn all(&self) -> Vec<Arc<Server>> {
        self.servers.read().clone()
    }

    pub fn get(&self, uuid: &str) -> Option<Arc<Server>> {
        self.servers.read().iter().find(|s| s.id() == uuid).cloned()
    }

    pub fn add_if_missing(&self, s: Arc<Server>) -> bool {
        let mut v = self.servers.write();
        if v.iter().any(|x| x.id() == s.id()) {
            return false;
        }
        v.push(s);
        true
    }

    pub fn remove(&self, uuid: &str) {
        self.servers.write().retain(|s| s.id() != uuid);
    }

    pub fn remove_ptr(&self, s: &Arc<Server>) {
        self.servers.write().retain(|x| !Arc::ptr_eq(x, s));
    }

    /// Wings `InitServer`: builds a server instance from a panel configuration payload.
    pub fn init_server(
        &self,
        uuid: &str,
        settings: &Value,
        process: &Value,
    ) -> anyhow::Result<Arc<Server>> {
        let cfg = self.app.config.get();
        let data_dir = std::path::Path::new(&cfg.system.data).join(uuid);
        let fs = Filesystem::new(
            &data_dir,
            0,
            &[],
            cfg.system.disk_check_interval,
            cfg.system.user.uid,
            cfg.system.user.gid,
        )?;
        crate::config::set_mode(&data_dir, 0o755);
        let (tx, rx) = mpsc::unbounded_channel();
        let env = DockerEnvironment::new(
            uuid.to_string(),
            self.app.docker.clone(),
            self.app.config.clone(),
            Default::default(),
            tx,
        );
        let server = Arc::new(Server::assemble(
            self.app.clone(),
            NewServerParts {
                uuid: uuid.to_string(),
                fs,
                env,
            },
        ));
        server.sync_with_configuration(settings, process)?;
        server.fs.set_disk_limit(server.disk_space());
        let settings = server.env_settings();
        server.env.update_settings(|s| *s = settings);
        listeners::spawn(Arc::downgrade(&server), rx);
        if server.fs.path().exists() {
            let fs = server.fs.clone();
            std::thread::spawn(move || {
                fs.has_space_available(true);
            });
        }
        Ok(server)
    }

    /// Loads every server assigned to this node from the panel.
    pub async fn load_from_panel(&self) -> anyhow::Result<()> {
        tracing::info!("fetching list of servers from API");
        let per_page = self.app.config.get().remote_query.boot_servers_per_page;
        let servers = self.app.client.get_servers(per_page).await.map_err(|e| {
            anyhow::anyhow!("manager: failed to retrieve server configurations: {e}")
        })?;
        tracing::info!(
            total_configs = servers.len(),
            "processing servers returned by the API"
        );
        for data in servers {
            tracing::info!(server = %data.uuid, "creating new server object from API response");
            match self.init_server(&data.uuid, &data.settings, &data.process_configuration) {
                Ok(s) => {
                    if !self.add_if_missing(s.clone()) {
                        s.cleanup_for_destroy();
                        tracing::error!(server = %data.uuid, "server was returned by the API more than once, skipping...");
                    }
                }
                Err(e) => {
                    tracing::error!(server = %data.uuid, error = %e, "failed to load server, skipping...")
                }
            }
        }
        Ok(())
    }

    pub fn persist_states(&self) -> anyhow::Result<()> {
        let states: HashMap<String, String> = self
            .all()
            .iter()
            .map(|s| (s.id().to_string(), s.env.state().as_str().to_string()))
            .collect();
        let path = self.app.config.get().system.states_path();
        std::fs::write(&path, serde_json::to_vec(&states)?)?;
        crate::config::set_mode(&path, 0o600);
        Ok(())
    }

    pub fn read_states(&self) -> anyhow::Result<HashMap<String, String>> {
        let path = self.app.config.get().system.states_path();
        let raw = match std::fs::read(&path) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::write(&path, b"")?;
                crate::config::set_mode(&path, 0o600);
                return Ok(HashMap::new());
            }
            Err(e) => return Err(e.into()),
        };
        if raw.iter().all(|c| c.is_ascii_whitespace()) {
            return Ok(HashMap::new());
        }
        let states: HashMap<String, String> = serde_json::from_slice(&raw)?;
        Ok(states
            .into_iter()
            .filter(|(id, _)| self.get(id).is_some())
            .collect())
    }
}
