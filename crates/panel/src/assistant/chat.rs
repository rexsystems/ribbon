//! A conversation: what is stored, and what the browser sees of it.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::tools::Risk;
use super::Level;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// What a model wants back exactly as it sent it (its signed reasoning).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Raw {
    pub conn: String,
    pub model: String,
    pub content: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Waits for the person to allow it.
    Asking,
    #[default]
    Queued,
    Running,
    Done,
    Failed,
    /// The person said no, or this isn't allowed.
    Denied,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub input: Value,
    pub output: String,
    pub status: Status,
    /// One line for people: "Write server.properties".
    pub title: String,
    pub server: Option<String>,
    pub risk: Risk,
    /// The person allowed this one call.
    pub approved: bool,
}

impl Tool {
    pub fn failed(&self) -> bool {
        matches!(self.status, Status::Failed | Status::Denied)
    }
    pub fn open(&self) -> bool {
        matches!(
            self.status,
            Status::Asking | Status::Queued | Status::Running
        )
    }
    pub fn close(&mut self, status: Status, output: impl Into<String>) {
        self.status = status;
        self.output = output.into();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "lowercase")]
pub enum Turn {
    User {
        text: String,
        /// Where they were in the panel when they wrote it, for the model.
        #[serde(default)]
        note: Option<String>,
        #[serde(default)]
        server: Option<String>,
    },
    Assistant {
        text: String,
        #[serde(default)]
        thought: String,
        #[serde(default)]
        tools: Vec<Tool>,
        #[serde(default)]
        raw: Option<Raw>,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        model: String,
    },
}

impl Turn {
    pub fn user(text: &str, note: Option<String>, server: Option<String>) -> Turn {
        Turn::User {
            text: text.into(),
            note,
            server,
        }
    }
    pub fn tools_mut(&mut self) -> &mut [Tool] {
        match self {
            Turn::Assistant { tools, .. } => tools,
            _ => &mut [],
        }
    }
    pub fn tools(&self) -> &[Tool] {
        match self {
            Turn::Assistant { tools, .. } => tools,
            _ => &[],
        }
    }

    fn view(&self) -> Value {
        match self {
            Turn::User { text, .. } => json!({ "role": "user", "text": text }),
            Turn::Assistant {
                text,
                thought,
                tools,
                error,
                model,
                ..
            } => json!({
                "role": "assistant",
                "text": text,
                "thought": thought,
                "error": error,
                "model": model,
                "tools": tools.iter().map(|t| json!({
                    "id": t.id, "name": t.name, "input": t.input, "status": t.status, "title": t.title,
                    "server": t.server, "risk": t.risk,
                    "output": t.output.chars().take(6000).collect::<String>(),
                })).collect::<Vec<_>>(),
            }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub level: Level,
    pub conn: String,
    pub model: String,
    /// Written once: models check that what came before their reasoning is unchanged.
    pub system: String,
    pub turns: Vec<Turn>,
}

impl Chat {
    /// The server the person was last looking at.
    pub fn server(&self) -> Option<String> {
        self.turns.iter().rev().find_map(|t| match t {
            Turn::User { server, .. } => Some(server.clone()),
            _ => None,
        })?
    }

    pub fn asking(&self) -> bool {
        self.turns
            .last()
            .is_some_and(|t| t.tools().iter().any(|t| t.status == Status::Asking))
    }

    /// Every call needs an answer before the conversation can go on.
    pub fn close_open(&mut self, why: &str) {
        for t in self.turns.iter_mut().flat_map(|t| t.tools_mut()) {
            if t.open() {
                t.close(Status::Denied, why);
            }
        }
    }

    pub fn view(&self, running: bool) -> Value {
        json!({
            "id": self.id, "title": self.title, "level": self.level, "connection": self.conn, "model": self.model,
            "running": running, "turns": self.turns.iter().map(|t| t.view()).collect::<Vec<_>>(),
        })
    }

    pub fn view_last(&self) -> Value {
        json!({ "at": self.turns.len().saturating_sub(1), "turn": self.turns.last().map(|t| t.view()) })
    }
}

// ---------------------------------------------------------------- storage

/// A table of Ribbon's own beside Pterodactyl's, made the first time the
/// assistant is used. The content is encrypted with the panel's key: it can
/// hold parts of people's files.
pub async fn prepare(state: &AppState) -> ApiResult<()> {
    static READY: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    READY
        .get_or_try_init(|| async {
            sqlx::query("CREATE TABLE IF NOT EXISTS ribbon_assistant_chats (id CHAR(36) NOT NULL PRIMARY KEY, user_id INT UNSIGNED NOT NULL, title VARCHAR(191) NOT NULL, data LONGTEXT NOT NULL, created_at TIMESTAMP NULL, updated_at TIMESTAMP NULL, KEY ribbon_assistant_chats_user (user_id, updated_at)) DEFAULT CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci")
                .execute(&state.db)
                .await?;
            // Of users deleted since.
            sqlx::query("DELETE c FROM ribbon_assistant_chats c LEFT JOIN users u ON u.id = c.user_id WHERE u.id IS NULL")
                .execute(&state.db)
                .await?;
            Ok::<_, sqlx::Error>(())
        })
        .await?;
    Ok(())
}

pub async fn list(state: &AppState, user: u32) -> ApiResult<Vec<Value>> {
    let rows: Vec<(String, String, Option<chrono::DateTime<chrono::Utc>>)> = sqlx::query_as(
        "SELECT id, title, updated_at FROM ribbon_assistant_chats WHERE user_id = ? ORDER BY updated_at DESC, id LIMIT 100",
    )
    .bind(user)
    .fetch_all(&state.db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, at)| json!({ "id": id, "title": title, "updated_at": at.map(|a| a.to_rfc3339()) }))
        .collect())
}

pub async fn load(state: &AppState, user: u32, id: &str) -> ApiResult<Chat> {
    let data: Option<String> =
        sqlx::query_scalar("SELECT data FROM ribbon_assistant_chats WHERE id = ? AND user_id = ?")
            .bind(id)
            .bind(user)
            .fetch_optional(&state.db)
            .await?;
    let data = data.ok_or_else(ApiError::not_found)?;
    let text = state
        .enc
        .decrypt(&data)
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("reading a chat: {e}")))?;
    Ok(serde_json::from_str(&text).map_err(anyhow::Error::from)?)
}

pub async fn create(state: &AppState, user: u32, chat: &Chat) -> ApiResult<()> {
    sqlx::query("INSERT INTO ribbon_assistant_chats (id, user_id, title, data, created_at, updated_at) VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
        .bind(&chat.id)
        .bind(user)
        .bind(&chat.title)
        .bind(sealed(state, chat)?)
        .execute(&state.db)
        .await?;
    Ok(())
}

/// Changes nothing when the chat was deleted in the meantime.
pub async fn save(state: &AppState, chat: &Chat) -> ApiResult<()> {
    sqlx::query("UPDATE ribbon_assistant_chats SET title = ?, data = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(&chat.title)
        .bind(sealed(state, chat)?)
        .bind(&chat.id)
        .execute(&state.db)
        .await?;
    Ok(())
}

fn sealed(state: &AppState, chat: &Chat) -> ApiResult<String> {
    let text = serde_json::to_string(chat).map_err(anyhow::Error::from)?;
    Ok(state.enc.encrypt(&text))
}

pub async fn delete(state: &AppState, user: u32, id: &str) -> ApiResult<()> {
    let n = sqlx::query("DELETE FROM ribbon_assistant_chats WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(user)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(())
}
