//! `/api/application/servers` and server databases.

use axum::extract::{OriginalUri, Path, State};
use axum::response::Response;
use serde_json::{json, Value};

use super::common::*;
use super::rules::{php_number, Rule, Validation};
use super::transform::{list_rel, one, render_databases, render_servers, transfer_attrs, Inc};
use crate::auth::{AppResource, Auth};
use crate::error::{as_bool, as_i64, ApiError, ApiResult};
use crate::fractal::{item, ListQuery};
use crate::models::{Database, DatabaseHost, Server, ServerTransfer};
use crate::services::servers as svc;
use crate::state::AppState;

const SPEC: ListSpec = ListSpec {
    filters: &[
        ("uuid", "uuid", FilterKind::Partial),
        ("uuidShort", "uuidShort", FilterKind::Partial),
        ("name", "name", FilterKind::Partial),
        ("description", "description", FilterKind::Partial),
        ("image", "image", FilterKind::Partial),
        ("external_id", "external_id", FilterKind::Partial),
    ],
    sorts: &[("id", "id"), ("uuid", "uuid")],
};

const IMAGE_RULE: &str = r"required|string|max:191|regex:/^~?[\w\.\/\-:@ ]*$/";

pub async fn find(st: &AppState, id: &str) -> ApiResult<Server> {
    svc::load(st, parse_id(id)?).await
}

pub async fn index(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    OriginalUri(uri): OriginalUri,
) -> ApiResult<Response> {
    acl(&auth, AppResource::Servers, false)?;
    let input = query_input(&uri);
    Validation::new(&input)
        .rules("search", "string|max:100")
        .run_sync()?;
    let (w, binds) = filters_sql(&q, &SPEC)?;
    let order = sort_sql(&q, &SPEC, "id")?;
    let (page, per_page) = page_params(&q)?;
    let count_sql = format!("SELECT COUNT(*) FROM servers WHERE 1=1{w}");

    let total: i64 = crate::bind_all!(sqlx::query_scalar(&count_sql), &binds)
        .fetch_one(&st.db)
        .await?;
    let sql = format!(
        "SELECT * FROM servers WHERE 1=1{w}{order} LIMIT {per_page} OFFSET {}",
        (page - 1) * per_page
    );
    let rows: Vec<Server> = crate::bind_all!(sqlx::query_as(&sql), &binds)
        .fetch_all(&st.db)
        .await?;
    let data = render_servers(&st, &auth, rows, Inc::new(&q.include)).await?;
    Ok(ok(paginate(
        data,
        total as u64,
        page,
        per_page,
        &st.url("/api/application/servers"),
    )))
}

pub async fn view(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::Servers, false)?;
    Ok(ok(one(render_servers(
        &st,
        &auth,
        vec![server],
        Inc::new(&q.include),
    ))
    .await?))
}

pub async fn external(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(ext): Path<String>,
) -> ApiResult<Response> {
    acl(&auth, AppResource::Servers, false)?;
    let server: Server = sqlx::query_as("SELECT * FROM servers WHERE external_id = ? LIMIT 1")
        .bind(&ext)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(ok(one(render_servers(
        &st,
        &auth,
        vec![server],
        Inc::new(&q.include),
    ))
    .await?))
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::String(s)) => !s.is_empty() && s != "0",
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
    }
}

fn int(v: Option<&Value>) -> Option<i64> {
    v.and_then(|x| php_number(x).map(|f| f as i64))
}

fn list_u32(v: Option<&Value>) -> Vec<u32> {
    match v {
        Some(Value::Array(a)) => a.iter().filter_map(as_i64).map(|i| i as u32).collect(),
        Some(Value::Object(o)) => o.values().filter_map(as_i64).map(|i| i as u32).collect(),
        _ => vec![],
    }
}

fn free_allocation() -> Rule {
    Rule::Exists {
        table: "allocations",
        column: "id".into(),
        extra: Some("server_id IS NULL".into()),
    }
}

pub async fn store(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Input(body): Input,
) -> ApiResult<Response> {
    acl(&auth, AppResource::Servers, true)?;
    let deploying = truthy(body.get("deploy"));
    let mut v = Validation::new(&body)
        .rule_list(
            "external_id",
            vec![
                "sometimes".into(),
                "nullable".into(),
                "string".into(),
                "between:1,191".into(),
                Rule::Unique {
                    table: "servers",
                    column: "external_id".into(),
                    ignore: None,
                    wheres: vec![],
                },
            ],
        )
        .rules("name", "required|string|min:1|max:191")
        .rules("description", "nullable|string")
        .rule_list(
            "user",
            vec![
                "required".into(),
                "integer".into(),
                Rule::Exists {
                    table: "users",
                    column: "id".into(),
                    extra: None,
                },
            ],
        )
        .rule_list(
            "egg",
            vec![
                "required".into(),
                Rule::Exists {
                    table: "eggs",
                    column: "id".into(),
                    extra: None,
                },
            ],
        )
        .rules("docker_image", IMAGE_RULE)
        .rules("startup", "required|string")
        .rules("environment", "present|array")
        .rules("skip_scripts", "sometimes|boolean")
        .rules("oom_disabled", "sometimes|boolean")
        .rules("limits", "required|array")
        .rules("limits.memory", "required|numeric|min:0")
        .rules("limits.swap", "required|numeric|min:-1")
        .rules("limits.disk", "required|numeric|min:0")
        .rules("limits.io", "required|numeric|between:10,1000")
        .rules("limits.threads", "nullable|regex:/^[0-9-,]+$/")
        .rules("limits.cpu", "required|numeric|min:0")
        .rules("feature_limits", "required|array")
        .rules("feature_limits.databases", "present|nullable|integer|min:0")
        .rules(
            "feature_limits.allocations",
            "sometimes|nullable|integer|min:0",
        )
        .rules("feature_limits.backups", "present|nullable|integer|min:0");
    if !deploying {
        v = v
            .rule_list(
                "allocation.default",
                vec![
                    "required".into(),
                    "integer".into(),
                    "bail".into(),
                    free_allocation(),
                ],
            )
            .rule_list(
                "allocation.additional.*",
                vec!["integer".into(), free_allocation()],
            );
    }
    v = v
        .rules("deploy", "sometimes|required|array")
        .rules(
            "deploy.locations",
            if deploying { "array|present" } else { "array" },
        )
        .rules("deploy.locations.*", "integer|min:1")
        .rules("deploy.dedicated_ip", "required_with:deploy,boolean")
        .rules(
            "deploy.port_range",
            if deploying { "array|present" } else { "array" },
        )
        .rules("deploy.port_range.*", "string")
        .rules("start_on_completion", "sometimes|boolean");
    v.run(&st.db).await?;

    let s = |k: &str| body.get(k).and_then(crate::error::as_str);
    let limits = &body["limits"];
    let features = &body["feature_limits"];
    let data = svc::NewServer {
        external_id: s("external_id"),
        name: s("name").unwrap_or_default(),
        description: s("description"),
        owner_id: int(body.get("user")).unwrap_or(0) as u32,
        egg_id: int(body.get("egg")).unwrap_or(0) as u32,
        image: s("docker_image").unwrap_or_default(),
        startup: s("startup").unwrap_or_default(),
        environment: body.get("environment").cloned().unwrap_or(json!({})),
        memory: int(limits.get("memory")).unwrap_or(0),
        swap: int(limits.get("swap")).unwrap_or(0),
        disk: int(limits.get("disk")).unwrap_or(0),
        io: int(limits.get("io")).unwrap_or(500),
        cpu: int(limits.get("cpu")).unwrap_or(0),
        threads: limits.get("threads").and_then(crate::error::as_str),
        skip_scripts: body.get("skip_scripts").and_then(as_bool).unwrap_or(false),
        oom_disabled: body.get("oom_disabled").and_then(as_bool),
        allocation_id: int(body.pointer("/allocation/default")).map(|i| i as u32),
        allocation_additional: list_u32(body.pointer("/allocation/additional")),
        start_on_completion: body
            .get("start_on_completion")
            .and_then(as_bool)
            .unwrap_or(false),
        database_limit: int(features.get("databases")),
        allocation_limit: int(features.get("allocations")),
        backup_limit: int(features.get("backups")),
    };
    let deploy = match body.get("deploy") {
        None | Some(Value::Null) => None,
        Some(d) => Some(svc::Deployment {
            dedicated: d.get("dedicated_ip").and_then(as_bool).unwrap_or(false),
            locations: list_u32(d.get("locations")),
            ports: match d.get("port_range") {
                Some(Value::Array(a)) => a.iter().filter_map(crate::error::as_str).collect(),
                _ => vec![],
            },
        }),
    };
    let server = svc::create(&st, data, deploy).await?;
    Ok(created(
        one(render_servers(
            &st,
            &auth,
            vec![server],
            Inc::new(&includes(&q, &body)),
        ))
        .await?,
    ))
}

pub async fn details(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::Servers, true)?;
    Validation::new(&body)
        .rule_list(
            "external_id",
            vec![
                "sometimes".into(),
                "nullable".into(),
                "string".into(),
                "between:1,191".into(),
                Rule::Unique {
                    table: "servers",
                    column: "external_id".into(),
                    ignore: Some(("id".into(), server.id as u64)),
                    wheres: vec![],
                },
            ],
        )
        .rules("name", "required|string|min:1|max:191")
        .rule_list(
            "user",
            vec![
                "required".into(),
                "integer".into(),
                Rule::Exists {
                    table: "users",
                    column: "id".into(),
                    extra: None,
                },
            ],
        )
        .rules("description", "nullable|string")
        .attribute("user", "User ID")
        .attribute("name", "Server Name")
        .run(&st.db)
        .await?;
    let s = |k: &str| body.get(k).and_then(crate::error::as_str);
    let updated = svc::update_details(
        &st,
        &server,
        s("external_id"),
        int(body.get("user")).unwrap_or(0) as u32,
        s("name").unwrap_or_default(),
        s("description"),
    )
    .await?;
    Ok(ok(one(render_servers(
        &st,
        &auth,
        vec![updated],
        Inc::new(&includes(&q, &body)),
    ))
    .await?))
}

pub async fn build(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::Servers, true)?;
    Validation::new(&body)
        .rule_list(
            "allocation",
            vec![
                "required".into(),
                "bail".into(),
                Rule::Unique {
                    table: "servers",
                    column: "allocation_id".into(),
                    ignore: Some(("id".into(), server.id as u64)),
                    wheres: vec![],
                },
                Rule::Exists {
                    table: "allocations",
                    column: "id".into(),
                    extra: None,
                },
            ],
        )
        .rules("oom_disabled", "sometimes|boolean")
        .rules("limits", "sometimes|array")
        .rules("limits.memory", "required_with:limits|numeric|min:0")
        .rules("limits.swap", "required_with:limits|numeric|min:-1")
        .rules("limits.io", "required_with:limits|numeric|between:10,1000")
        .rules("limits.cpu", "required_with:limits|numeric|min:0")
        .rules("limits.threads", "nullable|regex:/^[0-9-,]+$/")
        .rules("limits.disk", "required_with:limits|numeric|min:0")
        .rules("memory", "required_without:limits|numeric|min:0")
        .rules("swap", "required_without:limits|numeric|min:-1")
        .rules("io", "required_without:limits|numeric|between:10,1000")
        .rules("cpu", "required_without:limits|numeric|min:0")
        .rules("threads", "nullable|regex:/^[0-9-,]+$/")
        .rules("disk", "required_without:limits|numeric|min:0")
        .rules("add_allocations", "bail|array")
        .rules("add_allocations.*", "integer")
        .rules("remove_allocations", "bail|array")
        .rules("remove_allocations.*", "integer")
        .rules("feature_limits", "required|array")
        .rules("feature_limits.databases", "present|nullable|integer|min:0")
        .rules(
            "feature_limits.allocations",
            "sometimes|nullable|integer|min:0",
        )
        .rules("feature_limits.backups", "present|nullable|integer|min:0")
        .attribute("add_allocations", "allocations to add")
        .attribute("remove_allocations", "allocations to remove")
        .attribute("add_allocations.*", "allocation to add")
        .attribute("remove_allocations.*", "allocation to remove")
        .attribute("feature_limits.databases", "Database Limit")
        .attribute("feature_limits.allocations", "Allocation Limit")
        .attribute("feature_limits.backups", "Backup Limit")
        .run(&st.db)
        .await?;
    // Flatten like the request's validated(): `limits.*` override top-level keys.
    let mut flat = serde_json::Map::new();
    for k in [
        "oom_disabled",
        "memory",
        "swap",
        "io",
        "cpu",
        "threads",
        "disk",
    ] {
        if let Some(v) = body.get(k) {
            flat.insert(k.into(), v.clone());
        }
    }
    if let Some(Value::Object(l)) = body.get("limits") {
        for (k, v) in l {
            flat.insert(k.clone(), v.clone());
        }
    }
    let f = |k: &str| flat.get(k);
    let mut data = svc::BuildUpdate {
        allocation_id: int(body.get("allocation")).unwrap_or(0) as u32,
        oom_disabled: f("oom_disabled").and_then(as_bool),
        memory: int(f("memory")),
        swap: int(f("swap")),
        io: int(f("io")),
        cpu: int(f("cpu")),
        threads: f("threads").map(crate::error::as_str),
        disk: int(f("disk")),
        add_allocations: list_u32(body.get("add_allocations")),
        remove_allocations: list_u32(body.get("remove_allocations")),
        database_limit: int(body.pointer("/feature_limits/databases")),
        allocation_limit: int(body.pointer("/feature_limits/allocations")),
        backup_limit: int(body.pointer("/feature_limits/backups")),
    };
    if let Some(a) = f("allocation_id").and_then(as_i64) {
        data.allocation_id = a as u32;
    }
    let updated = svc::update_build(&st, &server, data).await?;
    Ok(ok(one(render_servers(
        &st,
        &auth,
        vec![updated],
        Inc::new(&includes(&q, &body)),
    ))
    .await?))
}

pub async fn startup(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::Servers, true)?;
    Validation::new(&body)
        .rules("startup", "required|string")
        .rules("environment", "present|array")
        .rule_list(
            "egg",
            vec![
                "required".into(),
                Rule::Exists {
                    table: "eggs",
                    column: "id".into(),
                    extra: None,
                },
            ],
        )
        .rules("image", IMAGE_RULE)
        .rules("skip_scripts", "present|boolean")
        .run(&st.db)
        .await?;
    let s = |k: &str| body.get(k).and_then(crate::error::as_str);
    let egg = body.get("egg").and_then(as_i64).map(|e| e as u32);
    let updated = svc::update_startup(
        &st,
        &server,
        s("startup"),
        body.get("environment").unwrap_or(&Value::Null),
        egg,
        s("image"),
        body.get("skip_scripts").and_then(as_bool),
    )
    .await?;
    Ok(ok(one(render_servers(
        &st,
        &auth,
        vec![updated],
        Inc::new(&includes(&q, &body)),
    ))
    .await?))
}

pub async fn suspend(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::Servers, true)?;
    svc::set_suspended(&st, &server, true).await?;
    Ok(no_content())
}

pub async fn unsuspend(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::Servers, true)?;
    svc::set_suspended(&st, &server, false).await?;
    Ok(no_content())
}

pub async fn reinstall(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::Servers, true)?;
    svc::reinstall(&st, &server).await?;
    Ok(no_content())
}

pub async fn delete(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::Servers, true)?;
    svc::delete(&st, &server, false).await?;
    Ok(no_content())
}

pub async fn delete_force(
    State(st): State<AppState>,
    auth: Auth,
    Path((id, force)): Path<(String, String)>,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::Servers, true)?;
    svc::delete(&st, &server, force == "force").await?;
    Ok(no_content())
}

/// Ribbon: `POST /servers/{id}/transfer`.
pub async fn transfer(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::Servers, true)?;
    Validation::new(&body)
        .rule_list(
            "node_id",
            vec![
                "required".into(),
                Rule::Exists {
                    table: "nodes",
                    column: "id".into(),
                    extra: None,
                },
            ],
        )
        .rule_list(
            "allocation_id",
            vec![
                "required".into(),
                "bail".into(),
                Rule::Unique {
                    table: "servers",
                    column: "allocation_id".into(),
                    ignore: None,
                    wheres: vec![],
                },
                Rule::Exists {
                    table: "allocations",
                    column: "id".into(),
                    extra: None,
                },
            ],
        )
        .rules("allocation_additional", "nullable|array")
        .rules("allocation_additional.*", "integer")
        .run(&st.db)
        .await?;
    let t = svc::start_transfer(
        &st,
        &server,
        int(body.get("node_id")).unwrap_or(0) as u32,
        int(body.get("allocation_id")).unwrap_or(0) as u32,
        list_u32(body.get("allocation_additional")),
    )
    .await?;
    Ok(created(item("server_transfer", transfer_attrs(&t))))
}

/// Ribbon: `GET /servers/{id}/transfer`: the last transfer (null when there was
/// none) and, while it runs, how far the old node is with it.
pub async fn transfer_status(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::Servers, false)?;
    let last: Option<ServerTransfer> = sqlx::query_as(
        "SELECT * FROM server_transfers WHERE server_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(server.id)
    .fetch_optional(&st.db)
    .await?;
    let Some(t) = last else {
        return Ok(ok(item("server_transfer", Value::Null)));
    };
    let mut attrs = transfer_attrs(&t);
    attrs["new_node_name"] = json!(crate::wings::node_by_id(&st, t.new_node)
        .await
        .ok()
        .map(|n| n.name));
    // The node remembers how it ended for a few minutes: why, when it failed.
    let recent = t
        .updated_at
        .is_some_and(|at| (chrono::Utc::now() - at).num_seconds() < 300);
    let mut found = Progress::default();
    if t.successful.is_none() || (t.successful == Some(false) && recent) {
        if let Ok(old) = crate::wings::node_by_id(&st, t.old_node).await {
            found = transfer_progress(&st, &old, &server.uuid).await;
        }
    }
    attrs["progress"] = found.operation.unwrap_or(Value::Null);
    attrs["progress_supported"] = json!(found.supported);
    Ok(ok(item("server_transfer", attrs)))
}

#[derive(Default)]
struct Progress {
    /// None when the node didn't answer.
    supported: Option<bool>,
    operation: Option<Value>,
}

async fn transfer_progress(st: &AppState, node: &crate::models::Node, uuid: &str) -> Progress {
    let path = format!("/api/servers/{uuid}/progress");
    let Ok(rb) = crate::wings::Wings::new(st, node).request(reqwest::Method::GET, &path) else {
        return Progress::default();
    };
    let Ok(resp) = rb.timeout(std::time::Duration::from_secs(5)).send().await else {
        return Progress::default();
    };
    if !resp.status().is_success() {
        // Pterodactyl's Wings and older Ribbon nodes can't tell.
        let unknown = resp.status() == reqwest::StatusCode::NOT_FOUND;
        return Progress {
            supported: unknown.then_some(false),
            operation: None,
        };
    }
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    let last = v
        .get("operations")
        .and_then(Value::as_array)
        .and_then(|l| l.iter().rev().find(|o| o["kind"] == "transfer"));
    Progress {
        supported: Some(true),
        operation: last.map(|o| {
            json!({
                "state": o["state"], "stage": o["stage"], "bytes": o["bytes"], "total": o["total"],
                "progress": crate::api::client::operation_progress(o), "error": o["error"],
            })
        }),
    }
}

// ---------- databases ----------

/// Pterodactyl binds `{database}` with `Route::model`, so it isn't scoped to the server.
async fn find_database(st: &AppState, _server: &Server, id: &str) -> ApiResult<Database> {
    let id = parse_id(id)?;
    sqlx::query_as("SELECT * FROM `databases` WHERE id = ?")
        .bind(id)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn databases(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::ServerDatabases, false)?;
    let rows: Vec<Database> =
        sqlx::query_as("SELECT * FROM `databases` WHERE server_id = ? ORDER BY id")
            .bind(server.id)
            .fetch_all(&st.db)
            .await?;
    Ok(ok(list_rel(
        render_databases(&st, &auth, rows, Inc::new(&q.include), "server_database").await?,
    )))
}

pub async fn database(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path((id, db)): Path<(String, String)>,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    let db = find_database(&st, &server, &db).await?;
    acl(&auth, AppResource::ServerDatabases, false)?;
    Ok(ok(one(render_databases(
        &st,
        &auth,
        vec![db],
        Inc::new(&q.include),
        "server_database",
    ))
    .await?))
}

pub async fn database_store(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    acl(&auth, AppResource::ServerDatabases, true)?;
    let requested = body
        .get("database")
        .and_then(crate::error::as_str)
        .unwrap_or_default();
    let name = crate::services::databases::unique_name(&requested, server.id);
    Validation::new(&body)
        .rule_list(
            "database",
            vec![
                "required".into(),
                "alpha_dash".into(),
                "min:1".into(),
                "max:48".into(),
                Rule::Unique {
                    table: "databases",
                    column: "database".into(),
                    ignore: None,
                    wheres: vec![
                        ("server_id".into(), json!(server.id)),
                        ("database".into(), json!(name)),
                    ],
                },
            ],
        )
        .rules("remote", "required|string|regex:/^[0-9%.]{1,15}$/")
        .rule_list(
            "host",
            vec![
                "required".into(),
                "integer".into(),
                Rule::Exists {
                    table: "database_hosts",
                    column: "id".into(),
                    extra: None,
                },
            ],
        )
        .attribute("host", "Database Host Server ID")
        .attribute("remote", "Remote Connection String")
        .attribute("database", "Database Name")
        .run(&st.db)
        .await?;
    if let Some(limit) = server.database_limit {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM `databases` WHERE server_id = ?")
            .bind(server.id)
            .fetch_one(&st.db)
            .await?;
        if count >= limit as i64 {
            return Err(display_err("TooManyDatabasesException", "Operation aborted: creating a new database would put this server over the defined limit."));
        }
    }
    let exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM `databases` WHERE server_id = ? AND `database` = ?",
    )
    .bind(server.id)
    .bind(&name)
    .fetch_one(&st.db)
    .await?;
    if exists > 0 {
        return Err(display_err(
            "DuplicateDatabaseNameException",
            "A database with that name already exists for this server.",
        ));
    }
    let host: DatabaseHost = sqlx::query_as("SELECT * FROM database_hosts WHERE id = ?")
        .bind(as_i64(&body["host"]).unwrap_or(0))
        .fetch_one(&st.db)
        .await?;
    let remote = body["remote"].as_str().unwrap_or("%").to_string();
    let new_id =
        crate::services::databases::create(&st, server.id, &host, &name, &remote, None).await?;
    let db = find_database(&st, &server, &new_id.to_string()).await?;
    let mut out = one(render_databases(
        &st,
        &auth,
        vec![db],
        Inc::new(&includes(&q, &body)),
        "server_database",
    ))
    .await?;
    // The model isn't reloaded after the insert, so the column default isn't shown.
    out["attributes"]["max_connections"] = Value::Null;
    out["meta"] = json!({ "resource": st.url(&format!("/api/application/servers/{}/databases/{new_id}", server.id)) });
    Ok(created(out))
}

pub async fn database_reset(
    State(st): State<AppState>,
    auth: Auth,
    Path((id, db)): Path<(String, String)>,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    let db = find_database(&st, &server, &db).await?;
    acl(&auth, AppResource::ServerDatabases, true)?;
    crate::services::databases::rotate_password(&st, &db).await?;
    Ok(no_content())
}

pub async fn database_delete(
    State(st): State<AppState>,
    auth: Auth,
    Path((id, db)): Path<(String, String)>,
) -> ApiResult<Response> {
    let server = find(&st, &id).await?;
    let db = find_database(&st, &server, &db).await?;
    acl(&auth, AppResource::ServerDatabases, true)?;
    crate::services::databases::delete(&st, &db).await?;
    Ok(no_content())
}
