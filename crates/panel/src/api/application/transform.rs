//! Application API transformers (Pterodactyl's `Transformers/Api/Application`)
//! with batched includes: every include is one `WHERE id IN (...)` query per
//! page, never one query per row.

use std::collections::{HashMap, HashSet};

use futures::future::BoxFuture;
use serde_json::{json, Map, Value};

use crate::auth::{AppResource, Auth};
use crate::error::ApiResult;
use crate::fractal::{iso_micro, item, null_resource, ts};
use crate::models::*;
use crate::state::AppState;

use super::common::{can, placeholders};

/// Requested includes at one nesting level (Fractal with `limitRecursion(2)`).
#[derive(Clone, Debug, Default)]
pub struct Inc {
    list: Vec<String>,
    depth: u8,
}

impl Inc {
    pub fn new(list: &[String]) -> Self {
        Inc {
            list: list.to_vec(),
            depth: 1,
        }
    }
    pub fn none() -> Self {
        Inc {
            list: vec![],
            depth: 3,
        }
    }
    pub fn has(&self, name: &str) -> bool {
        self.depth <= 2
            && self
                .list
                .iter()
                .any(|i| i == name || i.starts_with(&format!("{name}.")))
    }
    pub fn sub(&self, name: &str) -> Inc {
        let prefix = format!("{name}.");
        Inc {
            list: self
                .list
                .iter()
                .filter_map(|i| i.strip_prefix(&prefix).map(String::from))
                .collect(),
            depth: self.depth + 1,
        }
    }
}

pub fn list_rel(items: Vec<Value>) -> Value {
    json!({ "object": "list", "data": items })
}

fn attach(it: &mut Value, name: &str, rel: Value) {
    if let Some(attrs) = it.get_mut("attributes").and_then(|a| a.as_object_mut()) {
        let rels = attrs.entry("relationships").or_insert_with(|| json!({}));
        if let Some(r) = rels.as_object_mut() {
            r.insert(name.to_string(), rel);
        }
    }
}

fn uniq(mut v: Vec<u32>) -> Vec<u32> {
    let mut seen = HashSet::new();
    v.retain(|x| seen.insert(*x));
    v
}

async fn fetch_in<T>(
    state: &AppState,
    sql_prefix: &str,
    ids: &[u32],
    suffix: &str,
) -> ApiResult<Vec<T>>
where
    T: for<'r> sqlx::FromRow<'r, sqlx::mysql::MySqlRow> + Send + Unpin,
{
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!("{sql_prefix} ({}){suffix}", placeholders(ids.len()));
    let mut q = sqlx::query_as::<_, T>(&sql);
    for id in ids {
        q = q.bind(id);
    }
    Ok(q.fetch_all(&state.db).await?)
}

// ---------- plain attribute transforms ----------

pub fn user_attrs(u: &User) -> Value {
    json!({
        "id": u.id, "external_id": u.external_id, "uuid": u.uuid, "username": u.username, "email": u.email,
        "first_name": u.name_first, "last_name": u.name_last, "language": u.language,
        "root_admin": u.root_admin != 0, "2fa": u.use_totp != 0,
        "created_at": ts(&u.created_at), "updated_at": ts(&u.updated_at),
    })
}

pub fn node_attrs(n: &Node, memory: i64, disk: i64, sums: Option<(&Value, &Value)>) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(n.id));
    m.insert("uuid".into(), json!(n.uuid));
    m.insert("public".into(), json!(n.public != 0));
    m.insert("name".into(), json!(n.name));
    m.insert("description".into(), json!(n.description));
    m.insert("location_id".into(), json!(n.location_id));
    m.insert("fqdn".into(), json!(n.fqdn));
    m.insert("scheme".into(), json!(n.scheme));
    m.insert("behind_proxy".into(), json!(n.behind_proxy));
    m.insert("maintenance_mode".into(), json!(n.maintenance_mode));
    m.insert("memory".into(), json!(n.memory));
    m.insert("memory_overallocate".into(), json!(n.memory_overallocate));
    m.insert("disk".into(), json!(n.disk));
    m.insert("disk_overallocate".into(), json!(n.disk_overallocate));
    m.insert("upload_size".into(), json!(n.upload_size));
    m.insert("daemon_listen".into(), json!(n.daemon_listen));
    m.insert("daemon_sftp".into(), json!(n.daemon_sftp));
    m.insert("daemon_base".into(), json!(n.daemon_base));
    m.insert("created_at".into(), ts(&n.created_at));
    m.insert("updated_at".into(), ts(&n.updated_at));
    if let Some((sm, sd)) = sums {
        m.insert("sum_memory".into(), sm.clone());
        m.insert("sum_disk".into(), sd.clone());
    }
    m.insert(
        "allocated_resources".into(),
        json!({ "memory": memory, "disk": disk }),
    );
    Value::Object(m)
}

pub fn allocation_attrs(a: &Allocation) -> Value {
    json!({ "id": a.id, "ip": a.ip, "alias": a.ip_alias, "port": a.port, "notes": a.notes, "assigned": a.server_id.is_some() })
}

pub fn location_attrs(l: &Location) -> Value {
    json!({ "id": l.id, "short": l.short, "long": l.long, "updated_at": ts(&l.updated_at), "created_at": ts(&l.created_at) })
}

pub fn nest_attrs(n: &Nest) -> Value {
    json!({ "id": n.id, "uuid": n.uuid, "author": n.author, "name": n.name, "description": n.description, "created_at": ts(&n.created_at), "updated_at": ts(&n.updated_at) })
}

fn json_text(s: &Option<String>) -> Value {
    match s {
        Some(t) => serde_json::from_str(t).unwrap_or(Value::Null),
        None => Value::Null,
    }
}

/// What `json_decode($json, true)` and Eloquent's `array` cast give back once
/// encoded again: empty objects become empty lists.
pub fn php_assoc(v: Value) -> Value {
    match v {
        Value::Object(o) if o.is_empty() => json!([]),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, x)| (k, php_assoc(x))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(php_assoc).collect()),
        other => other,
    }
}

fn assoc_text(s: &Option<String>) -> Value {
    php_assoc(json_text(s))
}

fn assoc_json(j: &Option<sqlx::types::Json<Value>>) -> Value {
    j.as_ref()
        .map(|j| php_assoc(j.0.clone()))
        .unwrap_or(Value::Null)
}

pub fn egg_attrs(e: &Egg) -> Value {
    let files = match assoc_text(&e.config_files) {
        Value::Null => json!({}),
        Value::Array(a) if a.is_empty() => json!({}),
        other => other,
    };
    let images = assoc_json(&e.docker_images);
    let first = match &images {
        Value::Object(o) => o.values().next().cloned().unwrap_or(json!("")),
        Value::Array(a) => a.first().cloned().unwrap_or(json!("")),
        _ => json!(""),
    };
    json!({
        "id": e.id, "uuid": e.uuid, "name": e.name, "nest": e.nest_id, "author": e.author, "description": e.description,
        "docker_image": first, "docker_images": images,
        "config": {
            "files": files,
            "startup": assoc_text(&e.config_startup),
            "stop": e.config_stop,
            "logs": assoc_text(&e.config_logs),
            "file_denylist": assoc_json(&e.file_denylist),
            "extends": e.config_from,
        },
        "startup": e.startup,
        "script": {
            "privileged": e.script_is_privileged, "install": e.script_install, "entry": e.script_entry,
            "container": e.script_container, "extends": e.copy_script_from,
        },
        "created_at": ts(&e.created_at), "updated_at": ts(&e.updated_at),
    })
}

fn micro(t: &Ts) -> Value {
    t.as_ref()
        .map(|t| json!(iso_micro(t)))
        .unwrap_or(Value::Null)
}

pub fn egg_variable_attrs(v: &EggVariable) -> Value {
    json!({
        "id": v.id, "egg_id": v.egg_id, "name": v.name, "description": v.description, "env_variable": v.env_variable,
        "default_value": v.default_value, "user_viewable": v.user_viewable != 0, "user_editable": v.user_editable != 0,
        "rules": v.rules, "created_at": micro(&v.created_at), "updated_at": micro(&v.updated_at),
    })
}

fn server_variable_attrs(v: &EggVariable, server_value: Option<&String>) -> Value {
    let mut a = egg_variable_attrs(v);
    a["server_value"] = json!(server_value);
    a
}

pub fn database_attrs(d: &Database) -> Value {
    json!({
        "id": d.id, "server": d.server_id, "host": d.database_host_id, "database": d.database, "username": d.username,
        "remote": d.remote, "max_connections": d.max_connections, "created_at": ts(&d.created_at), "updated_at": ts(&d.updated_at),
    })
}

pub fn db_host_attrs(h: &DatabaseHost) -> Value {
    json!({ "id": h.id, "name": h.name, "host": h.host, "port": h.port, "username": h.username, "node": h.node_id, "created_at": ts(&h.created_at), "updated_at": ts(&h.updated_at) })
}

pub fn mount_attrs(m: &Mount) -> Value {
    json!({ "id": m.id, "uuid": m.uuid, "name": m.name, "description": m.description, "source": m.source, "target": m.target, "read_only": m.read_only != 0, "user_mountable": m.user_mountable != 0 })
}

fn subuser_attrs(s: &Subuser) -> Value {
    json!({
        "id": s.id, "user_id": s.user_id, "server_id": s.server_id, "permissions": assoc_json(&s.permissions),
        "created_at": ts(&s.created_at), "updated_at": ts(&s.updated_at),
    })
}

// ---------- renderers with includes ----------

pub fn render_users<'a>(
    st: &'a AppState,
    auth: &'a Auth,
    users: Vec<User>,
    inc: Inc,
) -> BoxFuture<'a, ApiResult<Vec<Value>>> {
    Box::pin(async move {
        let mut out: Vec<Value> = users.iter().map(|u| item("user", user_attrs(u))).collect();
        if inc.has("servers") {
            if can(auth, AppResource::Servers) {
                let ids: Vec<u32> = users.iter().map(|u| u.id).collect();
                let servers: Vec<Server> = fetch_in(
                    st,
                    "SELECT * FROM servers WHERE owner_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                let owners: Vec<u32> = servers.iter().map(|s| s.owner_id).collect();
                let rendered = render_servers(st, auth, servers, inc.sub("servers")).await?;
                for (o, u) in out.iter_mut().zip(&users) {
                    let list: Vec<Value> = rendered
                        .iter()
                        .zip(&owners)
                        .filter(|(_, ow)| **ow == u.id)
                        .map(|(r, _)| r.clone())
                        .collect();
                    attach(o, "servers", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "servers", null_resource()));
            }
        }
        Ok(out)
    })
}

/// `SUM(memory), SUM(disk)` of servers per node.
pub async fn node_usage(st: &AppState, ids: &[u32]) -> ApiResult<HashMap<u32, (i64, i64)>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!("SELECT node_id, CAST(COALESCE(SUM(memory), 0) AS SIGNED), CAST(COALESCE(SUM(disk), 0) AS SIGNED) FROM servers WHERE node_id IN ({}) GROUP BY node_id", placeholders(ids.len()));
    let mut q = sqlx::query_as::<_, (u32, i64, i64)>(&sql);
    for id in ids {
        q = q.bind(id);
    }
    Ok(q.fetch_all(&st.db)
        .await?
        .into_iter()
        .map(|(n, m, d)| (n, (m, d)))
        .collect())
}

/// Nodes, with optional `sum_memory`/`sum_disk` (deployable nodes) per node id.
pub fn render_nodes<'a>(
    st: &'a AppState,
    auth: &'a Auth,
    nodes: Vec<Node>,
    inc: Inc,
    sums: Option<HashMap<u32, (Value, Value)>>,
) -> BoxFuture<'a, ApiResult<Vec<Value>>> {
    Box::pin(async move {
        let ids: Vec<u32> = nodes.iter().map(|n| n.id).collect();
        let usage = node_usage(st, &ids).await?;
        let local_ports = crate::services::nodes::local_ports(&st.db, &nodes).await?;
        let mut out: Vec<Value> = nodes
            .iter()
            .map(|n| {
                let (m, d) = usage.get(&n.id).copied().unwrap_or((0, 0));
                let s = sums
                    .as_ref()
                    .and_then(|s| s.get(&n.id))
                    .map(|(a, b)| (a, b));
                let mut attrs = node_attrs(n, m, d, s);
                // Ribbon only, and only when set: other nodes look exactly like Pterodactyl's.
                if let Some(p) = local_ports.get(&n.uuid) {
                    attrs["daemon_local_port"] = json!(p);
                }
                item("node", attrs)
            })
            .collect();
        if inc.has("allocations") {
            if can(auth, AppResource::Allocations) {
                let allocs: Vec<Allocation> = fetch_in(
                    st,
                    "SELECT * FROM allocations WHERE node_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                let owners: Vec<u32> = allocs.iter().map(|a| a.node_id).collect();
                let rendered = render_allocations(st, auth, allocs, inc.sub("allocations")).await?;
                for (o, n) in out.iter_mut().zip(&nodes) {
                    let list = rendered
                        .iter()
                        .zip(&owners)
                        .filter(|(_, x)| **x == n.id)
                        .map(|(r, _)| r.clone())
                        .collect();
                    attach(o, "allocations", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "allocations", null_resource()));
            }
        }
        if inc.has("location") {
            if can(auth, AppResource::Locations) {
                let lids = uniq(nodes.iter().map(|n| n.location_id).collect());
                let locs: Vec<Location> =
                    fetch_in(st, "SELECT * FROM locations WHERE id IN", &lids, "").await?;
                let rendered =
                    render_locations(st, auth, locs.clone(), inc.sub("location")).await?;
                let by: HashMap<u32, Value> = locs.iter().map(|l| l.id).zip(rendered).collect();
                for (o, n) in out.iter_mut().zip(&nodes) {
                    attach(
                        o,
                        "location",
                        by.get(&n.location_id)
                            .cloned()
                            .unwrap_or_else(null_resource),
                    );
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "location", null_resource()));
            }
        }
        if inc.has("servers") {
            if can(auth, AppResource::Servers) {
                let servers: Vec<Server> = fetch_in(
                    st,
                    "SELECT * FROM servers WHERE node_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                let owners: Vec<u32> = servers.iter().map(|s| s.node_id).collect();
                let rendered = render_servers(st, auth, servers, inc.sub("servers")).await?;
                for (o, n) in out.iter_mut().zip(&nodes) {
                    let list = rendered
                        .iter()
                        .zip(&owners)
                        .filter(|(_, x)| **x == n.id)
                        .map(|(r, _)| r.clone())
                        .collect();
                    attach(o, "servers", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "servers", null_resource()));
            }
        }
        Ok(out)
    })
}

pub fn render_allocations<'a>(
    st: &'a AppState,
    auth: &'a Auth,
    allocs: Vec<Allocation>,
    inc: Inc,
) -> BoxFuture<'a, ApiResult<Vec<Value>>> {
    Box::pin(async move {
        let mut out: Vec<Value> = allocs
            .iter()
            .map(|a| item("allocation", allocation_attrs(a)))
            .collect();
        if inc.has("node") {
            if can(auth, AppResource::Nodes) {
                let ids = uniq(allocs.iter().map(|a| a.node_id).collect());
                let nodes: Vec<Node> =
                    fetch_in(st, "SELECT * FROM nodes WHERE id IN", &ids, "").await?;
                let nids: Vec<u32> = nodes.iter().map(|n| n.id).collect();
                let rendered = render_nodes(st, auth, nodes, inc.sub("node"), None).await?;
                let by: HashMap<u32, Value> = nids.into_iter().zip(rendered).collect();
                for (o, a) in out.iter_mut().zip(&allocs) {
                    attach(
                        o,
                        "node",
                        by.get(&a.node_id).cloned().unwrap_or_else(null_resource),
                    );
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "node", null_resource()));
            }
        }
        if inc.has("server") {
            let allowed = can(auth, AppResource::Servers);
            let ids = uniq(allocs.iter().filter_map(|a| a.server_id).collect());
            let by: HashMap<u32, Value> = if allowed && !ids.is_empty() {
                let servers: Vec<Server> =
                    fetch_in(st, "SELECT * FROM servers WHERE id IN", &ids, "").await?;
                let sids: Vec<u32> = servers.iter().map(|s| s.id).collect();
                sids.into_iter()
                    .zip(render_servers(st, auth, servers, inc.sub("server")).await?)
                    .collect()
            } else {
                HashMap::new()
            };
            for (o, a) in out.iter_mut().zip(&allocs) {
                let rel = a
                    .server_id
                    .and_then(|id| by.get(&id).cloned())
                    .filter(|_| allowed)
                    .unwrap_or_else(null_resource);
                attach(o, "server", rel);
            }
        }
        Ok(out)
    })
}

pub fn render_locations<'a>(
    st: &'a AppState,
    auth: &'a Auth,
    locs: Vec<Location>,
    inc: Inc,
) -> BoxFuture<'a, ApiResult<Vec<Value>>> {
    Box::pin(async move {
        let mut out: Vec<Value> = locs
            .iter()
            .map(|l| item("location", location_attrs(l)))
            .collect();
        let ids: Vec<u32> = locs.iter().map(|l| l.id).collect();
        if inc.has("nodes") {
            if can(auth, AppResource::Nodes) {
                let nodes: Vec<Node> = fetch_in(
                    st,
                    "SELECT * FROM nodes WHERE location_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                let owners: Vec<u32> = nodes.iter().map(|n| n.location_id).collect();
                let rendered = render_nodes(st, auth, nodes, inc.sub("nodes"), None).await?;
                for (o, l) in out.iter_mut().zip(&locs) {
                    let list = rendered
                        .iter()
                        .zip(&owners)
                        .filter(|(_, x)| **x == l.id)
                        .map(|(r, _)| r.clone())
                        .collect();
                    attach(o, "nodes", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "nodes", null_resource()));
            }
        }
        if inc.has("servers") {
            if can(auth, AppResource::Servers) {
                let rows: Vec<Server> = fetch_in(st, "SELECT servers.* FROM servers JOIN nodes ON nodes.id = servers.node_id WHERE nodes.location_id IN", &ids, " ORDER BY servers.id").await?;
                let node_loc: HashMap<u32, u32> = {
                    let nids = uniq(rows.iter().map(|s| s.node_id).collect());
                    let ns: Vec<Node> =
                        fetch_in(st, "SELECT * FROM nodes WHERE id IN", &nids, "").await?;
                    ns.into_iter().map(|n| (n.id, n.location_id)).collect()
                };
                let owners: Vec<u32> = rows
                    .iter()
                    .map(|s| node_loc.get(&s.node_id).copied().unwrap_or(0))
                    .collect();
                let rendered = render_servers(st, auth, rows, inc.sub("servers")).await?;
                for (o, l) in out.iter_mut().zip(&locs) {
                    let list = rendered
                        .iter()
                        .zip(&owners)
                        .filter(|(_, x)| **x == l.id)
                        .map(|(r, _)| r.clone())
                        .collect();
                    attach(o, "servers", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "servers", null_resource()));
            }
        }
        Ok(out)
    })
}

/// Build each server's `container.environment` in three queries for the whole page.
pub async fn environments(st: &AppState, servers: &[Server]) -> ApiResult<Vec<Map<String, Value>>> {
    let egg_ids = uniq(servers.iter().map(|s| s.egg_id).collect());
    let server_ids: Vec<u32> = servers.iter().map(|s| s.id).collect();
    let node_ids = uniq(servers.iter().map(|s| s.node_id).collect());
    let vars: Vec<EggVariable> = fetch_in(
        st,
        "SELECT * FROM egg_variables WHERE egg_id IN",
        &egg_ids,
        " ORDER BY id",
    )
    .await?;
    let values: Vec<ServerVariable> = fetch_in(
        st,
        "SELECT * FROM server_variables WHERE server_id IN",
        &server_ids,
        " ORDER BY id",
    )
    .await?;
    let locs: Vec<(u32, String)> = if node_ids.is_empty() {
        vec![]
    } else {
        let sql = format!("SELECT nodes.id, locations.short FROM nodes JOIN locations ON locations.id = nodes.location_id WHERE nodes.id IN ({})", placeholders(node_ids.len()));
        let mut q = sqlx::query_as::<_, (u32, String)>(&sql);
        for id in &node_ids {
            q = q.bind(id);
        }
        q.fetch_all(&st.db).await?
    };
    let loc: HashMap<u32, String> = locs.into_iter().collect();
    let mut value_map: HashMap<(u32, u32), String> = HashMap::new();
    for v in values {
        if let Some(sid) = v.server_id {
            value_map.insert((sid, v.variable_id), v.variable_value);
        }
    }
    Ok(servers
        .iter()
        .map(|s| {
            let mut env = Map::new();
            for v in vars.iter().filter(|v| v.egg_id == s.egg_id) {
                let val = value_map
                    .get(&(s.id, v.id))
                    .cloned()
                    .unwrap_or_else(|| v.default_value.clone());
                env.insert(v.env_variable.clone(), json!(val));
            }
            env.insert("STARTUP".into(), json!(s.startup));
            env.insert("P_SERVER_LOCATION".into(), json!(loc.get(&s.node_id)));
            env.insert("P_SERVER_UUID".into(), json!(s.uuid));
            env.insert(
                "P_SERVER_ALLOCATION_LIMIT".into(),
                json!(s.allocation_limit),
            );
            env
        })
        .collect())
}

pub fn server_attrs(s: &Server, env: Map<String, Value>) -> Value {
    let installed =
        s.status.as_deref() != Some("installing") && s.status.as_deref() != Some("install_failed");
    json!({
        "id": s.id, "external_id": s.external_id, "uuid": s.uuid, "identifier": s.uuid_short, "name": s.name,
        "description": s.description, "status": s.status, "suspended": s.status.as_deref() == Some("suspended"),
        "limits": { "memory": s.memory, "swap": s.swap, "disk": s.disk, "io": s.io, "cpu": s.cpu, "threads": s.threads, "oom_disabled": s.oom_disabled != 0 },
        "feature_limits": { "databases": s.database_limit, "allocations": s.allocation_limit, "backups": s.backup_limit },
        "user": s.owner_id, "node": s.node_id, "allocation": s.allocation_id, "nest": s.nest_id, "egg": s.egg_id,
        "container": { "startup_command": s.startup, "image": s.image, "installed": if installed { 1 } else { 0 }, "environment": env, "skip_scripts": s.skip_scripts },
        "updated_at": ts(&s.updated_at), "created_at": ts(&s.created_at),
    })
}

pub fn render_servers<'a>(
    st: &'a AppState,
    auth: &'a Auth,
    servers: Vec<Server>,
    inc: Inc,
) -> BoxFuture<'a, ApiResult<Vec<Value>>> {
    Box::pin(async move {
        let envs = environments(st, &servers).await?;
        let mut out: Vec<Value> = servers
            .iter()
            .zip(envs)
            .map(|(s, e)| item("server", server_attrs(s, e)))
            .collect();
        let ids: Vec<u32> = servers.iter().map(|s| s.id).collect();
        // Helper closures can't be async; spell each include out.
        if inc.has("allocations") {
            if can(auth, AppResource::Allocations) {
                let allocs: Vec<Allocation> = fetch_in(
                    st,
                    "SELECT * FROM allocations WHERE server_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                let owners: Vec<u32> = allocs.iter().map(|a| a.server_id.unwrap_or(0)).collect();
                let rendered = render_allocations(st, auth, allocs, inc.sub("allocations")).await?;
                for (o, s) in out.iter_mut().zip(&servers) {
                    let list = rendered
                        .iter()
                        .zip(&owners)
                        .filter(|(_, x)| **x == s.id)
                        .map(|(r, _)| r.clone())
                        .collect();
                    attach(o, "allocations", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "allocations", null_resource()));
            }
        }
        if inc.has("user") {
            if can(auth, AppResource::Users) {
                let uids = uniq(servers.iter().map(|s| s.owner_id).collect());
                let users: Vec<User> =
                    fetch_in(st, "SELECT * FROM users WHERE id IN", &uids, "").await?;
                let keys: Vec<u32> = users.iter().map(|u| u.id).collect();
                let by: HashMap<u32, Value> = keys
                    .into_iter()
                    .zip(render_users(st, auth, users, inc.sub("user")).await?)
                    .collect();
                for (o, s) in out.iter_mut().zip(&servers) {
                    attach(
                        o,
                        "user",
                        by.get(&s.owner_id).cloned().unwrap_or_else(null_resource),
                    );
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "user", null_resource()));
            }
        }
        if inc.has("subusers") {
            if can(auth, AppResource::Users) {
                let subs: Vec<Subuser> = fetch_in(
                    st,
                    "SELECT * FROM subusers WHERE server_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                for (o, s) in out.iter_mut().zip(&servers) {
                    let list = subs
                        .iter()
                        .filter(|x| x.server_id == s.id)
                        .map(|x| item("subuser", subuser_attrs(x)))
                        .collect();
                    attach(o, "subusers", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "subusers", null_resource()));
            }
        }
        if inc.has("nest") {
            if can(auth, AppResource::Nests) {
                let nids = uniq(servers.iter().map(|s| s.nest_id).collect());
                let nests: Vec<Nest> =
                    fetch_in(st, "SELECT * FROM nests WHERE id IN", &nids, "").await?;
                let keys: Vec<u32> = nests.iter().map(|n| n.id).collect();
                let by: HashMap<u32, Value> = keys
                    .into_iter()
                    .zip(render_nests(st, auth, nests, inc.sub("nest")).await?)
                    .collect();
                for (o, s) in out.iter_mut().zip(&servers) {
                    attach(
                        o,
                        "nest",
                        by.get(&s.nest_id).cloned().unwrap_or_else(null_resource),
                    );
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "nest", null_resource()));
            }
        }
        if inc.has("egg") {
            if can(auth, AppResource::Eggs) {
                let eids = uniq(servers.iter().map(|s| s.egg_id).collect());
                let eggs: Vec<Egg> =
                    fetch_in(st, "SELECT * FROM eggs WHERE id IN", &eids, "").await?;
                let keys: Vec<u32> = eggs.iter().map(|e| e.id).collect();
                let by: HashMap<u32, Value> = keys
                    .into_iter()
                    .zip(render_eggs(st, auth, eggs, inc.sub("egg")).await?)
                    .collect();
                for (o, s) in out.iter_mut().zip(&servers) {
                    attach(
                        o,
                        "egg",
                        by.get(&s.egg_id).cloned().unwrap_or_else(null_resource),
                    );
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "egg", null_resource()));
            }
        }
        if inc.has("variables") {
            if can(auth, AppResource::Servers) {
                let eids = uniq(servers.iter().map(|s| s.egg_id).collect());
                let vars: Vec<EggVariable> = fetch_in(
                    st,
                    "SELECT * FROM egg_variables WHERE egg_id IN",
                    &eids,
                    " ORDER BY id",
                )
                .await?;
                let values: Vec<ServerVariable> = fetch_in(
                    st,
                    "SELECT * FROM server_variables WHERE server_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                for (o, s) in out.iter_mut().zip(&servers) {
                    let list = vars
                        .iter()
                        .filter(|v| v.egg_id == s.egg_id)
                        .map(|v| {
                            let sv = values
                                .iter()
                                .rev()
                                .find(|x| x.server_id == Some(s.id) && x.variable_id == v.id)
                                .map(|x| &x.variable_value);
                            item("server_variable", server_variable_attrs(v, sv))
                        })
                        .collect();
                    attach(o, "variables", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "variables", null_resource()));
            }
        }
        if inc.has("location") {
            if can(auth, AppResource::Locations) {
                let nids = uniq(servers.iter().map(|s| s.node_id).collect());
                let nodes: Vec<Node> =
                    fetch_in(st, "SELECT * FROM nodes WHERE id IN", &nids, "").await?;
                let lids = uniq(nodes.iter().map(|n| n.location_id).collect());
                let locs: Vec<Location> =
                    fetch_in(st, "SELECT * FROM locations WHERE id IN", &lids, "").await?;
                let keys: Vec<u32> = locs.iter().map(|l| l.id).collect();
                let by: HashMap<u32, Value> = keys
                    .into_iter()
                    .zip(render_locations(st, auth, locs, inc.sub("location")).await?)
                    .collect();
                let node_loc: HashMap<u32, u32> =
                    nodes.iter().map(|n| (n.id, n.location_id)).collect();
                for (o, s) in out.iter_mut().zip(&servers) {
                    let rel = node_loc
                        .get(&s.node_id)
                        .and_then(|l| by.get(l).cloned())
                        .unwrap_or_else(null_resource);
                    attach(o, "location", rel);
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "location", null_resource()));
            }
        }
        if inc.has("node") {
            if can(auth, AppResource::Nodes) {
                let nids = uniq(servers.iter().map(|s| s.node_id).collect());
                let nodes: Vec<Node> =
                    fetch_in(st, "SELECT * FROM nodes WHERE id IN", &nids, "").await?;
                let keys: Vec<u32> = nodes.iter().map(|n| n.id).collect();
                let by: HashMap<u32, Value> = keys
                    .into_iter()
                    .zip(render_nodes(st, auth, nodes, inc.sub("node"), None).await?)
                    .collect();
                for (o, s) in out.iter_mut().zip(&servers) {
                    attach(
                        o,
                        "node",
                        by.get(&s.node_id).cloned().unwrap_or_else(null_resource),
                    );
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "node", null_resource()));
            }
        }
        if inc.has("databases") {
            if can(auth, AppResource::ServerDatabases) {
                let dbs: Vec<Database> = fetch_in(
                    st,
                    "SELECT * FROM `databases` WHERE server_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                let owners: Vec<u32> = dbs.iter().map(|d| d.server_id).collect();
                let rendered =
                    render_databases(st, auth, dbs, inc.sub("databases"), "databases").await?;
                for (o, s) in out.iter_mut().zip(&servers) {
                    let list = rendered
                        .iter()
                        .zip(&owners)
                        .filter(|(_, x)| **x == s.id)
                        .map(|(r, _)| r.clone())
                        .collect();
                    attach(o, "databases", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "databases", null_resource()));
            }
        }
        if inc.has("transfer") {
            // Pterodactyl lists `transfer` as an include but has no transformer for it;
            // Ribbon returns the active transfer, if any.
            let rows: Vec<ServerTransfer> = fetch_in(
                st,
                "SELECT * FROM server_transfers WHERE successful IS NULL AND server_id IN",
                &ids,
                " ORDER BY id DESC",
            )
            .await?;
            for (o, s) in out.iter_mut().zip(&servers) {
                let rel = rows
                    .iter()
                    .find(|t| t.server_id == s.id)
                    .map(|t| item("server_transfer", transfer_attrs(t)))
                    .unwrap_or_else(null_resource);
                attach(o, "transfer", rel);
            }
        }
        Ok(out)
    })
}

pub fn transfer_attrs(t: &ServerTransfer) -> Value {
    let parse = |s: &Option<String>| {
        s.as_deref()
            .and_then(|x| serde_json::from_str::<Value>(x).ok())
            .unwrap_or(json!([]))
    };
    json!({
        "id": t.id, "server_id": t.server_id, "successful": t.successful, "old_node": t.old_node, "new_node": t.new_node,
        "old_allocation": t.old_allocation, "new_allocation": t.new_allocation,
        "old_additional_allocations": parse(&t.old_additional_allocations), "new_additional_allocations": parse(&t.new_additional_allocations),
        "archived": t.archived, "created_at": ts(&t.created_at), "updated_at": ts(&t.updated_at),
    })
}

pub fn render_nests<'a>(
    st: &'a AppState,
    auth: &'a Auth,
    nests: Vec<Nest>,
    inc: Inc,
) -> BoxFuture<'a, ApiResult<Vec<Value>>> {
    Box::pin(async move {
        let mut out: Vec<Value> = nests.iter().map(|n| item("nest", nest_attrs(n))).collect();
        let ids: Vec<u32> = nests.iter().map(|n| n.id).collect();
        if inc.has("eggs") {
            if can(auth, AppResource::Eggs) {
                let eggs: Vec<Egg> = fetch_in(
                    st,
                    "SELECT * FROM eggs WHERE nest_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                let owners: Vec<u32> = eggs.iter().map(|e| e.nest_id).collect();
                let rendered = render_eggs(st, auth, eggs, inc.sub("eggs")).await?;
                for (o, n) in out.iter_mut().zip(&nests) {
                    let list = rendered
                        .iter()
                        .zip(&owners)
                        .filter(|(_, x)| **x == n.id)
                        .map(|(r, _)| r.clone())
                        .collect();
                    attach(o, "eggs", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "eggs", null_resource()));
            }
        }
        if inc.has("servers") {
            if can(auth, AppResource::Servers) {
                let servers: Vec<Server> = fetch_in(
                    st,
                    "SELECT * FROM servers WHERE nest_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                let owners: Vec<u32> = servers.iter().map(|s| s.nest_id).collect();
                let rendered = render_servers(st, auth, servers, inc.sub("servers")).await?;
                for (o, n) in out.iter_mut().zip(&nests) {
                    let list = rendered
                        .iter()
                        .zip(&owners)
                        .filter(|(_, x)| **x == n.id)
                        .map(|(r, _)| r.clone())
                        .collect();
                    attach(o, "servers", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "servers", null_resource()));
            }
        }
        Ok(out)
    })
}

pub fn render_eggs<'a>(
    st: &'a AppState,
    auth: &'a Auth,
    eggs: Vec<Egg>,
    inc: Inc,
) -> BoxFuture<'a, ApiResult<Vec<Value>>> {
    Box::pin(async move {
        let mut out: Vec<Value> = eggs.iter().map(|e| item("egg", egg_attrs(e))).collect();
        let ids: Vec<u32> = eggs.iter().map(|e| e.id).collect();
        if inc.has("nest") {
            if can(auth, AppResource::Nests) {
                let nids = uniq(eggs.iter().map(|e| e.nest_id).collect());
                let nests: Vec<Nest> =
                    fetch_in(st, "SELECT * FROM nests WHERE id IN", &nids, "").await?;
                let keys: Vec<u32> = nests.iter().map(|n| n.id).collect();
                let by: HashMap<u32, Value> = keys
                    .into_iter()
                    .zip(render_nests(st, auth, nests, inc.sub("nest")).await?)
                    .collect();
                for (o, e) in out.iter_mut().zip(&eggs) {
                    attach(
                        o,
                        "nest",
                        by.get(&e.nest_id).cloned().unwrap_or_else(null_resource),
                    );
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "nest", null_resource()));
            }
        }
        if inc.has("servers") {
            if can(auth, AppResource::Servers) {
                let servers: Vec<Server> = fetch_in(
                    st,
                    "SELECT * FROM servers WHERE egg_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                let owners: Vec<u32> = servers.iter().map(|s| s.egg_id).collect();
                let rendered = render_servers(st, auth, servers, inc.sub("servers")).await?;
                for (o, e) in out.iter_mut().zip(&eggs) {
                    let list = rendered
                        .iter()
                        .zip(&owners)
                        .filter(|(_, x)| **x == e.id)
                        .map(|(r, _)| r.clone())
                        .collect();
                    attach(o, "servers", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "servers", null_resource()));
            }
        }
        if inc.has("config") || inc.has("script") {
            let pids = uniq(
                eggs.iter()
                    .flat_map(|e| [e.config_from, e.copy_script_from])
                    .flatten()
                    .collect(),
            );
            let parents: HashMap<u32, Egg> =
                fetch_in::<Egg>(st, "SELECT * FROM eggs WHERE id IN", &pids, "")
                    .await?
                    .into_iter()
                    .map(|e| (e.id, e))
                    .collect();
            for (o, e) in out.iter_mut().zip(&eggs) {
                if inc.has("config") {
                    let rel = match e.config_from {
                        None => null_resource(),
                        Some(pid) => {
                            let p = parents.get(&pid);
                            let pick = |own: &Option<String>,
                                        f: fn(&Egg) -> &Option<String>|
                             -> Option<String> {
                                own.clone().or_else(|| p.and_then(|p| f(p).clone()))
                            };
                            json!({ "object": null, "attributes": {
                                "files": json_text(&pick(&e.config_files, |x| &x.config_files)),
                                "startup": json_text(&pick(&e.config_startup, |x| &x.config_startup)),
                                "stop": pick(&e.config_stop, |x| &x.config_stop),
                                "logs": json_text(&pick(&e.config_logs, |x| &x.config_logs)),
                            }})
                        }
                    };
                    attach(o, "config", rel);
                }
                if inc.has("script") {
                    let rel = match e.copy_script_from {
                        None => null_resource(),
                        Some(pid) => {
                            let p = parents.get(&pid);
                            let install = if e.script_install.is_some() {
                                e.script_install.clone()
                            } else {
                                p.and_then(|p| p.script_install.clone())
                            };
                            json!({ "object": null, "attributes": {
                                "privileged": e.script_is_privileged,
                                "install": install,
                                "entry": p.map(|p| p.script_entry.clone()).unwrap_or_else(|| e.script_entry.clone()),
                                "container": p.map(|p| p.script_container.clone()).unwrap_or_else(|| e.script_container.clone()),
                            }})
                        }
                    };
                    attach(o, "script", rel);
                }
            }
        }
        if inc.has("variables") {
            if can(auth, AppResource::Eggs) {
                let vars: Vec<EggVariable> = fetch_in(
                    st,
                    "SELECT * FROM egg_variables WHERE egg_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                for (o, e) in out.iter_mut().zip(&eggs) {
                    let list = vars
                        .iter()
                        .filter(|v| v.egg_id == e.id)
                        .map(|v| item("egg_variable", egg_variable_attrs(v)))
                        .collect();
                    attach(o, "variables", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "variables", null_resource()));
            }
        }
        // Fractal renders includes in the transformer's order, which puts
        // `config`/`script` before `variables` and after `servers`.
        Ok(out)
    })
}

/// Server databases; `object` is the item name (`server_database`, or `databases` inside a server include).
pub fn render_databases<'a>(
    st: &'a AppState,
    auth: &'a Auth,
    dbs: Vec<Database>,
    inc: Inc,
    object: &'a str,
) -> BoxFuture<'a, ApiResult<Vec<Value>>> {
    Box::pin(async move {
        let mut out: Vec<Value> = dbs
            .iter()
            .map(|d| item(object, database_attrs(d)))
            .collect();
        if inc.has("password") {
            for (o, d) in out.iter_mut().zip(&dbs) {
                let pw = st.enc.decrypt(&d.password).unwrap_or_default();
                attach(
                    o,
                    "password",
                    json!({ "object": "database_password", "attributes": { "password": pw } }),
                );
            }
        }
        if inc.has("host") {
            if can(auth, AppResource::DatabaseHosts) {
                let hids = uniq(dbs.iter().map(|d| d.database_host_id).collect());
                let hosts: Vec<DatabaseHost> =
                    fetch_in(st, "SELECT * FROM database_hosts WHERE id IN", &hids, "").await?;
                let keys: Vec<u32> = hosts.iter().map(|h| h.id).collect();
                let by: HashMap<u32, Value> = keys
                    .into_iter()
                    .zip(render_db_hosts(st, auth, hosts, inc.sub("host")).await?)
                    .collect();
                for (o, d) in out.iter_mut().zip(&dbs) {
                    attach(
                        o,
                        "host",
                        by.get(&d.database_host_id)
                            .cloned()
                            .unwrap_or_else(null_resource),
                    );
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "host", null_resource()));
            }
        }
        Ok(out)
    })
}

pub fn render_db_hosts<'a>(
    st: &'a AppState,
    auth: &'a Auth,
    hosts: Vec<DatabaseHost>,
    inc: Inc,
) -> BoxFuture<'a, ApiResult<Vec<Value>>> {
    Box::pin(async move {
        let mut out: Vec<Value> = hosts
            .iter()
            .map(|h| item("database_host", db_host_attrs(h)))
            .collect();
        if inc.has("databases") {
            if can(auth, AppResource::ServerDatabases) {
                let ids: Vec<u32> = hosts.iter().map(|h| h.id).collect();
                let dbs: Vec<Database> = fetch_in(
                    st,
                    "SELECT * FROM `databases` WHERE database_host_id IN",
                    &ids,
                    " ORDER BY id",
                )
                .await?;
                let owners: Vec<u32> = dbs.iter().map(|d| d.database_host_id).collect();
                let rendered =
                    render_databases(st, auth, dbs, inc.sub("databases"), "server_database")
                        .await?;
                for (o, h) in out.iter_mut().zip(&hosts) {
                    let list = rendered
                        .iter()
                        .zip(&owners)
                        .filter(|(_, x)| **x == h.id)
                        .map(|(r, _)| r.clone())
                        .collect();
                    attach(o, "databases", list_rel(list));
                }
            } else {
                out.iter_mut()
                    .for_each(|o| attach(o, "databases", null_resource()));
            }
        }
        Ok(out)
    })
}

pub fn render_mounts<'a>(
    st: &'a AppState,
    auth: &'a Auth,
    mounts: Vec<Mount>,
    inc: Inc,
) -> BoxFuture<'a, ApiResult<Vec<Value>>> {
    Box::pin(async move {
        let mut out: Vec<Value> = mounts
            .iter()
            .map(|m| item("mount", mount_attrs(m)))
            .collect();
        let ids: Vec<u32> = mounts.iter().map(|m| m.id).collect();
        if inc.has("eggs") {
            let links: Vec<EggMount> =
                fetch_in(st, "SELECT * FROM egg_mount WHERE mount_id IN", &ids, "").await?;
            let eids = uniq(links.iter().map(|l| l.egg_id).collect());
            let eggs: Vec<Egg> =
                fetch_in(st, "SELECT * FROM eggs WHERE id IN", &eids, " ORDER BY id").await?;
            let keys: Vec<u32> = eggs.iter().map(|e| e.id).collect();
            let rendered: HashMap<u32, Value> = keys
                .into_iter()
                .zip(render_eggs(st, auth, eggs, inc.sub("eggs")).await?)
                .collect();
            for (o, m) in out.iter_mut().zip(&mounts) {
                let mut mine: Vec<u32> = links
                    .iter()
                    .filter(|l| l.mount_id == m.id)
                    .map(|l| l.egg_id)
                    .collect();
                mine.sort();
                attach(
                    o,
                    "eggs",
                    list_rel(
                        mine.iter()
                            .filter_map(|id| rendered.get(id).cloned())
                            .collect(),
                    ),
                );
            }
        }
        if inc.has("nodes") {
            let links: Vec<MountNode> =
                fetch_in(st, "SELECT * FROM mount_node WHERE mount_id IN", &ids, "").await?;
            let nids = uniq(links.iter().map(|l| l.node_id).collect());
            let nodes: Vec<Node> =
                fetch_in(st, "SELECT * FROM nodes WHERE id IN", &nids, " ORDER BY id").await?;
            let keys: Vec<u32> = nodes.iter().map(|n| n.id).collect();
            let rendered: HashMap<u32, Value> = keys
                .into_iter()
                .zip(render_nodes(st, auth, nodes, inc.sub("nodes"), None).await?)
                .collect();
            for (o, m) in out.iter_mut().zip(&mounts) {
                let mut mine: Vec<u32> = links
                    .iter()
                    .filter(|l| l.mount_id == m.id)
                    .map(|l| l.node_id)
                    .collect();
                mine.sort();
                attach(
                    o,
                    "nodes",
                    list_rel(
                        mine.iter()
                            .filter_map(|id| rendered.get(id).cloned())
                            .collect(),
                    ),
                );
            }
        }
        if inc.has("servers") {
            let links: Vec<MountServer> =
                fetch_in(st, "SELECT * FROM mount_server WHERE mount_id IN", &ids, "").await?;
            let sids = uniq(links.iter().map(|l| l.server_id).collect());
            let servers: Vec<Server> = fetch_in(
                st,
                "SELECT * FROM servers WHERE id IN",
                &sids,
                " ORDER BY id",
            )
            .await?;
            let keys: Vec<u32> = servers.iter().map(|s| s.id).collect();
            let rendered: HashMap<u32, Value> = keys
                .into_iter()
                .zip(render_servers(st, auth, servers, inc.sub("servers")).await?)
                .collect();
            for (o, m) in out.iter_mut().zip(&mounts) {
                let mut mine: Vec<u32> = links
                    .iter()
                    .filter(|l| l.mount_id == m.id)
                    .map(|l| l.server_id)
                    .collect();
                mine.sort();
                attach(
                    o,
                    "servers",
                    list_rel(
                        mine.iter()
                            .filter_map(|id| rendered.get(id).cloned())
                            .collect(),
                    ),
                );
            }
        }
        Ok(out)
    })
}

/// Render one row with a renderer and return the single item.
pub async fn one(fut: BoxFuture<'_, ApiResult<Vec<Value>>>) -> ApiResult<Value> {
    Ok(fut.await?.into_iter().next().unwrap_or(Value::Null))
}
