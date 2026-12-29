//! The same tools over the Model Context Protocol, for people who would rather
//! use the assistant they already have: Claude Code, Claude Desktop, Codex and
//! others, on their own subscription. They sign in with an API key from their
//! account page, and that app asks them before it changes something.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::tools::{self, Risk};
use super::Level;
use crate::api::client::common::require_client_key;
use crate::auth::{Auth, KEY_TYPE_ACCOUNT};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Tools that never change anything, whatever their arguments.
fn only_reads(name: &str) -> bool {
    !matches!(
        name,
        "send_command" | "power" | "edit_file" | "write_file" | "delete_files" | "panel_api"
    )
}

pub async fn handle(
    State(state): State<AppState>,
    auth: Auth,
    Json(req): Json<Value>,
) -> ApiResult<Response> {
    // A browser's cookies are not enough, so no web page can reach this.
    if auth
        .api_key()
        .is_none_or(|k| k.key_type != KEY_TYPE_ACCOUNT)
    {
        return Err(ApiError::unauthenticated());
    }
    require_client_key(&auth)?;
    let settings = super::allowed(&state, &auth).await?;
    if !settings.mcp {
        return Err(ApiError::forbidden_msg(
            "Connecting other AI apps is turned off on this panel.",
        ));
    }
    let id = req["id"].clone();
    // Notifications get no answer.
    if id.is_null() {
        return Ok(StatusCode::ACCEPTED.into_response());
    }
    let look = settings.level_for(&auth) == Level::Look;
    let result = match req["method"].as_str().unwrap_or("") {
        "initialize" => {
            let asked = req["params"]["protocolVersion"].as_str().unwrap_or("");
            let version = VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "ribbon", "title": "Ribbon", "version": ribbon_updater::VERSION },
                "instructions": "Game servers on a Ribbon panel. Find a server's id with list_servers first and pass it to the other tools.",
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": tools::SPECS.iter()
                .filter(|s| !look || only_reads(s.name) || s.name == "panel_api")
                .map(|s| json!({
                    "name": s.name, "description": s.description, "inputSchema": s.schema,
                    "annotations": { "readOnlyHint": only_reads(s.name), "destructiveHint": matches!(s.name, "delete_files" | "panel_api" | "power"), "openWorldHint": false },
                }))
                .collect::<Vec<_>>(),
        })),
        "tools/call" => {
            if !state.limiter.hit(
                &format!("assistant:mcp:{}", auth.user.uuid),
                120,
                std::time::Duration::from_secs(60),
            ) {
                return Err(ApiError::too_many("Too Many Attempts."));
            }
            let (text, failed) = match call(&state, &auth, &settings, look, &req["params"]).await {
                Ok(t) => (t, false),
                Err(t) => (t, true),
            };
            Ok(json!({ "content": [{ "type": "text", "text": text }], "isError": failed }))
        }
        m => Err(json!({ "code": -32601, "message": format!("Unknown method {m}") })),
    };
    let mut out = json!({ "jsonrpc": "2.0", "id": id });
    match result {
        Ok(r) => out["result"] = r,
        Err(e) => out["error"] = e,
    }
    Ok(Json(out).into_response())
}

async fn call(
    state: &AppState,
    auth: &Auth,
    settings: &super::Settings,
    look: bool,
    params: &Value,
) -> Result<String, String> {
    let name = params["name"].as_str().unwrap_or("");
    let empty = json!({});
    let input = params
        .get("arguments")
        .filter(|a| a.is_object())
        .unwrap_or(&empty);
    let plan = tools::plan(name, input, None)?;
    settings.covers(auth, plan.group)?;
    if look && plan.risk != Risk::Read {
        return Err("This panel only lets AI apps look, not change anything.".into());
    }
    tools::run(state, auth, name, input, &plan).await
}
