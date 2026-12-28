//! Shared pieces of the Application API: request bodies, ids, ACL checks,
//! spatie/laravel-query-builder style filters and sorts, and pagination.

use axum::body::Bytes;
use axum::extract::{FromRequest, Request};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value};

use crate::auth::{AppResource, Auth, ACL_READ, KEY_TYPE_ACCOUNT};
use crate::error::{ApiError, ApiResult};
use crate::fractal::ListQuery;

use super::rules::normalize_input;

/// Request input (JSON or form body), trimmed and with empty strings turned
/// into null, like Laravel's global middleware does.
pub struct Input(pub Value);

impl<S: Send + Sync> FromRequest<S> for Input {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let ctype = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let bytes = Bytes::from_request(req, state)
            .await
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let mut value = if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            json!({})
        } else if ctype.contains("application/x-www-form-urlencoded") {
            let mut m = Map::new();
            for (k, v) in url::form_urlencoded::parse(&bytes) {
                insert_form_pair(&mut m, &k, Value::String(v.into_owned()));
            }
            Value::Object(m)
        } else {
            serde_json::from_slice::<Value>(&bytes).map_err(|_| {
                ApiError::bad_request(
                    "The JSON data passed in the request appears to be malformed: Syntax error",
                )
            })?
        };
        if !value.is_object() {
            // A JSON list or scalar body has no named fields.
            value = if value.is_array() {
                array_to_object(value)
            } else {
                json!({})
            };
        }
        normalize_input(&mut value);
        Ok(Input(value))
    }
}

fn array_to_object(v: Value) -> Value {
    match v {
        Value::Array(a) => Value::Object(
            a.into_iter()
                .enumerate()
                .map(|(i, x)| (i.to_string(), x))
                .collect(),
        ),
        other => other,
    }
}

/// `a[b][]=1` style form keys into nested objects/arrays.
pub fn insert_form_pair(m: &mut Map<String, Value>, key: &str, val: Value) {
    let mut parts: Vec<String> = vec![];
    let (head, rest) = match key.find('[') {
        Some(i) => (&key[..i], &key[i..]),
        None => (key, ""),
    };
    parts.push(head.to_string());
    let mut r = rest;
    while let Some(stripped) = r.strip_prefix('[') {
        match stripped.find(']') {
            Some(end) => {
                parts.push(stripped[..end].to_string());
                r = &stripped[end + 1..];
            }
            None => break,
        }
    }
    fn put(cur: &mut Value, parts: &[String], val: Value) {
        if parts.is_empty() {
            *cur = val;
            return;
        }
        let p = &parts[0];
        if p.is_empty() {
            if !cur.is_array() {
                *cur = json!([]);
            }
            let arr = cur.as_array_mut().unwrap();
            arr.push(Value::Null);
            let last = arr.last_mut().unwrap();
            put(last, &parts[1..], val);
        } else {
            if !cur.is_object() {
                *cur = json!({});
            }
            let o = cur.as_object_mut().unwrap();
            let e = o.entry(p.clone()).or_insert(Value::Null);
            put(e, &parts[1..], val);
        }
    }
    let mut root = Value::Object(std::mem::take(m));
    put(&mut root, &parts, val);
    if let Value::Object(o) = root {
        *m = o;
    }
}

/// Query string pairs as a nested input object (for GET validation).
pub fn query_input(uri: &axum::http::Uri) -> Value {
    let mut m = Map::new();
    if let Some(q) = uri.query() {
        for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
            insert_form_pair(&mut m, &k, Value::String(v.into_owned()));
        }
    }
    let mut v = Value::Object(m);
    normalize_input(&mut v);
    v
}

/// Route ids are matched like Laravel route model binding: anything that
/// isn't an existing id is a 404.
pub fn parse_id(s: &str) -> ApiResult<u32> {
    s.parse::<u32>().map_err(|_| ApiError::not_found())
}

/// Application API access: the caller must be a root admin, then the API key's
/// ACL must allow the resource.
pub fn acl(auth: &Auth, res: AppResource, write: bool) -> ApiResult<()> {
    if !auth.is_admin() {
        return Err(ApiError::forbidden_msg(
            "This account does not have permission to access the API.",
        ));
    }
    auth.require_app(res, write)
}

/// Only the admin check (Rexactyl admin routes with no ACL resource).
pub fn admin_only(auth: &Auth) -> ApiResult<()> {
    if !auth.is_admin() {
        return Err(ApiError::forbidden_msg(
            "This account does not have permission to access the API.",
        ));
    }
    Ok(())
}

/// Whether includes of a resource are shown (Pterodactyl's transformer `authorize()`).
/// Browser sessions of admins see everything (the web UI depends on includes).
pub fn can(auth: &Auth, res: AppResource) -> bool {
    match auth.api_key() {
        None => auth.is_admin(),
        Some(k) if k.key_type == KEY_TYPE_ACCOUNT => auth.is_admin(),
        Some(k) => {
            let bits = match res {
                AppResource::Servers => k.r_servers,
                AppResource::Nodes => k.r_nodes,
                AppResource::Allocations => k.r_allocations,
                AppResource::Users => k.r_users,
                AppResource::Locations => k.r_locations,
                AppResource::Nests => k.r_nests,
                AppResource::Eggs => k.r_eggs,
                AppResource::DatabaseHosts => k.r_database_hosts,
                AppResource::ServerDatabases => k.r_server_databases,
            };
            bits & ACL_READ == ACL_READ
        }
    }
}

pub fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

pub fn created(v: Value) -> Response {
    (StatusCode::CREATED, axum::Json(v)).into_response()
}

pub fn ok(v: Value) -> Response {
    axum::Json(v).into_response()
}

/// Page and per-page like Laravel's paginator: `per_page=0` falls back to 15,
/// garbage and negatives are errors (Pterodactyl returns a 500 for both).
pub fn page_params(q: &ListQuery) -> ApiResult<(u64, u64)> {
    let per_page = match q.get("per_page") {
        None => 50,
        Some(s) if s.trim().is_empty() => 50,
        Some(s) => {
            let t = s.trim();
            let int_part: String = t
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            let n: i64 = match int_part.parse() {
                Ok(n) if !int_part.is_empty() => n,
                _ => {
                    return Err(ApiError::Internal(anyhow::anyhow!(
                        "invalid per_page value"
                    )))
                }
            };
            if n < 0 {
                return Err(ApiError::Internal(anyhow::anyhow!(
                    "negative per_page value"
                )));
            }
            if n == 0 {
                15
            } else {
                n as u64
            }
        }
    };
    let page = q
        .get("page")
        .and_then(|p| p.trim().parse::<i64>().ok())
        .filter(|p| *p >= 1)
        .unwrap_or(1) as u64;
    Ok((page, per_page))
}

/// Pagination envelope with Laravel's links (only `page` is kept in them).
pub fn paginate(data: Vec<Value>, total: u64, page: u64, per_page: u64, base_url: &str) -> Value {
    let total_pages = total.div_ceil(per_page.max(1)).max(1);
    let mut links = Map::new();
    if page > 1 {
        links.insert(
            "previous".into(),
            json!(format!("{base_url}?page={}", page - 1)),
        );
    }
    if page < total_pages {
        links.insert(
            "next".into(),
            json!(format!("{base_url}?page={}", page + 1)),
        );
    }
    let count = data.len();
    json!({
        "object": "list",
        "data": data,
        "meta": { "pagination": {
            "total": total, "count": count, "per_page": per_page, "current_page": page, "total_pages": total_pages, "links": links,
        }}
    })
}

#[derive(Clone, Copy)]
pub enum FilterKind {
    /// `LOWER(col) LIKE %value%`
    Partial,
    /// `col = value` (or `IN` for comma lists)
    Exact,
    /// `server_id` on allocations: a number, otherwise `IS NULL`.
    ServerId,
}

pub struct ListSpec {
    pub filters: &'static [(&'static str, &'static str, FilterKind)],
    pub sorts: &'static [(&'static str, &'static str)],
}

/// WHERE fragment (starting with " AND ...") and binds for `filter[...]`.
pub fn filters_sql(q: &ListQuery, spec: &ListSpec) -> ApiResult<(String, Vec<String>)> {
    let mut unknown: Vec<&str> = q
        .filters
        .keys()
        .map(|k| k.as_str())
        .filter(|k| !spec.filters.iter().any(|(n, _, _)| n == k))
        .collect();
    if !unknown.is_empty() {
        unknown.sort();
        let allowed = spec
            .filters
            .iter()
            .map(|(n, _, _)| *n)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "InvalidFilterQuery",
            format!(
                "Requested filter(s) `{}` are not allowed. Allowed filter(s) are `{allowed}`.",
                unknown.join(", ")
            ),
        ));
    }
    let mut sql = String::new();
    let mut binds = vec![];
    for (name, col, kind) in spec.filters {
        let Some(raw) = q.filter(name) else { continue };
        let values: Vec<String> = raw.split(',').map(|s| s.to_string()).collect();
        match kind {
            FilterKind::Partial => {
                let vals: Vec<&String> = values.iter().filter(|v| !v.is_empty()).collect();
                if vals.is_empty() {
                    continue;
                }
                let parts: Vec<String> = vals
                    .iter()
                    .map(|_| format!("LOWER({col}) LIKE ?"))
                    .collect();
                sql.push_str(&format!(" AND ({})", parts.join(" OR ")));
                for v in vals {
                    let esc = v
                        .to_lowercase()
                        .replace('\\', "\\\\")
                        .replace('_', "\\_")
                        .replace('%', "\\%");
                    binds.push(format!("%{esc}%"));
                }
            }
            FilterKind::Exact => {
                if values.len() == 1 {
                    sql.push_str(&format!(" AND {col} = ?"));
                } else {
                    sql.push_str(&format!(
                        " AND {col} IN ({})",
                        vec!["?"; values.len()].join(", ")
                    ));
                }
                binds.extend(values);
            }
            FilterKind::ServerId => {
                if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
                    sql.push_str(&format!(" AND {col} = ?"));
                    binds.push(raw.to_string());
                } else {
                    sql.push_str(&format!(" AND {col} IS NULL"));
                }
            }
        }
    }
    Ok((sql, binds))
}

/// ORDER BY clause for `sort=a,-b`.
pub fn sort_sql(q: &ListQuery, spec: &ListSpec, default: &str) -> ApiResult<String> {
    let Some(raw) = q.sort.as_deref().filter(|s| !s.is_empty()) else {
        return Ok(format!(" ORDER BY {default}"));
    };
    let mut parts = vec![];
    let mut unknown = vec![];
    for s in raw.split(',') {
        let (name, dir) = match s.strip_prefix('-') {
            Some(n) => (n, "DESC"),
            None => (s, "ASC"),
        };
        match spec.sorts.iter().find(|(n, _)| *n == name) {
            Some((_, col)) => parts.push(format!("{col} {dir}")),
            None => unknown.push(name.to_string()),
        }
    }
    if !unknown.is_empty() {
        let allowed = spec
            .sorts
            .iter()
            .map(|(n, _)| *n)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "InvalidSortQuery",
            format!(
                "Requested sort(s) `{}` is not allowed. Allowed sort(s) are `{allowed}`.",
                unknown.join(", ")
            ),
        ));
    }
    Ok(format!(" ORDER BY {}", parts.join(", ")))
}

/// Comma separated `?` placeholders.
pub fn placeholders(n: usize) -> String {
    vec!["?"; n.max(1)].join(", ")
}

/// Bind a list of values to a query built with [`placeholders`].
#[macro_export]
macro_rules! bind_all {
    ($q:expr, $vals:expr) => {{
        let mut q = $q;
        for v in $vals {
            q = q.bind(v);
        }
        q
    }};
}

/// Error used by Pterodactyl's `DisplayException` subclasses (400).
pub fn display_err(code: &'static str, msg: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, code, msg)
}

/// Daemon errors as Pterodactyl reports them: no connection is a 504.
pub fn daemon_error(e: ApiError) -> ApiError {
    match e {
        ApiError::Http { status, code: "DaemonConnectionException", detail } if status == StatusCode::BAD_GATEWAY && detail.starts_with("Could not establish") => {
            ApiError::new(StatusCode::GATEWAY_TIMEOUT, "DaemonConnectionException", detail)
        }
        ApiError::Http { status, code: "DaemonConnectionException", detail } if status.is_client_error() => {
            ApiError::new(status, "DaemonConnectionException", format!("An error occurred on the remote host: {detail}. (request id: <nil>)"))
        }
        ApiError::Http { status, code: "DaemonConnectionException", detail } if detail.starts_with("There was an error while communicating with the daemon") => ApiError::new(
            status,
            "DaemonConnectionException",
            "There was an error while communicating with the machine running this server. This error has been logged, please try again. (code: 500) (request_id: <nil>)",
        ),
        other => other,
    }
}

/// Requested includes: Laravel's `$request->input('include')` reads the body
/// first, then the query string.
pub fn includes(q: &ListQuery, body: &Value) -> Vec<String> {
    match body.get("include") {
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
        _ => q.include.clone(),
    }
}
