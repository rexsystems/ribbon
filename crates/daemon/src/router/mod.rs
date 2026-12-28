//! HTTP API, route-for-route compatible with Wings' gin router.

mod download;
mod files;
mod servers;
mod system;
mod transfers;
mod ws;

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequest, FromRequestParts, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde_json::json;

use crate::filesystem::FsError;
use crate::server::manager::Manager;
use crate::server::Server;
use crate::transfer;
use crate::App;

#[derive(Clone)]
pub struct AppState {
    pub app: Arc<App>,
    pub manager: Arc<Manager>,
    pub incoming: Arc<transfer::Registry>,
    pub outgoing: Arc<transfer::Registry>,
}

tokio::task_local! {
    static REQUEST_ID: String;
}

fn current_request_id() -> String {
    REQUEST_ID.try_with(|r| r.clone()).unwrap_or_default()
}

/// JSON error response `{"error": "..."}` (optionally with `request_id`), like Wings.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
    pub request_id: bool,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            request_id: false,
        }
    }

    pub fn not_found() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "The requested resource does not exist on this instance.",
        )
    }

    /// Generic 500 with request id; logs the underlying error.
    pub fn internal(err: impl std::fmt::Display) -> Self {
        tracing::error!(request_id = %current_request_id(), error = %err, "error while handling HTTP request");
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: "An unexpected error was encountered while processing this request".into(),
            request_id: true,
        }
    }

    pub fn bad_json() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "The data passed in the request was not in a parsable format. Please try again.",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = if self.request_id {
            json!({"error": self.message, "request_id": current_request_id()})
        } else {
            json!({"error": self.message})
        };
        (self.status, Json(body)).into_response()
    }
}

impl From<FsError> for ApiError {
    fn from(e: FsError) -> Self {
        let (status, msg) = match &e {
            FsError::NotExist | FsError::PathResolution(_) => (
                StatusCode::NOT_FOUND,
                "The requested resources was not found on the system.",
            ),
            FsError::Denylist(_) => (
                StatusCode::FORBIDDEN,
                "This file cannot be modified: present in egg denylist.",
            ),
            FsError::IsDirectory(_) => (
                StatusCode::BAD_REQUEST,
                "Cannot perform that action: file is a directory.",
            ),
            FsError::DiskSpace => (
                StatusCode::BAD_REQUEST,
                "There is not enough disk space available to perform that action.",
            ),
            FsError::NameTooLong => (
                StatusCode::BAD_REQUEST,
                "Cannot perform that action: file name is too long.",
            ),
            FsError::NotDirectory => (
                StatusCode::NOT_FOUND,
                "The requested directory does not exist.",
            ),
            _ => return ApiError::internal(e),
        };
        tracing::debug!(error = %e, "filesystem error handling HTTP request");
        Self {
            status,
            message: msg.into(),
            request_id: true,
        }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        if let Some(fs) = e.downcast_ref::<FsError>() {
            return ApiError::from(clone_fs_error(fs));
        }
        ApiError::internal(e)
    }
}

fn clone_fs_error(e: &FsError) -> FsError {
    match e {
        FsError::NotExist => FsError::NotExist,
        FsError::IsDirectory(s) => FsError::IsDirectory(s.clone()),
        FsError::DiskSpace => FsError::DiskSpace,
        FsError::UnknownArchive => FsError::UnknownArchive,
        FsError::PathResolution(s) => FsError::PathResolution(s.clone()),
        FsError::Denylist(s) => FsError::Denylist(s.clone()),
        FsError::Exists => FsError::Exists,
        FsError::NotDirectory => FsError::NotDirectory,
        FsError::NameTooLong => FsError::NameTooLong,
        other => FsError::Other(other.to_string()),
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// JSON body extractor returning Wings' error message on malformed input.
pub struct JsonBody<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for JsonBody<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let bytes = axum::body::Bytes::from_request(req, state)
            .await
            .map_err(|_| ApiError::bad_json())?;
        serde_json::from_slice(&bytes).map(JsonBody).map_err(|e| {
            tracing::debug!(error = %e, "failed to bind request JSON");
            ApiError::bad_json()
        })
    }
}

/// Resolves `:server` to a loaded server or answers 404 like Wings' ServerExists.
pub struct ServerExt(pub Arc<Server>);

impl FromRequestParts<AppState> for ServerExt {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let path = parts.uri.path();
        let id = path
            .strip_prefix("/api/servers/")
            .and_then(|r| r.split('/').next())
            .unwrap_or_default();
        state
            .manager
            .get(id)
            .map(ServerExt)
            .ok_or_else(ApiError::not_found)
    }
}

/// Client IP honouring `api.trusted_proxies` like gin's ClientIP.
pub struct ClientIp(pub String);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let remote = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip())
            .unwrap_or(IpAddr::from([127, 0, 0, 1]));
        Ok(ClientIp(client_ip(
            &parts.headers,
            remote,
            &state.app.config.get().api.trusted_proxies,
        )))
    }
}

pub fn client_ip(headers: &HeaderMap, remote: IpAddr, trusted: &[String]) -> String {
    let is_trusted = |ip: IpAddr| {
        trusted
            .iter()
            .any(|t| t == "*" || crate::util::is_allowed(std::slice::from_ref(t), "", ip))
    };
    if is_trusted(remote) {
        if let Some(xff) = headers.get("X-Forwarded-For").and_then(|v| v.to_str().ok()) {
            let hops: Vec<&str> = xff.split(',').map(|s| s.trim()).collect();
            for hop in hops.iter().rev() {
                match hop.parse::<IpAddr>() {
                    Ok(ip) if is_trusted(ip) => continue,
                    Ok(ip) => return ip.to_string(),
                    Err(_) => break,
                }
            }
        }
        if let Some(real) = headers.get("X-Real-IP").and_then(|v| v.to_str().ok()) {
            if let Ok(ip) = real.trim().parse::<IpAddr>() {
                return ip.to_string();
            }
        }
    }
    remote.to_string()
}

async fn request_id_mw(req: Request, next: Next) -> Response {
    let id = uuid::Uuid::new_v4().to_string();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let started = std::time::Instant::now();
    let mut res = REQUEST_ID.scope(id.clone(), next.run(req)).await;
    if let Ok(v) = HeaderValue::from_str(&id) {
        res.headers_mut().insert("X-Request-Id", v);
    }
    tracing::debug!(request_id = %id, status = res.status().as_u16(), latency = ?started.elapsed(), "{method} {path}");
    res
}

async fn cors_mw(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let cfg = state.app.config.get();
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let is_options = req.method() == Method::OPTIONS;
    let mut res = if is_options {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(req).await
    };
    let h = res.headers_mut();
    let mut allow_origin = cfg.remote.clone();
    if origin != cfg.remote {
        for o in &cfg.allowed_origins {
            if o != "*" && *o != origin {
                continue;
            }
            allow_origin = o.clone();
            break;
        }
    }
    if let Ok(v) = HeaderValue::from_str(&allow_origin) {
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
    }
    h.insert(
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderValue::from_static("true"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PATCH, PUT, DELETE, OPTIONS"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "Accept, Accept-Encoding, Authorization, Cache-Control, Content-Type, Content-Length, Origin, X-Real-IP, X-CSRF-Token",
        ),
    );
    if cfg.allow_cors_private_network {
        h.insert(
            "Access-Control-Allow-Private-Network",
            HeaderValue::from_static("true"),
        );
    }
    h.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("7200"),
    );
    res
}

async fn auth_mw(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let header = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let mut parts = header.splitn(2, ' ');
    let (scheme, token) = (parts.next().unwrap_or(""), parts.next());
    let Some(token) = token.filter(|_| scheme == "Bearer") else {
        let mut r = ApiError::new(
            StatusCode::UNAUTHORIZED,
            "The required authorization heads were not present in the request.",
        )
        .into_response();
        r.headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        return r;
    };
    let (_, expected) = state.app.config.token();
    use subtle::ConstantTimeEq;
    if !bool::from(token.as_bytes().ct_eq(expected.as_bytes())) {
        return ApiError::new(
            StatusCode::FORBIDDEN,
            "You are not authorized to access this endpoint.",
        )
        .into_response();
    }
    next.run(req).await
}

async fn remote_download_enabled(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if state.app.config.get().api.disable_remote_download {
        return ApiError::new(
            StatusCode::BAD_REQUEST,
            "This functionality is not currently enabled on this instance.",
        )
        .into_response();
    }
    next.run(req).await
}

pub fn router(state: AppState) -> Router {
    let pull = Router::new()
        .route(
            "/api/servers/{server}/files/pull",
            get(files::get_pulls).post(files::post_pull),
        )
        .route(
            "/api/servers/{server}/files/pull/{download}",
            delete(files::delete_pull),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            remote_download_enabled,
        ));

    let protected = Router::new()
        .route("/api/update", post(system::post_update))
        .route("/api/system", get(system::get_system))
        .route(
            "/api/servers",
            get(system::get_servers).post(system::post_create_server),
        )
        .route(
            "/api/transfers/{server}",
            delete(transfers::delete_incoming),
        )
        .route("/api/deauthorize-user", post(system::post_deauthorize_user))
        .route(
            "/api/servers/{server}",
            get(servers::get_server).delete(servers::delete_server),
        )
        .route("/api/servers/{server}/logs", get(servers::get_logs))
        .route("/api/servers/{server}/power", post(servers::post_power))
        .route(
            "/api/servers/{server}/commands",
            post(servers::post_commands),
        )
        .route("/api/servers/{server}/install", post(servers::post_install))
        .route(
            "/api/servers/{server}/reinstall",
            post(servers::post_reinstall),
        )
        .route("/api/servers/{server}/sync", post(servers::post_sync))
        .route("/api/servers/{server}/ws/deny", post(servers::post_ws_deny))
        .route(
            "/api/servers/{server}/transfer",
            post(transfers::post_outgoing).delete(transfers::delete_outgoing),
        )
        .route(
            "/api/servers/{server}/files/contents",
            get(files::get_contents),
        )
        .route(
            "/api/servers/{server}/files/list-directory",
            get(files::list_directory),
        )
        .route("/api/servers/{server}/files/rename", put(files::rename))
        .route("/api/servers/{server}/files/copy", post(files::copy))
        .route(
            "/api/servers/{server}/files/write",
            post(files::write).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/servers/{server}/files/create-directory",
            post(files::create_directory),
        )
        .route("/api/servers/{server}/files/delete", post(files::delete))
        .route(
            "/api/servers/{server}/files/compress",
            post(files::compress),
        )
        .route(
            "/api/servers/{server}/files/decompress",
            post(files::decompress),
        )
        .route("/api/servers/{server}/files/chmod", post(files::chmod))
        .merge(pull)
        .route("/api/servers/{server}/backup", post(servers::post_backup))
        .route(
            "/api/servers/{server}/backup/{backup}/restore",
            post(servers::post_restore_backup),
        )
        .route(
            "/api/servers/{server}/backup/{backup}",
            delete(servers::delete_backup),
        )
        .route_layer(middleware::from_fn_with_state(state.clone(), auth_mw));

    Router::new()
        .route("/download/backup", get(download::get_backup))
        .route("/download/file", get(download::get_file))
        .route(
            "/upload/file",
            post(download::post_upload).layer(DefaultBodyLimit::disable()),
        )
        .route("/api/servers/{server}/ws", get(ws::handler))
        .route(
            "/api/transfers",
            post(transfers::post_incoming).layer(DefaultBodyLimit::disable()),
        )
        .merge(protected)
        .layer(middleware::from_fn_with_state(state.clone(), cors_mw))
        .layer(middleware::from_fn(request_id_mw))
        .with_state(state)
}

pub fn empty(status: StatusCode) -> Response {
    (status, Body::empty()).into_response()
}
