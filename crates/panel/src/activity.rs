//! Activity log writer (same tables and morph class names as Pterodactyl, so
//! existing history keeps showing up and new entries read the same).

use serde_json::{json, Value};

use crate::auth::Auth;
use crate::state::AppState;

pub const USER_CLASS: &str = "Pterodactyl\\Models\\User";
pub const SERVER_CLASS: &str = "Pterodactyl\\Models\\Server";
pub const API_KEY_CLASS: &str = "Pterodactyl\\Models\\ApiKey";
pub const BACKUP_CLASS: &str = "Pterodactyl\\Models\\Backup";
pub const DATABASE_CLASS: &str = "Pterodactyl\\Models\\Database";
pub const SCHEDULE_CLASS: &str = "Pterodactyl\\Models\\Schedule";
pub const TASK_CLASS: &str = "Pterodactyl\\Models\\Task";
pub const ALLOCATION_CLASS: &str = "Pterodactyl\\Models\\Allocation";
pub const SUBUSER_CLASS: &str = "Pterodactyl\\Models\\Subuser";
pub const SSH_KEY_CLASS: &str = "Pterodactyl\\Models\\UserSSHKey";

pub struct Activity {
    pub event: String,
    pub ip: String,
    pub actor_id: Option<u32>,
    pub api_key_id: Option<u32>,
    pub description: Option<String>,
    pub properties: Value,
    pub subjects: Vec<(&'static str, u64)>,
}

impl Activity {
    pub fn new(event: &str) -> Self {
        Activity { event: event.into(), ip: "127.0.0.1".into(), actor_id: None, api_key_id: None, description: None, properties: json!({}), subjects: vec![] }
    }
    /// Actor, IP and API key from the authenticated request.
    pub fn by(mut self, auth: &Auth) -> Self {
        self.actor_id = Some(auth.user.id);
        self.api_key_id = auth.api_key_id();
        self.ip = auth.ip.to_string();
        self
    }
    pub fn ip(mut self, ip: impl ToString) -> Self {
        self.ip = ip.to_string();
        self
    }
    pub fn actor(mut self, user_id: u32) -> Self {
        self.actor_id = Some(user_id);
        self
    }
    pub fn subject(mut self, class: &'static str, id: u64) -> Self {
        self.subjects.push((class, id));
        self
    }
    pub fn server(self, id: u32) -> Self {
        self.subject(SERVER_CLASS, id as u64)
    }
    pub fn prop(mut self, k: &str, v: impl Into<Value>) -> Self {
        if let Some(o) = self.properties.as_object_mut() {
            o.insert(k.into(), v.into());
        }
        self
    }
    pub fn props(mut self, v: Value) -> Self {
        self.properties = v;
        self
    }
    pub fn description(mut self, d: impl Into<String>) -> Self {
        self.description = Some(d.into());
        self
    }

    /// Write the entry. Errors are logged, never returned: activity must not
    /// break the request it describes.
    pub async fn log(self, state: &AppState) {
        if let Err(e) = self.write(state).await {
            tracing::warn!(error = %e, "failed to write activity log");
        }
    }

    async fn write(self, state: &AppState) -> anyhow::Result<()> {
        let mut tx = state.db.begin().await?;
        let res = sqlx::query(
            "INSERT INTO activity_logs (batch, event, ip, description, actor_type, actor_id, api_key_id, properties, timestamp) VALUES (NULL, ?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP())",
        )
        .bind(&self.event)
        .bind(&self.ip)
        .bind(&self.description)
        .bind(self.actor_id.map(|_| USER_CLASS))
        .bind(self.actor_id)
        .bind(self.api_key_id)
        .bind(serde_json::to_string(&self.properties)?)
        .execute(&mut *tx)
        .await?;
        let id = res.last_insert_id();
        for (class, sid) in &self.subjects {
            sqlx::query("INSERT INTO activity_log_subjects (activity_log_id, subject_id, subject_type) VALUES (?, ?, ?)").bind(id).bind(sid).bind(*class).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
