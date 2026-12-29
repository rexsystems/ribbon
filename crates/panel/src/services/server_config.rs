//! The server configuration handed to node daemons (Wings / ribbon-wings) through
//! the Remote API: the `settings` block (what Pterodactyl's
//! `ServerConfigurationStructureService` builds) and the
//! `process_configuration` block (what `EggConfigurationService` builds,
//! including the panel-side `{{server.*}}` / `{{env.*}}` placeholder
//! replacement in egg config files).
//!
//! Loading is split from building: `load_contexts` fetches everything for a
//! batch of servers in a handful of queries, and the builders are pure
//! functions over a `ServerContext`, which keeps them easy to test.

use std::collections::HashMap;

use anyhow::{anyhow, Result};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Map, Value};
use sqlx::Row;

use crate::db::Db;
use crate::models::{Allocation, Egg, Mount, Server};

/// One egg variable with the server's own value, if it has one.
#[derive(Debug, Clone)]
pub struct VariableValue {
    pub env_variable: String,
    pub server_value: Option<String>,
    pub default_value: String,
}

/// Everything needed to describe one server to its daemon.
#[derive(Debug, Clone)]
pub struct ServerContext {
    pub server: Server,
    pub egg: Egg,
    /// The egg named by `config_from`, if any.
    pub config_parent: Option<Egg>,
    pub location_short: Option<String>,
    /// The primary allocation (`allocation_id`).
    pub primary: Option<Allocation>,
    /// Every allocation assigned to the server, on any node.
    pub allocations: Vec<Allocation>,
    pub variables: Vec<VariableValue>,
    pub mounts: Vec<Mount>,
    /// The admin accepted the Minecraft EULA for every server (`EULA_SETTING`).
    pub accept_eula: bool,
}

/// `settings` key of "Accept the Minecraft EULA on every server".
pub const EULA_SETTING: &str = "ribbon:eula:auto_accept";

// ---------------------------------------------------------------- loading

fn placeholders(n: usize) -> String {
    vec!["?"; n.max(1)].join(", ")
}

/// Load the contexts for a batch of servers, keeping their order.
pub async fn load_contexts(db: &Db, servers: Vec<Server>) -> Result<Vec<ServerContext>> {
    if servers.is_empty() {
        return Ok(vec![]);
    }
    let server_ids: Vec<u32> = servers.iter().map(|s| s.id).collect();

    // Eggs, plus the eggs they inherit their configuration from.
    let mut egg_ids: Vec<u32> = servers.iter().map(|s| s.egg_id).collect();
    egg_ids.sort_unstable();
    egg_ids.dedup();
    let mut eggs: HashMap<u32, Egg> = HashMap::new();
    let mut wanted = egg_ids.clone();
    for _ in 0..2 {
        let missing: Vec<u32> = wanted
            .iter()
            .copied()
            .filter(|id| !eggs.contains_key(id))
            .collect();
        if missing.is_empty() {
            break;
        }
        let sql = format!(
            "SELECT * FROM eggs WHERE id IN ({})",
            placeholders(missing.len())
        );
        let mut q = sqlx::query_as::<_, Egg>(&sql);
        for id in &missing {
            q = q.bind(id);
        }
        for e in q.fetch_all(db).await? {
            eggs.insert(e.id, e);
        }
        wanted = eggs.values().filter_map(|e| e.config_from).collect();
    }

    // Location short codes by node.
    let mut node_ids: Vec<u32> = servers.iter().map(|s| s.node_id).collect();
    node_ids.sort_unstable();
    node_ids.dedup();
    let sql = format!(
        "SELECT nodes.id AS node_id, locations.short FROM nodes JOIN locations ON locations.id = nodes.location_id WHERE nodes.id IN ({})",
        placeholders(node_ids.len())
    );
    let mut q = sqlx::query(&sql);
    for id in &node_ids {
        q = q.bind(id);
    }
    let mut locations: HashMap<u32, String> = HashMap::new();
    for row in q.fetch_all(db).await? {
        locations.insert(row.try_get("node_id")?, row.try_get("short")?);
    }

    // Allocations: assigned ones plus the primary ones.
    let primary_ids: Vec<u32> = servers.iter().map(|s| s.allocation_id).collect();
    let sql = format!(
        "SELECT * FROM allocations WHERE server_id IN ({}) OR id IN ({}) ORDER BY id",
        placeholders(server_ids.len()),
        placeholders(primary_ids.len())
    );
    let mut q = sqlx::query_as::<_, Allocation>(&sql);
    for id in server_ids.iter().chain(primary_ids.iter()) {
        q = q.bind(id);
    }
    let all_allocations = q.fetch_all(db).await?;

    // Egg variables and the servers' values.
    let sql = format!(
        "SELECT id, egg_id, env_variable, default_value FROM egg_variables WHERE egg_id IN ({}) ORDER BY id",
        placeholders(egg_ids.len())
    );
    let mut q = sqlx::query(&sql);
    for id in &egg_ids {
        q = q.bind(id);
    }
    let mut egg_vars: HashMap<u32, Vec<(u32, String, String)>> = HashMap::new();
    for row in q.fetch_all(db).await? {
        let egg_id: u32 = row.try_get("egg_id")?;
        egg_vars.entry(egg_id).or_default().push((
            row.try_get("id")?,
            row.try_get("env_variable")?,
            row.try_get("default_value")?,
        ));
    }
    let sql = format!(
        "SELECT server_id, variable_id, variable_value FROM server_variables WHERE server_id IN ({}) ORDER BY id",
        placeholders(server_ids.len())
    );
    let mut q = sqlx::query(&sql);
    for id in &server_ids {
        q = q.bind(id);
    }
    let mut values: HashMap<(u32, u32), String> = HashMap::new();
    for row in q.fetch_all(db).await? {
        let sid: Option<u32> = row.try_get("server_id")?;
        if let Some(sid) = sid {
            values.insert(
                (sid, row.try_get("variable_id")?),
                row.try_get("variable_value")?,
            );
        }
    }

    // Mounts attached to the servers.
    let sql = format!(
        "SELECT mount_server.server_id AS server_id, mounts.* FROM mounts JOIN mount_server ON mount_server.mount_id = mounts.id WHERE mount_server.server_id IN ({}) ORDER BY mounts.id",
        placeholders(server_ids.len())
    );
    let mut q = sqlx::query(&sql);
    for id in &server_ids {
        q = q.bind(id);
    }
    let mut mounts: HashMap<u32, Vec<Mount>> = HashMap::new();
    for row in q.fetch_all(db).await? {
        let sid: u32 = row.try_get("server_id")?;
        mounts.entry(sid).or_default().push(Mount {
            id: row.try_get("id")?,
            uuid: row.try_get("uuid")?,
            name: row.try_get("name")?,
            description: row.try_get("description")?,
            source: row.try_get("source")?,
            target: row.try_get("target")?,
            read_only: row.try_get("read_only")?,
            user_mountable: row.try_get("user_mountable")?,
        });
    }

    let accept_eula = crate::db::setting(db, EULA_SETTING).await?.as_deref() == Some("true");

    let mut out = Vec::with_capacity(servers.len());
    for server in servers {
        let egg = eggs.get(&server.egg_id).cloned().ok_or_else(|| {
            anyhow!(
                "server {} references missing egg {}",
                server.id,
                server.egg_id
            )
        })?;
        let config_parent = egg.config_from.and_then(|id| eggs.get(&id).cloned());
        let variables = egg_vars
            .get(&server.egg_id)
            .map(|vars| {
                vars.iter()
                    .map(|(vid, env, default)| VariableValue {
                        env_variable: env.clone(),
                        server_value: values.get(&(server.id, *vid)).cloned(),
                        default_value: default.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(ServerContext {
            location_short: locations.get(&server.node_id).cloned(),
            primary: all_allocations
                .iter()
                .find(|a| a.id == server.allocation_id)
                .cloned(),
            allocations: all_allocations
                .iter()
                .filter(|a| a.server_id == Some(server.id))
                .cloned()
                .collect(),
            mounts: mounts.remove(&server.id).unwrap_or_default(),
            variables,
            config_parent,
            accept_eula,
            egg,
            server,
        });
    }
    Ok(out)
}

pub async fn load_context(db: &Db, server: Server) -> Result<ServerContext> {
    load_contexts(db, vec![server])
        .await?
        .pop()
        .ok_or_else(|| anyhow!("server context not loaded"))
}

/// `{"settings": ..., "process_configuration": ...}` for one server, as the
/// Remote API's `GET /servers/{uuid}` returns it.
pub async fn for_server(db: &Db, server: Server) -> Result<Value> {
    let ctx = load_context(db, server).await?;
    Ok(json!({ "settings": settings(&ctx), "process_configuration": process_configuration(&ctx) }))
}

// ---------------------------------------------------------------- settings

/// Environment variables like Pterodactyl's `EnvironmentService`: egg
/// variables (server value or default), then the panel's own keys.
pub fn environment(ctx: &ServerContext) -> Map<String, Value> {
    let mut env = Map::new();
    for v in &ctx.variables {
        let value = v
            .server_value
            .clone()
            .unwrap_or_else(|| v.default_value.clone());
        env.insert(v.env_variable.clone(), Value::String(value));
    }
    env.insert("STARTUP".into(), Value::String(ctx.server.startup.clone()));
    env.insert(
        "P_SERVER_LOCATION".into(),
        ctx.location_short
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    env.insert(
        "P_SERVER_UUID".into(),
        Value::String(ctx.server.uuid.clone()),
    );
    env.insert(
        "P_SERVER_ALLOCATION_LIMIT".into(),
        ctx.server
            .allocation_limit
            .map(Value::from)
            .unwrap_or(Value::Null),
    );
    env
}

/// `{ip: [ports]}` grouped in first-seen order; an empty PHP array (`[]`) when
/// there is nothing to group.
fn group_ports<'a>(allocs: impl Iterator<Item = &'a Allocation>) -> Value {
    let mut map = Map::new();
    for a in allocs {
        let entry = map.entry(a.ip.clone()).or_insert_with(|| json!([]));
        if let Some(list) = entry.as_array_mut() {
            list.push(json!(a.port));
        }
    }
    if map.is_empty() {
        json!([])
    } else {
        Value::Object(map)
    }
}

fn file_denylist(ctx: &ServerContext) -> Value {
    let source = if ctx.egg.config_from.is_none() {
        Some(&ctx.egg)
    } else {
        ctx.config_parent.as_ref()
    };
    source
        .and_then(|e| e.file_denylist.as_ref().map(|j| j.0.clone()))
        .unwrap_or(Value::Null)
}

fn default_allocation(ctx: &ServerContext) -> Value {
    json!({
        "ip": ctx.primary.as_ref().map(|a| Value::String(a.ip.clone())).unwrap_or(Value::Null),
        "port": ctx.primary.as_ref().map(|a| json!(a.port)).unwrap_or(Value::Null),
    })
}

/// The Wings `settings` block (`returnCurrentFormat`).
pub fn settings(ctx: &ServerContext) -> Value {
    let s = &ctx.server;
    let oom = s.oom_disabled != 0;
    let mounts: Vec<Value> = ctx
        .mounts
        .iter()
        .map(|m| json!({ "source": m.source, "target": m.target, "read_only": m.read_only != 0 }))
        .collect();
    json!({
        "uuid": s.uuid,
        "meta": { "name": s.name, "description": s.description },
        "suspended": s.status.as_deref() == Some("suspended"),
        "environment": Value::Object(environment(ctx)),
        "invocation": s.startup,
        "skip_egg_scripts": s.skip_scripts,
        "build": {
            "memory_limit": s.memory,
            "swap": s.swap,
            "io_weight": s.io,
            "cpu_limit": s.cpu,
            "threads": s.threads,
            "disk_space": s.disk,
            "oom_disabled": oom,
        },
        "container": { "image": s.image, "oom_disabled": oom, "requires_rebuild": false },
        "allocations": {
            "force_outgoing_ip": ctx.egg.force_outgoing_ip,
            "default": default_allocation(ctx),
            "mappings": group_ports(ctx.allocations.iter().filter(|a| a.node_id == s.node_id)),
        },
        "mounts": mounts,
        "egg": { "id": ctx.egg.uuid, "file_denylist": file_denylist(ctx) },
    })
}

/// The old daemon's structure (`returnLegacyFormat`), which egg placeholders
/// like `{{server.build.default.port}}` are resolved against.
pub fn legacy_structure(ctx: &ServerContext) -> Value {
    let s = &ctx.server;
    json!({
        "uuid": s.uuid,
        "build": {
            "default": default_allocation(ctx),
            "ports": group_ports(ctx.allocations.iter()),
            "env": Value::Object(environment(ctx)),
            "oom_disabled": s.oom_disabled != 0,
            "memory": s.memory,
            "swap": s.swap,
            "io": s.io,
            "cpu": s.cpu,
            "threads": s.threads,
            "disk": s.disk,
            "image": s.image,
        },
        "service": { "egg": ctx.egg.uuid, "skip_scripts": s.skip_scripts },
        "rebuild": false,
        "suspended": if s.status.as_deref() == Some("suspended") { 1 } else { 0 },
    })
}

// ---------------------------------------------------------------- process configuration

/// An egg config value with `config_from` inheritance (a null own value means
/// inherit, like Pterodactyl's `inherit_*` accessors).
fn inherited<'a>(
    ctx: &'a ServerContext,
    pick: impl Fn(&'a Egg) -> &'a Option<String>,
) -> Option<&'a str> {
    match (pick(&ctx.egg), ctx.egg.config_from, &ctx.config_parent) {
        (Some(own), _, _) => Some(own.as_str()),
        (None, Some(_), Some(parent)) => pick(parent).as_deref(),
        _ => None,
    }
}

/// The `process_configuration` block (`EggConfigurationService::handle`).
pub fn process_configuration(ctx: &ServerContext) -> Value {
    let structure = legacy_structure(ctx);
    let configs = inherited(ctx, |e| &e.config_files)
        .and_then(|t| serde_json::from_str::<Value>(t).ok())
        .unwrap_or(Value::Null);
    let startup = inherited(ctx, |e| &e.config_startup)
        .and_then(|t| serde_json::from_str::<Value>(t).ok())
        .unwrap_or(Value::Null);
    let stop = inherited(ctx, |e| &e.config_stop).unwrap_or("");
    let mut configs = replace_placeholders(&configs, &structure);
    let is_eula = |c: &Value| {
        c["file"]
            .as_str()
            .is_some_and(|f| f.trim_start_matches('/') == "eula.txt")
    };
    // Daemons apply these files before every start, stock Wings included.
    if ctx.accept_eula && has_feature(ctx, "eula") && !configs.iter().any(is_eula) {
        configs.push(json!({
            "file": "eula.txt",
            "parser": "properties",
            "replace": [{ "match": "eula", "replace_with": "true" }],
        }));
    }
    json!({
        "startup": convert_startup(&startup),
        "stop": convert_stop(stop),
        "configs": configs,
    })
}

/// Whether the egg (or the one it inherits from) lists `feature`.
fn has_feature(ctx: &ServerContext, feature: &str) -> bool {
    let features = match (&ctx.egg.features, &ctx.config_parent) {
        (Some(own), _) => Some(own),
        (None, Some(parent)) => parent.features.as_ref(),
        _ => None,
    };
    features
        .and_then(|f| f.0.as_array())
        .is_some_and(|l| l.iter().any(|v| v == feature))
}

/// `done` always becomes a list; `strip_ansi` defaults to false.
pub fn convert_startup(startup: &Value) -> Value {
    let done = match startup.get("done") {
        Some(Value::String(s)) => json!([s]),
        Some(other) => other.clone(),
        None => Value::Null,
    };
    let strip_ansi = match startup.get("strip_ansi") {
        None | Some(Value::Null) => Value::Bool(false),
        Some(v) => v.clone(),
    };
    json!({ "done": done, "user_interaction": [], "strip_ansi": strip_ansi })
}

/// A stop value starting with `^` is a signal (`^C` → `C`), anything else a
/// console command.
pub fn convert_stop(stop: &str) -> Value {
    match stop.strip_prefix('^') {
        Some(signal) => json!({ "type": "signal", "value": signal.to_ascii_uppercase() }),
        None => json!({ "type": "command", "value": stop }),
    }
}

/// Turn the egg's `config_files` (`{file: {parser, find: {...}}}`) into the
/// list Wings reads, with placeholders resolved.
pub fn replace_placeholders(configs: &Value, structure: &Value) -> Vec<Value> {
    let Value::Object(files) = configs else {
        return vec![];
    };
    let mut out = Vec::new();
    for (file, data) in files {
        let Value::Object(data) = data else { continue };
        let Some(find) = data.get("find").filter(|f| !f.is_null()) else {
            continue;
        };
        let mut append = data.clone();
        append.insert("file".into(), Value::String(file.clone()));
        let entries: Vec<(Value, Value)> = match iterate(find, structure) {
            Value::Object(m) => m.into_iter().map(|(k, v)| (Value::String(k), v)).collect(),
            Value::Array(a) => a
                .into_iter()
                .enumerate()
                .map(|(i, v)| (json!(i), v))
                .collect(),
            _ => vec![],
        };
        let mut replace = Vec::new();
        for (key, value) in entries {
            match value {
                Value::Object(m) => {
                    for (if_value, with) in m {
                        replace.push(
                            json!({ "match": key, "if_value": if_value, "replace_with": with }),
                        );
                    }
                }
                other => replace.push(json!({ "match": key, "replace_with": other })),
            }
        }
        append.insert("replace".into(), Value::Array(replace));
        append.shift_remove("find");
        out.push(Value::Object(append));
    }
    out
}

/// Walk nested find values, replacing placeholders in every leaf.
fn iterate(data: &Value, structure: &Value) -> Value {
    match data {
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| (k.clone(), iterate_leaf(v, structure)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(|v| iterate_leaf(v, structure)).collect()),
        other => other.clone(),
    }
}

fn iterate_leaf(v: &Value, structure: &Value) -> Value {
    match v {
        Value::Object(_) | Value::Array(_) => iterate(v, structure),
        other => match_and_replace(other, structure),
    }
}

static PLACEHOLDER: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\{\{([0-9A-Za-z_.\-]*)\}\}").expect("regex"));

/// Map legacy placeholders (set by the old daemon) to their current names.
fn legacy_modifier(key: &str, value: &str) -> String {
    let replace = match key {
        "config.docker.interface" => "config.docker.network.interface",
        "server.build.env.SERVER_MEMORY" | "env.SERVER_MEMORY" => "server.build.memory",
        "server.build.env.SERVER_IP" | "env.SERVER_IP" => "server.build.default.ip",
        "server.build.env.SERVER_PORT" | "env.SERVER_PORT" => "server.build.default.port",
        _ => key,
    };
    value.replace(&format!("{{{{{key}}}}}"), &format!("{{{{{replace}}}}}"))
}

/// Laravel's `Arr::get` with dot notation; None when the path is missing.
fn arr_get<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    if let Value::Object(m) = root {
        if let Some(v) = m.get(key) {
            return Some(v);
        }
    }
    let mut cur = root;
    for seg in key.split('.') {
        cur = match cur {
            Value::Object(m) => m.get(seg)?,
            Value::Array(a) => a.get(seg.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

/// How PHP's `str_replace` turns a scalar into a string; None for arrays and
/// objects (which PHP would refuse).
fn php_scalar(v: Option<&Value>) -> Option<String> {
    Some(match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(true)) => "1".into(),
        Some(Value::Bool(false)) => String::new(),
        Some(Value::Number(n)) => n.to_string(),
        Some(_) => return None,
    })
}

/// Replace `{{server.*}}` and `{{env.*}}` placeholders in a string value with
/// values from the legacy structure; `{{config.*}}` is left to the daemon.
fn match_and_replace(value: &Value, structure: &Value) -> Value {
    let Value::String(original) = value else {
        return value.clone();
    };
    let keys: Vec<String> = PLACEHOLDER
        .captures_iter(original)
        .map(|c| c[1].to_string())
        .collect();
    let mut s = original.clone();
    for key in keys {
        if !(key.starts_with("server.") || key.starts_with("env.") || key.starts_with("config.")) {
            continue;
        }
        s = legacy_modifier(&key, &s);
        if key.starts_with("config.") {
            continue;
        }
        let path = match key.strip_prefix("server.") {
            Some(rest) => rest.to_string(),
            None => format!("build.env.{}", &key["env.".len()..]),
        };
        if let Some(plucked) = php_scalar(arr_get(structure, &path)) {
            s = s.replace(&format!("{{{{{key}}}}}"), &plucked);
        }
    }
    Value::String(s)
}

// ---------------------------------------------------------------- install script

/// The installation script for a server's egg, following `copy_script_from`
/// like Pterodactyl's `copy_script_*` accessors.
pub struct InstallScript {
    pub container_image: String,
    pub entrypoint: String,
    pub script: Option<String>,
}

pub fn install_script(egg: &Egg, script_from: Option<&Egg>) -> InstallScript {
    match (egg.copy_script_from, script_from) {
        (Some(_), Some(src)) => InstallScript {
            container_image: src.script_container.clone(),
            entrypoint: src.script_entry.clone(),
            script: egg
                .script_install
                .clone()
                .or_else(|| src.script_install.clone()),
        },
        _ => InstallScript {
            container_image: egg.script_container.clone(),
            entrypoint: egg.script_entry.clone(),
            script: egg.script_install.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::types::Json;

    fn egg(id: u32) -> Egg {
        Egg {
            id,
            uuid: format!("egg-{id}"),
            nest_id: 1,
            author: "a@b.c".into(),
            name: "Egg".into(),
            description: None,
            features: None,
            docker_images: None,
            file_denylist: Some(Json(json!([]))),
            update_url: None,
            config_files: Some("{}".into()),
            config_startup: Some(r#"{"done":"Done"}"#.into()),
            config_logs: Some("{}".into()),
            config_stop: Some("stop".into()),
            config_from: None,
            startup: Some("run".into()),
            script_container: "alpine".into(),
            copy_script_from: None,
            script_entry: "ash".into(),
            script_is_privileged: true,
            script_install: Some("echo".into()),
            created_at: None,
            updated_at: None,
            force_outgoing_ip: false,
        }
    }

    fn alloc(id: u32, node: u32, ip: &str, port: u32, server: u32) -> Allocation {
        Allocation {
            id,
            node_id: node,
            ip: ip.into(),
            ip_alias: None,
            port,
            server_id: Some(server),
            notes: None,
            created_at: None,
            updated_at: None,
        }
    }

    fn server() -> Server {
        Server {
            id: 11,
            external_id: None,
            uuid: "11111111-0000-4000-8000-000000000001".into(),
            uuid_short: "11111111".into(),
            node_id: 1,
            name: "Paper one".into(),
            description: "A paper server".into(),
            status: None,
            skip_scripts: false,
            owner_id: 2,
            memory: 2048,
            swap: 0,
            disk: 5000,
            io: 500,
            cpu: 200,
            threads: None,
            oom_disabled: 1,
            allocation_id: 100,
            nest_id: 1,
            egg_id: 5,
            startup: "java -Xmx{{SERVER_MEMORY}}M -jar {{SERVER_JARFILE}}".into(),
            image: "ghcr.io/pterodactyl/yolks:java_21".into(),
            allocation_limit: Some(3),
            database_limit: Some(1),
            backup_limit: 2,
            created_at: None,
            updated_at: None,
            installed_at: None,
        }
    }

    fn ctx() -> ServerContext {
        let mut e = egg(5);
        e.uuid = "a05bccc5-ef5e-468d-91ae-319de7918476".into();
        e.config_files = Some(r#"{"server.properties":{"parser":"properties","find":{"server-ip":"0.0.0.0","server-port":"{{server.build.default.port}}","query.port":"{{server.build.default.port}}"}}}"#.into());
        e.config_startup = Some(r#"{"done":")! For help, type "}"#.into());
        let allocations = vec![
            alloc(100, 1, "127.0.0.1", 26000, 11),
            alloc(101, 1, "127.0.0.1", 26001, 11),
            alloc(102, 1, "10.0.0.5", 26002, 11),
        ];
        ServerContext {
            accept_eula: false,
            server: server(),
            egg: e,
            config_parent: None,
            location_short: Some("ro".into()),
            primary: Some(allocations[0].clone()),
            allocations,
            variables: vec![
                VariableValue {
                    env_variable: "MINECRAFT_VERSION".into(),
                    server_value: Some("latest".into()),
                    default_value: "latest".into(),
                },
                VariableValue {
                    env_variable: "SERVER_JARFILE".into(),
                    server_value: Some("paper.jar".into()),
                    default_value: "server.jar".into(),
                },
                VariableValue {
                    env_variable: "DL_PATH".into(),
                    server_value: Some(String::new()),
                    default_value: String::new(),
                },
                VariableValue {
                    env_variable: "BUILD_NUMBER".into(),
                    server_value: Some("123".into()),
                    default_value: "latest".into(),
                },
            ],
            mounts: vec![
                Mount {
                    id: 1,
                    uuid: "m1".into(),
                    name: "shared".into(),
                    description: None,
                    source: "/srv/shared".into(),
                    target: "/shared".into(),
                    read_only: 1,
                    user_mountable: 1,
                },
                Mount {
                    id: 2,
                    uuid: "m2".into(),
                    name: "other".into(),
                    description: None,
                    source: "/srv/other".into(),
                    target: "/other".into(),
                    read_only: 0,
                    user_mountable: 0,
                },
            ],
        }
    }

    /// Captured from Pterodactyl 1.15.3's `GET /api/remote/servers/{uuid}` for the same rows.
    #[test]
    fn matches_reference_paper_server() {
        let expected = json!({
            "settings": {
                "uuid": "11111111-0000-4000-8000-000000000001",
                "meta": {"name": "Paper one", "description": "A paper server"},
                "suspended": false,
                "environment": {
                    "MINECRAFT_VERSION": "latest", "SERVER_JARFILE": "paper.jar", "DL_PATH": "", "BUILD_NUMBER": "123",
                    "STARTUP": "java -Xmx{{SERVER_MEMORY}}M -jar {{SERVER_JARFILE}}",
                    "P_SERVER_LOCATION": "ro", "P_SERVER_UUID": "11111111-0000-4000-8000-000000000001", "P_SERVER_ALLOCATION_LIMIT": 3
                },
                "invocation": "java -Xmx{{SERVER_MEMORY}}M -jar {{SERVER_JARFILE}}",
                "skip_egg_scripts": false,
                "build": {"memory_limit": 2048, "swap": 0, "io_weight": 500, "cpu_limit": 200, "threads": null, "disk_space": 5000, "oom_disabled": true},
                "container": {"image": "ghcr.io/pterodactyl/yolks:java_21", "oom_disabled": true, "requires_rebuild": false},
                "allocations": {"force_outgoing_ip": false, "default": {"ip": "127.0.0.1", "port": 26000}, "mappings": {"127.0.0.1": [26000, 26001], "10.0.0.5": [26002]}},
                "mounts": [{"source": "/srv/shared", "target": "/shared", "read_only": true}, {"source": "/srv/other", "target": "/other", "read_only": false}],
                "egg": {"id": "a05bccc5-ef5e-468d-91ae-319de7918476", "file_denylist": []}
            },
            "process_configuration": {
                "startup": {"done": [")! For help, type "], "user_interaction": [], "strip_ansi": false},
                "stop": {"type": "command", "value": "stop"},
                "configs": [{"parser": "properties", "file": "server.properties", "replace": [
                    {"match": "server-ip", "replace_with": "0.0.0.0"},
                    {"match": "server-port", "replace_with": "26000"},
                    {"match": "query.port", "replace_with": "26000"}
                ]}]
            }
        });
        let c = ctx();
        let got =
            json!({ "settings": settings(&c), "process_configuration": process_configuration(&c) });
        assert_eq!(
            serde_json::to_string(&got).unwrap(),
            serde_json::to_string(&expected).unwrap()
        );
    }

    /// Placeholder rules, compared with what Pterodactyl produced for egg 17 of the compat fixtures.
    #[test]
    fn placeholder_rules_match_reference() {
        let mut c = ctx();
        c.server.memory = 768;
        c.server.threads = Some("0-1".into());
        c.primary = Some(alloc(106, 1, "127.0.0.1", 26006, 11));
        c.allocations = vec![alloc(106, 1, "127.0.0.1", 26006, 11)];
        c.variables = vec![VariableValue {
            env_variable: "MY_VAR".into(),
            server_value: None,
            default_value: "default-my".into(),
        }];
        c.egg.config_stop = Some("^c".into());
        c.egg.config_startup =
            Some(r#"{"done":[")! For help, type ","Done ("],"strip_ansi":true}"#.into());
        c.egg.config_files = Some(
            json!({
                "server.properties": {"parser": "properties", "find": {
                    "query.port": "{{server.build.env.SERVER_PORT}}",
                    "memory": "{{env.SERVER_MEMORY}} MB / {{server.build.memory}} / {{env.SERVER_MEMORY}}",
                    "my-var": "{{env.MY_VAR}}-{{server.build.env.MY_VAR}}",
                    "threads": "[{{server.build.threads}}]",
                    "oom": "x{{server.build.oom_disabled}}y",
                    "missing": "{{server.build.nope.nope}}|{{env.NOPE}}|{{other.thing}}",
                    "iface": "{{config.docker.interface}} {{config.docker.network.name}}",
                    "number": 25565, "flag": true, "nothing": null
                }},
                "config.yml": {"parser": "yaml", "find": {
                    "servers.*.address": {"127.0.0.1": "{{config.docker.interface}}", "25565": "{{env.SERVER_IP}}"},
                    "nested": {"a": {"b": "{{server.build.default.ip}}"}, "list": ["{{server.build.memory}}", 3]}
                }},
                "extra.json": {"file": "renamed.json", "parser": "json", "find": {"x": "{{server.uuid}}"}, "replace": "keep?"},
                "broken.txt": "not an object",
                "nofind.ini": {"parser": "ini"},
                "list.yml": {"parser": "yaml", "find": ["a", "{{server.build.default.port}}"]}
            })
            .to_string(),
        );
        let got = process_configuration(&c);
        let expected = json!({
            "startup": {"done": [")! For help, type ", "Done ("], "user_interaction": [], "strip_ansi": true},
            "stop": {"type": "signal", "value": "C"},
            "configs": [
                {"parser": "properties", "file": "server.properties", "replace": [
                    {"match": "query.port", "replace_with": "{{server.build.default.port}}"},
                    {"match": "memory", "replace_with": "768 MB / 768 / 768"},
                    {"match": "my-var", "replace_with": "default-my-default-my"},
                    {"match": "threads", "replace_with": "[0-1]"},
                    {"match": "oom", "replace_with": "x1y"},
                    {"match": "missing", "replace_with": "||{{other.thing}}"},
                    {"match": "iface", "replace_with": "{{config.docker.network.interface}} {{config.docker.network.name}}"},
                    {"match": "number", "replace_with": 25565},
                    {"match": "flag", "replace_with": true},
                    {"match": "nothing", "replace_with": null}
                ]},
                {"parser": "yaml", "file": "config.yml", "replace": [
                    {"match": "servers.*.address", "if_value": "127.0.0.1", "replace_with": "{{config.docker.network.interface}}"},
                    {"match": "servers.*.address", "if_value": "25565", "replace_with": "{{server.build.default.ip}}"},
                    {"match": "nested", "if_value": "a", "replace_with": {"b": "127.0.0.1"}},
                    {"match": "nested", "if_value": "list", "replace_with": ["768", 3]}
                ]},
                {"file": "extra.json", "parser": "json", "replace": [{"match": "x", "replace_with": "11111111-0000-4000-8000-000000000001"}]},
                {"parser": "yaml", "file": "list.yml", "replace": [{"match": 0, "replace_with": "a"}, {"match": 1, "replace_with": "26006"}]}
            ]
        });
        assert_eq!(
            serde_json::to_string(&got).unwrap(),
            serde_json::to_string(&expected).unwrap()
        );
    }

    #[test]
    fn inheritance_uses_parent_config_and_denylist() {
        let mut c = ctx();
        let parent = c.egg.clone();
        let mut child = egg(16);
        child.config_from = Some(5);
        child.config_files = None;
        child.config_startup = None;
        child.config_stop = None;
        child.file_denylist = Some(Json(json!(["child-only.txt"])));
        c.egg = child;
        c.config_parent = Some(parent);
        let pc = process_configuration(&c);
        assert_eq!(pc["stop"], json!({"type": "command", "value": "stop"}));
        assert_eq!(
            pc["configs"][0]["replace"][1]["replace_with"],
            json!("26000")
        );
        // Pterodactyl always takes the parent's deny list when config_from is set.
        assert_eq!(settings(&c)["egg"]["file_denylist"], json!([]));
    }

    #[test]
    fn install_script_inheritance() {
        let mut child = egg(16);
        child.copy_script_from = Some(4);
        child.script_install = None;
        let mut src = egg(4);
        src.script_container = "installer:alpine".into();
        src.script_install = Some("install".into());
        let s = install_script(&child, Some(&src));
        assert_eq!(
            (s.container_image.as_str(), s.script.as_deref()),
            ("installer:alpine", Some("install"))
        );
        child.script_install = Some("own".into());
        assert_eq!(
            install_script(&child, Some(&src)).script.as_deref(),
            Some("own")
        );
    }

    #[test]
    fn stop_and_startup_conversion() {
        assert_eq!(
            convert_stop("^SIGKILL"),
            json!({"type": "signal", "value": "SIGKILL"})
        );
        assert_eq!(
            convert_stop("end"),
            json!({"type": "command", "value": "end"})
        );
        assert_eq!(
            convert_startup(&json!({"done": "x", "strip_ansi": null})),
            json!({"done": ["x"], "user_interaction": [], "strip_ansi": false})
        );
    }

    #[test]
    fn eula_accepted_for_every_minecraft_server() {
        let files = |c: &ServerContext| process_configuration(c)["configs"].clone();
        let mut c = ctx();
        c.egg.features = Some(Json(json!(["eula", "java_version"])));
        c.egg.config_files = Some("{}".into());
        assert_eq!(files(&c), json!([]));
        c.accept_eula = true;
        assert_eq!(
            files(&c),
            json!([{ "file": "eula.txt", "parser": "properties", "replace": [{ "match": "eula", "replace_with": "true" }] }])
        );
        // An egg that writes eula.txt itself keeps its own rule.
        c.egg.config_files =
            Some(r#"{"eula.txt":{"parser":"file","find":{"eula":"eula=x"}}}"#.into());
        assert_eq!(files(&c).as_array().unwrap().len(), 1);
        assert_eq!(files(&c)[0]["parser"], "file");
        // Not a Minecraft egg.
        c.egg.config_files = Some("{}".into());
        c.egg.features = Some(Json(json!(["steam_disk_space"])));
        assert_eq!(files(&c), json!([]));
    }
}
