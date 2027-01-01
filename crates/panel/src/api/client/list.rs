//! Ribbon's server list: each person's own order and groups, sorting that is
//! right across pages, and what the cards show (state, the last hour, players,
//! the last backup, what runs next). Not in Pterodactyl; without `arrange`,
//! `GET /api/client` answers exactly as before.

use std::cmp::Ordering as Ord_;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{OriginalUri, State};
use axum::response::Response;
use dashmap::DashMap;
use futures::stream::{self, StreamExt};
use once_cell::sync::Lazy;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use super::common::*;
use super::transform::placeholders;
use crate::auth::Auth;
use crate::error::ApiResult;
use crate::extensions::{minecraft, players};
use crate::fractal::ts;
use crate::models::{Node, Server, Subuser, Ts};
use crate::state::AppState;
use crate::wings::Wings;

/// Servers someone owns or was invited to; binds their id twice.
pub const ACCESSIBLE: &str = "SELECT servers.id FROM servers LEFT JOIN subusers ON subusers.server_id = servers.id WHERE servers.owner_id = ? OR subusers.user_id = ?";

// ---------------------------------------------------------------- the saved order

/// The group of every server that isn't in another one.
const REST: &str = "rest";
const MAX_GROUPS: usize = 50;
const MAX_NAME: usize = 60;
const MAX_SERVERS: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    #[default]
    Mine,
    Name,
    Running,
    Cpu,
    Memory,
    Disk,
    Newest,
}

impl Sort {
    fn parse(s: &str) -> Option<Sort> {
        serde_json::from_value(Value::String(s.into())).ok()
    }
    fn needs_usage(self) -> bool {
        matches!(self, Sort::Running | Sort::Cpu | Sort::Memory | Sort::Disk)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Group {
    id: String,
    #[serde(default)]
    name: String,
    /// Uuids, in order.
    #[serde(default)]
    servers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    sort: Sort,
    /// Always holds one group with the id `rest`.
    groups: Vec<Group>,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            sort: Sort::Mine,
            groups: vec![Group {
                id: REST.into(),
                name: String::new(),
                servers: vec![],
            }],
        }
    }
}

/// A table of Ribbon's own beside Pterodactyl's, made when somebody first
/// saves an order. It goes by the user's uuid, which is never used twice.
async fn prepare(st: &AppState) -> ApiResult<()> {
    static READY: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    READY
        .get_or_try_init(|| async {
            sqlx::query("CREATE TABLE IF NOT EXISTS ribbon_server_lists (user_uuid CHAR(36) NOT NULL PRIMARY KEY, version INT UNSIGNED NOT NULL, data MEDIUMTEXT NOT NULL, updated_at TIMESTAMP NULL) DEFAULT CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci")
                .execute(&st.db)
                .await?;
            // Of users deleted since.
            sqlx::query("DELETE l FROM ribbon_server_lists l LEFT JOIN users u ON u.uuid = l.user_uuid WHERE u.id IS NULL")
                .execute(&st.db)
                .await?;
            Ok::<_, sqlx::Error>(())
        })
        .await?;
    Ok(())
}

async fn load(st: &AppState, user: &str) -> ApiResult<(u32, Layout)> {
    let row: Result<Option<(u32, String)>, sqlx::Error> =
        sqlx::query_as("SELECT version, data FROM ribbon_server_lists WHERE user_uuid = ?")
            .bind(user)
            .fetch_optional(&st.db)
            .await;
    match row {
        Ok(Some((version, data))) => Ok((version, serde_json::from_str(&data).unwrap_or_default())),
        Ok(None) => Ok((0, Layout::default())),
        // Nobody saved an order on this panel yet.
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("42S02") => {
            Ok((0, Layout::default()))
        }
        Err(e) => Err(e.into()),
    }
}

/// Puts servers this person can't see right now (no longer shared, or only
/// visible to an admin under Show all) back where they were, so that saving
/// from one view doesn't lose them.
fn keep_hidden(old: &Layout, new: &mut Layout, hidden: &HashSet<String>) {
    for g in &old.groups {
        for (i, uuid) in g.servers.iter().enumerate() {
            if !hidden.contains(uuid) {
                continue;
            }
            let at = new.groups.iter().position(|n| n.id == g.id);
            let at = at.or_else(|| new.groups.iter().position(|n| n.id == REST));
            let Some(target) = at.map(|x| &mut new.groups[x]) else {
                continue;
            };
            let after = g.servers[..i]
                .iter()
                .rev()
                .find_map(|p| target.servers.iter().position(|s| s == p));
            target
                .servers
                .insert(after.map_or(0, |x| x + 1), uuid.clone());
        }
    }
}

/// Groups as sent by the browser, with everything odd taken out.
fn read_groups(v: &Value, allowed: &HashSet<String>) -> Result<Vec<Group>, &'static str> {
    let list = v.as_array().ok_or("The groups must be a list.")?;
    if list.len() > MAX_GROUPS + 1 {
        return Err("There can be at most 50 groups.");
    }
    let mut out: Vec<Group> = vec![];
    let mut seen = HashSet::new();
    for g in list {
        let id = g["id"].as_str().unwrap_or_default();
        let plain = id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if id.is_empty() || id.len() > 36 || !plain || out.iter().any(|o| o.id == id) {
            return Err("Every group needs an id of its own.");
        }
        let name: String = g["name"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>()
            .trim()
            .chars()
            .take(MAX_NAME)
            .collect();
        if id != REST && name.is_empty() {
            return Err("Every group needs a name.");
        }
        let servers = g["servers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|u| allowed.contains(*u) && seen.insert(u.to_string()))
            .map(String::from)
            .collect();
        out.push(Group {
            name: if id == REST { String::new() } else { name },
            id: id.into(),
            servers,
        });
    }
    if !out.iter().any(|g| g.id == REST) {
        out.push(Layout::default().groups.remove(0));
    }
    Ok(out)
}

// ---------------------------------------------------------------- arranging

#[derive(Debug, Clone, sqlx::FromRow)]
struct Light {
    id: u32,
    uuid: String,
    name: String,
    node_id: u32,
    owner_id: u32,
}

/// Lower case without accents; numbers compare by value, so "2" is before "10".
fn natural(a: &str, b: &str) -> Ord_ {
    fn plain(s: &str) -> Vec<char> {
        s.nfkd()
            .filter(|c| !is_combining_mark(*c))
            .flat_map(char::to_lowercase)
            .collect()
    }
    fn number(c: &[char], i: &mut usize) -> (usize, String) {
        let start = *i;
        while *i < c.len() && c[*i].is_ascii_digit() {
            *i += 1;
        }
        let digits: String = c[start..*i].iter().collect();
        let digits = digits.trim_start_matches('0').to_string();
        (digits.len(), digits)
    }
    let (a, b) = (plain(a), plain(b));
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let order = if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            number(&a, &mut i).cmp(&number(&b, &mut j))
        } else {
            let o = a[i].cmp(&b[j]);
            i += 1;
            j += 1;
            o
        };
        if order != Ord_::Equal {
            return order;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

/// Biggest first, servers whose node doesn't answer last.
fn by_usage(sort: Sort, a: Option<&Sample>, b: Option<&Sample>) -> Ord_ {
    let (Some(a), Some(b)) = (a, b) else {
        return b.is_some().cmp(&a.is_some());
    };
    match sort {
        Sort::Running => b.is_on().cmp(&a.is_on()),
        Sort::Cpu => b.cpu.total_cmp(&a.cpu),
        Sort::Memory => b.memory.cmp(&a.memory),
        Sort::Disk => b.disk.cmp(&a.disk),
        _ => Ord_::Equal,
    }
}

struct Section<'a> {
    id: &'a str,
    name: &'a str,
    total: usize,
    /// On this page.
    rows: Vec<&'a Light>,
}

struct PageOf<'a> {
    page: i64,
    /// Without the servers in closed groups: those take no place on a page.
    total: i64,
    rows: Vec<&'a Light>,
    sections: Vec<Section<'a>>,
}

fn arrange<'a>(
    rows: &'a [Light],
    layout: &'a Layout,
    sort: Sort,
    usage: &HashMap<String, Sample>,
    closed: &HashSet<&str>,
    by_owner: bool,
    (page, per): (i64, i64),
) -> PageOf<'a> {
    let mut place: HashMap<&str, (usize, usize)> = HashMap::new();
    for (g, group) in layout.groups.iter().enumerate() {
        for (i, uuid) in group.servers.iter().enumerate() {
            place.insert(uuid, (g, i));
        }
    }
    let rest = layout.groups.iter().position(|g| g.id == REST).unwrap_or(0);
    // New servers come last, oldest first.
    let spot = |r: &Light| {
        place
            .get(r.uuid.as_str())
            .copied()
            .unwrap_or((rest, usize::MAX))
    };
    // With owners, the query already put the servers of each one together.
    let mut nth: HashMap<u32, usize> = HashMap::new();
    if by_owner {
        for r in rows {
            let n = nth.len();
            nth.entry(r.owner_id).or_insert(n);
        }
    }
    let mut sorted: Vec<(&Light, usize, usize)> = rows
        .iter()
        .map(|r| {
            let (g, i) = spot(r);
            (r, if by_owner { nth[&r.owner_id] } else { g }, i)
        })
        .collect();
    let mine = |a: &(&Light, usize, usize), b: &(&Light, usize, usize)| {
        let whole = |x: &(&Light, usize, usize)| if by_owner { spot(x.0).0 } else { 0 };
        (whole(a), a.2, a.0.id).cmp(&(whole(b), b.2, b.0.id))
    };
    sorted.sort_by(|a, b| {
        let first = match sort {
            Sort::Mine => Ord_::Equal,
            Sort::Name => natural(&a.0.name, &b.0.name),
            Sort::Newest => b.0.id.cmp(&a.0.id),
            _ => by_usage(sort, usage.get(&a.0.uuid), usage.get(&b.0.uuid)),
        };
        a.1.cmp(&b.1).then(first).then_with(|| mine(a, b))
    });

    let per = per.max(1);
    let is_closed = |g: usize| !by_owner && closed.contains(layout.groups[g].id.as_str());
    let shown: Vec<&(&Light, usize, usize)> = sorted.iter().filter(|x| !is_closed(x.1)).collect();
    let total = shown.len() as i64;
    let last = ((total + per - 1) / per).max(1);
    let page = page.clamp(1, last);
    let (from, to) = ((page - 1) * per, page * per);
    let on_page: Vec<&Light> = shown
        .iter()
        .skip(from as usize)
        .take(per as usize)
        .map(|x| x.0)
        .collect();
    let mut sections = vec![];
    if !by_owner {
        let mut start = 0i64;
        for (g, group) in layout.groups.iter().enumerate() {
            let all = sorted.iter().filter(|x| x.1 == g).count();
            if all == 0 {
                continue;
            }
            let here: Vec<&Light> = if is_closed(g) {
                vec![]
            } else {
                let from = (from - start).max(0) as usize;
                let to = (to - start).max(0) as usize;
                let of = sorted.iter().filter(|x| x.1 == g).map(|x| x.0);
                of.skip(from).take(to.saturating_sub(from)).collect()
            };
            // A closed group shows on the page where its servers would start.
            let closed_here = is_closed(g) && start >= from && (start < to || page == last);
            if !here.is_empty() || closed_here {
                sections.push(Section {
                    id: &group.id,
                    name: &group.name,
                    total: all,
                    rows: here,
                });
            }
            if !is_closed(g) {
                start += all as i64;
            }
        }
    }
    PageOf {
        page,
        total,
        rows: on_page,
        sections,
    }
}

pub struct Found {
    pub servers: Vec<Server>,
    pub total: i64,
    pub page: i64,
    pub meta: Value,
}

/// The page of `GET /api/client` when it asks for an order. `from` holds the
/// joins and conditions the list was asked with, so nobody sees more than before.
#[allow(clippy::too_many_arguments)]
pub async fn arranged(
    st: &AppState,
    auth: &Auth,
    from: &str,
    binds: &[String],
    sort: &str,
    closed: Option<&str>,
    by_owner: bool,
    page: (i64, i64),
) -> ApiResult<Found> {
    let (_, layout) = load(st, &auth.user.uuid).await?;
    // "saved" is what this account last picked.
    let sort = Sort::parse(sort).unwrap_or(layout.sort);
    let order = if by_owner {
        format!("servers.owner_id <> {}, (SELECT username FROM users WHERE users.id = servers.owner_id), servers.owner_id, ", auth.user.id)
    } else {
        String::new()
    };
    let sql = format!("SELECT servers.id, servers.uuid, servers.name, servers.node_id, servers.owner_id FROM servers{from} GROUP BY servers.id ORDER BY {order}servers.id");
    let mut q = sqlx::query_as::<_, Light>(&sql);
    for b in binds {
        q = q.bind(b);
    }
    let rows = q.fetch_all(&st.db).await?;
    let usage = if sort.needs_usage() {
        let ids: HashSet<u32> = rows.iter().map(|r| r.node_id).collect();
        samples(st, &ids, DOWN).await?
    } else {
        HashMap::new()
    };
    let closed: HashSet<&str> = closed.unwrap_or_default().split(',').collect();
    let p = arrange(&rows, &layout, sort, &usage, &closed, by_owner, page);
    let ids: Vec<u32> = p.rows.iter().map(|r| r.id).collect();
    let mut servers = by_ids(st, &ids).await?;
    let nth: HashMap<u32, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    servers.sort_by_key(|s| nth.get(&s.id).copied());
    let sections: Vec<Value> = p
        .sections
        .iter()
        .map(|s| {
            json!({
                "id": s.id, "name": s.name, "total": s.total,
                "servers": s.rows.iter().map(|r| &r.uuid).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(Found {
        total: p.total,
        page: p.page,
        meta: json!({
            "sort": sort,
            "total": rows.len(),
            "groups": layout.groups.len() - 1,
            "sections": sections,
        }),
        servers,
    })
}

async fn by_ids(st: &AppState, ids: &[u32]) -> ApiResult<Vec<Server>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT * FROM servers WHERE id IN ({})",
        placeholders(ids.len())
    );
    let mut q = sqlx::query_as::<_, Server>(&sql);
    for id in ids {
        q = q.bind(id);
    }
    Ok(q.fetch_all(&st.db).await?)
}

// ---------------------------------------------------------------- reading and saving

#[derive(sqlx::FromRow)]
struct Entry {
    uuid: String,
    #[sqlx(rename = "uuidShort")]
    short: String,
    name: String,
    node: String,
}

/// Every server this person may put in a group: their own and shared ones, and
/// for admins under Show all everybody's.
async fn visible(st: &AppState, auth: &Auth, all: bool) -> ApiResult<Vec<Entry>> {
    let all = all && auth.is_admin();
    let filter = if all {
        String::new()
    } else {
        format!(" WHERE servers.id IN (SELECT id FROM ({ACCESSIBLE}) acc)")
    };
    let sql = format!("SELECT servers.uuid, servers.uuidShort, servers.name, nodes.name AS node FROM servers JOIN nodes ON nodes.id = servers.node_id{filter} ORDER BY servers.id LIMIT {MAX_SERVERS}");
    let mut q = sqlx::query_as::<_, Entry>(&sql);
    if !all {
        q = q.bind(auth.user.id).bind(auth.user.id);
    }
    Ok(q.fetch_all(&st.db).await?)
}

/// The whole order at once, for arranging: every server, whatever the page.
pub async fn view(
    State(st): State<AppState>,
    auth: Auth,
    input: ClientInput,
) -> ApiResult<Response> {
    let all = input.str("type").as_deref() == Some("admin-all");
    let (version, layout) = load(&st, &auth.user.uuid).await?;
    let mut left: HashMap<String, Entry> = HashMap::new();
    let mut order = vec![];
    for e in visible(&st, &auth, all).await? {
        order.push(e.uuid.clone());
        left.insert(e.uuid.clone(), e);
    }
    let entry =
        |e: Entry| json!({ "uuid": e.uuid, "identifier": e.short, "name": e.name, "node": e.node });
    let mut groups: Vec<(String, String, Vec<Value>)> = vec![];
    for g in layout.groups {
        let servers = g.servers.iter().filter_map(|u| left.remove(u));
        let servers = servers.map(entry).collect();
        groups.push((g.id, g.name, servers));
    }
    let new = order.iter().filter_map(|u| left.remove(u)).map(entry);
    if let Some(rest) = groups.iter_mut().find(|g| g.0 == REST) {
        rest.2.extend(new);
    }
    Ok(ok(json!({
        "version": version,
        "sort": layout.sort,
        "groups": groups.into_iter().map(|(id, name, servers)| json!({ "id": id, "name": name, "servers": servers })).collect::<Vec<_>>(),
    })))
}

/// Body: `{ "sort"?, "groups"?, "version" }`. `version` is the one the groups
/// were read with, so two open tabs can't undo each other's work unnoticed.
pub async fn save(
    State(st): State<AppState>,
    auth: Auth,
    input: ClientInput,
) -> ApiResult<Response> {
    prepare(&st).await?;
    let sort = match input.str("sort") {
        None => None,
        Some(s) => Some(
            Sort::parse(&s)
                .ok_or_else(|| crate::error::ApiError::field("sort", "in", "Unknown order."))?,
        ),
    };
    let groups = match input.get("groups") {
        None => None,
        Some(v) => {
            let seen = visible(&st, &auth, true).await?;
            let allowed: HashSet<String> = seen.into_iter().map(|e| e.uuid).collect();
            Some(
                read_groups(v, &allowed)
                    .map_err(|m| crate::error::ApiError::field("groups", "array", m))?,
            )
        }
    };
    let mut tx = st.db.begin().await?;
    let row: Option<(u32, String)> = sqlx::query_as(
        "SELECT version, data FROM ribbon_server_lists WHERE user_uuid = ? FOR UPDATE",
    )
    .bind(&auth.user.uuid)
    .fetch_optional(&mut *tx)
    .await?;
    let (version, old) = match row {
        Some((v, d)) => (v, serde_json::from_str(&d).unwrap_or_default()),
        None => (0, Layout::default()),
    };
    let mut new = old.clone();
    if let Some(s) = sort {
        new.sort = s;
    }
    if let Some(groups) = groups {
        if input.get("version").and_then(Value::as_u64) != Some(version as u64) {
            return Err(err(
                409,
                "ConflictHttpException",
                "The list was changed somewhere else in the meantime.",
            ));
        }
        new.groups = groups;
        let kept: HashSet<&String> = new.groups.iter().flat_map(|g| &g.servers).collect();
        let gone: Vec<String> = old
            .groups
            .iter()
            .flat_map(|g| &g.servers)
            .filter(|u| !kept.contains(u))
            .cloned()
            .collect();
        // Deleted servers are forgotten here.
        let mut hidden = HashSet::new();
        for part in gone.chunks(500) {
            let sql = format!(
                "SELECT uuid FROM servers WHERE uuid IN ({})",
                placeholders(part.len())
            );
            let mut q = sqlx::query_scalar::<_, String>(&sql);
            for u in part {
                q = q.bind(u);
            }
            hidden.extend(q.fetch_all(&mut *tx).await?);
        }
        keep_hidden(&old, &mut new, &hidden);
    }
    let next = if new.groups == old.groups {
        version
    } else {
        version + 1
    };
    let data = serde_json::to_string(&new).map_err(anyhow::Error::from)?;
    sqlx::query("INSERT INTO ribbon_server_lists (user_uuid, version, data, updated_at) VALUES (?, ?, ?, UTC_TIMESTAMP()) ON DUPLICATE KEY UPDATE version = VALUES(version), data = VALUES(data), updated_at = VALUES(updated_at)")
        .bind(&auth.user.uuid)
        .bind(next)
        .bind(data)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(ok(json!({ "version": next, "sort": new.sort })))
}

// ---------------------------------------------------------------- what nodes say

#[derive(Debug, Clone, PartialEq)]
struct Sample {
    state: String,
    cpu: f64,
    memory: u64,
    disk: u64,
    uptime: u64,
    problems: Vec<Problem>,
}

/// What a node noticed in a server's console: a crash or an error.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Problem {
    pub id: String,
    /// crash or error
    pub kind: String,
    pub at: chrono::DateTime<chrono::Utc>,
    pub title: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub more: u32,
}

impl Sample {
    fn is_on(&self) -> bool {
        self.state != "offline"
    }
    fn read(v: &Value) -> Option<(String, Sample)> {
        let u = &v["utilization"];
        Some((
            v["configuration"]["uuid"].as_str()?.to_string(),
            Sample {
                state: v["state"].as_str().unwrap_or("offline").into(),
                cpu: u["cpu_absolute"].as_f64().unwrap_or(0.0).max(0.0),
                memory: u["memory_bytes"].as_u64().unwrap_or(0),
                disk: u["disk_bytes"].as_u64().unwrap_or(0),
                uptime: u["uptime"].as_u64().unwrap_or(0),
                // Stock Wings has none.
                problems: serde_json::from_value(v["problems"].clone()).unwrap_or_default(),
            },
        ))
    }
}

struct Snapshot {
    at: Instant,
    /// None when the node didn't answer.
    servers: Option<HashMap<String, Sample>>,
}

type Slot = Arc<tokio::sync::Mutex<Option<Arc<Snapshot>>>>;
static NODES: Lazy<DashMap<u32, Slot>> = Lazy::new(DashMap::new);
const FRESH: Duration = Duration::from_secs(10);
/// A node that is down is only asked again in the background, so a page never
/// waits for it twice.
const DOWN: Duration = Duration::from_secs(45);

/// All servers of a node with one request, however many people look at them.
async fn snapshot(st: &AppState, node: &Node, down: Duration) -> Arc<Snapshot> {
    let slot = NODES.entry(node.id).or_default().clone();
    let mut slot = slot.lock().await;
    if let Some(s) = slot
        .as_ref()
        .filter(|s| s.at.elapsed() < if s.servers.is_some() { FRESH } else { down })
    {
        return s.clone();
    }
    let ask = async {
        let rb = Wings::new(st, node)
            .request(Method::GET, "/api/servers")
            .ok()?;
        let res = rb.timeout(Duration::from_secs(4)).send().await.ok()?;
        let list: Vec<Value> = res.error_for_status().ok()?.json().await.ok()?;
        Some(list.iter().filter_map(Sample::read).collect())
    };
    let new = Arc::new(Snapshot {
        servers: ask.await,
        at: Instant::now(),
    });
    *slot = Some(new.clone());
    new
}

async fn nodes(st: &AppState, ids: &HashSet<u32>) -> ApiResult<Vec<Node>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT * FROM nodes WHERE id IN ({})",
        placeholders(ids.len())
    );
    let mut q = sqlx::query_as::<_, Node>(&sql);
    for id in ids {
        q = q.bind(id);
    }
    Ok(q.fetch_all(&st.db).await?)
}

async fn samples(
    st: &AppState,
    ids: &HashSet<u32>,
    down: Duration,
) -> ApiResult<HashMap<String, Sample>> {
    let nodes = nodes(st, ids).await?;
    let all = futures::future::join_all(nodes.iter().map(|n| snapshot(st, n, down))).await;
    let known = all.iter().filter_map(|s| s.servers.as_ref()).flatten();
    Ok(known.map(|(k, v)| (k.clone(), v.clone())).collect())
}

// ---------------------------------------------------------------- the last hour

const EVERY: u64 = 30;
const POINTS: usize = 120;

#[derive(Default)]
struct Hour {
    cpu: VecDeque<f64>,
    memory: VecDeque<u64>,
    at: Option<Instant>,
}

/// Only kept in memory: it starts again when the panel restarts.
static HOURS: Lazy<DashMap<String, Hour>> = Lazy::new(DashMap::new);
/// When somebody last looked at a list (unix time). Nodes aren't asked for nobody.
static LOOKED: AtomicI64 = AtomicI64::new(0);

pub fn start(st: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(EVERY));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let idle = chrono::Utc::now().timestamp() - LOOKED.load(Ordering::Relaxed);
            if idle > 86_400 {
                continue;
            }
            let ids: Vec<u32> = match sqlx::query_scalar("SELECT id FROM nodes")
                .fetch_all(&st.db)
                .await
            {
                Ok(ids) => ids,
                Err(_) => continue,
            };
            let Ok(found) = samples(&st, &ids.into_iter().collect(), FRESH).await else {
                continue;
            };
            for (uuid, s) in found {
                let mut h = HOURS.entry(uuid).or_default();
                h.cpu.push_back((s.cpu * 10.0).round() / 10.0);
                h.memory.push_back(s.memory);
                if h.cpu.len() > POINTS {
                    h.cpu.pop_front();
                    h.memory.pop_front();
                }
                h.at = Some(Instant::now());
            }
            HOURS.retain(|_, h| {
                h.at.is_some_and(|a| a.elapsed() < Duration::from_secs(3600))
            });
        }
    });
}

// ---------------------------------------------------------------- games

#[derive(Clone)]
struct Game {
    at: Instant,
    version: Option<String>,
    icon: Option<String>,
    players: Value,
}
/// The last answer of each Minecraft server; None when its port can't be reached.
static GAMES: Lazy<DashMap<String, (Instant, Option<Game>)>> = Lazy::new(DashMap::new);

/// "Paper 1.21.11" says 1.21.11, a proxy's "Velocity 1.7.2-1.21.11" nothing.
fn game_version(text: &str) -> Option<String> {
    static V: Lazy<regex::Regex> = Lazy::new(|| regex::Regex::new(r"\d+(?:\.\d+)+").unwrap());
    let mut all = V.find_iter(text);
    let first = all.next()?.as_str().to_string();
    (all.next().is_none() && first.len() <= 16).then_some(first)
}

fn game_icon(v: &Value) -> Option<String> {
    let s = v["favicon"].as_str()?;
    let data = s.strip_prefix("data:image/png;base64,")?;
    // Old servers break the line every 76 characters.
    let data: String = data.chars().filter(|c| !c.is_whitespace()).collect();
    let plain = data
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    (plain && data.len() <= 40_000).then(|| format!("data:image/png;base64,{data}"))
}

struct Ask {
    uuid: String,
    ip: String,
    port: u16,
    fqdn: String,
}

/// Asks the servers not asked lately. Slow ones finish on their own and show up
/// with the next look at the list.
async fn ask_games(list: Vec<Ask>) {
    let due: Vec<Ask> = list
        .into_iter()
        .filter(|a| {
            GAMES.get(&a.uuid).is_none_or(|g| {
                let wait = if g.1.is_some() { 20 } else { 60 };
                g.0.elapsed() > Duration::from_secs(wait)
            })
        })
        .collect();
    if due.is_empty() {
        return;
    }
    let work = tokio::spawn(async move {
        stream::iter(due)
            .for_each_concurrent(24, |a| async move {
                let answer = players::raw_status(&a.ip, a.port, &a.fqdn).await;
                let game = answer.map(|v| Game {
                    at: Instant::now(),
                    version: v["version"]["name"].as_str().and_then(game_version),
                    icon: game_icon(&v),
                    players: players::read_status(&v),
                });
                GAMES.insert(a.uuid, (Instant::now(), game));
            })
            .await;
        if GAMES.len() > 5_000 {
            GAMES.retain(|_, g| g.0.elapsed() < Duration::from_secs(600));
        }
    });
    let _ = tokio::time::timeout(Duration::from_millis(1200), work).await;
}

// ---------------------------------------------------------------- the cards

#[derive(sqlx::FromRow)]
struct Card {
    id: u32,
    uuid: String,
    #[sqlx(rename = "uuidShort")]
    short: String,
    name: String,
    node_id: u32,
    owner_id: u32,
    status: Option<String>,
    memory: u32,
    startup: String,
    egg: String,
    features: Option<sqlx::types::Json<Value>>,
    ip: String,
    port: u32,
    fqdn: String,
}

async fn cards(st: &AppState, auth: &Auth, all: bool) -> ApiResult<Vec<Card>> {
    let all = all && auth.is_admin();
    let filter = if all {
        String::new()
    } else {
        format!(" WHERE servers.id IN (SELECT id FROM ({ACCESSIBLE}) acc)")
    };
    let sql = format!(
        "SELECT servers.id, servers.uuid, servers.uuidShort, servers.name, servers.node_id, servers.owner_id, servers.status, servers.memory, servers.startup, eggs.name AS egg, COALESCE(eggs.features, parents.features) AS features, allocations.ip, allocations.port, nodes.fqdn
         FROM servers JOIN eggs ON eggs.id = servers.egg_id LEFT JOIN eggs parents ON parents.id = eggs.config_from
         JOIN allocations ON allocations.id = servers.allocation_id JOIN nodes ON nodes.id = servers.node_id{filter} ORDER BY servers.id LIMIT {MAX_SERVERS}"
    );
    let mut q = sqlx::query_as::<_, Card>(&sql);
    if !all {
        q = q.bind(auth.user.id).bind(auth.user.id);
    }
    Ok(q.fetch_all(&st.db).await?)
}

/// Whether it answers the multiplayer menu's question.
fn is_minecraft(c: &Card) -> bool {
    let features = c.features.as_ref().map(|f| &f.0);
    minecraft::from_egg(&c.egg, features, &c.startup).is_some()
        || c.egg.to_ascii_lowercase().contains("lilac")
}

/// `?servers=` takes identifiers (up to 100); totals are for the whole list.
pub async fn live(
    State(st): State<AppState>,
    auth: Auth,
    OriginalUri(uri): OriginalUri,
) -> ApiResult<Response> {
    LOOKED.store(chrono::Utc::now().timestamp(), Ordering::Relaxed);
    let q = query_map(&uri);
    let all = q.get("type").is_some_and(|t| t == "admin-all");
    let wanted: HashSet<&str> = q
        .get("servers")
        .map(|s| s.split(',').take(100).collect())
        .unwrap_or_default();
    let cards = cards(&st, &auth, all).await?;
    let usage = samples(&st, &cards.iter().map(|c| c.node_id).collect(), DOWN).await?;
    let here: Vec<&Card> = cards
        .iter()
        .filter(|c| wanted.contains(c.short.as_str()))
        .collect();
    let on = |c: &Card| usage.get(&c.uuid).is_some_and(|s| s.state == "running");

    // Those on the page first, then others for the totals.
    let others = cards.iter().filter(|c| !wanted.contains(c.short.as_str()));
    let ask = here.iter().copied().chain(others);
    let ask = ask.filter(|c| on(c) && is_minecraft(c)).take(150);
    ask_games(
        ask.map(|c| Ask {
            uuid: c.uuid.clone(),
            ip: c.ip.clone(),
            port: c.port as u16,
            fqdn: c.fqdn.clone(),
        })
        .collect(),
    )
    .await;
    let game = |c: &Card| {
        let g = GAMES.get(&c.uuid)?.1.clone()?;
        (on(c) && g.at.elapsed() < Duration::from_secs(300)).then_some(g)
    };

    let ids: Vec<u32> = here.iter().map(|c| c.id).collect();
    let facts = facts(&st, &auth, &ids, |id| {
        here.iter().any(|c| c.id == id && !on(c))
    })
    .await?;
    let mut servers = Map::new();
    for c in &here {
        let s = usage.get(&c.uuid);
        let hour = HOURS.get(&c.uuid);
        let mut v = json!({
            "state": s.map(|s| &s.state),
            "cpu": s.map_or(0.0, |s| s.cpu),
            "memory": s.map_or(0, |s| s.memory),
            "disk": s.map_or(0, |s| s.disk),
            "uptime": s.map_or(0, |s| s.uptime),
            "every": EVERY,
            "history": {
                "cpu": hour.as_ref().map(|h| &h.cpu),
                "memory": hour.as_ref().map(|h| &h.memory),
            },
            "game": c.egg,
        });
        if let Some(g) = game(c) {
            v["version"] = json!(g.version);
            v["icon"] = json!(g.icon);
            let names = g.players["players"].as_array().into_iter().flatten();
            v["players"] = json!({
                "online": g.players["count"], "max": g.players["max"],
                "names": names.take(20).map(|p| &p["name"]).collect::<Vec<_>>(),
            });
        }
        if let Some(f) = facts.get(&c.id) {
            for (k, x) in f {
                v[k] = x.clone();
            }
        }
        servers.insert(c.short.clone(), v);
    }

    let running: Vec<&Card> = cards
        .iter()
        .filter(|c| c.status.is_none() && usage.get(&c.uuid).is_some_and(Sample::is_on))
        .collect();
    let games: Vec<Game> = running.iter().filter_map(|c| game(c)).collect();
    let sum = |f: fn(&Sample) -> f64| -> f64 {
        running
            .iter()
            .filter_map(|c| usage.get(&c.uuid))
            .map(f)
            .sum()
    };
    let limit = cards.iter().map(|c| c.memory as u64 * 1024 * 1024);
    Ok(ok(json!({
        "servers": servers,
        "total": {
            "servers": cards.len(),
            "running": running.len(),
            // On nodes that don't answer.
            "unknown": cards.iter().filter(|c| !usage.contains_key(&c.uuid)).count(),
            "cpu": sum(|s| s.cpu),
            "memory": sum(|s| s.memory as f64) as u64,
            "memory_limit": if cards.iter().any(|c| c.memory == 0) { 0 } else { limit.sum::<u64>() },
            "players": games.iter().filter_map(|g| g.players["count"].as_u64()).sum::<u64>(),
            "players_on": games.len(),
            "next": next_of_all(&st, &auth, &cards, all).await?,
        },
    })))
}

/// The newest problem of each of the person's servers whose console they may
/// read, with the server's identifier and name. An admin isn't told about other
/// people's servers.
pub async fn problems(st: &AppState, auth: &Auth) -> ApiResult<Vec<(String, String, Problem)>> {
    let cards = cards(st, auth, false).await?;
    let usage = samples(st, &cards.iter().map(|c| c.node_id).collect(), DOWN).await?;
    let since = chrono::Utc::now() - chrono::Duration::hours(24);
    let found: Vec<(&Card, &Problem)> = cards
        .iter()
        .filter(|c| c.status.is_none())
        .filter_map(|c| {
            let p = usage.get(&c.uuid)?.problems.iter();
            // The crash comes first, and matters more than what was printed.
            Some((c, p.into_iter().find(|p| p.at > since)?))
        })
        .collect();
    if found.is_empty() {
        return Ok(vec![]);
    }
    let shared: Vec<Subuser> = sqlx::query_as("SELECT * FROM subusers WHERE user_id = ?")
        .bind(auth.user.id)
        .fetch_all(&st.db)
        .await?;
    let may = |c: &Card| {
        auth.is_admin()
            || c.owner_id == auth.user.id
            || shared.iter().any(|s| {
                s.server_id == c.id
                    && subuser_permissions(s)
                        .iter()
                        .any(|p| p == "websocket.connect")
            })
    };
    let mut out: Vec<_> = found
        .into_iter()
        .filter(|(c, _)| may(c))
        .map(|(c, p)| (c.short.clone(), c.name.clone(), p.clone()))
        .collect();
    out.sort_by_key(|(_, _, p)| std::cmp::Reverse(p.at));
    Ok(out)
}

/// Server, event, when, who, and whether that is an admin.
type PowerRow = (u64, String, Ts, Option<String>, Option<bool>);
type Facts = HashMap<u32, Vec<(&'static str, Value)>>;

/// The last backup, the next schedule and who stopped it, each only for people
/// who may see that page of the server.
async fn facts(
    st: &AppState,
    auth: &Auth,
    ids: &[u32],
    stopped: impl Fn(u32) -> bool,
) -> ApiResult<Facts> {
    let mut out: Facts = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let marks = placeholders(ids.len());
    macro_rules! fetch {
        ($row:ty, $sql:expr) => {{
            let sql = $sql;
            let mut q = sqlx::query_as::<_, $row>(&sql);
            for id in ids {
                q = q.bind(id);
            }
            q.fetch_all(&st.db).await?
        }};
    }
    let owners = fetch!(
        (u32, u32),
        format!("SELECT id, owner_id FROM servers WHERE id IN ({marks})")
    );
    let shared: Vec<Subuser> = {
        let sql = format!("SELECT * FROM subusers WHERE server_id IN ({marks}) AND user_id = ?");
        let mut q = sqlx::query_as::<_, Subuser>(&sql);
        for id in ids {
            q = q.bind(id);
        }
        q.bind(auth.user.id).fetch_all(&st.db).await?
    };
    let may = |id: u32, perm: &str| {
        auth.is_admin()
            || owners.contains(&(id, auth.user.id))
            || shared
                .iter()
                .any(|s| s.server_id == id && subuser_permissions(s).iter().any(|p| p == perm))
    };
    let backups: HashMap<u32, Ts> = fetch!((u32, Ts), format!("SELECT server_id, MAX(completed_at) FROM backups WHERE server_id IN ({marks}) AND is_successful = 1 AND deleted_at IS NULL GROUP BY server_id")).into_iter().collect();
    let mut next: HashMap<u32, (String, Ts)> = HashMap::new();
    for (id, name, at) in fetch!((u32, String, Ts), format!("SELECT server_id, name, next_run_at FROM schedules WHERE server_id IN ({marks}) AND is_active = 1 AND next_run_at IS NOT NULL ORDER BY next_run_at, id")) {
        next.entry(id).or_insert((name, at));
    }
    let hide_admins = env_bool(st, "APP_ACTIVITY_HIDE_ADMIN", false);
    let power: Vec<PowerRow> = if ids.iter().any(|id| stopped(*id)) {
        fetch!(PowerRow, format!("SELECT m.subject_id, l.event, l.timestamp, u.username, u.root_admin FROM (SELECT s.subject_id, MAX(l.id) AS id FROM activity_log_subjects s JOIN activity_logs l ON l.id = s.activity_log_id WHERE s.subject_type = 'server' AND s.subject_id IN ({marks}) AND l.event LIKE 'server:power.%' GROUP BY s.subject_id) m JOIN activity_logs l ON l.id = m.id LEFT JOIN users u ON u.id = l.actor_id AND l.actor_type = 'user'"))
    } else {
        vec![]
    };
    for id in ids {
        let f = out.entry(*id).or_default();
        if may(*id, "backup.read") {
            f.push(("backup", backups.get(id).map_or(Value::Null, ts)));
        }
        if may(*id, "schedule.read") {
            let n = next.get(id);
            f.push((
                "next",
                n.map_or(
                    Value::Null,
                    |(name, at)| json!({ "name": name, "at": ts(at) }),
                ),
            ));
        }
        if !stopped(*id) || !may(*id, "activity.read") {
            continue;
        }
        if let Some((_, event, at, who, admin)) = power.iter().find(|p| p.0 == *id as u64) {
            let hide = hide_admins && *admin == Some(true) && !auth.is_admin();
            f.push((
                "power",
                json!({
                    "event": event.rsplit('.').next(), "at": ts(at),
                    "by": who.as_ref().filter(|_| !hide),
                }),
            ));
        }
    }
    Ok(out)
}

/// The schedule that runs next on any server of the list.
async fn next_of_all(st: &AppState, auth: &Auth, cards: &[Card], all: bool) -> ApiResult<Value> {
    let from = "SELECT schedules.server_id, schedules.name, schedules.next_run_at FROM schedules JOIN servers ON servers.id = schedules.server_id";
    let when = "schedules.is_active = 1 AND schedules.next_run_at IS NOT NULL ORDER BY schedules.next_run_at, schedules.id LIMIT 1";
    let me = auth.user.id;
    let row: Option<(u32, String, Ts)> = if all && auth.is_admin() {
        sqlx::query_as(&format!("{from} WHERE {when}"))
            .fetch_optional(&st.db)
            .await?
    } else if auth.is_admin() {
        // Admins may see the schedules of servers shared with them, whatever their permissions.
        sqlx::query_as(&format!(
            "{from} WHERE servers.id IN (SELECT id FROM ({ACCESSIBLE}) acc) AND {when}"
        ))
        .bind(me)
        .bind(me)
        .fetch_optional(&st.db)
        .await?
    } else {
        sqlx::query_as(&format!("{from} LEFT JOIN subusers ON subusers.server_id = servers.id AND subusers.user_id = ? WHERE (servers.owner_id = ? OR JSON_CONTAINS(subusers.permissions, '\"schedule.read\"')) AND {when}"))
            .bind(me).bind(me).fetch_optional(&st.db).await?
    };
    Ok(row.map_or(Value::Null, |(id, name, at)| {
        let server = cards.iter().find(|c| c.id == id).map(|c| &c.name);
        json!({ "name": name, "at": ts(&at), "server": server })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(n: u32) -> Vec<Light> {
        (1..=n)
            .map(|id| Light {
                id,
                uuid: format!("u{id}"),
                name: format!("Server {id}"),
                node_id: 1,
                owner_id: 1 + id % 2,
            })
            .collect()
    }
    fn layout(groups: &[(&str, &[u32])]) -> Layout {
        let groups = groups.iter().map(|(id, s)| Group {
            id: id.to_string(),
            name: if *id == REST {
                String::new()
            } else {
                id.to_uppercase()
            },
            servers: s.iter().map(|n| format!("u{n}")).collect(),
        });
        Layout {
            sort: Sort::Mine,
            groups: groups.collect(),
        }
    }
    fn ids(p: &PageOf) -> Vec<u32> {
        p.rows.iter().map(|r| r.id).collect()
    }
    type Sections = Vec<(String, usize, usize)>;
    fn sections(p: &PageOf) -> Sections {
        let s = p.sections.iter();
        s.map(|s| (s.id.to_string(), s.total, s.rows.len()))
            .collect()
    }
    fn get(
        rows: &[Light],
        l: &Layout,
        sort: Sort,
        closed: &[&str],
        page: (i64, i64),
    ) -> (Vec<u32>, Sections, i64, i64) {
        let p = arrange(
            rows,
            l,
            sort,
            &HashMap::new(),
            &closed.iter().copied().collect(),
            false,
            page,
        );
        (ids(&p), sections(&p), p.total, p.page)
    }
    fn s(id: &str, total: usize, here: usize) -> (String, usize, usize) {
        (id.into(), total, here)
    }

    #[test]
    fn untouched_lists_stay_in_the_old_order() {
        let r = rows(5);
        let l = Layout::default();
        assert_eq!(
            get(&r, &l, Sort::Mine, &[], (1, 50)),
            (vec![1, 2, 3, 4, 5], vec![s("rest", 5, 5)], 5, 1)
        );
        assert_eq!(
            get(&[], &l, Sort::Mine, &[], (3, 50)),
            (vec![], vec![], 0, 1)
        );
    }

    #[test]
    fn groups_go_across_pages() {
        let r = rows(7);
        let l = layout(&[
            ("a", &[6, 2, 99]),
            ("rest", &[5, 1]),
            ("b", &[7]),
            ("empty", &[]),
        ]);
        // 3 and 4 are new: last of the rest.
        assert_eq!(
            get(&r, &l, Sort::Mine, &[], (1, 3)),
            (vec![6, 2, 5], vec![s("a", 2, 2), s("rest", 4, 1)], 7, 1)
        );
        assert_eq!(
            get(&r, &l, Sort::Mine, &[], (2, 3)),
            (vec![1, 3, 4], vec![s("rest", 4, 3)], 7, 2)
        );
        assert_eq!(
            get(&r, &l, Sort::Mine, &[], (3, 3)),
            (vec![7], vec![s("b", 1, 1)], 7, 3)
        );
        // Past the end is the last page.
        assert_eq!(get(&r, &l, Sort::Mine, &[], (9, 3)).3, 3);
    }

    #[test]
    fn closed_groups_take_no_place_but_show_once() {
        let r = rows(7);
        let l = layout(&[("a", &[6, 2]), ("rest", &[]), ("b", &[7])]);
        let pages: Vec<_> = (1..=2)
            .map(|p| get(&r, &l, Sort::Mine, &["rest"], (p, 2)))
            .collect();
        assert_eq!(pages[0], (vec![6, 2], vec![s("a", 2, 2)], 3, 1));
        assert_eq!(
            pages[1],
            (vec![7], vec![s("rest", 4, 0), s("b", 1, 1)], 3, 2)
        );
        // The last one closed, right at the end of a full page.
        let end = get(&r, &l, Sort::Mine, &["rest", "b"], (1, 2));
        assert_eq!(
            end,
            (
                vec![6, 2],
                vec![s("a", 2, 2), s("rest", 4, 0), s("b", 1, 0)],
                2,
                1
            )
        );
        let none = get(&r, &l, Sort::Mine, &["a", "rest", "b"], (1, 2));
        assert_eq!((none.0.len(), none.1.len(), none.2), (0, 3, 0));
    }

    #[test]
    fn sorts_inside_groups() {
        let r = rows(12);
        let l = layout(&[("a", &[10, 2]), ("rest", &[])]);
        let got = get(&r, &l, Sort::Name, &[], (1, 50)).0;
        assert_eq!(got, [2, 10, 1, 3, 4, 5, 6, 7, 8, 9, 11, 12]);
        let got = get(&r, &l, Sort::Newest, &[], (1, 50)).0;
        assert_eq!(got, [10, 2, 12, 11, 9, 8, 7, 6, 5, 4, 3, 1]);
        let sample = |cpu, state: &str| Sample {
            state: state.into(),
            cpu,
            memory: 1,
            disk: 1,
            uptime: 1,
            problems: vec![],
        };
        let usage = HashMap::from([
            ("u1".to_string(), sample(5.0, "running")),
            ("u3".to_string(), sample(50.0, "running")),
            ("u4".to_string(), sample(0.0, "offline")),
        ]);
        let r = rows(5);
        let l = layout(&[("rest", &[5, 4, 3, 2, 1])]);
        let p = arrange(&r, &l, Sort::Cpu, &usage, &HashSet::new(), false, (1, 50));
        // 5 and 2 are on a node that doesn't answer.
        assert_eq!(ids(&p), [3, 1, 4, 5, 2]);
        let p = arrange(
            &r,
            &l,
            Sort::Running,
            &usage,
            &HashSet::new(),
            false,
            (1, 50),
        );
        assert_eq!(ids(&p), [3, 1, 4, 5, 2]);
    }

    #[test]
    fn owners_stay_together() {
        let mut r = rows(6);
        r.sort_by_key(|x| (x.owner_id != 2, x.id));
        let l = layout(&[("a", &[6]), ("rest", &[5])]);
        let p = arrange(
            &r,
            &l,
            Sort::Mine,
            &HashMap::new(),
            &HashSet::new(),
            true,
            (1, 50),
        );
        assert_eq!(ids(&p), [5, 1, 3, 6, 2, 4]);
        assert!(p.sections.is_empty());
    }

    #[test]
    fn names_compare_like_people_do() {
        let mut v = [
            "b",
            "Server 10",
            "server 2",
            "Șah",
            "Sah 1",
            "zeta",
            "Ăsta",
            "Server 02b",
            "a9",
            "a10",
            "",
        ];
        v.sort_by(|a, b| natural(a, b));
        assert_eq!(
            v,
            [
                "",
                "a9",
                "a10",
                "Ăsta",
                "b",
                "Șah",
                "Sah 1",
                "server 2",
                "Server 02b",
                "Server 10",
                "zeta"
            ]
        );
    }

    #[test]
    fn hidden_servers_keep_their_place() {
        let old = layout(&[("a", &[1, 2, 3]), ("b", &[4, 5]), ("rest", &[6])]);
        // Group b was deleted, 1 moved away; 2, 3 and 5 aren't visible to the sender.
        let mut new = layout(&[("a", &[6]), ("rest", &[4, 1])]);
        let hidden = ["u2", "u3", "u5"].map(String::from).into();
        keep_hidden(&old, &mut new, &hidden);
        assert_eq!(new, layout(&[("a", &[2, 3, 6]), ("rest", &[4, 5, 1])]));
    }

    #[test]
    fn groups_from_the_browser_are_checked() {
        let allowed: HashSet<String> = ["u1", "u2"].map(String::from).into();
        let v = json!([{ "id": "g1", "name": "  Two\nlines ", "servers": ["u2", "u3", "u2", 5] }, { "id": "g2", "name": "x", "servers": ["u2", "u1"] }]);
        let g = read_groups(&v, &allowed).unwrap();
        assert_eq!(
            g[0],
            Group {
                id: "g1".into(),
                name: "Two lines".into(),
                servers: vec!["u2".into()]
            }
        );
        assert_eq!(g[1].servers, ["u1"]);
        assert_eq!(g[2].id, REST);
        for bad in [
            json!({}),
            json!([{ "id": "", "name": "x" }]),
            json!([{ "id": "a b", "name": "x" }]),
            json!([{ "id": "a", "name": " " }]),
            json!([{ "id": "a", "name": "x" }, { "id": "a", "name": "y" }]),
        ] {
            assert!(read_groups(&bad, &allowed).is_err(), "{bad}");
        }
    }

    #[test]
    fn what_a_game_says() {
        assert_eq!(game_version("Paper 1.21.11").as_deref(), Some("1.21.11"));
        assert_eq!(game_version("Velocity 1.7.2-1.21.11"), None);
        assert_eq!(game_version("Requires 1.8.x / 1.9.x"), None);
        assert_eq!(game_version("hello"), None);
        assert!(
            game_icon(&json!({ "favicon": "data:image/png;base64,iVBO\nRw0=" }))
                .is_some_and(|s| s.ends_with(",iVBORw0="))
        );
        for bad in [
            "data:image/svg+xml;base64,AAAA",
            "data:image/png;base64,AA\"onerror",
            "https://x.test/a.png",
        ] {
            assert_eq!(game_icon(&json!({ "favicon": bad })), None);
        }
    }
}
