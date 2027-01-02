//! Shared pieces of the Client API: request input, the server context that
//! mirrors Pterodactyl's bindings and `AuthenticateServerAccess`, permission
//! checks, daemon calls with Pterodactyl's error messages, settings and
//! pagination.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{
    FromRequest, FromRequestParts, MatchedPath, OriginalUri, RawPathParams, Request,
};
use axum::http::{header, request::Parts, StatusCode};
use axum::response::{IntoResponse, Response};
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde_json::{json, Map, Value};

use crate::activity::{Activity, USER_CLASS};
use crate::api::application::common::insert_form_pair;
use crate::auth::{Auth, KEY_TYPE_APPLICATION};
use crate::error::{ApiError, ApiResult};
use crate::models::{
    Allocation, Backup, Database, Node, Schedule, Server, ServerTransfer, Subuser, Task, User,
};
use crate::state::AppState;

// ---------------------------------------------------------------- errors

pub fn err(status: u16, code: &'static str, msg: impl Into<String>) -> ApiError {
    ApiError::new(
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        code,
        msg,
    )
}

/// Laravel's failed `authorize()` on a form request.
pub fn unauthorized() -> ApiError {
    ApiError::forbidden()
}

/// Pterodactyl's `HttpForbiddenException`.
pub fn http_forbidden(msg: &str) -> ApiError {
    err(403, "HttpForbiddenException", msg)
}

/// A `DisplayException` (or a subclass, named by `code`): 400.
pub fn display(code: &'static str, msg: impl Into<String>) -> ApiError {
    err(400, code, msg)
}

pub fn bad_request(msg: impl Into<String>) -> ApiError {
    err(400, "BadRequestHttpException", msg)
}

/// Route model binding miss.
pub fn model_not_found() -> ApiError {
    ApiError::not_found()
}

pub fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

pub fn accepted() -> Response {
    (StatusCode::ACCEPTED, axum::Json(json!([]))).into_response()
}

pub fn ok(v: Value) -> Response {
    axum::Json(v).into_response()
}

// ---------------------------------------------------------------- input

/// Request input like Laravel's `$request->all()`: query string merged with
/// the JSON or form body (body wins), trimmed and with empty strings turned
/// into null. The raw body is kept for endpoints that read it directly.
pub struct ClientInput {
    pub data: Value,
    pub raw: Bytes,
}

impl ClientInput {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.data.get(key).filter(|v| !v.is_null())
    }
    pub fn str(&self, key: &str) -> Option<String> {
        self.get(key).and_then(crate::error::as_str)
    }
    pub fn has(&self, key: &str) -> bool {
        self.data.get(key).is_some()
    }
    /// Laravel `$request->boolean()`.
    pub fn boolean(&self, key: &str) -> bool {
        match self.get(key) {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) => n.as_f64().map(|f| f == 1.0).unwrap_or(false),
            Some(Value::String(s)) => {
                matches!(s.to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes")
            }
            _ => false,
        }
    }
}

static FILE_PATH: Lazy<regex::Regex> = Lazy::new(|| {
    regex::Regex::new(r"(?i)^/api/client/servers/([a-z0-9-]{36})/files(/?$|/(.)*$)").unwrap()
});

fn normalize(v: &mut Value, trim: bool) {
    fn walk(v: &mut Value, key: Option<&str>, trim: bool) {
        match v {
            Value::String(s) => {
                if trim
                    && !matches!(
                        key,
                        Some("password") | Some("password_confirmation") | Some("current_password")
                    )
                {
                    let t = s.trim_matches(|c: char| {
                        matches!(c, ' ' | '\t' | '\n' | '\r' | '\0' | '\x0b')
                    });
                    if t.len() != s.len() {
                        *s = t.to_string();
                    }
                }
                if s.is_empty() {
                    *v = Value::Null;
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| walk(x, None, trim)),
            Value::Object(o) => {
                for (k, x) in o.iter_mut() {
                    walk(x, Some(k.as_str()), trim);
                }
            }
            _ => {}
        }
    }
    walk(v, None, trim);
}

fn is_json_type(ctype: &str) -> bool {
    ctype.contains("/json") || ctype.contains("+json")
}

impl<S: Send + Sync> FromRequest<S> for ClientInput {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let path = req
            .extensions()
            .get::<OriginalUri>()
            .map(|u| u.0.path().to_string())
            .unwrap_or_else(|| req.uri().path().to_string());
        let query = req.uri().query().map(|q| q.to_string());
        let ctype = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let raw = Bytes::from_request(req, state)
            .await
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let mut data = Map::new();
        if let Some(q) = query {
            for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
                insert_form_pair(&mut data, &k, Value::String(v.into_owned()));
            }
        }
        let empty = raw.iter().all(|b| b.is_ascii_whitespace());
        if is_json_type(&ctype) && !empty {
            let body: Value = serde_json::from_slice(&raw).map_err(|_| {
                ApiError::bad_request(
                    "The JSON data passed in the request appears to be malformed: Syntax error",
                )
            })?;
            match body {
                Value::Object(o) => {
                    for (k, v) in o {
                        data.insert(k, v);
                    }
                }
                Value::Array(a) => {
                    for (i, v) in a.into_iter().enumerate() {
                        data.insert(i.to_string(), v);
                    }
                }
                _ => {}
            }
        } else if ctype.contains("application/x-www-form-urlencoded") && !empty {
            let mut form = Map::new();
            for (k, v) in url::form_urlencoded::parse(&raw) {
                insert_form_pair(&mut form, &k, Value::String(v.into_owned()));
            }
            for (k, v) in form {
                data.insert(k, v);
            }
        }
        let mut data = Value::Object(data);
        normalize(&mut data, !FILE_PATH.is_match(&path));
        Ok(ClientInput { data, raw })
    }
}

// ---------------------------------------------------------------- settings

static SETTINGS: Lazy<DashMap<String, (Instant, Option<String>)>> = Lazy::new(DashMap::new);

/// A Pterodactyl setting: the `settings` table (unless APP_ENVIRONMENT_ONLY),
/// then the environment variable, then the default. Cached for a few seconds.
pub async fn setting(state: &AppState, key: &str, env: &str, default: &str) -> String {
    let env_only = state
        .config
        .raw
        .get("APP_ENVIRONMENT_ONLY")
        .map(|v| matches!(v.as_str(), "true" | "1"))
        .unwrap_or(false);
    if !env_only {
        let cached = SETTINGS
            .get(key)
            .filter(|e| e.0.elapsed() < Duration::from_secs(5))
            .map(|e| e.1.clone());
        let value = match cached {
            Some(v) => v,
            None => {
                let v = crate::db::setting(&state.db, key).await.ok().flatten();
                SETTINGS.insert(key.to_string(), (Instant::now(), v.clone()));
                v
            }
        };
        if let Some(v) = value {
            return v;
        }
    }
    env_value(state, env).unwrap_or_else(|| default.to_string())
}

pub fn env_value(state: &AppState, env: &str) -> Option<String> {
    std::env::var(env)
        .ok()
        .or_else(|| state.config.raw.get(env).cloned())
        .filter(|v| !v.is_empty())
}

/// PHP truthiness of a config string (`env()` turns "true"/"false" into booleans).
pub fn truthy(v: &str) -> bool {
    !matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "" | "0" | "false" | "(false)" | "null" | "(null)"
    )
}

pub fn env_bool(state: &AppState, env: &str, default: bool) -> bool {
    env_value(state, env).map(|v| truthy(&v)).unwrap_or(default)
}

pub fn env_int(state: &AppState, env: &str, default: i64) -> i64 {
    env_value(state, env)
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

// ---------------------------------------------------------------- guard

static GLOBAL: once_cell::sync::OnceCell<AppState> = once_cell::sync::OnceCell::new();

/// What is made one at a time, so that requests at the same moment can't each see
/// room for one more and go over a limit together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Making {
    /// For a server.
    Database(u32),
    /// For a server.
    Backup(u32),
    /// On a node: its free ports are for all of its servers.
    Allocation(u32),
}

/// Waits for its turn. Hold on to what this gives until the new one is saved.
pub async fn one_at_a_time(what: Making) -> tokio::sync::OwnedMutexGuard<()> {
    static TURNS: once_cell::sync::Lazy<
        dashmap::DashMap<Making, std::sync::Arc<tokio::sync::Mutex<()>>>,
    > = once_cell::sync::Lazy::new(Default::default);
    let turn = TURNS.entry(what).or_default().clone();
    turn.lock_owned().await
}

/// The app state for the route guard (set once at boot).
pub fn set_global(state: AppState) {
    let _ = GLOBAL.set(state);
}

/// Pterodactyl's `RequireTwoFactorAuthentication`: when the panel is configured
/// to require two-factor authentication (level 2 for everyone, level 1 for
/// admins), an account that has not enabled it may not use the API. Pterodactyl
/// applies this to both the client and the application API, so Ribbon does too.
pub async fn two_factor_required(state: &AppState, auth: &Auth) -> bool {
    if auth.user.use_totp != 0 {
        return false;
    }
    let level: i64 = setting(
        state,
        "pterodactyl:auth:2fa_required",
        "APP_2FA_REQUIRED",
        "0",
    )
    .await
    .trim()
    .parse()
    .unwrap_or(0);
    level == 2 || (level == 1 && auth.is_admin())
}

/// Client API guard run before routing: authentication, the 2FA requirement
/// and the global client rate limit. Application keys are refused after
/// route model binding (see [`Srv`]) like Pterodactyl's middleware order.
pub async fn guard(req: Request, next: axum::middleware::Next) -> Response {
    let Some(auth) = req.extensions().get::<Auth>().cloned() else {
        return ApiError::unauthenticated().into_response();
    };
    let Some(state) = GLOBAL.get().cloned() else {
        return ApiError::Internal(anyhow::anyhow!("the client API was not started"))
            .into_response();
    };
    let path = req.uri().path().trim_end_matches('/').to_string();
    let exempt = matches!(
        path.as_str(),
        "/account" | "/account/two-factor" | "/account/two-factor/disable"
    );
    if !exempt && two_factor_required(&state, &auth).await {
        return err(400, "TwoFactorAuthRequiredException", "Two-factor authentication is required on this account in order to access this endpoint.").into_response();
    }
    let per = env_int(&state, "APP_API_CLIENT_RATELIMIT", 256).max(1) as u32;
    let period = 1u64;
    let internal = req
        .extensions()
        .get::<crate::assistant::Internal>()
        .is_some();
    if !internal
        && !state.limiter.hit(
            &format!("api.client:{}", auth.user.uuid),
            per,
            Duration::from_secs(period * 60),
        )
    {
        return err(429, "ThrottleRequestsException", "Too Many Attempts.").into_response();
    }
    let is_server_route = path.starts_with("/servers/");
    if !is_server_route {
        if let Err(e) = require_client_key(&auth) {
            return e.into_response();
        }
    }
    next.run(req).await
}

pub fn require_client_key(auth: &Auth) -> ApiResult<()> {
    if auth
        .api_key()
        .map(|k| k.key_type == KEY_TYPE_APPLICATION)
        .unwrap_or(false)
    {
        return Err(ApiError::forbidden_msg("You are attempting to use an application API key on an endpoint that requires a client API key."));
    }
    Ok(())
}

/// Per-server throttles (`ResourceLimit`): allocation, backup, database,
/// schedule, subuser, websocket and file pull.
pub fn resource_limit(state: &AppState, server: &Server, kind: &str) -> ApiResult<()> {
    let (max, mins) = match kind {
        "backup" => (3, 15),
        "database" => (2, 1),
        "filepull" => (5, 10),
        "subuser" => (10, 15),
        "websocket" => (5, 1),
        _ => (2, 1),
    };
    if state.limiter.hit(
        &format!("api.client:server-resource:{kind}:{}", server.uuid),
        max,
        Duration::from_secs(mins * 60),
    ) {
        Ok(())
    } else {
        Err(err(429, "ThrottleRequestsException", "Too Many Attempts."))
    }
}

// ---------------------------------------------------------------- identifiers

/// Pterodactyl's realtime identifier: `prefix_` + lowercase unpadded base32 of the UUID bytes.
pub fn realtime_identifier(prefix: &str, uuid: &str) -> String {
    let bytes = uuid::Uuid::parse_str(uuid)
        .map(|u| u.as_bytes().to_vec())
        .unwrap_or_default();
    format!(
        "{prefix}_{}",
        data_encoding::BASE32_NOPAD.encode(&bytes).to_lowercase()
    )
}

/// Reverse of [`realtime_identifier`]; None when it doesn't decode to a UUID.
pub fn identifier_uuid(prefix: &str, ident: &str) -> Option<String> {
    let rest = ident.strip_prefix(prefix)?.strip_prefix('_')?;
    let bytes = data_encoding::BASE32_NOPAD
        .decode(rest.to_uppercase().as_bytes())
        .ok()?;
    let arr: [u8; 16] = bytes.try_into().ok()?;
    Some(uuid::Uuid::from_bytes(arr).to_string())
}

// ---------------------------------------------------------------- server context

/// What a request on `/servers/{server}/...` carries once bindings and the
/// access checks have passed.
pub struct Srv {
    pub state: AppState,
    pub auth: Auth,
    pub server: Server,
    pub node: Node,
    pub subuser: Option<Subuser>,
    pub transfer: Option<ServerTransfer>,
    pub schedule: Option<Schedule>,
    pub task: Option<Task>,
    pub backup: Option<Backup>,
    pub database: Option<Database>,
    pub allocation: Option<Allocation>,
    /// The `{user}` route parameter: the subuser's account and subuser row.
    pub target: Option<(User, Subuser)>,
}

pub async fn find_server(state: &AppState, value: &str) -> ApiResult<Option<Server>> {
    let row = if value.starts_with("serv_") {
        match identifier_uuid("serv", value) {
            Some(u) => {
                sqlx::query_as::<_, Server>("SELECT * FROM servers WHERE uuid = ?")
                    .bind(u)
                    .fetch_optional(&state.db)
                    .await?
            }
            None => None,
        }
    } else if value.chars().count() == 8 {
        sqlx::query_as::<_, Server>("SELECT * FROM servers WHERE uuidShort = ?")
            .bind(value)
            .fetch_optional(&state.db)
            .await?
    } else {
        sqlx::query_as::<_, Server>("SELECT * FROM servers WHERE uuid = ?")
            .bind(value)
            .fetch_optional(&state.db)
            .await?
    };
    Ok(row)
}

pub fn subuser_permissions(s: &Subuser) -> Vec<String> {
    match s.permissions.as_ref().map(|j| &j.0) {
        Some(Value::Array(a)) => a.iter().filter_map(crate::error::as_str).collect(),
        Some(Value::Object(o)) => o.values().filter_map(crate::error::as_str).collect(),
        _ => vec![],
    }
}

/// `ServerPolicy`: root admins and the owner may do anything, subusers what they hold.
pub fn user_can(user: &User, server: &Server, subuser: Option<&Subuser>, perm: &str) -> bool {
    if user.root_admin == 1 || server.owner_id == user.id {
        return true;
    }
    if perm.is_empty() {
        return false;
    }
    subuser
        .map(|s| subuser_permissions(s).iter().any(|p| p == perm))
        .unwrap_or(false)
}

/// `GetUserPermissionsService`.
pub fn user_permissions(user: &User, server: &Server, subuser: Option<&Subuser>) -> Vec<String> {
    if user.root_admin == 1 || user.id == server.owner_id {
        let mut p = vec!["*".to_string()];
        if user.root_admin == 1 {
            p.extend(
                [
                    "admin.websocket.errors",
                    "admin.websocket.install",
                    "admin.websocket.transfer",
                ]
                .map(String::from),
            );
        }
        return p;
    }
    subuser.map(subuser_permissions).unwrap_or_default()
}

pub async fn active_transfer(
    state: &AppState,
    server_id: u32,
) -> ApiResult<Option<ServerTransfer>> {
    Ok(sqlx::query_as::<_, ServerTransfer>("SELECT * FROM server_transfers WHERE server_id = ? AND successful IS NULL ORDER BY id DESC LIMIT 1").bind(server_id).fetch_optional(&state.db).await?)
}

/// `ServerStateConflictException` message for a server, if it is in a conflicting state.
pub fn state_conflict(
    server: &Server,
    node: &Node,
    transfer: Option<&ServerTransfer>,
) -> Option<&'static str> {
    use crate::services::servers::*;
    let suspended = server.status.as_deref() == Some(STATUS_SUSPENDED);
    let installed = is_installed(server);
    let restoring = server.status.as_deref() == Some(STATUS_RESTORING_BACKUP);
    if !(suspended || node.maintenance_mode || !installed || restoring || transfer.is_some()) {
        return None;
    }
    Some(if suspended {
        "This server is currently suspended and the functionality requested is unavailable."
    } else if node.maintenance_mode {
        "The node of this server is currently under maintenance and the functionality requested is unavailable."
    } else if !installed {
        "This server has not yet completed its installation process, please try again later."
    } else if restoring {
        "This server is currently restoring from a backup, please try again later."
    } else if transfer.is_some() {
        "This server is currently being transferred to a new machine, please try again later."
    } else {
        "This server is currently in an unsupported state, please try again later."
    })
}

impl FromRequestParts<AppState> for Srv {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let auth = parts
            .extensions
            .get::<Auth>()
            .cloned()
            .ok_or_else(ApiError::unauthenticated)?;
        let params = RawPathParams::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::not_found())?;
        let params: Vec<(String, String)> = params
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let route = MatchedPath::from_request_parts(parts, state)
            .await
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let get = |name: &str| {
            params
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        };

        // Route model binding, in parameter order.
        let server = find_server(state, &get("server").unwrap_or_default())
            .await?
            .ok_or_else(model_not_found)?;
        let mut schedule = None;
        let mut task = None;
        let mut backup = None;
        let mut database = None;
        let mut allocation = None;
        let mut target = None;
        for (name, value) in &params {
            match name.as_str() {
                "schedule" => {
                    schedule = Some(
                        sqlx::query_as::<_, Schedule>(
                            "SELECT * FROM schedules WHERE server_id = ? AND id = ? LIMIT 1",
                        )
                        .bind(server.id)
                        .bind(value)
                        .fetch_optional(&state.db)
                        .await?
                        .ok_or_else(model_not_found)?,
                    );
                }
                "task" => {
                    let sid = schedule.as_ref().map(|s| s.id).unwrap_or(0);
                    task = Some(
                        sqlx::query_as::<_, Task>(
                            "SELECT * FROM tasks WHERE schedule_id = ? AND id = ? LIMIT 1",
                        )
                        .bind(sid)
                        .bind(value)
                        .fetch_optional(&state.db)
                        .await?
                        .ok_or_else(model_not_found)?,
                    );
                }
                "backup" => {
                    backup = Some(
                        sqlx::query_as::<_, Backup>("SELECT * FROM backups WHERE server_id = ? AND uuid = ? AND deleted_at IS NULL LIMIT 1").bind(server.id).bind(value).fetch_optional(&state.db).await?.ok_or_else(model_not_found)?,
                    );
                }
                "allocation" => {
                    allocation = Some(
                        sqlx::query_as::<_, Allocation>(
                            "SELECT * FROM allocations WHERE server_id = ? AND id = ? LIMIT 1",
                        )
                        .bind(server.id)
                        .bind(value)
                        .fetch_optional(&state.db)
                        .await?
                        .ok_or_else(model_not_found)?,
                    );
                }
                "database" => {
                    let id: Option<u64> =
                        if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
                            value.parse().ok()
                        } else {
                            super::hashids::decode(state, value)
                        };
                    let row = match id {
                        Some(id) => {
                            sqlx::query_as::<_, Database>("SELECT * FROM `databases` WHERE id = ?")
                                .bind(id)
                                .fetch_optional(&state.db)
                                .await?
                        }
                        None => None,
                    };
                    database = Some(row.ok_or_else(model_not_found)?);
                }
                "user" => {
                    let row: Option<User> = sqlx::query_as("SELECT users.* FROM subusers JOIN users ON users.id = subusers.user_id WHERE subusers.server_id = ? AND users.uuid = ? LIMIT 1").bind(server.id).bind(value).fetch_optional(&state.db).await?;
                    let user = row.ok_or_else(model_not_found)?;
                    let sub: Subuser = sqlx::query_as(
                        "SELECT * FROM subusers WHERE server_id = ? AND user_id = ? LIMIT 1",
                    )
                    .bind(server.id)
                    .bind(user.id)
                    .fetch_one(&state.db)
                    .await?;
                    target = Some((user, sub));
                }
                _ => {}
            }
        }

        require_client_key(&auth)?;

        // AuthenticateServerAccess.
        let subuser: Option<Subuser> = if auth.user.id == server.owner_id {
            None
        } else {
            sqlx::query_as("SELECT * FROM subusers WHERE server_id = ? AND user_id = ? LIMIT 1")
                .bind(server.id)
                .bind(auth.user.id)
                .fetch_optional(&state.db)
                .await?
        };
        if auth.user.id != server.owner_id && !auth.is_admin() && subuser.is_none() {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "NotFoundHttpException",
                "The requested resource does not exist on this server.",
            ));
        }
        let node = crate::wings::node_by_id(state, server.node_id).await?;
        let transfer = active_transfer(state, server.id).await?;
        if let Some(msg) = state_conflict(&server, &node, transfer.as_ref()) {
            let is_view = route == "/api/client/servers/{server}"
                || route == "/servers/{server}"
                || route.ends_with("/servers/{server}");
            let is_resources = route.ends_with("/servers/{server}/resources");
            let is_ws = route.ends_with("/servers/{server}/websocket");
            // Ribbon only: how far the restore is, while it runs.
            let is_progress = route.ends_with("/servers/{server}/backups/progress")
                && server.status.as_deref()
                    == Some(crate::services::servers::STATUS_RESTORING_BACKUP)
                && !node.maintenance_mode;
            if !is_view && !is_progress {
                let suspended_or_maint = server.status.as_deref()
                    == Some(crate::services::servers::STATUS_SUSPENDED)
                    || node.maintenance_mode;
                if suspended_or_maint && !is_resources {
                    return Err(err(409, "ServerStateConflictException", msg));
                }
                if !auth.is_admin() || !is_ws {
                    return Err(err(409, "ServerStateConflictException", msg));
                }
            }
        }

        // ResourceBelongsToServer: only the database binding isn't scoped.
        if let Some(db) = &database {
            if db.server_id != server.id {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "NotFoundHttpException",
                    "The requested resource was not found for this server.",
                ));
            }
        }

        Ok(Srv {
            state: state.clone(),
            auth,
            server,
            node,
            subuser,
            transfer,
            schedule,
            task,
            backup,
            database,
            allocation,
            target,
        })
    }
}

impl Srv {
    pub fn can(&self, perm: &str) -> bool {
        user_can(&self.auth.user, &self.server, self.subuser.as_ref(), perm)
    }
    /// Form request `authorize()` with a permission.
    pub fn authorize(&self, perm: &str) -> ApiResult<()> {
        if self.can(perm) {
            Ok(())
        } else {
            Err(unauthorized())
        }
    }
    pub fn permissions(&self) -> Vec<String> {
        user_permissions(&self.auth.user, &self.server, self.subuser.as_ref())
    }
    pub fn is_owner(&self) -> bool {
        self.auth.user.id == self.server.owner_id
    }
    /// Activity entry with the server as default subject (ServerSubject middleware).
    pub fn activity(&self, event: &str) -> Activity {
        Activity::new(event).by(&self.auth).server(self.server.id)
    }
    pub fn daemon(&self) -> Daemon<'_> {
        Daemon {
            state: &self.state,
            node: &self.node,
        }
    }
}

/// Activity entry with the user as default subject (AccountSubject middleware).
pub fn account_activity(auth: &Auth, event: &str) -> Activity {
    Activity::new(event)
        .by(auth)
        .subject(USER_CLASS, auth.user.id as u64)
}

// ---------------------------------------------------------------- daemon

/// A failed daemon call, as Guzzle would surface it.
#[derive(Debug, Clone)]
pub struct DaemonFailure {
    pub status: Option<u16>,
    pub body: Value,
    pub request_id: String,
}

impl DaemonFailure {
    /// Pterodactyl's `DaemonConnectionException` (with `useStatusCode`).
    pub fn into_api(self, use_status: bool) -> ApiError {
        let mut status: u16 = 504;
        if use_status {
            if let Some(s) = self.status {
                status = if s < 400 { 502 } else { s };
            }
        }
        let mut msg = match self.status {
            None => "Could not establish a connection to the machine running this server. Please try again.".to_string(),
            Some(s) => format!("There was an error while communicating with the machine running this server. This error has been logged, please try again. (code: {s}) (request_id: {})", self.request_id),
        };
        if status < 500 && self.status.is_some() {
            let inner = self
                .body
                .get("error")
                .and_then(|v| v.as_str())
                .map(String::from)
                .unwrap_or(msg.clone());
            msg = format!(
                "An error occurred on the remote host: {inner}. (request id: {})",
                self.request_id
            );
        }
        err(status, "DaemonConnectionException", msg)
    }
}

pub struct Daemon<'a> {
    pub state: &'a AppState,
    pub node: &'a Node,
}

impl Daemon<'_> {
    pub fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> ApiResult<reqwest::RequestBuilder> {
        let token = crate::wings::node_token(self.state, self.node)?;
        let timeout = env_int(self.state, "GUZZLE_TIMEOUT", 15).max(1) as u64;
        Ok(self
            .state
            .http
            .request(
                method,
                format!("{}{}", crate::wings::node_url(self.node), path),
            )
            .bearer_auth(token)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .timeout(Duration::from_secs(timeout)))
    }

    pub async fn send(
        &self,
        rb: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, DaemonFailure> {
        let resp = rb.send().await.map_err(|e| {
            tracing::warn!(node = self.node.id, error = %e, "daemon request failed");
            DaemonFailure {
                status: None,
                body: Value::Null,
                request_id: String::new(),
            }
        })?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status().as_u16();
        let request_id = resp
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let body = resp.json::<Value>().await.unwrap_or(Value::Null);
        Err(DaemonFailure {
            status: Some(status),
            body,
            request_id,
        })
    }

    /// JSON call; errors already mapped to the API error.
    pub async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> ApiResult<Value> {
        self.call_raw(method, path, body)
            .await
            .map_err(|f| f.into_api(true))
    }

    pub async fn call_raw(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, DaemonFailure> {
        let mut rb = self.request(method, path).map_err(|_| DaemonFailure {
            status: None,
            body: Value::Null,
            request_id: String::new(),
        })?;
        if let Some(b) = body {
            rb = rb.body(serde_json::to_vec(b).unwrap_or_default());
        }
        let resp = self.send(rb).await?;
        let bytes = resp.bytes().await.map_err(|_| DaemonFailure {
            status: None,
            body: Value::Null,
            request_id: String::new(),
        })?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
}

/// Fire-and-forget `RevokeSftpAccessJob` (with Pterodactyl's three tries).
pub fn revoke_sftp_access(state: &AppState, node: &Node, user_uuid: &str, server_uuid: &str) {
    let st = state.clone();
    let node = node.clone();
    let body = json!({ "user": user_uuid, "servers": [server_uuid] });
    tokio::spawn(async move {
        for attempt in 1..=3u64 {
            let d = Daemon {
                state: &st,
                node: &node,
            };
            match d
                .call_raw(reqwest::Method::POST, "/api/deauthorize-user", Some(&body))
                .await
            {
                Ok(_) => return,
                Err(_) => tokio::time::sleep(Duration::from_secs(attempt * 10)).await,
            }
        }
    });
}

// ---------------------------------------------------------------- pagination

/// Laravel's per-page handling for `min($request->query('per_page', default), max)`.
pub fn per_page(q: &HashMap<String, String>, default: i64, max: i64) -> i64 {
    let n = match q.get("per_page") {
        None => default,
        Some(v) => match v.trim().parse::<f64>() {
            // PHP's min() compares numeric strings numerically, others as strings.
            Ok(f) if v.trim() == v => f as i64,
            _ => max,
        },
    };
    let n = n.min(max);
    if n == 0 {
        15
    } else {
        n
    }
}

pub fn current_page(q: &HashMap<String, String>) -> i64 {
    q.get("page")
        .and_then(|p| p.parse::<i64>().ok())
        .filter(|p| *p >= 1)
        .unwrap_or(1)
}

/// Raw query pairs (first wins for repeated keys, like PHP takes the last; we keep the last).
pub fn query_pairs(uri: &axum::http::Uri) -> Vec<(String, String)> {
    uri.query()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default()
}

pub fn query_map(uri: &axum::http::Uri) -> HashMap<String, String> {
    query_pairs(uri).into_iter().collect()
}

/// Pagination meta with links that keep the request's query (`->appends($request->query())`).
pub fn paginate(
    state: &AppState,
    data: Vec<Value>,
    total: i64,
    page: i64,
    per_page: i64,
    path: &str,
    uri: &axum::http::Uri,
) -> Value {
    let last = if per_page > 0 {
        ((total as f64) / (per_page as f64)).ceil() as i64
    } else {
        1
    }
    .max(1);
    let pairs = query_pairs(uri);
    // Laravel's paginator keeps every query parameter but the page, then adds the page last.
    let link = |p: i64| {
        let mut out: Vec<(String, String)> = vec![];
        for (k, v) in &pairs {
            if k == "page" {
                continue;
            }
            match out.iter_mut().find(|(ok, _)| ok == k) {
                Some(e) => e.1 = v.clone(),
                None => out.push((k.clone(), v.clone())),
            }
        }
        out.push(("page".into(), p.to_string()));
        let qs = out
            .iter()
            .map(|(k, v)| format!("{}={}", php_urlencode(k), php_urlencode(v)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{}?{qs}", state.url(path))
    };
    let mut links = Map::new();
    if page > 1 {
        links.insert("previous".into(), Value::String(link(page - 1)));
    }
    if page < last {
        links.insert("next".into(), Value::String(link(page + 1)));
    }
    let count = data.len();
    json!({
        "object": "list",
        "data": data,
        "meta": { "pagination": {
            "total": total,
            "count": count,
            "per_page": per_page,
            "current_page": page,
            "total_pages": last,
            "links": Value::Object(links),
        }}
    })
}

/// PHP `urlencode` (spaces as `+`).
pub fn php_urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Includes from `?include=` (or the body), trimmed, like the base controller parses them.
pub fn includes(input: &Value) -> Vec<String> {
    match input.get("include") {
        Some(Value::String(s)) => s
            .split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect(),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str())
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect(),
        _ => vec![],
    }
}

/// Rewrite a validation message for one field/rule (Laravel `messages()`).
pub fn with_message(e: ApiError, field: &str, rule: &str, msg: &str) -> ApiError {
    match e {
        ApiError::Validation(mut list) => {
            for f in list.iter_mut() {
                if f.field == field && f.rule == rule {
                    f.detail = msg.to_string();
                }
            }
            ApiError::Validation(list)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_roundtrip() {
        let u = "5e5e5e5e-0000-4000-8000-000000000050";
        let id = realtime_identifier("serv", u);
        assert!(id.starts_with("serv_"));
        assert_eq!(id.len(), 5 + 26);
        assert_eq!(identifier_uuid("serv", &id).as_deref(), Some(u));
        assert_eq!(identifier_uuid("serv", "serv_zz"), None);
    }

    #[test]
    fn per_page_like_php() {
        let m = |v: &str| HashMap::from([("per_page".to_string(), v.to_string())]);
        assert_eq!(per_page(&HashMap::new(), 50, 100), 50);
        assert_eq!(per_page(&m("500"), 50, 100), 100);
        assert_eq!(per_page(&m("abc"), 50, 100), 100);
        assert_eq!(per_page(&m("0"), 25, 100), 15);
        assert_eq!(per_page(&m("10"), 25, 100), 10);
    }

    #[test]
    fn permission_logic() {
        let user = |id, admin| User {
            id,
            external_id: None,
            uuid: String::new(),
            username: String::new(),
            email: String::new(),
            name_first: None,
            name_last: None,
            password: String::new(),
            remember_token: None,
            language: "en".into(),
            root_admin: admin,
            use_totp: 0,
            totp_secret: None,
            totp_authenticated_at: None,
            gravatar: true,
            created_at: None,
            updated_at: None,
        };
        let sub = Subuser {
            id: 1,
            user_id: 3,
            server_id: 1,
            permissions: Some(sqlx::types::Json(json!(["control.console", "file.read"]))),
            created_at: None,
            updated_at: None,
        };
        let server: Server = serde_like_server(2);
        assert!(user_can(&user(2, 0), &server, None, "anything"));
        assert!(user_can(&user(9, 1), &server, None, "file.delete"));
        assert!(user_can(&user(3, 0), &server, Some(&sub), "file.read"));
        assert!(!user_can(&user(3, 0), &server, Some(&sub), "file.delete"));
        assert!(!user_can(&user(3, 0), &server, Some(&sub), ""));
        assert_eq!(
            user_permissions(&user(9, 1), &server, None),
            vec![
                "*",
                "admin.websocket.errors",
                "admin.websocket.install",
                "admin.websocket.transfer"
            ]
        );
        assert_eq!(user_permissions(&user(2, 0), &server, None), vec!["*"]);
        assert_eq!(
            user_permissions(&user(3, 0), &server, Some(&sub)),
            vec!["control.console", "file.read"]
        );
    }

    fn serde_like_server(owner: u32) -> Server {
        Server {
            id: 1,
            external_id: None,
            uuid: String::new(),
            uuid_short: String::new(),
            node_id: 1,
            name: String::new(),
            description: String::new(),
            status: None,
            skip_scripts: false,
            owner_id: owner,
            memory: 0,
            swap: 0,
            disk: 0,
            io: 500,
            cpu: 0,
            threads: None,
            oom_disabled: 1,
            allocation_id: 1,
            nest_id: 1,
            egg_id: 1,
            startup: String::new(),
            image: String::new(),
            allocation_limit: None,
            database_limit: None,
            backup_limit: 0,
            created_at: None,
            updated_at: None,
            installed_at: None,
        }
    }
}
