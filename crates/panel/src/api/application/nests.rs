//! `/api/application/nests`, eggs and (Ribbon) egg/variable management.

use axum::extract::{Path, State};
use axum::response::Response;
use serde_json::{json, Value};

use super::common::*;
use super::rules::{unknown_rule, Rule, Validation};
use super::transform::{egg_variable_attrs, list_rel, one, render_eggs, render_nests, Inc};
use crate::auth::{AppResource, Auth};
use crate::error::{as_bool, ApiError, ApiResult};
use crate::fractal::{item, ListQuery};
use crate::models::{Egg, EggVariable, Nest};
use crate::state::AppState;

pub const RESERVED_ENV_NAMES: &[&str] = &[
    "SERVER_MEMORY",
    "SERVER_IP",
    "SERVER_PORT",
    "ENV",
    "HOME",
    "USER",
    "STARTUP",
    "SERVER_UUID",
    "UUID",
];

async fn find_nest(st: &AppState, id: &str) -> ApiResult<Nest> {
    let id = parse_id(id)?;
    sqlx::query_as::<_, Nest>("SELECT * FROM nests WHERE id = ?")
        .bind(id)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(ApiError::not_found)
}

async fn find_egg(st: &AppState, nest: &Nest, id: &str) -> ApiResult<Egg> {
    let id = parse_id(id)?;
    sqlx::query_as::<_, Egg>("SELECT * FROM eggs WHERE id = ? AND nest_id = ?")
        .bind(id)
        .bind(nest.id)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn index(State(st): State<AppState>, auth: Auth, q: ListQuery) -> ApiResult<Response> {
    acl(&auth, AppResource::Nests, false)?;
    let (page, per_page) = page_params(&q)?;
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM nests")
        .fetch_one(&st.db)
        .await?;
    let rows: Vec<Nest> = sqlx::query_as(&format!(
        "SELECT * FROM nests ORDER BY id LIMIT {per_page} OFFSET {}",
        (page - 1) * per_page
    ))
    .fetch_all(&st.db)
    .await?;
    let data = render_nests(&st, &auth, rows, Inc::new(&q.include)).await?;
    Ok(ok(paginate(
        data,
        total as u64,
        page,
        per_page,
        &st.url("/api/application/nests"),
    )))
}

pub async fn view(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    acl(&auth, AppResource::Nests, false)?;
    Ok(ok(one(render_nests(
        &st,
        &auth,
        vec![nest],
        Inc::new(&q.include),
    ))
    .await?))
}

pub async fn eggs(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    acl(&auth, AppResource::Eggs, false)?;
    let rows: Vec<Egg> = sqlx::query_as("SELECT * FROM eggs WHERE nest_id = ? ORDER BY id")
        .bind(nest.id)
        .fetch_all(&st.db)
        .await?;
    Ok(ok(list_rel(
        render_eggs(&st, &auth, rows, Inc::new(&q.include)).await?,
    )))
}

pub async fn egg(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path((id, egg)): Path<(String, String)>,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    let egg = find_egg(&st, &nest, &egg).await?;
    acl(&auth, AppResource::Eggs, false)?;
    Ok(ok(one(render_eggs(
        &st,
        &auth,
        vec![egg],
        Inc::new(&q.include),
    ))
    .await?))
}

// ---------- Ribbon: nest management ----------

fn author(st: &AppState) -> String {
    st.config
        .raw
        .get("APP_SERVICE_AUTHOR")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown@unknown.com".into())
}

pub async fn store(
    State(st): State<AppState>,
    auth: Auth,
    Input(body): Input,
) -> ApiResult<Response> {
    acl(&auth, AppResource::Nests, true)?;
    Validation::new(&body)
        .rules("name", "required|string|min:1|max:191")
        .rules("description", "string|nullable")
        .run(&st.db)
        .await?;
    let res = sqlx::query("INSERT INTO nests (uuid, author, name, description, created_at, updated_at) VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(author(&st))
        .bind(body["name"].as_str())
        .bind(body.get("description").and_then(|v| v.as_str()))
        .execute(&st.db)
        .await?;
    let nest = find_nest(&st, &res.last_insert_id().to_string()).await?;
    Ok(created(
        one(render_nests(&st, &auth, vec![nest], Inc::none())).await?,
    ))
}

pub async fn update(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    acl(&auth, AppResource::Nests, true)?;
    Validation::new(&body)
        .rules("name", "required|string|min:1|max:191")
        .rules("description", "string|nullable")
        .run(&st.db)
        .await?;
    let desc = if body.get("description").is_some() {
        body["description"].as_str().map(String::from)
    } else {
        nest.description.clone()
    };
    sqlx::query(
        "UPDATE nests SET name = ?, description = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?",
    )
    .bind(body["name"].as_str())
    .bind(desc)
    .bind(nest.id)
    .execute(&st.db)
    .await?;
    let nest = find_nest(&st, &id).await?;
    Ok(ok(
        one(render_nests(&st, &auth, vec![nest], Inc::none())).await?
    ))
}

pub async fn delete(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    acl(&auth, AppResource::Nests, true)?;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM servers WHERE nest_id = ?")
        .bind(nest.id)
        .fetch_one(&st.db)
        .await?;
    if n > 0 {
        return Err(display_err(
            "HasActiveServersException",
            "A Nest with active servers attached to it cannot be deleted from the Panel.",
        ));
    }
    sqlx::query("DELETE FROM nests WHERE id = ?")
        .bind(nest.id)
        .execute(&st.db)
        .await?;
    Ok(no_content())
}

// ---------- Ribbon: egg management ----------

fn as_json_text(v: Option<&Value>) -> Option<Option<String>> {
    match v {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) => Some(Some(s.clone())),
        Some(other) => Some(Some(serde_json::to_string(other).unwrap_or_default())),
    }
}

fn egg_validation(body: &Value, creating: bool) -> Validation<'_> {
    let req = if creating {
        "required"
    } else {
        "sometimes|required"
    };
    let exists_egg = || Rule::Exists {
        table: "eggs",
        column: "id".into(),
        extra: None,
    };
    let mut v = Validation::new(body)
        .rules("name", &format!("{req}|string|max:191"))
        .rules("description", "nullable|string")
        .rules("docker_images", &format!("{req}|array|min:1"))
        .rules(
            "docker_images.*",
            r"required|string|max:191|regex:/^[\w#\.\/\- ]*\|?~?[\w\.\/\-:@ ]*$/",
        )
        .rules("startup", &format!("{req}|string"))
        .rules("features", "nullable|array")
        .rules("force_outgoing_ip", "sometimes|boolean")
        .rules("update_url", "sometimes|nullable|string")
        .rules("config", "sometimes|array")
        .rule_list(
            "config.extends",
            vec![
                "sometimes".into(),
                "nullable".into(),
                "integer".into(),
                exists_egg(),
            ],
        )
        .rules("config.stop", "sometimes|nullable|string|max:191")
        .rules("config.file_denylist", "sometimes|nullable|array")
        .rules("config.file_denylist.*", "string")
        .rules("script", "sometimes|array")
        .rules("script.privileged", "sometimes|boolean")
        .rules("script.install", "sometimes|nullable|string")
        .rules("script.entry", "sometimes|nullable|string|max:191")
        .rules("script.container", "sometimes|nullable|string|max:191")
        .rule_list(
            "script.extends",
            vec![
                "sometimes".into(),
                "nullable".into(),
                "integer".into(),
                exists_egg(),
            ],
        );
    for k in ["files", "startup", "logs"] {
        v = v.rule_list(
            &format!("config.{k}"),
            vec![Rule::Custom {
                name: "json",
                check: Box::new(|x: &Value| match x {
                    Value::String(s) => serde_json::from_str::<Value>(s).is_ok(),
                    _ => true,
                }),
                message: "The :attribute must be a valid JSON string.".into(),
            }],
        );
    }
    v
}

/// Columns to set from an egg body (only the fields present).
fn egg_columns(body: &Value) -> Vec<(&'static str, Value)> {
    let mut cols: Vec<(&'static str, Value)> = vec![];
    let s = |v: &Value| v.as_str().map(String::from);
    if let Some(v) = body.get("name") {
        cols.push(("name", json!(s(v))));
    }
    if let Some(v) = body.get("description") {
        cols.push(("description", json!(s(v))));
    }
    if let Some(v) = body.get("docker_images") {
        cols.push((
            "docker_images",
            json!(serde_json::to_string(v).unwrap_or_default()),
        ));
    }
    if let Some(v) = body.get("startup") {
        cols.push(("startup", json!(s(v))));
    }
    if let Some(v) = body.get("features") {
        cols.push((
            "features",
            if v.is_null() {
                Value::Null
            } else {
                json!(serde_json::to_string(v).unwrap_or_default())
            },
        ));
    }
    if let Some(v) = body.get("force_outgoing_ip") {
        cols.push((
            "force_outgoing_ip",
            json!(as_bool(v).unwrap_or(false) as u8),
        ));
    }
    if let Some(v) = body.get("update_url") {
        cols.push(("update_url", json!(s(v))));
    }
    if let Some(c) = body.get("config").and_then(|c| c.as_object()) {
        for (key, col) in [
            ("files", "config_files"),
            ("startup", "config_startup"),
            ("logs", "config_logs"),
        ] {
            if let Some(t) = as_json_text(c.get(key)) {
                cols.push((col, json!(t)));
            }
        }
        if let Some(v) = c.get("stop") {
            cols.push(("config_stop", json!(s(v))));
        }
        if let Some(v) = c.get("file_denylist") {
            let list: Vec<Value> = v.as_array().cloned().unwrap_or_default();
            cols.push((
                "file_denylist",
                json!(serde_json::to_string(&list).unwrap()),
            ));
        }
        if let Some(v) = c.get("extends") {
            cols.push(("config_from", json!(crate::error::as_i64(v))));
        }
    }
    if let Some(c) = body.get("script").and_then(|c| c.as_object()) {
        if let Some(v) = c.get("privileged") {
            cols.push((
                "script_is_privileged",
                json!(as_bool(v).unwrap_or(true) as u8),
            ));
        }
        if let Some(v) = c.get("install") {
            cols.push(("script_install", json!(s(v))));
        }
        if let Some(v) = c.get("entry") {
            cols.push(("script_entry", json!(s(v).unwrap_or_else(|| "ash".into()))));
        }
        if let Some(v) = c.get("container") {
            cols.push((
                "script_container",
                json!(s(v).unwrap_or_else(|| "alpine:3.4".into())),
            ));
        }
        if let Some(v) = c.get("extends") {
            cols.push(("copy_script_from", json!(crate::error::as_i64(v))));
        }
    }
    cols
}

/// `config_from` must be an egg in the same nest; `copy_script_from` must be
/// one in the same nest that doesn't copy its script itself.
async fn check_parents(
    st: &AppState,
    nest_id: u32,
    self_id: Option<u32>,
    cols: &[(&'static str, Value)],
) -> ApiResult<()> {
    for (c, v) in cols {
        let Some(pid) = v.as_i64() else { continue };
        if Some(pid as u32) == self_id {
            return Err(display_err("NoParentConfigurationFoundException", "The \"Copy Settings From\" directive for this Egg must be a child option for the selected Nest."));
        }
        if *c == "config_from" {
            let n: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM eggs WHERE nest_id = ? AND id = ?")
                    .bind(nest_id)
                    .bind(pid)
                    .fetch_one(&st.db)
                    .await?;
            if n != 1 {
                return Err(display_err("NoParentConfigurationFoundException", "The \"Copy Settings From\" directive for this Egg must be a child option for the selected Nest."));
            }
        }
        if *c == "copy_script_from" {
            let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM eggs WHERE nest_id = ? AND id = ? AND copy_script_from IS NULL").bind(nest_id).bind(pid).fetch_one(&st.db).await?;
            if n != 1 {
                return Err(display_err("InvalidCopyFromException", "The Egg selected for copying a script from either does not exist, or is copying a script itself."));
            }
        }
    }
    Ok(())
}

fn bind_cols<'q>(
    mut q: sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments>,
    cols: &'q [(&'static str, Value)],
) -> sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments> {
    for (_, v) in cols {
        q = match v {
            Value::Null => q.bind(Option::<String>::None),
            Value::Number(n) => q.bind(n.as_i64()),
            Value::String(s) => q.bind(s.as_str()),
            other => q.bind(other.to_string()),
        };
    }
    q
}

pub async fn egg_store(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    acl(&auth, AppResource::Eggs, true)?;
    egg_validation(&body, true).run(&st.db).await?;
    let mut cols = egg_columns(&body);
    check_parents(&st, nest.id, None, &cols).await?;
    let has = |c: &str, cols: &[(&str, Value)]| cols.iter().any(|(k, _)| *k == c);
    if !has("config_stop", &cols) && !has("config_from", &cols) {
        cols.push(("config_stop", json!("stop")));
    }
    for (c, def) in [("script_container", "alpine:3.4"), ("script_entry", "ash")] {
        if !has(c, &cols) {
            cols.push((c, json!(def)));
        }
    }
    if !has("file_denylist", &cols) {
        cols.push(("file_denylist", json!("[]")));
    }
    if !has("script_is_privileged", &cols) {
        cols.push(("script_is_privileged", json!(1)));
    }
    cols.push(("uuid", json!(uuid::Uuid::new_v4().to_string())));
    cols.push(("author", json!(author(&st))));
    cols.push(("nest_id", json!(nest.id)));
    let names: Vec<String> = cols.iter().map(|(c, _)| format!("`{c}`")).collect();
    let sql = format!("INSERT INTO eggs ({}, created_at, updated_at) VALUES ({}, UTC_TIMESTAMP(), UTC_TIMESTAMP())", names.join(", "), placeholders(cols.len()));
    let res = bind_cols(sqlx::query(&sql), &cols).execute(&st.db).await?;
    let egg = find_egg(&st, &nest, &res.last_insert_id().to_string()).await?;
    Ok(created(
        one(render_eggs(
            &st,
            &auth,
            vec![egg],
            Inc::new(&includes(&q, &body)),
        ))
        .await?,
    ))
}

pub async fn egg_update(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path((id, egg)): Path<(String, String)>,
    Input(body): Input,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    let egg = find_egg(&st, &nest, &egg).await?;
    acl(&auth, AppResource::Eggs, true)?;
    egg_validation(&body, false).run(&st.db).await?;
    let cols = egg_columns(&body);
    check_parents(&st, nest.id, Some(egg.id), &cols).await?;
    if !cols.is_empty() {
        let sets: Vec<String> = cols.iter().map(|(c, _)| format!("`{c}` = ?")).collect();
        let sql = format!(
            "UPDATE eggs SET {}, updated_at = UTC_TIMESTAMP() WHERE id = ?",
            sets.join(", ")
        );
        bind_cols(sqlx::query(&sql), &cols)
            .bind(egg.id)
            .execute(&st.db)
            .await?;
    }
    let egg = find_egg(&st, &nest, &egg.id.to_string()).await?;
    Ok(ok(one(render_eggs(
        &st,
        &auth,
        vec![egg],
        Inc::new(&includes(&q, &body)),
    ))
    .await?))
}

pub async fn egg_delete(
    State(st): State<AppState>,
    auth: Auth,
    Path((id, egg)): Path<(String, String)>,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    let egg = find_egg(&st, &nest, &egg).await?;
    acl(&auth, AppResource::Eggs, true)?;
    let servers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM servers WHERE egg_id = ?")
        .bind(egg.id)
        .fetch_one(&st.db)
        .await?;
    if servers > 0 {
        return Err(display_err(
            "HasActiveServersException",
            "An Egg with active servers attached to it cannot be deleted from the Panel.",
        ));
    }
    let children: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM eggs WHERE config_from = ?")
        .bind(egg.id)
        .fetch_one(&st.db)
        .await?;
    if children > 0 {
        return Err(display_err("HasChildrenException", "This Egg is a parent to one or more other Eggs. Please delete those Eggs before deleting this Egg."));
    }
    sqlx::query("DELETE FROM eggs WHERE id = ?")
        .bind(egg.id)
        .execute(&st.db)
        .await?;
    Ok(no_content())
}

pub async fn egg_import(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
    raw: axum::body::Bytes,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    acl(&auth, AppResource::Eggs, true)?;
    // The body is the export file itself, taken as is (no trimming).
    let body: Value = serde_json::from_slice(&raw).map_err(|e| {
        display_err(
            "BadJsonFormatException",
            format!("There was an error while attempting to parse the JSON file: {e}."),
        )
    })?;
    let parsed = crate::services::eggs::parse_export(&body)
        .map_err(|e| display_err("InvalidFileUploadException", e.to_string()))?;
    let mut conn = st.db.acquire().await?;
    let egg_id = crate::services::eggs::import(&mut conn, nest.id, &parsed).await?;
    drop(conn);
    let egg = find_egg(&st, &nest, &egg_id.to_string()).await?;
    Ok(created(
        one(render_eggs(&st, &auth, vec![egg], Inc::new(&q.include))).await?,
    ))
}

/// Ribbon: the eggs that come with the panel.
pub async fn library(State(st): State<AppState>, auth: Auth) -> ApiResult<Response> {
    acl(&auth, AppResource::Eggs, false)?;
    let library = crate::services::eggs::library()?;
    let have = crate::services::eggs::installed(&st.db, &library).await?;
    let data: Vec<Value> = library
        .iter()
        .map(|e| {
            json!({
                "key": e.key, "nest": e.nest, "name": e.name(), "author": e.author(),
                "description": e.egg.get("description"), "installed": have.contains(&e.key),
            })
        })
        .collect();
    Ok(ok(json!({ "data": data })))
}

/// Ribbon: add bundled eggs by key; ones the panel already has are skipped.
pub async fn library_add(
    State(st): State<AppState>,
    auth: Auth,
    Input(body): Input,
) -> ApiResult<Response> {
    acl(&auth, AppResource::Nests, true)?;
    acl(&auth, AppResource::Eggs, true)?;
    Validation::new(&body)
        .rules("eggs", "required|array")
        .rules("eggs.*", "string")
        .run(&st.db)
        .await?;
    let keys: Vec<String> = body["eggs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    let added = crate::services::eggs::add_from_library(&st.db, &keys, &author(&st)).await?;
    Ok(ok(json!({ "added": added })))
}

pub async fn egg_export(
    State(st): State<AppState>,
    auth: Auth,
    Path((id, egg)): Path<(String, String)>,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    let egg = find_egg(&st, &nest, &egg).await?;
    acl(&auth, AppResource::Eggs, false)?;
    Ok(ok(crate::services::eggs::export(&st.db, &egg).await?))
}

// ---------- Ribbon: egg variables ----------

fn variable_validation(body: &Value, creating: bool) -> Validation<'_> {
    let req = if creating {
        "required"
    } else {
        "sometimes|required"
    };
    Validation::new(body)
        .rules("name", &format!("{req}|string|min:1|max:191"))
        .rules("description", "sometimes|nullable|string")
        .rules(
            "env_variable",
            &format!(
                "{req}|regex:/^[\\w]{{1,191}}$/|notIn:{}",
                RESERVED_ENV_NAMES.join(",")
            ),
        )
        .rules("default_value", "nullable")
        .rules("user_viewable", "sometimes|boolean")
        .rules("user_editable", "sometimes|boolean")
        .rules("options", "sometimes|array")
        .rules("rules", &format!("bail|{req}|string"))
}

async fn find_variable(st: &AppState, egg: &Egg, id: &str) -> ApiResult<EggVariable> {
    let id = parse_id(id)?;
    sqlx::query_as("SELECT * FROM egg_variables WHERE id = ? AND egg_id = ?")
        .bind(id)
        .bind(egg.id)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(ApiError::not_found)
}

fn check_variable(body: &Value, env_conflict: bool) -> ApiResult<()> {
    if let Some(env) = body.get("env_variable").and_then(|v| v.as_str()) {
        if RESERVED_ENV_NAMES.contains(&env.to_uppercase().as_str()) {
            return Err(display_err(
                "ReservedVariableNameException",
                format!("Cannot use the protected name {env} for this environment variable."),
            ));
        }
        if env_conflict {
            return Err(display_err(
                "DisplayException",
                format!("The environment variable {env} must be unique to this Egg."),
            ));
        }
    }
    if let Some(rules) = body.get("rules").and_then(|v| v.as_str()) {
        if let Some(bad) = unknown_rule(rules) {
            return Err(display_err(
                "BadValidationRuleException",
                format!("The validation rule \"{bad}\" is not a valid rule for this application."),
            ));
        }
    }
    Ok(())
}

fn options_flag(body: &Value, key: &str) -> Option<bool> {
    if let Some(v) = body.get(key) {
        return as_bool(v);
    }
    body.get("options")
        .and_then(|o| o.as_array())
        .map(|a| a.iter().any(|x| x.as_str() == Some(key)))
}

pub async fn variable_store(
    State(st): State<AppState>,
    auth: Auth,
    Path((id, egg)): Path<(String, String)>,
    Input(body): Input,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    let egg = find_egg(&st, &nest, &egg).await?;
    acl(&auth, AppResource::Eggs, true)?;
    variable_validation(&body, true).run(&st.db).await?;
    let env = body["env_variable"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let dup: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM egg_variables WHERE egg_id = ? AND env_variable = ?",
    )
    .bind(egg.id)
    .bind(&env)
    .fetch_one(&st.db)
    .await?;
    check_variable(&body, dup > 0)?;
    let res = sqlx::query(
        "INSERT INTO egg_variables (egg_id, name, description, env_variable, default_value, user_viewable, user_editable, rules, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(egg.id)
    .bind(body["name"].as_str().unwrap_or_default())
    .bind(body.get("description").and_then(|v| v.as_str()).unwrap_or_default())
    .bind(&env)
    .bind(body.get("default_value").and_then(crate::error::as_str).unwrap_or_default())
    .bind(options_flag(&body, "user_viewable").unwrap_or(false) as u8)
    .bind(options_flag(&body, "user_editable").unwrap_or(false) as u8)
    .bind(body["rules"].as_str().unwrap_or_default())
    .execute(&st.db)
    .await?;
    let v = find_variable(&st, &egg, &res.last_insert_id().to_string()).await?;
    Ok(created(item("egg_variable", egg_variable_attrs(&v))))
}

pub async fn variable_update(
    State(st): State<AppState>,
    auth: Auth,
    Path((id, egg, var)): Path<(String, String, String)>,
    Input(body): Input,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    let egg = find_egg(&st, &nest, &egg).await?;
    let var = find_variable(&st, &egg, &var).await?;
    acl(&auth, AppResource::Eggs, true)?;
    variable_validation(&body, false).run(&st.db).await?;
    let env = body
        .get("env_variable")
        .and_then(|v| v.as_str())
        .map(String::from)
        .unwrap_or_else(|| var.env_variable.clone());
    let dup: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM egg_variables WHERE egg_id = ? AND env_variable = ? AND id <> ?",
    )
    .bind(egg.id)
    .bind(&env)
    .bind(var.id)
    .fetch_one(&st.db)
    .await?;
    check_variable(&body, dup > 0)?;
    let s = |k: &str, cur: &str| -> String {
        match body.get(k) {
            Some(v) => crate::error::as_str(v).unwrap_or_default(),
            None => cur.to_string(),
        }
    };
    sqlx::query("UPDATE egg_variables SET name = ?, description = ?, env_variable = ?, default_value = ?, user_viewable = ?, user_editable = ?, rules = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(s("name", &var.name))
        .bind(s("description", &var.description))
        .bind(&env)
        .bind(s("default_value", &var.default_value))
        .bind(options_flag(&body, "user_viewable").map(|b| b as u8).unwrap_or(var.user_viewable))
        .bind(options_flag(&body, "user_editable").map(|b| b as u8).unwrap_or(var.user_editable))
        .bind(s("rules", var.rules.as_deref().unwrap_or("")))
        .bind(var.id)
        .execute(&st.db)
        .await?;
    let v = find_variable(&st, &egg, &var.id.to_string()).await?;
    Ok(ok(item("egg_variable", egg_variable_attrs(&v))))
}

pub async fn variable_delete(
    State(st): State<AppState>,
    auth: Auth,
    Path((id, egg, var)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let nest = find_nest(&st, &id).await?;
    let egg = find_egg(&st, &nest, &egg).await?;
    let var = find_variable(&st, &egg, &var).await?;
    acl(&auth, AppResource::Eggs, true)?;
    sqlx::query("DELETE FROM egg_variables WHERE id = ?")
        .bind(var.id)
        .execute(&st.db)
        .await?;
    Ok(no_content())
}
