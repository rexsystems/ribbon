use std::sync::Arc;

use crate::config::Config;
use crate::crypto::Encrypter;
use crate::db::Db;

#[derive(Clone)]
pub struct AppState(pub Arc<Inner>);

pub struct Inner {
    pub config: Config,
    pub db: Db,
    pub enc: Encrypter,
    /// HTTP client for talking to nodes (ribbon-wings / Wings).
    pub http: reqwest::Client,
    #[allow(dead_code)]
    pub started: std::time::Instant,
    pub limiter: crate::ratelimit::Limiter,
    pub updates: crate::update::UpdateState,
}

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    pub fn new(config: Config, db: Db) -> anyhow::Result<Self> {
        let enc = Encrypter::new(&config.app_key);
        let http = reqwest::Client::builder()
            .user_agent(format!("Ribbon/{}", ribbon_updater::VERSION))
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(30))
            .pool_idle_timeout(std::time::Duration::from_secs(60))
            .build()?;
        Ok(AppState(Arc::new(Inner {
            config,
            db,
            enc,
            http,
            started: std::time::Instant::now(),
            limiter: Default::default(),
            updates: Default::default(),
        })))
    }

    /// Absolute URL for a panel path.
    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.config.app_url, path)
    }
}
