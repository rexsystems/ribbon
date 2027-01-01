//! Server console websocket (`/api/servers/:server/ws`), protocol-compatible with Wings.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{ApiError, AppState, ClientIp, ServerExt};
use crate::activity;
use crate::environment::ProcessState;
use crate::events;
use crate::server::power::PowerAction;
use crate::server::{Server, ServerError};
use crate::tokens::{self, Claims, JwtError};

const MAX_CONNECTIONS: usize = 30;
const AUTH_TIMEOUT: Duration = Duration::from_secs(30);

const PERM_CONNECT: &str = "websocket.connect";
const PERM_COMMAND: &str = "control.console";
const PERM_START: &str = "control.start";
const PERM_STOP: &str = "control.stop";
const PERM_RESTART: &str = "control.restart";
const PERM_ERRORS: &str = "admin.websocket.errors";
const PERM_INSTALL: &str = "admin.websocket.install";
const PERM_TRANSFER: &str = "admin.websocket.transfer";
const PERM_BACKUPS: &str = "backup.read";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WsMessage {
    pub event: String,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::util::null_default"
    )]
    pub args: Vec<String>,
}

impl WsMessage {
    fn new(event: &str, args: Vec<String>) -> Self {
        Self {
            event: event.to_string(),
            args,
        }
    }
}

pub async fn handler(
    State(state): State<AppState>,
    ServerExt(s): ServerExt,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    if s.websockets.len() >= MAX_CONNECTIONS {
        return ApiError::new(
            StatusCode::BAD_REQUEST,
            "Too many open websocket connections.",
        )
        .into_response();
    }
    let cfg = state.app.config.get();
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let origin_ok =
        origin == cfg.remote || cfg.allowed_origins.iter().any(|o| o == "*" || o == origin);
    if !origin_ok {
        return (StatusCode::FORBIDDEN, "Forbidden").into_response();
    }
    let ws = match ws {
        Ok(ws) => ws,
        Err(e) => return e.into_response(),
    };
    let mut res = ws
        .max_message_size(32 * 1024)
        .on_upgrade(move |socket| async move { run(state, s, ip, socket).await });
    let h = res.headers_mut();
    h.insert(
        "Content-Security-Policy",
        "default-src 'self'".parse().unwrap(),
    );
    h.insert("X-Frame-Options", "DENY".parse().unwrap());
    res
}

struct Limiter {
    buckets: Mutex<HashMap<&'static str, (f64, Instant, bool)>>,
}

impl Limiter {
    fn new() -> Self {
        Self {
            buckets: Mutex::new(HashMap::new()),
        }
    }

    fn values(event: &str) -> (&'static str, f64, f64) {
        match event {
            "auth" => ("auth", 1.0 / 5.0, 2.0),
            "send logs" => ("send logs", 1.0 / 5.0, 2.0),
            "send command" => ("send command", 1.0, 10.0),
            _ => ("_default", 1.0, 4.0),
        }
    }

    /// Returns (allowed, notify_throttled).
    fn allow(&self, event: &str) -> (bool, bool) {
        let (name, rate, burst) = Self::values(event);
        let mut b = self.buckets.lock();
        let e = b.entry(name).or_insert((burst, Instant::now(), false));
        let now = Instant::now();
        e.0 = (e.0 + now.duration_since(e.1).as_secs_f64() * rate).min(burst);
        e.1 = now;
        if e.0 >= 1.0 {
            e.0 -= 1.0;
            e.2 = false;
            return (true, false);
        }
        let notify = !e.2;
        e.2 = true;
        (false, notify)
    }
}

struct Conn {
    server: Arc<Server>,
    id: uuid::Uuid,
    ip: String,
    out: mpsc::UnboundedSender<Message>,
    jwt: Mutex<Option<Claims>>,
    limiter: Limiter,
    cancel: CancellationToken,
    auth_deadline_passed: std::sync::atomic::AtomicBool,
    authenticated: std::sync::atomic::AtomicBool,
    secret: String,
}

impl Conn {
    fn raw_send(&self, m: &WsMessage) {
        if let Ok(s) = serde_json::to_string(m) {
            let _ = self.out.send(Message::Text(s.into()));
        }
    }

    fn valid_jwt(&self) -> Result<Claims, JwtError> {
        let Some(j) = self.jwt.lock().clone() else {
            return Err(JwtError::NotPresent);
        };
        if j.is_expired() {
            return Err(JwtError::Expired);
        }
        if j.denylisted() {
            return Err(JwtError::Denylisted);
        }
        if !j.has_permission(PERM_CONNECT) || !j.has_scope(tokens::SCOPE_WEBSOCKET) {
            return Err(JwtError::NoConnectPermission);
        }
        if j.server_uuid != self.server.id() {
            return Err(JwtError::UuidMismatch);
        }
        Ok(j)
    }

    /// Wings `SendJson`: validates the JWT and the per-event permission before sending.
    fn send(&self, m: WsMessage) {
        let j = match self.valid_jwt() {
            Ok(j) => j,
            Err(e) => {
                self.raw_send(&WsMessage::new("jwt error", vec![e.to_string()]));
                return;
            }
        };
        if m.event == events::INSTALL_OUTPUT && !j.has_permission(PERM_INSTALL) {
            return;
        }
        if m.event.starts_with(events::BACKUP_COMPLETED) && !j.has_permission(PERM_BACKUPS) {
            return;
        }
        if m.event == events::TRANSFER_LOGS && !j.has_permission(PERM_TRANSFER) {
            return;
        }
        self.raw_send(&m);
    }

    fn error_message(msg: &str) -> (String, uuid::Uuid) {
        let u = uuid::Uuid::new_v4();
        (format!("Error Event [{u}]: {msg}"), u)
    }

    fn send_error(&self, event: &str, err: &str, is_jwt: bool) {
        let j = self.valid_jwt().ok();
        let mut name = "daemon error";
        let mut arg = "an unexpected error was encountered while handling this request".to_string();
        if is_jwt
            || j.as_ref()
                .map(|j| j.has_permission(PERM_ERRORS))
                .unwrap_or(false)
        {
            if is_jwt {
                name = "jwt error";
            }
            arg = err.to_string();
        }
        let (m, u) = Self::error_message(&arg);
        if !is_jwt {
            tracing::error!(server = %self.server.id(), event, error_identifier = %u, error = err, "error processing websocket event \"{event}\"");
        }
        self.raw_send(&WsMessage::new(name, vec![m]));
    }

    fn stats_json(&self) -> String {
        serde_json::to_string(&self.server.proc()).unwrap_or_default()
    }
}

async fn run(state: AppState, s: Arc<Server>, ip: String, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
    let cancel = s.context().child_token();
    let conn = Arc::new(Conn {
        server: s.clone(),
        id: uuid::Uuid::new_v4(),
        ip,
        out: tx,
        jwt: Mutex::new(None),
        limiter: Limiter::new(),
        cancel: cancel.clone(),
        auth_deadline_passed: std::sync::atomic::AtomicBool::new(false),
        authenticated: std::sync::atomic::AtomicBool::new(false),
        secret: state.app.config.token().1,
    });

    // Writer task.
    let writer_cancel = cancel.clone();
    let writer = tokio::spawn(async move {
        loop {
            tokio::select! {
                m = rx.recv() => match m {
                    Some(m) => {
                        let close = matches!(m, Message::Close(_));
                        if tokio::time::timeout(Duration::from_secs(10), sink.send(m)).await.map(|r| r.is_err()).unwrap_or(true) {
                            break;
                        }
                        if close { break; }
                    }
                    None => break,
                },
                _ = writer_cancel.cancelled() => {
                    let _ = sink.send(Message::Close(None)).await;
                    break;
                }
            }
        }
        let _ = sink.close().await;
    });

    // Authentication timeout.
    {
        let conn = conn.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = tokio::time::sleep(AUTH_TIMEOUT) => {
                    conn.auth_deadline_passed.store(true, std::sync::atomic::Ordering::SeqCst);
                    if !conn.authenticated.load(std::sync::atomic::Ordering::SeqCst) {
                        conn.cancel.cancel();
                    }
                }
                _ = conn.cancel.cancelled() => {}
            }
        });
    }

    if s.is_suspended() {
        let _ = conn.out.send(Message::Close(Some(CloseFrame {
            code: 4409,
            reason: "server is suspended".into(),
        })));
        let _ = writer.await;
        return;
    }

    // Global inbound rate limit: burst 10, one token per 200ms.
    let mut global = (10.0f64, Instant::now(), false);
    loop {
        let msg = tokio::select! {
            m = stream.next() => m,
            _ = cancel.cancelled() => break,
        };
        let Some(Ok(msg)) = msg else { break };
        let now = Instant::now();
        global.0 = (global.0 + now.duration_since(global.1).as_secs_f64() * 5.0).min(10.0);
        global.1 = now;
        if global.0 < 1.0 {
            if !global.2 {
                global.2 = true;
                conn.raw_send(&WsMessage::new("throttled", vec!["global".into()]));
            }
            continue;
        }
        global.0 -= 1.0;
        global.2 = false;
        let text = match msg {
            Message::Text(t) => t,
            Message::Close(_) => break,
            _ => continue,
        };
        if text.len() > 32_768 {
            continue;
        }
        let Ok(m) = serde_json::from_str::<WsMessage>(text.as_str()) else {
            continue;
        };
        let conn = conn.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_inbound(&conn, &m).await {
                match e {
                    InboundError::Suspended => conn.cancel.cancel(),
                    InboundError::Jwt(e) => conn.send_error(&m.event, &e.to_string(), true),
                    InboundError::Other(e) => conn.send_error(&m.event, &e, false),
                }
            }
        });
    }
    cancel.cancel();
    s.websockets.remove(&conn.id);
    let _ = writer.await;
}

enum InboundError {
    Suspended,
    Jwt(JwtError),
    Other(String),
}

async fn handle_inbound(conn: &Arc<Conn>, m: &WsMessage) -> Result<(), InboundError> {
    let s = &conn.server;
    if s.is_suspended() {
        return Err(InboundError::Suspended);
    }
    let (allowed, notify) = conn.limiter.allow(&m.event);
    if !allowed {
        if notify {
            conn.raw_send(&WsMessage::new("throttled", vec![m.event.clone()]));
        }
        return Ok(());
    }
    let mut j = None;
    if m.event != "auth" {
        match conn.valid_jwt() {
            Ok(v) => j = Some(v),
            Err(e) => {
                conn.raw_send(&WsMessage::new("jwt error", vec![e.to_string()]));
                return Ok(());
            }
        }
    }
    let arg = m.args.join("");
    match m.event.as_str() {
        "auth" => {
            let token = tokens::parse(&arg, conn.secret.as_bytes()).map_err(|e| match e {
                JwtError::Expired => InboundError::Jwt(e),
                other => InboundError::Other(other.to_string()),
            })?;
            if token.denylisted() {
                return Err(InboundError::Jwt(JwtError::Denylisted));
            }
            if !token.has_permission(PERM_CONNECT) || !token.has_scope(tokens::SCOPE_WEBSOCKET) {
                return Err(InboundError::Jwt(JwtError::NoConnectPermission));
            }
            if token.server_uuid != s.id() {
                return Err(InboundError::Jwt(JwtError::UuidMismatch));
            }
            let new_connection = conn.jwt.lock().is_none();
            if new_connection {
                if conn
                    .auth_deadline_passed
                    .load(std::sync::atomic::Ordering::SeqCst)
                    || conn.cancel.is_cancelled()
                {
                    return Err(InboundError::Other("context canceled".into()));
                }
                if !s.websockets.try_push(
                    conn.id,
                    token.user_uuid.clone(),
                    conn.cancel.clone(),
                    MAX_CONNECTIONS,
                ) {
                    conn.cancel.cancel();
                    return Err(InboundError::Other(
                        "too many open websocket connections".into(),
                    ));
                }
                conn.authenticated
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
            *conn.jwt.lock() = Some(token);
            conn.raw_send(&WsMessage::new("auth success", vec![]));
            if !new_connection {
                return Ok(());
            }
            register_listeners(conn.clone());
            let st = s.env.state();
            conn.send(WsMessage::new(
                events::STATUS,
                vec![st.as_str().to_string()],
            ));
            if st == ProcessState::Offline && !s.is_installing() && !s.is_transferring() {
                let fs = s.fs.clone();
                let _ = tokio::task::spawn_blocking(move || fs.has_space_available(false)).await;
                conn.send(WsMessage::new(events::STATS, vec![conn.stats_json()]));
            }
            Ok(())
        }
        "set state" => {
            let j = j.unwrap();
            let action = PowerAction::parse(&arg);
            if let Some(a) = action {
                let perm = match a {
                    PowerAction::Start => PERM_START,
                    PowerAction::Stop | PowerAction::Kill => PERM_STOP,
                    PowerAction::Restart => PERM_RESTART,
                };
                if !j.has_permission(perm) {
                    return Ok(());
                }
            }
            let Some(a) = action else {
                return Err(InboundError::Other(
                    "attempting to handle unknown power action".into(),
                ));
            };
            s.forget_problems(a);
            match s.handle_power_action(a, 0).await {
                Ok(()) => {
                    s.new_activity(
                        Some(&j.user_uuid),
                        &conn.ip,
                        &format!("{}{}", activity::POWER_PREFIX, a.as_str()),
                        Map::new(),
                    );
                    Ok(())
                }
                Err(ServerError::Locked) => {
                    let (m, _) = Conn::error_message(
                        "another power action is currently being processed for this server, please try again later",
                    );
                    conn.send(WsMessage::new("daemon error", vec![m]));
                    Ok(())
                }
                Err(ServerError::Suspended) => Err(InboundError::Suspended),
                Err(e) => Err(InboundError::Other(e.to_string())),
            }
        }
        "send logs" => {
            let running = tokio::time::timeout(Duration::from_secs(5), s.env.is_running())
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or(false);
            if !running {
                return Ok(());
            }
            let n = s.app.config.get().system.websocket_log_count;
            let lines = s
                .env
                .readlog(n)
                .await
                .map_err(|e| InboundError::Other(e.to_string()))?;
            for l in lines {
                conn.send(WsMessage::new(events::CONSOLE_OUTPUT, vec![l]));
            }
            Ok(())
        }
        "send stats" => {
            conn.send(WsMessage::new(events::STATS, vec![conn.stats_json()]));
            Ok(())
        }
        "send command" => {
            let j = j.unwrap();
            if !j.has_permission(PERM_COMMAND) {
                return Ok(());
            }
            let st = s.env.state();
            if st == ProcessState::Offline {
                return Ok(());
            }
            if st == ProcessState::Starting && !s.env.is_attached() {
                return Ok(());
            }
            s.env
                .send_command(&arg)
                .await
                .map_err(|e| InboundError::Other(e.to_string()))?;
            let mut meta = Map::new();
            meta.insert("command".into(), Value::String(arg));
            s.new_activity(
                Some(&j.user_uuid),
                &conn.ip,
                activity::CONSOLE_COMMAND,
                meta,
            );
            Ok(())
        }
        _ => Ok(()),
    }
}

fn register_listeners(conn: Arc<Conn>) {
    let s = conn.server.clone();
    let mut ev = s.events.subscribe();
    let mut logs = s.log_sink.subscribe();
    let mut install = s.install_sink.subscribe();
    let cancel = conn.cancel.clone();
    {
        let conn = conn.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    r = logs.recv() => match r {
                        Ok(line) => conn.send(WsMessage::new(events::CONSOLE_OUTPUT, vec![line.to_string()])),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    },
                    r = install.recv() => match r {
                        Ok(line) => conn.send(WsMessage::new(events::INSTALL_OUTPUT, vec![line.to_string()])),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    },
                    r = ev.recv() => match r {
                        // Data-less events are sent as a JSON `null` argument, as Wings does.
                        Ok(e) => conn.send(WsMessage::new(&e.topic, vec![e.arg()])),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    },
                }
            }
        });
    }
    // Token expiry notifications.
    let cancel = conn.cancel.clone();
    tokio::spawn(async move {
        let mut t = tokio::time::interval(Duration::from_secs(30));
        t.tick().await;
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = t.tick() => {
                    let left = conn.jwt.lock().as_ref().and_then(|j| j.expires_in());
                    if let Some(left) = left {
                        if left <= 0 {
                            conn.send(WsMessage::new("token expired", vec![]));
                        } else if left <= 60 {
                            conn.send(WsMessage::new("token expiring", vec![]));
                        }
                    }
                }
            }
        }
    });
}
