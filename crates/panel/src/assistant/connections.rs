//! Accounts at AI services: a person's own, or one an admin shares with
//! everyone. Keys are stored encrypted and never leave the panel again.

use std::time::Duration;

use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::chatgpt;
use super::providers::{Model, Provider, Target};
use super::Settings;
use crate::auth::Auth;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

const PREFIX: &str = "ribbon:assistant:connection:";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub owner: u32,
    /// Everyone who may use the assistant can use this one.
    pub shared: bool,
    pub provider: Provider,
    pub name: String,
    #[serde(default)]
    pub url: String,
    pub models: Vec<Model>,
    /// Encrypted: the API key, or ChatGPT's tokens as JSON.
    pub secret: String,
}

impl Connection {
    pub fn view(&self, user: u32) -> Value {
        json!({
            "id": self.id, "provider": self.provider, "name": self.name, "shared": self.shared,
            "own": self.owner == user, "models": self.models,
        })
    }
}

pub async fn all(state: &AppState) -> ApiResult<Vec<Connection>> {
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT value FROM settings WHERE `key` LIKE ? ORDER BY id")
            .bind(format!("settings::{PREFIX}%"))
            .fetch_all(&state.db)
            .await?;
    Ok(rows
        .iter()
        .filter_map(|(v,)| serde_json::from_str(v).ok())
        .collect())
}

/// Whether this person can use it, with the rules as they are now.
fn usable(c: &Connection, auth: &Auth, s: &Settings) -> bool {
    if c.shared {
        return true;
    }
    c.owner == auth.user.id
        && (auth.is_admin() || (s.own && (c.provider != Provider::Chatgpt || s.chatgpt_everyone)))
}

pub async fn mine(state: &AppState, auth: &Auth, s: &Settings) -> ApiResult<Vec<Connection>> {
    Ok(all(state)
        .await?
        .into_iter()
        .filter(|c| usable(c, auth, s))
        .collect())
}

pub async fn save(state: &AppState, c: &Connection) -> ApiResult<()> {
    let text = serde_json::to_string(c).map_err(anyhow::Error::from)?;
    if text.len() > 60_000 {
        return Err(ApiError::display("That's too many models. Pick fewer."));
    }
    crate::db::set_setting(&state.db, &format!("{PREFIX}{}", c.id), Some(&text)).await?;
    Ok(())
}

pub async fn remove(state: &AppState, c: &Connection) -> ApiResult<()> {
    crate::db::set_setting(&state.db, &format!("{PREFIX}{}", c.id), None).await?;
    if c.provider == Provider::Chatgpt {
        if let Some(tokens) = tokens(state, c) {
            tokio::spawn(async move { chatgpt::revoke(&tokens).await });
        }
    }
    Ok(())
}

/// One the person may change: their own, or for admins a shared one.
pub async fn editable(state: &AppState, auth: &Auth, id: &str) -> ApiResult<Connection> {
    all(state)
        .await?
        .into_iter()
        .find(|c| c.id == id && (c.owner == auth.user.id || (c.shared && auth.is_admin())))
        .ok_or_else(ApiError::not_found)
}

fn tokens(state: &AppState, c: &Connection) -> Option<chatgpt::Tokens> {
    serde_json::from_str(&state.enc.decrypt(&c.secret).ok()?).ok()
}

static REFRESH: Lazy<DashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>> =
    Lazy::new(DashMap::new);

/// The secret to send. ChatGPT's token lasts an hour and is renewed here, one
/// request at a time: each renewal token works once.
pub async fn secret(state: &AppState, c: &Connection) -> ApiResult<String> {
    let broken = || {
        ApiError::display(format!(
            "The key of {} can't be read anymore. Connect it again.",
            c.name
        ))
    };
    if c.provider != Provider::Chatgpt {
        return state.enc.decrypt(&c.secret).map_err(|_| broken());
    }
    let lock = REFRESH.entry(c.id.clone()).or_default().clone();
    let _one = lock.lock().await;
    // Another request may have renewed it while this one waited.
    let mut c = all(state)
        .await?
        .into_iter()
        .find(|x| x.id == c.id)
        .ok_or_else(ApiError::not_found)?;
    let mut t = tokens(state, &c).ok_or_else(broken)?;
    if t.expires_within(Duration::from_secs(300)) {
        chatgpt::refresh(&mut t).await.map_err(ApiError::display)?;
        c.secret = state
            .enc
            .encrypt(&serde_json::to_string(&t).map_err(anyhow::Error::from)?);
        save(state, &c).await?;
    }
    Ok(t.access_token)
}

pub async fn target(
    state: &AppState,
    auth: &Auth,
    s: &Settings,
    conn: &str,
    model: &str,
) -> ApiResult<Target> {
    let c = mine(state, auth, s)
        .await?
        .into_iter()
        .find(|c| c.id == conn)
        .ok_or_else(|| {
            ApiError::display("The AI account this chat used is gone. Pick another one below.")
        })?;
    if !c.models.iter().any(|m| m.id == model) {
        return Err(ApiError::display(
            "This model isn't offered anymore. Pick another one below.",
        ));
    }
    Ok(Target {
        provider: c.provider,
        url: c.url.clone(),
        secret: secret(state, &c).await?,
        conn: c.id,
        model: model.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthKind;

    #[test]
    fn who_can_use_what() {
        let auth = |id: u32, admin: u8| Auth {
            user: crate::models::User {
                id,
                external_id: None,
                uuid: String::new(),
                username: String::new(),
                email: String::new(),
                name_first: None,
                name_last: None,
                password: String::new(),
                remember_token: None,
                language: String::new(),
                root_admin: admin,
                use_totp: 0,
                totp_secret: None,
                totp_authenticated_at: None,
                gravatar: false,
                created_at: None,
                updated_at: None,
            },
            kind: AuthKind::Session { id: String::new() },
            ip: [127, 0, 0, 1].into(),
        };
        let conn = |owner, shared, provider| Connection {
            id: "c".into(),
            owner,
            shared,
            provider,
            name: String::new(),
            url: String::new(),
            models: vec![],
            secret: String::new(),
        };
        let own = Settings::default();
        assert!(own.own && !own.chatgpt_everyone);
        let shut = Settings {
            own: false,
            ..Settings::default()
        };
        use Provider::*;
        assert!(usable(&conn(1, true, Anthropic), &auth(2, 0), &shut));
        assert!(usable(&conn(2, false, Anthropic), &auth(2, 0), &own));
        assert!(!usable(&conn(2, false, Anthropic), &auth(2, 0), &shut));
        assert!(!usable(&conn(1, false, Anthropic), &auth(2, 0), &own));
        // Not even an admin uses someone else's.
        assert!(!usable(&conn(2, false, Anthropic), &auth(1, 1), &own));
        assert!(!usable(&conn(2, false, Chatgpt), &auth(2, 0), &own));
        assert!(usable(&conn(1, false, Chatgpt), &auth(1, 1), &shut));
    }
}
