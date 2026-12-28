//! Server lifecycle as Pterodactyl's services do it: creation (with automatic
//! deployment), build/startup/details changes, suspension, reinstall,
//! deletion and the start of a transfer.

use std::collections::HashSet;

use axum::http::StatusCode;
use serde_json::{json, Value};
use sqlx::{MySql, Row};

use crate::api::application::common::{daemon_error, display_err};
use crate::api::application::rules::Validation;
use crate::error::{ApiError, ApiResult};
use crate::models::{Allocation, Database, EggVariable, Node, Server};
use crate::state::AppState;
use crate::wings::{node_by_id, Wings};

pub const STATUS_INSTALLING: &str = "installing";
pub const STATUS_INSTALL_FAILED: &str = "install_failed";
pub const STATUS_REINSTALL_FAILED: &str = "reinstall_failed";
pub const STATUS_SUSPENDED: &str = "suspended";
pub const STATUS_RESTORING_BACKUP: &str = "restoring_backup";

pub async fn load(state: &AppState, id: u32) -> ApiResult<Server> {
    sqlx::query_as::<_, Server>("SELECT * FROM servers WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub fn is_installed(s: &Server) -> bool {
    !matches!(
        s.status.as_deref(),
        Some(STATUS_INSTALLING) | Some(STATUS_INSTALL_FAILED)
    )
}

fn php_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(true) => "1".into(),
        Value::Bool(false) => String::new(),
        other => other.to_string(),
    }
}

/// One validated egg variable: (variable id, env name, value or null).
pub struct VariableValue {
    pub id: u32,
    #[allow(dead_code)]
    pub key: String,
    pub value: Option<String>,
}

/// Pterodactyl's `VariableValidatorService`: validate `fields` (an object of
/// env name => value) against the egg's variable rules. Admins validate every
/// variable; users only those that are viewable and editable.
pub async fn validate_variables(
    state: &AppState,
    egg_id: u32,
    fields: &Value,
    admin: bool,
) -> ApiResult<Vec<VariableValue>> {
    let sql = if admin {
        "SELECT * FROM egg_variables WHERE egg_id = ? ORDER BY id"
    } else {
        "SELECT * FROM egg_variables WHERE egg_id = ? AND user_editable = 1 AND user_viewable = 1 ORDER BY id"
    };
    let vars: Vec<EggVariable> = sqlx::query_as(sql)
        .bind(egg_id)
        .fetch_all(&state.db)
        .await?;
    let mut env = serde_json::Map::new();
    for v in &vars {
        env.insert(
            v.env_variable.clone(),
            fields.get(&v.env_variable).cloned().unwrap_or(Value::Null),
        );
    }
    let data = json!({ "environment": Value::Object(env) });
    let mut validation = Validation::new(&data);
    for v in &vars {
        let key = format!("environment.{}", v.env_variable);
        validation = validation
            .rules(&key, v.rules.as_deref().unwrap_or(""))
            .attribute(&key, &format!("{} variable", v.name));
    }
    validation.run(&state.db).await?;
    Ok(vars
        .iter()
        .map(|v| VariableValue {
            id: v.id,
            key: v.env_variable.clone(),
            value: fields
                .get(&v.env_variable)
                .filter(|x| !x.is_null())
                .map(php_string),
        })
        .collect())
}

/// Viable node for automatic deployment, with the SUM columns Pterodactyl adds.
pub struct ViableNode {
    pub node: Node,
    pub sum_memory: String,
    pub sum_disk: String,
}

/// Pterodactyl's `FindViableNodesService`. `page` = Some((page, per_page)) paginates
/// and also returns the total.
pub async fn find_viable_nodes(
    state: &AppState,
    locations: &[u32],
    memory: i64,
    disk: i64,
    page: Option<(u64, u64)>,
) -> ApiResult<(Vec<ViableNode>, u64)> {
    let mut base = String::from(
        "FROM nodes LEFT JOIN servers ON servers.node_id = nodes.id WHERE nodes.public = 1",
    );
    if !locations.is_empty() {
        base.push_str(&format!(
            " AND nodes.location_id IN ({})",
            vec!["?"; locations.len()].join(", ")
        ));
    }
    base.push_str(
        " GROUP BY nodes.id HAVING (IFNULL(SUM(servers.memory), 0) + ?) <= (nodes.memory * (1 + (nodes.memory_overallocate / 100))) AND (IFNULL(SUM(servers.disk), 0) + ?) <= (nodes.disk * (1 + (nodes.disk_overallocate / 100)))",
    );
    let mut sql = format!("SELECT nodes.*, CAST(IFNULL(SUM(servers.memory), 0) AS CHAR) AS sum_memory, CAST(IFNULL(SUM(servers.disk), 0) AS CHAR) AS sum_disk {base} ORDER BY nodes.id");
    if let Some((p, per)) = page {
        sql.push_str(&format!(
            " LIMIT {} OFFSET {}",
            per,
            (p.saturating_sub(1)) * per
        ));
    }
    let mut q = sqlx::query::<MySql>(&sql);
    for l in locations {
        q = q.bind(l);
    }
    q = q.bind(memory).bind(disk);
    let rows = q.fetch_all(&state.db).await?;
    let mut out = vec![];
    for row in rows {
        let node = <Node as sqlx::FromRow<_>>::from_row(&row)?;
        out.push(ViableNode {
            node,
            sum_memory: row.try_get("sum_memory").unwrap_or_default(),
            sum_disk: row.try_get("sum_disk").unwrap_or_default(),
        });
    }
    let total = if page.is_some() {
        let count_sql = format!("SELECT COUNT(*) FROM (SELECT nodes.* {base}) AS viable");
        let mut cq = sqlx::query_scalar::<_, i64>(&count_sql);
        for l in locations {
            cq = cq.bind(l);
        }
        cq.bind(memory).bind(disk).fetch_one(&state.db).await? as u64
    } else {
        out.len() as u64
    };
    if total == 0 {
        return Err(display_err("NoViableNodeException", "No nodes satisfying the requirements specified for automatic deployment could be found."));
    }
    Ok((out, total))
}

/// Pterodactyl's `AllocationSelectionService`.
pub async fn select_allocation(
    state: &AppState,
    nodes: &[u32],
    ports: &[String],
    dedicated: bool,
) -> ApiResult<Allocation> {
    let mut singles: Vec<u32> = vec![];
    let mut ranges: Vec<(u32, u32)> = vec![];
    for p in ports {
        if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(n) = p.parse() {
                singles.push(n);
            }
        }
        if let Some((a, b)) = super::nodes::port_range(p) {
            if a.abs_diff(b) > super::nodes::PORT_RANGE_LIMIT {
                return Err(display_err(
                    "DisplayException",
                    "Adding more than 1000 ports in a single range at once is not supported.",
                ));
            }
            ranges.push((a, b));
        }
    }
    let mut sql = String::from("SELECT * FROM allocations WHERE server_id IS NULL");
    let mut binds: Vec<String> = vec![];
    if !nodes.is_empty() {
        sql.push_str(&format!(
            " AND node_id IN ({})",
            vec!["?"; nodes.len()].join(", ")
        ));
        binds.extend(nodes.iter().map(|n| n.to_string()));
    }
    if !singles.is_empty() || !ranges.is_empty() {
        let mut parts = vec![];
        for (a, b) in &ranges {
            parts.push("port BETWEEN ? AND ?".to_string());
            binds.push(a.to_string());
            binds.push(b.to_string());
        }
        if !singles.is_empty() {
            parts.push(format!("port IN ({})", vec!["?"; singles.len()].join(", ")));
            binds.extend(singles.iter().map(|s| s.to_string()));
        }
        sql.push_str(&format!(" AND ({})", parts.join(" OR ")));
    }
    if dedicated {
        let mut dsql = String::from("SELECT DISTINCT CONCAT_WS('-', node_id, ip) FROM allocations WHERE server_id IS NOT NULL");
        if !nodes.is_empty() {
            dsql.push_str(&format!(
                " AND node_id IN ({})",
                vec!["?"; nodes.len()].join(", ")
            ));
        }
        let mut dq = sqlx::query_scalar::<_, String>(&dsql);
        for n in nodes {
            dq = dq.bind(n);
        }
        let discard = dq.fetch_all(&state.db).await?;
        if !discard.is_empty() {
            sql.push_str(&format!(
                " AND CONCAT_WS('-', node_id, ip) NOT IN ({})",
                vec!["?"; discard.len()].join(", ")
            ));
            binds.extend(discard);
        }
    }
    sql.push_str(" ORDER BY RAND() LIMIT 1");
    let mut q = sqlx::query_as::<_, Allocation>(&sql);
    for b in &binds {
        q = q.bind(b);
    }
    q.fetch_optional(&state.db).await?.ok_or_else(|| {
        display_err(
            "NoViableAllocationException",
            "No allocations satisfying the requirements for automatic deployment were found.",
        )
    })
}

/// Validated input of `POST /api/application/servers`.
#[derive(Debug, Clone, Default)]
pub struct NewServer {
    pub external_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub owner_id: u32,
    pub egg_id: u32,
    pub image: String,
    pub startup: String,
    pub environment: Value,
    pub memory: i64,
    pub swap: i64,
    pub disk: i64,
    pub io: i64,
    pub cpu: i64,
    pub threads: Option<String>,
    pub skip_scripts: bool,
    pub oom_disabled: Option<bool>,
    pub allocation_id: Option<u32>,
    pub allocation_additional: Vec<u32>,
    pub start_on_completion: bool,
    pub database_limit: Option<i64>,
    pub allocation_limit: Option<i64>,
    pub backup_limit: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct Deployment {
    pub dedicated: bool,
    pub locations: Vec<u32>,
    pub ports: Vec<String>,
}

/// Create a server like `ServerCreationService::handle`.
pub async fn create(
    state: &AppState,
    mut data: NewServer,
    deploy: Option<Deployment>,
) -> ApiResult<Server> {
    let mut node_id: Option<u32> = None;
    if let Some(d) = &deploy {
        let (nodes, _) =
            find_viable_nodes(state, &d.locations, data.memory, data.disk, None).await?;
        let ids: Vec<u32> = nodes.iter().map(|n| n.node.id).collect();
        let alloc = select_allocation(state, &ids, &d.ports, d.dedicated).await?;
        data.allocation_id = Some(alloc.id);
        node_id = Some(alloc.node_id);
    }
    let allocation_id = data.allocation_id.ok_or_else(ApiError::not_found)?;
    let node_id = match node_id {
        Some(n) => n,
        None => sqlx::query_scalar::<_, u32>("SELECT node_id FROM allocations WHERE id = ?")
            .bind(allocation_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(ApiError::not_found)?,
    };
    let nest_id: u32 = sqlx::query_scalar("SELECT nest_id FROM eggs WHERE id = ?")
        .bind(data.egg_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let variables = validate_variables(state, data.egg_id, &data.environment, true).await?;

    let mut tx = state.db.begin().await?;
    let uuid = loop {
        let u = uuid::Uuid::new_v4().to_string();
        let taken: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM servers WHERE uuid = ? OR uuidShort = ?")
                .bind(&u)
                .bind(&u[..8])
                .fetch_one(&mut *tx)
                .await?;
        if taken == 0 {
            break u;
        }
    };
    let res = sqlx::query(
        "INSERT INTO servers (external_id, uuid, uuidShort, node_id, name, description, status, skip_scripts, owner_id, memory, swap, disk, io, cpu, threads, oom_disabled, allocation_id, nest_id, egg_id, startup, image, database_limit, allocation_limit, backup_limit, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, 'installing', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&data.external_id)
    .bind(&uuid)
    .bind(&uuid[..8])
    .bind(node_id)
    .bind(&data.name)
    .bind(data.description.clone().unwrap_or_default())
    .bind(data.skip_scripts)
    .bind(data.owner_id)
    .bind(data.memory)
    .bind(data.swap)
    .bind(data.disk)
    .bind(data.io)
    .bind(data.cpu)
    .bind(&data.threads)
    .bind(data.oom_disabled.unwrap_or(true))
    .bind(allocation_id)
    .bind(nest_id)
    .bind(data.egg_id)
    .bind(&data.startup)
    .bind(&data.image)
    .bind(data.database_limit.unwrap_or(0))
    .bind(data.allocation_limit.unwrap_or(0))
    .bind(data.backup_limit.unwrap_or(0))
    .execute(&mut *tx)
    .await?;
    let server_id = res.last_insert_id() as u32;
    let mut records = vec![allocation_id];
    records.extend(data.allocation_additional.iter().copied());
    let sql = format!(
        "UPDATE allocations SET server_id = ? WHERE id IN ({})",
        vec!["?"; records.len()].join(", ")
    );
    let mut q = sqlx::query(&sql).bind(server_id);
    for r in &records {
        q = q.bind(r);
    }
    q.execute(&mut *tx).await?;
    if !variables.is_empty() {
        let sql = format!(
            "INSERT INTO server_variables (server_id, variable_id, variable_value) VALUES {}",
            vec!["(?, ?, ?)"; variables.len()].join(", ")
        );
        let mut q = sqlx::query(&sql);
        for v in &variables {
            q = q
                .bind(server_id)
                .bind(v.id)
                .bind(v.value.clone().unwrap_or_default());
        }
        q.execute(&mut *tx).await?;
    }
    tx.commit().await?;

    let server = load(state, server_id).await?;
    let node = node_by_id(state, node_id).await?;
    if let Err(e) = Wings::new(state, &node)
        .create_server(&server.uuid, data.start_on_completion)
        .await
    {
        let e = daemon_error(e);
        if let Err(del) = delete(state, &server, true).await {
            tracing::warn!(error = ?del, server = server.id, "could not clean up a server after the daemon refused it");
        }
        return Err(e);
    }
    Ok(server)
}

/// `ServerDeletionService`: delete on the daemon (a 404 there is fine, other
/// errors only with `force`), drop its databases, then the row.
pub async fn delete(state: &AppState, server: &Server, force: bool) -> ApiResult<()> {
    let node = node_by_id(state, server.node_id).await?;
    if let Err(e) = Wings::new(state, &node).delete_server(&server.uuid).await {
        let e = daemon_error(e);
        let not_found =
            matches!(&e, ApiError::Http { status, .. } if *status == StatusCode::NOT_FOUND);
        if !force && !not_found {
            return Err(e);
        }
        tracing::warn!(error = ?e, server = server.id, "daemon refused the server deletion");
    }
    let dbs: Vec<Database> = sqlx::query_as("SELECT * FROM `databases` WHERE server_id = ?")
        .bind(server.id)
        .fetch_all(&state.db)
        .await?;
    for db in &dbs {
        if let Err(e) = crate::services::databases::delete(state, db).await {
            if !force {
                return Err(ApiError::Internal(e));
            }
            tracing::warn!(error = %e, database = db.id, "could not drop a server database; removing the record");
            sqlx::query("DELETE FROM `databases` WHERE id = ?")
                .bind(db.id)
                .execute(&state.db)
                .await?;
        }
    }
    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE allocations SET notes = NULL WHERE server_id = ?")
        .bind(server.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM servers WHERE id = ?")
        .bind(server.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Validated input of `PATCH /servers/{id}/build`.
#[derive(Debug, Clone, Default)]
pub struct BuildUpdate {
    pub allocation_id: u32,
    pub oom_disabled: Option<bool>,
    pub memory: Option<i64>,
    pub swap: Option<i64>,
    pub io: Option<i64>,
    pub cpu: Option<i64>,
    pub threads: Option<Option<String>>,
    pub disk: Option<i64>,
    pub add_allocations: Vec<u32>,
    pub remove_allocations: Vec<u32>,
    pub database_limit: Option<i64>,
    pub allocation_limit: Option<i64>,
    pub backup_limit: Option<i64>,
}

/// `BuildModificationService`.
pub async fn update_build(
    state: &AppState,
    server: &Server,
    mut data: BuildUpdate,
) -> ApiResult<Server> {
    let mut tx = state.db.begin().await?;
    if !data.add_allocations.is_empty() || !data.remove_allocations.is_empty() {
        let mut freshly: Option<u32> = None;
        if !data.add_allocations.is_empty() {
            let ph = vec!["?"; data.add_allocations.len()].join(", ");
            let sel = format!("SELECT id FROM allocations WHERE node_id = ? AND id IN ({ph}) AND server_id IS NULL ORDER BY id LIMIT 1");
            let mut q = sqlx::query_scalar::<_, u32>(&sel).bind(server.node_id);
            for a in &data.add_allocations {
                q = q.bind(a);
            }
            freshly = q.fetch_optional(&mut *tx).await?;
            let upd = format!("UPDATE allocations SET server_id = ?, notes = NULL WHERE node_id = ? AND id IN ({ph}) AND server_id IS NULL");
            let mut q = sqlx::query(&upd).bind(server.id).bind(server.node_id);
            for a in &data.add_allocations {
                q = q.bind(a);
            }
            q.execute(&mut *tx).await?;
        }
        if !data.remove_allocations.is_empty() {
            let primary = data.allocation_id;
            for a in &data.remove_allocations {
                if *a == primary {
                    match freshly {
                        None => return Err(display_err("DisplayException", "You are attempting to delete the default allocation for this server but there is no fallback allocation to use.")),
                        Some(f) => data.allocation_id = f,
                    }
                }
            }
            let adds: HashSet<u32> = data.add_allocations.iter().copied().collect();
            let removing: Vec<u32> = data
                .remove_allocations
                .iter()
                .copied()
                .filter(|a| !adds.contains(a))
                .collect();
            if !removing.is_empty() {
                let upd = format!("UPDATE allocations SET notes = NULL, server_id = NULL WHERE node_id = ? AND server_id = ? AND id IN ({})", vec!["?"; removing.len()].join(", "));
                let mut q = sqlx::query(&upd).bind(server.node_id).bind(server.id);
                for a in &removing {
                    q = q.bind(a);
                }
                q.execute(&mut *tx).await?;
            }
        }
    }
    if data.allocation_id != server.allocation_id {
        let owned: Option<u32> =
            sqlx::query_scalar("SELECT id FROM allocations WHERE id = ? AND server_id = ?")
                .bind(data.allocation_id)
                .bind(server.id)
                .fetch_optional(&mut *tx)
                .await?;
        if owned.is_none() {
            return Err(display_err(
                "DisplayException",
                "The requested default allocation is not currently assigned to this server.",
            ));
        }
    }
    let threads = match &data.threads {
        Some(t) => t.clone(),
        None => server.threads.clone(),
    };
    sqlx::query(
        "UPDATE servers SET oom_disabled = ?, memory = ?, swap = ?, io = ?, cpu = ?, threads = ?, disk = ?, allocation_id = ?, database_limit = ?, allocation_limit = ?, backup_limit = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?",
    )
    .bind(data.oom_disabled.map(|b| b as u8).unwrap_or(server.oom_disabled))
    .bind(data.memory.unwrap_or(server.memory as i64))
    .bind(data.swap.unwrap_or(server.swap as i64))
    .bind(data.io.unwrap_or(server.io as i64))
    .bind(data.cpu.unwrap_or(server.cpu as i64))
    .bind(threads)
    .bind(data.disk.unwrap_or(server.disk as i64))
    .bind(data.allocation_id)
    .bind(data.database_limit)
    .bind(data.allocation_limit)
    .bind(data.backup_limit.unwrap_or(0))
    .bind(server.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let fresh = load(state, server.id).await?;
    sync_quietly(state, &fresh).await;
    Ok(fresh)
}

/// Ask the daemon to re-sync the server, logging (not returning) failures.
pub async fn sync_quietly(state: &AppState, server: &Server) {
    match node_by_id(state, server.node_id).await {
        Ok(node) => {
            if let Err(e) = Wings::new(state, &node).sync_server(&server.uuid).await {
                tracing::warn!(error = ?e, server = server.id, "could not sync the server with its daemon");
            }
        }
        Err(e) => tracing::warn!(error = ?e, server = server.id, "server node missing"),
    }
}

/// `StartupModificationService` at admin level.
pub async fn update_startup(
    state: &AppState,
    server: &Server,
    startup: Option<String>,
    environment: &Value,
    egg_id: Option<u32>,
    image: Option<String>,
    skip_scripts: Option<bool>,
) -> ApiResult<Server> {
    let has_env = match environment {
        Value::Object(o) => !o.is_empty(),
        Value::Array(a) => !a.is_empty(),
        _ => false,
    };
    let mut tx_vars = vec![];
    if has_env {
        let egg = egg_id.unwrap_or(server.egg_id);
        tx_vars = validate_variables(state, egg, environment, true).await?;
    }
    let mut tx = state.db.begin().await?;
    for v in &tx_vars {
        let existing: Option<u32> = sqlx::query_scalar(
            "SELECT id FROM server_variables WHERE server_id = ? AND variable_id = ? LIMIT 1",
        )
        .bind(server.id)
        .bind(v.id)
        .fetch_optional(&mut *tx)
        .await?;
        match existing {
            Some(id) => {
                sqlx::query("UPDATE server_variables SET variable_value = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?").bind(v.value.clone().unwrap_or_default()).bind(id).execute(&mut *tx).await?;
            }
            None => {
                sqlx::query("INSERT INTO server_variables (server_id, variable_id, variable_value, created_at, updated_at) VALUES (?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
                    .bind(server.id)
                    .bind(v.id)
                    .bind(v.value.clone().unwrap_or_default())
                    .execute(&mut *tx)
                    .await?;
            }
        }
    }
    let (mut new_egg, mut new_nest) = (server.egg_id, server.nest_id);
    if let Some(e) = egg_id.filter(|e| *e != server.egg_id) {
        let nest: u32 = sqlx::query_scalar("SELECT nest_id FROM eggs WHERE id = ?")
            .bind(e)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(ApiError::not_found)?;
        new_egg = e;
        new_nest = nest;
    }
    sqlx::query("UPDATE servers SET egg_id = ?, nest_id = ?, startup = ?, skip_scripts = ?, image = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(new_egg)
        .bind(new_nest)
        .bind(startup.unwrap_or_else(|| server.startup.clone()))
        .bind(skip_scripts.unwrap_or(false))
        .bind(image.unwrap_or_else(|| server.image.clone()))
        .bind(server.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    load(state, server.id).await
}

/// `DetailsModificationService`.
pub async fn update_details(
    state: &AppState,
    server: &Server,
    external_id: Option<String>,
    owner_id: u32,
    name: String,
    description: Option<String>,
) -> ApiResult<Server> {
    sqlx::query("UPDATE servers SET external_id = ?, owner_id = ?, name = ?, description = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(external_id)
        .bind(owner_id)
        .bind(name)
        .bind(description.unwrap_or_default())
        .bind(server.id)
        .execute(&state.db)
        .await?;
    if owner_id != server.owner_id {
        // Revoke the previous owner's SFTP/websocket access on the node (RevokeSftpAccessJob).
        let old_uuid: Option<String> = sqlx::query_scalar("SELECT uuid FROM users WHERE id = ?")
            .bind(server.owner_id)
            .fetch_optional(&state.db)
            .await?;
        if let Some(user_uuid) = old_uuid {
            let st = state.clone();
            let node_id = server.node_id;
            let server_uuid = server.uuid.clone();
            tokio::spawn(async move {
                if let Ok(node) = node_by_id(&st, node_id).await {
                    let body = json!({ "user": user_uuid, "servers": [server_uuid] });
                    if let Err(e) = Wings::new(&st, &node)
                        .json(reqwest::Method::POST, "/api/deauthorize-user", Some(&body))
                        .await
                    {
                        tracing::warn!(error = ?e, "could not revoke the previous owner's access on the node");
                    }
                }
            });
        }
    }
    load(state, server.id).await
}

async fn active_transfer(state: &AppState, server_id: u32) -> ApiResult<bool> {
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM server_transfers WHERE server_id = ? AND successful IS NULL",
    )
    .bind(server_id)
    .fetch_one(&state.db)
    .await?;
    Ok(n > 0)
}

/// `SuspensionService::toggle`.
pub async fn set_suspended(state: &AppState, server: &Server, suspend: bool) -> ApiResult<()> {
    let is_suspended = server.status.as_deref() == Some(STATUS_SUSPENDED);
    if suspend == is_suspended {
        return Ok(());
    }
    if active_transfer(state, server.id).await? {
        return Err(ApiError::conflict(
            "Cannot toggle suspension status on a server that is currently being transferred.",
        ));
    }
    let set = |s: Option<&'static str>| {
        sqlx::query("UPDATE servers SET status = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
            .bind(s)
            .bind(server.id)
    };
    set(if suspend {
        Some(STATUS_SUSPENDED)
    } else {
        None
    })
    .execute(&state.db)
    .await?;
    let node = node_by_id(state, server.node_id).await?;
    if let Err(e) = Wings::new(state, &node).sync_server(&server.uuid).await {
        set(if suspend {
            None
        } else {
            Some(STATUS_SUSPENDED)
        })
        .execute(&state.db)
        .await?;
        return Err(daemon_error(e));
    }
    Ok(())
}

/// `ReinstallServerService`.
pub async fn reinstall(state: &AppState, server: &Server) -> ApiResult<()> {
    let can = !server.skip_scripts
        || matches!(
            server.status.as_deref(),
            Some(STATUS_INSTALLING) | Some(STATUS_INSTALL_FAILED) | Some(STATUS_REINSTALL_FAILED)
        );
    if !can {
        return Err(display_err("DisplayException", "This server is configured to skip its egg's install script. Reinstalling is not available until that setting is disabled."));
    }
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "UPDATE servers SET status = 'installing', updated_at = UTC_TIMESTAMP() WHERE id = ?",
    )
    .bind(server.id)
    .execute(&mut *tx)
    .await?;
    let node = node_by_id(state, server.node_id).await?;
    Wings::new(state, &node)
        .reinstall_server(&server.uuid)
        .await
        .map_err(daemon_error)?;
    tx.commit().await?;
    Ok(())
}

/// Start a transfer like the admin `ServerTransferController`: record it,
/// reserve the allocations on the new node and tell the old node to push the
/// server to the new one.
pub async fn start_transfer(
    state: &AppState,
    server: &Server,
    node_id: u32,
    allocation_id: u32,
    additional: Vec<u32>,
) -> ApiResult<crate::models::ServerTransfer> {
    let target = node_by_id(state, node_id).await?;
    let used: (i64, i64) = sqlx::query_as("SELECT CAST(COALESCE(SUM(memory), 0) AS SIGNED), CAST(COALESCE(SUM(disk), 0) AS SIGNED) FROM servers WHERE node_id = ?").bind(node_id).fetch_one(&state.db).await?;
    let mem_limit = target.memory as f64 * (1.0 + target.memory_overallocate as f64 / 100.0);
    let disk_limit = target.disk as f64 * (1.0 + target.disk_overallocate as f64 / 100.0);
    if (used.0 + server.memory as i64) as f64 > mem_limit
        || (used.1 + server.disk as i64) as f64 > disk_limit
    {
        return Err(display_err("DisplayException", "The node you selected does not have the required disk space or memory available to accommodate this server."));
    }
    let restoring = server.status.as_deref() == Some(STATUS_RESTORING_BACKUP);
    if !is_installed(server) || restoring || active_transfer(state, server.id).await? {
        let msg = if server.status.as_deref() == Some(STATUS_SUSPENDED) {
            "This server is currently suspended and the functionality requested is unavailable."
        } else if !is_installed(server) {
            "This server has not yet completed its installation process, please try again later."
        } else if restoring {
            "This server is currently restoring from a backup, please try again later."
        } else {
            "This server is currently being transferred to a new machine, please try again later."
        };
        return Err(ApiError::conflict(msg));
    }
    let old_additional: Vec<u32> = sqlx::query_scalar(
        "SELECT id FROM allocations WHERE server_id = ? AND id <> ? ORDER BY id",
    )
    .bind(server.id)
    .bind(server.allocation_id)
    .fetch_all(&state.db)
    .await?;
    let mut tx = state.db.begin().await?;
    let res = sqlx::query(
        "INSERT INTO server_transfers (server_id, old_node, new_node, old_allocation, new_allocation, old_additional_allocations, new_additional_allocations, archived, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, 0, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(server.id)
    .bind(server.node_id)
    .bind(node_id)
    .bind(server.allocation_id)
    .bind(allocation_id)
    .bind(serde_json::to_string(&old_additional).unwrap())
    .bind(serde_json::to_string(&additional).unwrap())
    .execute(&mut *tx)
    .await?;
    let transfer_id = res.last_insert_id() as u32;
    let mut wanted = additional.clone();
    wanted.push(allocation_id);
    let free: Vec<u32> =
        sqlx::query_scalar("SELECT id FROM allocations WHERE node_id = ? AND server_id IS NULL")
            .bind(node_id)
            .fetch_all(&mut *tx)
            .await?;
    let ids: Vec<u32> = wanted.into_iter().filter(|a| free.contains(a)).collect();
    if !ids.is_empty() {
        let sql = format!(
            "UPDATE allocations SET server_id = ? WHERE id IN ({})",
            vec!["?"; ids.len()].join(", ")
        );
        let mut q = sqlx::query(&sql).bind(server.id);
        for i in &ids {
            q = q.bind(i);
        }
        q.execute(&mut *tx).await?;
    }
    let token = crate::wings::node_token(state, &target)?;
    let jwt = crate::jwt::NodeJwt::new(
        &state.config.app_url,
        &crate::wings::node_url(&target),
        &server.uuid,
        chrono::Duration::minutes(15),
    )
    .subject(&server.uuid)
    .scope("transfer")
    .sign(&token);
    let source = node_by_id(state, server.node_id).await?;
    let body = json!({
        "server_id": server.uuid,
        "url": format!("{}/api/transfers", crate::wings::node_url(&target)),
        "token": format!("Bearer {jwt}"),
        "server": { "uuid": server.uuid, "start_on_completion": false },
    });
    Wings::new(state, &source)
        .json(
            reqwest::Method::POST,
            &format!("/api/servers/{}/transfer", server.uuid),
            Some(&body),
        )
        .await
        .map_err(daemon_error)?;
    tx.commit().await?;
    Ok(
        sqlx::query_as("SELECT * FROM server_transfers WHERE id = ?")
            .bind(transfer_id)
            .fetch_one(&state.db)
            .await?,
    )
}
