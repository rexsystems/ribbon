//! API errors in Pterodactyl's JSON format.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct FieldError {
    pub field: String,
    pub rule: String,
    pub detail: String,
}

#[derive(Debug)]
pub enum ApiError {
    /// Generic error with a status, an exception-style code and a message.
    Http {
        status: StatusCode,
        code: &'static str,
        detail: String,
    },
    Validation(Vec<FieldError>),
    Internal(anyhow::Error),
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, detail: impl Into<String>) -> Self {
        ApiError::Http {
            status,
            code,
            detail: detail.into(),
        }
    }
    pub fn not_found() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "NotFoundHttpException",
            "The requested resource could not be found on the server.",
        )
    }
    pub fn unauthenticated() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "AuthenticationException",
            "Unauthenticated.",
        )
    }
    pub fn forbidden() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "AccessDeniedHttpException",
            "This action is unauthorized.",
        )
    }
    pub fn forbidden_msg(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "AccessDeniedHttpException", msg)
    }
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "BadRequestHttpException", msg)
    }
    pub fn conflict(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "ConflictHttpException", msg)
    }
    pub fn display(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "DisplayException", msg)
    }
    pub fn too_many(msg: impl Into<String>) -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "TooManyRequestsHttpException",
            msg,
        )
    }
    #[allow(dead_code)]
    pub fn daemon(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, "DaemonConnectionException", msg)
    }
    /// What went wrong as one line, for the command line.
    pub fn message(&self) -> String {
        match self {
            ApiError::Http { detail, .. } => detail.clone(),
            ApiError::Validation(errs) => errs
                .iter()
                .map(|e| e.detail.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            ApiError::Internal(e) => format!("{e:#}"),
        }
    }
    pub fn field(field: &str, rule: &str, detail: impl Into<String>) -> Self {
        ApiError::Validation(vec![FieldError {
            field: field.into(),
            rule: rule.into(),
            detail: detail.into(),
        }])
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        match e {
            sqlx::Error::RowNotFound => ApiError::not_found(),
            other => ApiError::Internal(other.into()),
        }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError::Internal(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, body) = match self {
            ApiError::Http {
                status,
                code,
                detail,
            } => (
                status,
                json!({ "errors": [{ "code": code, "status": status.as_u16().to_string(), "detail": detail }] }),
            ),
            ApiError::Validation(errs) => {
                let list: Vec<Value> = errs
                    .into_iter()
                    .map(|e| json!({ "code": "ValidationException", "status": "422", "detail": e.detail, "meta": { "source_field": e.field, "rule": e.rule } }))
                    .collect();
                (StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": list }))
            }
            ApiError::Internal(e) => {
                let id = uuid::Uuid::new_v4();
                tracing::error!(error = ?e, request_id = %id, "internal error");
                // Pterodactyl's production body: the exception's class name, no
                // details. The request id only goes to the log and a header.
                let code = if e.chain().any(|c| c.is::<sqlx::Error>()) {
                    "QueryException"
                } else {
                    "ErrorException"
                };
                let mut resp = (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    axum::Json(json!({ "errors": [{ "code": code, "status": "500", "detail": "An unexpected error was encountered while processing this request, please try again." }] })),
                )
                    .into_response();
                if let Ok(v) = axum::http::HeaderValue::from_str(&id.to_string()) {
                    resp.headers_mut().insert("x-request-id", v);
                }
                return resp;
            }
        };
        (status, axum::Json(body)).into_response()
    }
}

/// Small validation helper collecting Laravel-style messages.
#[derive(Default)]
pub struct Validator {
    pub errors: Vec<FieldError>,
}

impl Validator {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn add(&mut self, field: &str, rule: &str, detail: impl Into<String>) {
        if !self.errors.iter().any(|e| e.field == field) {
            self.errors.push(FieldError {
                field: field.into(),
                rule: rule.into(),
                detail: detail.into(),
            });
        }
    }
    fn label(field: &str) -> String {
        field.rsplit('.').next().unwrap_or(field).replace('_', " ")
    }
    /// `required`: present, not null, not empty string.
    pub fn required(&mut self, body: &Value, field: &str) -> bool {
        let v = lookup(body, field);
        let ok = match v {
            None | Some(Value::Null) => false,
            Some(Value::String(s)) => !s.trim().is_empty(),
            Some(Value::Array(a)) => !a.is_empty(),
            _ => true,
        };
        if !ok {
            self.add(
                field,
                "required",
                format!("The {} field is required.", Self::label(field)),
            );
        }
        ok
    }
    #[allow(dead_code)]
    pub fn string_max(&mut self, body: &Value, field: &str, max: usize) {
        if let Some(v) = lookup(body, field) {
            match v {
                Value::Null => {}
                Value::String(s) if s.chars().count() <= max => {}
                Value::String(_) => self.add(
                    field,
                    "max",
                    format!(
                        "The {} may not be greater than {} characters.",
                        Self::label(field),
                        max
                    ),
                ),
                _ => self.add(
                    field,
                    "string",
                    format!("The {} must be a string.", Self::label(field)),
                ),
            }
        }
    }
    #[allow(dead_code)]
    pub fn integer(&mut self, body: &Value, field: &str, min: Option<i64>, max: Option<i64>) {
        if let Some(v) = lookup(body, field) {
            if v.is_null() {
                return;
            }
            match as_i64(v) {
                None => self.add(
                    field,
                    "integer",
                    format!("The {} must be an integer.", Self::label(field)),
                ),
                Some(n) => {
                    if let Some(m) = min {
                        if n < m {
                            self.add(
                                field,
                                "min",
                                format!("The {} must be at least {}.", Self::label(field), m),
                            );
                        }
                    }
                    if let Some(m) = max {
                        if n > m {
                            self.add(
                                field,
                                "max",
                                format!(
                                    "The {} may not be greater than {}.",
                                    Self::label(field),
                                    m
                                ),
                            );
                        }
                    }
                }
            }
        }
    }
    pub fn email(&mut self, body: &Value, field: &str) {
        if let Some(Value::String(s)) = lookup(body, field) {
            let ok = s.len() <= 191
                && s.contains('@')
                && !s.starts_with('@')
                && !s.ends_with('@')
                && !s.contains(char::is_whitespace);
            if !ok {
                self.add(
                    field,
                    "email",
                    format!("The {} must be a valid email address.", Self::label(field)),
                );
            }
        }
    }
    pub fn finish(self) -> ApiResult<()> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Validation(self.errors))
        }
    }
}

pub fn lookup<'a>(body: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = body;
    for part in path.split('.') {
        cur = cur.get(part)?;
    }
    Some(cur)
}

/// Lenient integer reading: numbers, numeric strings and booleans, like PHP.
pub fn as_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(*b as i64),
        _ => None,
    }
}

/// Lenient boolean reading (`true`, `1`, `"1"`, `"true"`, `"on"`).
pub fn as_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|i| i != 0),
        Value::String(s) => match s.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => Some(true),
            "0" | "false" | "off" | "no" | "" => Some(false),
            _ => None,
        },
        Value::Null => None,
        _ => None,
    }
}

pub fn as_str(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "1".into() } else { "0".into() }),
        _ => None,
    }
}
