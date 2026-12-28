//! Fractal-style response helpers matching Pterodactyl's JSON shapes.

use std::collections::HashMap;

use axum::extract::{FromRequestParts, Query};
use axum::http::request::Parts;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Map, Value};

use crate::error::ApiError;

/// ATOM timestamp in the panel's timezone (`2026-12-28T13:40:56+00:00` with the
/// default UTC), or null.
pub fn ts(t: &Option<DateTime<Utc>>) -> Value {
    match t {
        Some(t) => Value::String(atom(t)),
        None => Value::Null,
    }
}

pub fn atom(t: &DateTime<Utc>) -> String {
    t.with_timezone(&crate::tz::get())
        .to_rfc3339_opts(SecondsFormat::Secs, false)
}

/// ISO-8601 with microseconds, like Laravel's default JSON date cast
/// (`2026-12-28T13:40:56.000000Z`), used in a few client responses.
pub fn iso_micro(t: &DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
}

pub fn item(object: &str, attributes: Value) -> Value {
    json!({ "object": object, "attributes": attributes })
}

pub fn list(data: Vec<Value>) -> Value {
    json!({ "object": "list", "data": data })
}

/// Parsed common query parameters: `include`, `page`, `per_page`, `filter[..]`, `sort`.
#[derive(Debug, Clone, Default)]
pub struct ListQuery {
    pub include: Vec<String>,
    pub page: u64,
    pub per_page: u64,
    pub filters: HashMap<String, String>,
    pub sort: Option<String>,
    pub raw: HashMap<String, String>,
}

impl ListQuery {
    #[allow(dead_code)]
    pub fn includes(&self, name: &str) -> bool {
        self.include.iter().any(|i| i == name)
    }
    pub fn filter(&self, name: &str) -> Option<&str> {
        self.filters
            .get(name)
            .map(|s| s.as_str())
            .filter(|s| !s.is_empty())
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        self.raw.get(name).map(|s| s.as_str())
    }
    #[allow(dead_code)]
    pub fn offset(&self) -> u64 {
        (self.page.saturating_sub(1)) * self.per_page
    }
    /// Sort column and direction from `sort=field` / `sort=-field`, limited to `allowed`.
    #[allow(dead_code)]
    pub fn sort_by(&self, allowed: &[&str]) -> Option<(String, &'static str)> {
        let s = self.sort.as_deref()?;
        let (field, dir) = match s.strip_prefix('-') {
            Some(f) => (f, "DESC"),
            None => (s, "ASC"),
        };
        allowed.contains(&field).then(|| (field.to_string(), dir))
    }
    /// Reject includes that aren't allowed for the resource, like Fractal does.
    #[allow(dead_code)]
    pub fn check_includes(&self, allowed: &[&str]) -> Result<(), ApiError> {
        for inc in &self.include {
            let top = inc.split('.').next().unwrap_or(inc);
            if !allowed.contains(&top) {
                return Err(ApiError::bad_request(format!(
                    "Trying to request include \"{inc}\" which is not available on this resource. Available includes are: {}",
                    allowed.join(", ")
                )));
            }
        }
        Ok(())
    }
}

impl<S: Send + Sync> FromRequestParts<S> for ListQuery {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let Query(pairs): Query<Vec<(String, String)>> =
            Query::try_from_uri(&parts.uri).unwrap_or(Query(vec![]));
        let mut q = ListQuery {
            page: 1,
            per_page: 50,
            ..Default::default()
        };
        for (k, v) in pairs {
            if let Some(f) = k.strip_prefix("filter[").and_then(|r| r.strip_suffix(']')) {
                q.filters.insert(f.to_string(), v.clone());
            }
            match k.as_str() {
                "include" => {
                    q.include = v
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                }
                "page" => q.page = v.parse().unwrap_or(1).max(1),
                "per_page" => q.per_page = v.parse().unwrap_or(50),
                "sort" => q.sort = Some(v.clone()),
                _ => {}
            }
            q.raw.insert(k, v);
        }
        if q.per_page == 0 {
            q.per_page = 50;
        }
        Ok(q)
    }
}

/// Wrap a page of items with Pterodactyl's pagination meta.
#[allow(dead_code)]
pub fn paginated(data: Vec<Value>, total: u64, q: &ListQuery, base_url: &str) -> Value {
    let per_page = q.per_page.max(1);
    let total_pages = total.div_ceil(per_page).max(1);
    let mut links = Map::new();
    // Pterodactyl's links carry only the page number.
    let mk = |page: u64| format!("{base_url}?page={page}");
    if q.page > 1 {
        links.insert("previous".into(), Value::String(mk(q.page - 1)));
    }
    if q.page < total_pages {
        links.insert("next".into(), Value::String(mk(q.page + 1)));
    }
    json!({
        "object": "list",
        "data": data.clone(),
        "meta": { "pagination": {
            "total": total,
            "count": data.len(),
            "per_page": per_page,
            "current_page": q.page,
            "total_pages": total_pages,
            "links": Value::Object(links),
        }}
    })
}

/// Attach `relationships.{name}` to a fractal item.
#[allow(dead_code)]
pub fn with_relationship(mut it: Value, name: &str, rel: Value) -> Value {
    if let Some(attrs) = it.get_mut("attributes").and_then(|a| a.as_object_mut()) {
        let rels = attrs.entry("relationships").or_insert_with(|| json!({}));
        if let Some(r) = rels.as_object_mut() {
            r.insert(name.to_string(), rel);
        }
    }
    it
}

/// A null relationship in Pterodactyl's format.
pub fn null_resource() -> Value {
    json!({ "object": "null_resource", "attributes": null })
}
