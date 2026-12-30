//! Client API transformers (same attribute names, order and types as
//! Pterodactyl's `Transformers/Api/Client`), with batch loading so lists don't
//! run a query per row.

use std::collections::{HashMap, HashSet};

use once_cell::sync::Lazy;
use serde_json::{json, Map, Value};

use super::common::{realtime_identifier, user_can};
use crate::auth::Auth;
use crate::error::ApiResult;
use crate::fractal::{item, list, null_resource, ts};
use crate::models::{
    ActivityLog, Allocation, ApiKey, Backup, Egg, Node, Schedule, Server, ServerTransfer, Subuser,
    Task, User, UserSshKey,
};
use crate::state::AppState;

pub fn placeholders(n: usize) -> String {
    vec!["?"; n.max(1)].join(", ")
}

/// Server variable with its egg definition (`$server->variables`).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct VarRow {
    pub sid: u32,
    pub id: u32,
    pub name: String,
    pub description: String,
    pub env_variable: String,
    pub default_value: String,
    pub user_viewable: u8,
    pub user_editable: u8,
    pub rules: Option<String>,
    pub server_value: Option<String>,
}

pub async fn variables_for(
    state: &AppState,
    server_ids: &[u32],
) -> ApiResult<HashMap<u32, Vec<VarRow>>> {
    let mut out: HashMap<u32, Vec<VarRow>> = HashMap::new();
    if server_ids.is_empty() {
        return Ok(out);
    }
    let sql = format!(
        "SELECT s.id AS sid, ev.id, ev.name, ev.description, ev.env_variable, ev.default_value, ev.user_viewable, ev.user_editable, ev.rules, sv.variable_value AS server_value
         FROM servers s JOIN egg_variables ev ON ev.egg_id = s.egg_id
         LEFT JOIN server_variables sv ON sv.variable_id = ev.id AND sv.server_id = s.id
         WHERE s.id IN ({}) ORDER BY ev.id",
        placeholders(server_ids.len())
    );
    let mut q = sqlx::query_as::<_, VarRow>(&sql);
    for id in server_ids {
        q = q.bind(id);
    }
    for r in q.fetch_all(&state.db).await? {
        out.entry(r.sid).or_default().push(r);
    }
    Ok(out)
}

pub fn egg_variable(v: &VarRow) -> Value {
    item(
        "egg_variable",
        json!({
            "name": v.name,
            "description": v.description,
            "env_variable": v.env_variable,
            "default_value": v.default_value,
            "server_value": v.server_value,
            "is_editable": v.user_editable != 0,
            "rules": v.rules,
        }),
    )
}

/// `StartupCommandService`.
pub fn startup_command(
    server: &Server,
    primary: Option<&Allocation>,
    vars: &[VarRow],
    hide_all: bool,
) -> String {
    let mut pairs: Vec<(String, String)> = vec![
        ("{{SERVER_MEMORY}}".into(), server.memory.to_string()),
        (
            "{{SERVER_IP}}".into(),
            primary.map(|a| a.ip.clone()).unwrap_or_default(),
        ),
        (
            "{{SERVER_PORT}}".into(),
            primary.map(|a| a.port.to_string()).unwrap_or_default(),
        ),
    ];
    for v in vars {
        let value = if v.user_viewable != 0 && !hide_all {
            v.server_value
                .clone()
                .unwrap_or_else(|| v.default_value.clone())
        } else {
            "[hidden]".into()
        };
        pairs.push((format!("{{{{{}}}}}", v.env_variable), value));
    }
    let mut s = server.startup.clone();
    for (f, r) in pairs {
        if s.contains(&f) {
            s = s.replace(&f, &r);
        }
    }
    s
}

pub fn allocation(a: &Allocation, server_allocation_id: Option<u32>, hide_notes: bool) -> Value {
    item(
        "allocation",
        json!({
            "id": a.id,
            "ip": a.ip,
            "ip_alias": a.ip_alias,
            "port": a.port,
            "notes": if hide_notes { Value::Null } else { json!(a.notes) },
            "is_default": server_allocation_id == Some(a.id),
        }),
    )
}

pub fn user(u: &User) -> Value {
    json!({
        "uuid": u.uuid,
        "identifier": realtime_identifier("user", &u.uuid),
        "username": u.username,
        "email": u.email,
        "image": format!("https://gravatar.com/avatar/{}", crate::crypto::md5_hex(&u.email.to_lowercase())),
        "2fa_enabled": u.use_totp != 0,
        "created_at": ts(&u.created_at),
    })
}

pub fn subuser(u: &User, s: &Subuser) -> Value {
    let mut attrs = user(u);
    attrs["permissions"] = s
        .permissions
        .as_ref()
        .map(|j| j.0.clone())
        .unwrap_or(Value::Null);
    item("server_subuser", attrs)
}

pub fn account(u: &User) -> Value {
    item(
        "user",
        json!({
            "id": u.id,
            "admin": u.root_admin != 0,
            "username": u.username,
            "email": u.email,
            "first_name": u.name_first,
            "last_name": u.name_last,
            "language": u.language,
        }),
    )
}

pub fn api_key(k: &ApiKey) -> Value {
    let ips: Value = k
        .allowed_ips
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(json!([]));
    item(
        "api_key",
        json!({
            "identifier": k.identifier,
            "description": k.memo,
            "allowed_ips": ips,
            "last_used_at": ts(&k.last_used_at),
            "created_at": ts(&k.created_at),
        }),
    )
}

pub fn ssh_key(k: &UserSshKey) -> Value {
    item(
        "ssh_key",
        json!({
            "name": k.name,
            "fingerprint": k.fingerprint,
            "public_key": k.public_key,
            "created_at": ts(&k.created_at),
        }),
    )
}

pub fn backup(b: &Backup) -> Value {
    item(
        "backup",
        json!({
            "uuid": b.uuid,
            "is_successful": b.is_successful,
            "is_locked": b.is_locked != 0,
            "name": b.name,
            "ignored_files": serde_json::from_str::<Value>(&b.ignored_files).unwrap_or(json!([])),
            "checksum": b.checksum,
            "bytes": b.bytes,
            "created_at": ts(&b.created_at),
            "completed_at": ts(&b.completed_at),
        }),
    )
}

pub fn task(t: &Task) -> Value {
    item(
        "schedule_task",
        json!({
            "id": t.id,
            "sequence_id": t.sequence_id,
            "action": t.action,
            "payload": t.payload,
            "time_offset": t.time_offset,
            "is_queued": t.is_queued,
            "continue_on_failure": t.continue_on_failure != 0,
            "created_at": ts(&t.created_at),
            "updated_at": ts(&t.updated_at),
        }),
    )
}

pub fn schedule(s: &Schedule, tasks: &[Task]) -> Value {
    let mut it = item(
        "server_schedule",
        json!({
            "id": s.id,
            "name": s.name,
            "cron": {
                "day_of_week": s.cron_day_of_week,
                "day_of_month": s.cron_day_of_month,
                "month": s.cron_month,
                "hour": s.cron_hour,
                "minute": s.cron_minute,
            },
            "is_active": s.is_active,
            "is_processing": s.is_processing,
            "only_when_online": s.only_when_online != 0,
            "last_run_at": ts(&s.last_run_at),
            "next_run_at": ts(&s.next_run_at),
            "created_at": ts(&s.created_at),
            "updated_at": ts(&s.updated_at),
        }),
    );
    it["attributes"]["relationships"] = json!({ "tasks": list(tasks.iter().map(task).collect()) });
    it
}

pub async fn tasks_for(
    state: &AppState,
    schedule_ids: &[u32],
) -> ApiResult<HashMap<u32, Vec<Task>>> {
    let mut out: HashMap<u32, Vec<Task>> = HashMap::new();
    if schedule_ids.is_empty() {
        return Ok(out);
    }
    let sql = format!(
        "SELECT * FROM tasks WHERE schedule_id IN ({}) ORDER BY schedule_id, sequence_id, id",
        placeholders(schedule_ids.len())
    );
    let mut q = sqlx::query_as::<_, Task>(&sql);
    for id in schedule_ids {
        q = q.bind(id);
    }
    for t in q.fetch_all(&state.db).await? {
        out.entry(t.schedule_id).or_default().push(t);
    }
    Ok(out)
}

pub fn file_object(v: &Value) -> Value {
    let date = |k: &str| -> Value {
        let s = v.get(k).and_then(|x| x.as_str()).unwrap_or("");
        Value::String(carbon_parse(s))
    };
    item(
        "file_object",
        json!({
            "name": v.get("name").cloned().unwrap_or(Value::Null),
            "mode": v.get("mode").cloned().unwrap_or(Value::Null),
            "mode_bits": v.get("mode_bits").cloned().unwrap_or(Value::Null),
            "size": v.get("size").cloned().unwrap_or(Value::Null),
            "is_file": v.get("file").cloned().unwrap_or(Value::Bool(true)),
            "is_symlink": v.get("symlink").cloned().unwrap_or(Value::Bool(false)),
            "mimetype": v.get("mime").cloned().unwrap_or(json!("application/octet-stream")),
            "created_at": date("created"),
            "modified_at": date("modified"),
        }),
    )
}

/// What a node says about an archive or a download it works on (Ribbon only).
pub fn file_operation(v: &Value) -> Value {
    let get = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
    let progress = operation_progress(v);
    item(
        "file_operation",
        json!({
            "id": get("id"),
            "kind": get("kind"),
            "state": get("state"),
            "directory": get("directory"),
            "files": get("files"),
            "file_count": get("file_count"),
            "checking": get("checking"),
            "bytes": get("bytes"),
            "total": get("total"),
            "progress": progress,
            "result": get("result"),
            "error": get("error"),
        }),
    )
}

/// From 0 to 1, or None while the node doesn't know the total.
pub fn operation_progress(v: &Value) -> Option<f64> {
    let bytes = v.get("bytes").and_then(Value::as_f64).unwrap_or(0.0);
    let total = v.get("total").and_then(Value::as_f64).unwrap_or(0.0);
    (total > 0.0).then(|| (bytes / total).clamp(0.0, 1.0))
}

/// A backup being made or restored, from the node's list; None for anything else.
pub fn backup_operation(v: &Value) -> Option<Value> {
    let kind = v.get("kind").and_then(Value::as_str)?;
    if !matches!(kind, "backup" | "restore") {
        return None;
    }
    let get = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
    Some(item(
        "backup_operation",
        json!({
            "id": get("id"),
            "kind": kind,
            "backup": v.pointer("/files/0"),
            "state": get("state"),
            "stage": get("stage"),
            "bytes": get("bytes"),
            "total": get("total"),
            "progress": operation_progress(v),
            "error": get("error"),
        }),
    ))
}

/// A download in the list that Wings keeps: only its id and how far it is.
pub fn file_download(v: &Value) -> Value {
    let progress = v.get("Progress").and_then(Value::as_f64);
    let mut op = file_operation(&json!({
        "id": v.get("Identifier"),
        "kind": "pull",
        "state": "running",
        "files": [],
        "file_count": 1,
        "checking": false,
    }));
    op["attributes"]["progress"] = json!(progress.map(|p| p.clamp(0.0, 1.0)));
    op
}

/// `Carbon::parse($s)->toAtomString()` for the RFC 3339 timestamps Wings sends.
fn carbon_parse(s: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(s) {
        Ok(t) => t.to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        Err(_) => crate::fractal::atom(&chrono::Utc::now()),
    }
}

pub fn stats(v: &Value) -> Value {
    let g = |p: &[&str], d: Value| -> Value {
        let mut cur = v;
        for k in p {
            match cur.get(*k) {
                Some(x) => cur = x,
                None => return d,
            }
        }
        cur.clone()
    };
    item(
        "stats",
        json!({
            "current_state": g(&["state"], json!("stopped")),
            "is_suspended": g(&["is_suspended"], json!(false)),
            "resources": {
                "memory_bytes": g(&["utilization", "memory_bytes"], json!(0)),
                "cpu_absolute": g(&["utilization", "cpu_absolute"], json!(0)),
                "disk_bytes": g(&["utilization", "disk_bytes"], json!(0)),
                "network_rx_bytes": g(&["utilization", "network", "rx_bytes"], json!(0)),
                "network_tx_bytes": g(&["utilization", "network", "tx_bytes"], json!(0)),
                "uptime": g(&["utilization", "uptime"], json!(0)),
            },
        }),
    )
}

// ---------------------------------------------------------------- servers

/// Everything the server transformer needs, loaded in a few queries.
pub struct ServerBundle {
    pub nodes: HashMap<u32, Node>,
    pub eggs: HashMap<u32, Egg>,
    pub parent_features: HashMap<u32, Option<Value>>,
    pub allocations: HashMap<u32, Vec<Allocation>>,
    pub by_id: HashMap<u32, Allocation>,
    pub variables: HashMap<u32, Vec<VarRow>>,
    pub transfers: HashSet<u32>,
    pub subusers: HashMap<u32, Vec<Subuser>>,
    pub users: HashMap<u32, User>,
}

async fn fetch_in<T>(state: &AppState, sql: &str, ids: &[u32]) -> ApiResult<Vec<T>>
where
    T: for<'r> sqlx::FromRow<'r, sqlx::mysql::MySqlRow> + Send + Unpin,
{
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = sql.replace("{}", &placeholders(ids.len()));
    let mut q = sqlx::query_as::<_, T>(&sql);
    for id in ids {
        q = q.bind(id);
    }
    Ok(q.fetch_all(&state.db).await?)
}

fn uniq(v: impl Iterator<Item = u32>) -> Vec<u32> {
    let mut seen = HashSet::new();
    v.filter(|x| seen.insert(*x)).collect()
}

pub async fn load_bundle(
    state: &AppState,
    servers: &[Server],
    with_users: bool,
) -> ApiResult<ServerBundle> {
    let ids: Vec<u32> = servers.iter().map(|s| s.id).collect();
    let node_ids = uniq(servers.iter().map(|s| s.node_id));
    let egg_ids = uniq(servers.iter().map(|s| s.egg_id));
    let primary_ids = uniq(servers.iter().map(|s| s.allocation_id));
    let (nodes, eggs, allocs, primaries, variables, transfers, subs) = futures::try_join!(
        fetch_in::<Node>(state, "SELECT * FROM nodes WHERE id IN ({})", &node_ids),
        fetch_in::<Egg>(state, "SELECT * FROM eggs WHERE id IN ({})", &egg_ids),
        fetch_in::<Allocation>(
            state,
            "SELECT * FROM allocations WHERE server_id IN ({}) ORDER BY id",
            &ids
        ),
        fetch_in::<Allocation>(
            state,
            "SELECT * FROM allocations WHERE id IN ({})",
            &primary_ids
        ),
        variables_for(state, &ids),
        fetch_in::<ServerTransfer>(
            state,
            "SELECT * FROM server_transfers WHERE successful IS NULL AND server_id IN ({})",
            &ids
        ),
        fetch_in::<Subuser>(
            state,
            "SELECT * FROM subusers WHERE server_id IN ({}) ORDER BY id",
            &ids
        ),
    )?;
    let parent_ids: Vec<u32> = uniq(
        eggs.iter()
            .filter(|e| e.features.is_none())
            .filter_map(|e| e.config_from),
    );
    let parents =
        fetch_in::<Egg>(state, "SELECT * FROM eggs WHERE id IN ({})", &parent_ids).await?;
    let parent_features = parents
        .into_iter()
        .map(|e| (e.id, e.features.map(|j| j.0)))
        .collect();
    let mut allocations: HashMap<u32, Vec<Allocation>> = HashMap::new();
    for a in allocs {
        if let Some(sid) = a.server_id {
            allocations.entry(sid).or_default().push(a);
        }
    }
    let mut subusers: HashMap<u32, Vec<Subuser>> = HashMap::new();
    for s in subs {
        subusers.entry(s.server_id).or_default().push(s);
    }
    let users = if with_users {
        let uids = uniq(subusers.values().flatten().map(|s| s.user_id));
        fetch_in::<User>(state, "SELECT * FROM users WHERE id IN ({})", &uids)
            .await?
            .into_iter()
            .map(|u| (u.id, u))
            .collect()
    } else {
        HashMap::new()
    };
    Ok(ServerBundle {
        nodes: nodes.into_iter().map(|n| (n.id, n)).collect(),
        eggs: eggs.into_iter().map(|e| (e.id, e)).collect(),
        parent_features,
        allocations,
        by_id: primaries.into_iter().map(|a| (a.id, a)).collect(),
        variables,
        transfers: transfers.into_iter().map(|t| t.server_id).collect(),
        subusers,
        users,
    })
}

pub fn render_server(b: &ServerBundle, auth: &Auth, s: &Server, includes: &[String]) -> Value {
    let me = &auth.user;
    let my_sub = b
        .subusers
        .get(&s.id)
        .and_then(|l| l.iter().find(|x| x.user_id == me.id));
    let can = |p: &str| user_can(me, s, my_sub, p);
    let node = b.nodes.get(&s.node_id);
    let egg = b.eggs.get(&s.egg_id);
    let vars: &[VarRow] = b.variables.get(&s.id).map(|v| v.as_slice()).unwrap_or(&[]);
    let primary = b.by_id.get(&s.allocation_id);
    let features = egg.and_then(|e| match (&e.features, e.config_from) {
        (Some(f), _) => Some(f.0.clone()),
        (None, Some(p)) => b.parent_features.get(&p).cloned().flatten(),
        (None, None) => None,
    });
    let status = s.status.as_deref();
    let attrs = json!({
        "server_owner": me.id == s.owner_id,
        "identifier": s.uuid_short,
        "__deprecated_uuid_short": s.uuid_short,
        "server_identifier": realtime_identifier("serv", &s.uuid),
        "internal_id": s.id,
        "uuid": s.uuid,
        "name": s.name,
        "node": node.map(|n| n.name.clone()),
        "is_node_under_maintenance": node.map(|n| n.maintenance_mode).unwrap_or(false),
        "sftp_details": {
            "ip": node.map(|n| n.fqdn.clone()),
            "port": node.map(|n| n.daemon_sftp),
        },
        "description": s.description,
        "limits": {
            "memory": s.memory,
            "swap": s.swap,
            "disk": s.disk,
            "io": s.io,
            "cpu": s.cpu,
            "threads": s.threads,
            "oom_disabled": s.oom_disabled != 0,
        },
        "invocation": startup_command(s, primary, vars, !can("startup.read")),
        "docker_image": s.image,
        "egg_features": features,
        "feature_limits": {
            "databases": s.database_limit,
            "allocations": s.allocation_limit,
            "backups": s.backup_limit,
        },
        "status": s.status,
        "is_suspended": status == Some("suspended"),
        "is_installing": !crate::services::servers::is_installed(s),
        "is_transferring": b.transfers.contains(&s.id),
        "skip_scripts": s.skip_scripts,
    });
    let mut rels = Map::new();
    // Default include: allocations (only the primary, without notes, without allocation.read).
    let allocs = if can("allocation.read") {
        b.allocations
            .get(&s.id)
            .map(|l| {
                l.iter()
                    .map(|a| allocation(a, Some(s.allocation_id), false))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        primary
            .map(|a| vec![allocation(a, Some(s.allocation_id), true)])
            .unwrap_or_default()
    };
    rels.insert("allocations".into(), list(allocs));
    rels.insert(
        "variables".into(),
        if can("startup.read") {
            list(
                vars.iter()
                    .filter(|v| v.user_viewable != 0)
                    .map(egg_variable)
                    .collect(),
            )
        } else {
            null_resource()
        },
    );
    if includes.iter().any(|i| i == "egg") {
        rels.insert(
            "egg".into(),
            egg.map(|e| item("egg", json!({ "uuid": e.uuid, "name": e.name })))
                .unwrap_or_else(null_resource),
        );
    }
    if includes.iter().any(|i| i == "subusers") {
        rels.insert(
            "subusers".into(),
            if can("user.read") {
                list(
                    b.subusers
                        .get(&s.id)
                        .map(|l| {
                            l.iter()
                                .filter_map(|su| b.users.get(&su.user_id).map(|u| subuser(u, su)))
                                .collect()
                        })
                        .unwrap_or_default(),
                )
            } else {
                null_resource()
            },
        );
    }
    let mut it = item("server", attrs);
    it["attributes"]["relationships"] = Value::Object(rels);
    it
}

pub async fn render_servers(
    state: &AppState,
    auth: &Auth,
    servers: &[Server],
    includes: &[String],
) -> ApiResult<Vec<Value>> {
    let b = load_bundle(state, servers, includes.iter().any(|i| i == "subusers")).await?;
    Ok(servers
        .iter()
        .map(|s| render_server(&b, auth, s, includes))
        .collect())
}

// ---------------------------------------------------------------- activity

static LANG: Lazy<HashMap<&'static str, &'static str>> = Lazy::new(|| {
    HashMap::from([
        ("auth.fail", "Failed log in"),
        ("auth.success", "Logged in"),
        ("auth.password-reset", "Password reset"),
        ("auth.reset-password", "Requested password reset"),
        ("auth.checkpoint", "Two-factor authentication requested"),
        ("auth.recovery-token", "Used two-factor recovery token"),
        ("auth.token", "Solved two-factor challenge"),
        (
            "auth.ip-blocked",
            "Blocked request from unlisted IP address for :identifier",
        ),
        ("auth.sftp.fail", "Failed SFTP log in"),
        ("user.user.create", "Created a new user :email"),
        (
            "user.account.email-changed",
            "Changed email from :old to :new",
        ),
        ("user.account.password-changed", "Changed password"),
        ("user.api-key.create", "Created new API key :identifier"),
        ("user.api-key.delete", "Deleted API key :identifier"),
        (
            "user.ssh-key.create",
            "Added SSH key :fingerprint to account",
        ),
        (
            "user.ssh-key.delete",
            "Removed SSH key :fingerprint from account",
        ),
        ("user.two-factor.create", "Enabled two-factor auth"),
        ("user.two-factor.delete", "Disabled two-factor auth"),
        ("server.reinstall", "Reinstalled server"),
        (
            "server.console.command",
            "Executed \":command\" on the server",
        ),
        ("server.power.start", "Started the server"),
        ("server.power.stop", "Stopped the server"),
        ("server.power.restart", "Restarted the server"),
        ("server.power.kill", "Killed the server process"),
        ("server.backup.download", "Downloaded the :name backup"),
        ("server.backup.delete", "Deleted the :name backup"),
        (
            "server.backup.restore",
            "Restored the :name backup (deleted files: :truncate)",
        ),
        (
            "server.backup.restore-complete",
            "Completed restoration of the :name backup",
        ),
        (
            "server.backup.restore-failed",
            "Failed to complete restoration of the :name backup",
        ),
        ("server.backup.start", "Started a new backup :name"),
        (
            "server.backup.complete",
            "Marked the :name backup as complete",
        ),
        ("server.backup.fail", "Marked the :name backup as failed"),
        ("server.backup.lock", "Locked the :name backup"),
        ("server.backup.unlock", "Unlocked the :name backup"),
        ("server.database.create", "Created new database :name"),
        (
            "server.database.rotate-password",
            "Password rotated for database :name",
        ),
        ("server.database.delete", "Deleted database :name"),
        ("server.file.compress_one", "Compressed :directory:files.0"),
        (
            "server.file.compress_other",
            "Compressed :count files in :directory",
        ),
        ("server.file.read", "Viewed the contents of :file"),
        ("server.file.copy", "Created a copy of :file"),
        (
            "server.file.create-directory",
            "Created directory :directory:name",
        ),
        (
            "server.file.decompress",
            "Decompressed :files in :directory",
        ),
        ("server.file.delete_one", "Deleted :directory:files.0"),
        (
            "server.file.delete_other",
            "Deleted :count files in :directory",
        ),
        ("server.file.download", "Downloaded :file"),
        (
            "server.file.pull",
            "Downloaded a remote file from :url to :directory",
        ),
        (
            "server.file.rename_one",
            "Renamed :directory:files.0.from to :directory:files.0.to",
        ),
        (
            "server.file.rename_other",
            "Renamed :count files in :directory",
        ),
        ("server.file.write", "Wrote new content to :file"),
        ("server.file.upload", "Began a file upload"),
        ("server.file.uploaded", "Uploaded :directory:file"),
        (
            "server.sftp.denied",
            "Blocked SFTP access due to permissions",
        ),
        ("server.sftp.create_one", "Created :files.0"),
        ("server.sftp.create_other", "Created :count new files"),
        ("server.sftp.write_one", "Modified the contents of :files.0"),
        (
            "server.sftp.write_other",
            "Modified the contents of :count files",
        ),
        ("server.sftp.delete_one", "Deleted :files.0"),
        ("server.sftp.delete_other", "Deleted :count files"),
        (
            "server.sftp.create-directory_one",
            "Created the :files.0 directory",
        ),
        (
            "server.sftp.create-directory_other",
            "Created :count directories",
        ),
        (
            "server.sftp.rename_one",
            "Renamed :files.0.from to :files.0.to",
        ),
        ("server.sftp.rename_other", "Renamed or moved :count files"),
        (
            "server.allocation.create",
            "Added :allocation to the server",
        ),
        (
            "server.allocation.notes",
            "Updated the notes for :allocation from \":old\" to \":new\"",
        ),
        (
            "server.allocation.primary",
            "Set :allocation as the primary server allocation",
        ),
        (
            "server.allocation.delete",
            "Deleted the :allocation allocation",
        ),
        ("server.schedule.create", "Created the :name schedule"),
        ("server.schedule.update", "Updated the :name schedule"),
        (
            "server.schedule.execute",
            "Manually executed the :name schedule",
        ),
        ("server.schedule.delete", "Deleted the :name schedule"),
        (
            "server.task.create",
            "Created a new \":action\" task for the :name schedule",
        ),
        (
            "server.task.update",
            "Updated the \":action\" task for the :name schedule",
        ),
        (
            "server.task.delete",
            "Deleted a task for the :name schedule",
        ),
        (
            "server.settings.rename",
            "Renamed the server from :old to :new",
        ),
        (
            "server.settings.description",
            "Changed the server description from :old to :new",
        ),
        (
            "server.startup.edit",
            "Changed the :variable variable from \":old\" to \":new\"",
        ),
        (
            "server.startup.image",
            "Updated the Docker Image for the server from :old to :new",
        ),
        ("server.subuser.create", "Added :email as a subuser"),
        (
            "server.subuser.update",
            "Updated the subuser permissions for :email",
        ),
        ("server.subuser.delete", "Removed :email as a subuser"),
    ])
});

static PLACEHOLDER: Lazy<regex::Regex> =
    Lazy::new(|| regex::Regex::new(r":(?P<key>[\w.-]+\w)(?:[^\w:]?|$)").unwrap());

fn has_additional_metadata(event: &str, props: &Map<String, Value>) -> bool {
    if props.is_empty() {
        return false;
    }
    let key = event.replace(':', ".");
    let text = LANG
        .get(key.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("activity.{key}"));
    let mut exclude: Vec<String> = PLACEHOLDER
        .captures_iter(&text)
        .map(|c| c["key"].to_string())
        .collect();
    exclude.extend(["ip", "useragent", "using_sftp"].map(String::from));
    props.keys().any(|k| !exclude.contains(k))
}

fn properties(log: &ActivityLog, viewer: &User) -> Value {
    let Value::Object(props) = &log.properties.0 else {
        // A list of properties (written by PHP as an array) has numeric keys.
        if let Value::Array(a) = &log.properties.0 {
            if a.is_empty() {
                return json!({});
            }
            let m: Map<String, Value> = a
                .iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v.clone()))
                .collect();
            return transform_props(&m, log, viewer);
        }
        return json!({});
    };
    if props.is_empty() {
        return json!({});
    }
    transform_props(props, log, viewer)
}

fn transform_props(props: &Map<String, Value>, log: &ActivityLog, viewer: &User) -> Value {
    let actor_is_viewer = log.actor_id == Some(viewer.id as u64)
        && log.actor_type.as_deref() == Some(crate::activity::USER_CLASS);
    let mut out = Map::new();
    for (k, v) in props {
        if k == "ip" && !actor_is_viewer {
            out.insert(k.clone(), json!("[hidden]"));
            continue;
        }
        match v {
            Value::Array(a) => {
                out.insert(k.clone(), v.clone());
                out.insert(format!("{k}_count"), json!(a.len()));
            }
            Value::Object(o) => {
                out.insert(k.clone(), v.clone());
                out.insert(format!("{k}_count"), json!(o.len()));
            }
            _ if k == "directory" => {
                let raw = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    Value::Bool(true) => "1".into(),
                    Value::Bool(false) => String::new(),
                    other => other.to_string(),
                };
                let t = raw.trim_matches('/');
                out.insert(k.clone(), json!(format!("/{t}/").replace("//", "/")));
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    let counts: Vec<String> = out
        .keys()
        .filter(|k| k.ends_with("_count"))
        .cloned()
        .collect();
    if counts.len() == 1 {
        let c = out.remove(&counts[0]).unwrap_or(Value::Null);
        out.insert("count".into(), c);
    }
    Value::Object(out)
}

pub async fn render_activity(
    state: &AppState,
    auth: &Auth,
    logs: &[ActivityLog],
    with_actor: bool,
) -> ApiResult<Vec<Value>> {
    let actor_ids: Vec<u32> = uniq(
        logs.iter()
            .filter(|l| l.actor_type.as_deref() == Some(crate::activity::USER_CLASS))
            .filter_map(|l| l.actor_id.map(|i| i as u32)),
    );
    let actors: HashMap<u32, User> =
        fetch_in::<User>(state, "SELECT * FROM users WHERE id IN ({})", &actor_ids)
            .await?
            .into_iter()
            .map(|u| (u.id, u))
            .collect();
    let viewer = &auth.user;
    Ok(logs
        .iter()
        .map(|l| {
            let actor = if l.actor_type.as_deref() == Some(crate::activity::USER_CLASS) { l.actor_id.and_then(|i| actors.get(&(i as u32))) } else { None };
            let can_view_ip = actor.map(|a| a.id == viewer.id).unwrap_or(false) || viewer.root_admin == 1;
            let props_obj = match &l.properties.0 {
                Value::Object(o) => o.clone(),
                Value::Array(a) => a.iter().enumerate().map(|(i, v)| (i.to_string(), v.clone())).collect(),
                _ => Map::new(),
            };
            let mut it = item(
                "activity_log",
                json!({
                    "id": sha1_hex(&l.id.to_string()),
                    "batch": l.batch,
                    "event": l.event,
                    "is_api": l.api_key_id.is_some(),
                    "ip": if can_view_ip { json!(l.ip) } else { Value::Null },
                    "description": l.description,
                    "properties": properties(l, viewer),
                    "has_additional_metadata": has_additional_metadata(&l.event, &props_obj),
                    "timestamp": crate::fractal::atom(&l.timestamp),
                }),
            );
            if with_actor {
                it["attributes"]["relationships"] = json!({ "actor": actor.map(|a| item("user", user(a))).unwrap_or_else(null_resource) });
            }
            it
        })
        .collect())
}

fn sha1_hex(s: &str) -> String {
    use sha1::{Digest, Sha1};
    hex::encode(Sha1::digest(s.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_keys() {
        let m = |v: Value| v.as_object().unwrap().clone();
        assert!(!has_additional_metadata(
            "server:file.read",
            &m(json!({"file": "/a"}))
        ));
        assert!(has_additional_metadata(
            "server:file.read",
            &m(json!({"file": "/a", "x": 1}))
        ));
        assert!(has_additional_metadata(
            "server:file.compress",
            &m(json!({"directory": "/"}))
        ));
        assert!(!has_additional_metadata(
            "server:file.rename",
            &m(json!({"ip": "1"}))
        ));
        assert!(!has_additional_metadata(
            "server:task.create",
            &m(json!({"name": "a", "action": "b"}))
        ));
        assert!(has_additional_metadata(
            "server:task.create",
            &m(json!({"name": "a", "action": "b", "payload": "c"}))
        ));
    }
}
