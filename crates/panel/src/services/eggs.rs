//! Eggs: import/export in Pterodactyl's PTDL_v1/PTDL_v2 format, inheritance
//! (`config_from`, `copy_script_from`) and seeding of the default nests.

use std::collections::{HashMap, HashSet};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use sqlx::MySqlConnection;

use crate::db::Db;
use crate::models::{Egg, EggVariable};

/// Egg values after following `config_from` / `copy_script_from`.
#[derive(Debug, Clone)]
pub struct ResolvedEgg {
    pub config_files: Option<String>,
    pub config_startup: Option<String>,
    pub config_logs: Option<String>,
    pub config_stop: Option<String>,
    pub file_denylist: Value,
    pub script_install: Option<String>,
    pub script_container: String,
    pub script_entry: String,
}

pub async fn load_egg(db: &Db, id: u32) -> Result<Option<Egg>> {
    Ok(sqlx::query_as::<_, Egg>("SELECT * FROM eggs WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await?)
}

pub async fn resolve(db: &Db, egg: &Egg) -> Result<ResolvedEgg> {
    let parent = match egg.config_from {
        Some(pid) if pid != egg.id => load_egg(db, pid).await?,
        _ => None,
    };
    let script = match egg.copy_script_from {
        Some(sid) if sid != egg.id => load_egg(db, sid).await?,
        _ => None,
    };
    // Same rules as Pterodactyl's Egg accessors: only a NULL own value inherits.
    let pick = |own: &Option<String>, inherited: Option<&Option<String>>| -> Option<String> {
        if own.is_some() || egg.config_from.is_none() {
            own.clone()
        } else {
            inherited.and_then(|i| i.clone())
        }
    };
    let denylist = match (egg.config_from, parent.as_ref()) {
        (Some(_), Some(p)) => p
            .file_denylist
            .as_ref()
            .map(|j| j.0.clone())
            .unwrap_or(json!([])),
        _ => egg
            .file_denylist
            .as_ref()
            .map(|j| j.0.clone())
            .unwrap_or(json!([])),
    };
    let script_install = if egg.script_install.is_some() || egg.copy_script_from.is_none() {
        egg.script_install.clone()
    } else {
        script.as_ref().and_then(|s| s.script_install.clone())
    };
    Ok(ResolvedEgg {
        config_files: pick(&egg.config_files, parent.as_ref().map(|p| &p.config_files)),
        config_startup: pick(
            &egg.config_startup,
            parent.as_ref().map(|p| &p.config_startup),
        ),
        config_logs: pick(&egg.config_logs, parent.as_ref().map(|p| &p.config_logs)),
        config_stop: pick(&egg.config_stop, parent.as_ref().map(|p| &p.config_stop)),
        file_denylist: denylist,
        script_install,
        script_container: script
            .as_ref()
            .map(|s| s.script_container.clone())
            .unwrap_or_else(|| egg.script_container.clone()),
        script_entry: script
            .as_ref()
            .map(|s| s.script_entry.clone())
            .unwrap_or_else(|| egg.script_entry.clone()),
    })
}

fn json_text(v: Option<&Value>) -> Option<String> {
    match v {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(other) => Some(serde_json::to_string(other).unwrap_or_default()),
    }
}

/// Parse an egg export, converting PTDL_v1 into PTDL_v2 like Pterodactyl does.
pub fn parse_export(raw: &Value) -> Result<Value> {
    let version = raw
        .pointer("/meta/version")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let mut egg = raw.clone();
    match version {
        "PTDL_v2" => {}
        "PTDL_v1" => {
            let images: Vec<String> = match raw.get("images").and_then(|v| v.as_array()) {
                Some(a) => a
                    .iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect(),
                None => vec![raw
                    .get("image")
                    .and_then(|v| v.as_str())
                    .unwrap_or("nil")
                    .to_string()],
            };
            let mut map = serde_json::Map::new();
            for i in images {
                map.insert(i.clone(), json!(i));
            }
            let o = egg.as_object_mut().unwrap();
            o.remove("images");
            o.remove("image");
            o.insert("docker_images".into(), Value::Object(map));
            if let Some(vars) = o.get_mut("variables").and_then(|v| v.as_array_mut()) {
                for v in vars {
                    if let Some(vo) = v.as_object_mut() {
                        vo.insert("field_type".into(), json!("text"));
                    }
                }
            }
        }
        _ => bail!("The JSON file provided is not in a format that can be recognized."),
    }
    if egg
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.is_empty())
        .unwrap_or(true)
    {
        bail!("The egg is missing a name.");
    }
    Ok(egg)
}

fn rules_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|r| r.as_str())
            .collect::<Vec<_>>()
            .join("|"),
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

fn denylist_json(v: Option<&Value>) -> String {
    let list: Vec<Value> = v
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter(|x| x.as_str().map(|s| !s.is_empty()).unwrap_or(false))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    serde_json::to_string(&list).unwrap()
}

/// Insert an egg (and its variables) from a parsed PTDL_v2 document. Returns the new egg id.
pub async fn import(conn: &mut MySqlConnection, nest_id: u32, egg: &Value) -> Result<u32> {
    let g = |p: &str| egg.pointer(p);
    let res = sqlx::query(
        "INSERT INTO eggs (uuid, nest_id, author, name, description, features, docker_images, file_denylist, update_url, config_files, config_startup, config_logs, config_stop, startup, script_container, script_entry, script_is_privileged, script_install, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(nest_id)
    .bind(g("/author").and_then(|v| v.as_str()).unwrap_or("unknown@unknown.com"))
    .bind(g("/name").and_then(|v| v.as_str()).unwrap_or("Egg"))
    .bind(g("/description").and_then(|v| v.as_str()))
    .bind(g("/features").filter(|v| !v.is_null()).map(|v| v.to_string()))
    .bind(g("/docker_images").map(|v| v.to_string()).unwrap_or_else(|| "{}".into()))
    .bind(denylist_json(g("/file_denylist")))
    .bind(g("/meta/update_url").and_then(|v| v.as_str()))
    .bind(json_text(g("/config/files")))
    .bind(json_text(g("/config/startup")))
    .bind(json_text(g("/config/logs")))
    .bind(g("/config/stop").and_then(|v| v.as_str()))
    .bind(g("/startup").and_then(|v| v.as_str()))
    .bind(g("/scripts/installation/container").and_then(|v| v.as_str()).unwrap_or("alpine:3.4"))
    .bind(g("/scripts/installation/entrypoint").and_then(|v| v.as_str()).unwrap_or("ash"))
    .bind(g("/scripts/installation/script").and_then(|v| v.as_str()))
    .execute(&mut *conn)
    .await?;
    let id = res.last_insert_id() as u32;
    insert_variables(conn, id, egg.get("variables")).await?;
    Ok(id)
}

async fn insert_variables(
    conn: &mut MySqlConnection,
    egg_id: u32,
    vars: Option<&Value>,
) -> Result<()> {
    for v in vars.and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let b = |k: &str| v.get(k).and_then(crate::error::as_bool).unwrap_or(false);
        sqlx::query(
            "INSERT INTO egg_variables (egg_id, name, description, env_variable, default_value, user_viewable, user_editable, rules, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
        )
        .bind(egg_id)
        .bind(v.get("name").and_then(|x| x.as_str()).unwrap_or(""))
        .bind(v.get("description").and_then(|x| x.as_str()).unwrap_or(""))
        .bind(v.get("env_variable").and_then(|x| x.as_str()).unwrap_or(""))
        .bind(v.get("default_value").and_then(crate::error::as_str).unwrap_or_default())
        .bind(b("user_viewable") as u8)
        .bind(b("user_editable") as u8)
        .bind(rules_text(v.get("rules")))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Update an existing egg in place from an export (Pterodactyl's "update egg
/// from file"): replaces config and scripts, upserts variables by env name and
/// removes variables no longer present.
#[allow(dead_code)]
pub async fn update_from_export(
    conn: &mut MySqlConnection,
    egg_id: u32,
    egg: &Value,
) -> Result<()> {
    let g = |p: &str| egg.pointer(p);
    sqlx::query(
        "UPDATE eggs SET author = ?, name = ?, description = ?, features = ?, docker_images = ?, file_denylist = ?, update_url = ?, config_files = ?, config_startup = ?, config_logs = ?, config_stop = ?, startup = ?, script_container = ?, script_entry = ?, script_install = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?",
    )
    .bind(g("/author").and_then(|v| v.as_str()).unwrap_or("unknown@unknown.com"))
    .bind(g("/name").and_then(|v| v.as_str()).unwrap_or("Egg"))
    .bind(g("/description").and_then(|v| v.as_str()))
    .bind(g("/features").filter(|v| !v.is_null()).map(|v| v.to_string()))
    .bind(g("/docker_images").map(|v| v.to_string()).unwrap_or_else(|| "{}".into()))
    .bind(denylist_json(g("/file_denylist")))
    .bind(g("/meta/update_url").and_then(|v| v.as_str()))
    .bind(json_text(g("/config/files")))
    .bind(json_text(g("/config/startup")))
    .bind(json_text(g("/config/logs")))
    .bind(g("/config/stop").and_then(|v| v.as_str()))
    .bind(g("/startup").and_then(|v| v.as_str()))
    .bind(g("/scripts/installation/container").and_then(|v| v.as_str()).unwrap_or("alpine:3.4"))
    .bind(g("/scripts/installation/entrypoint").and_then(|v| v.as_str()).unwrap_or("ash"))
    .bind(g("/scripts/installation/script").and_then(|v| v.as_str()))
    .bind(egg_id)
    .execute(&mut *conn)
    .await?;
    let existing: Vec<EggVariable> = sqlx::query_as("SELECT * FROM egg_variables WHERE egg_id = ?")
        .bind(egg_id)
        .fetch_all(&mut *conn)
        .await?;
    let vars = egg
        .get("variables")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut keep = vec![];
    for v in &vars {
        let env = v.get("env_variable").and_then(|x| x.as_str()).unwrap_or("");
        let b = |k: &str| v.get(k).and_then(crate::error::as_bool).unwrap_or(false);
        if let Some(ex) = existing.iter().find(|e| e.env_variable == env) {
            keep.push(ex.id);
            sqlx::query("UPDATE egg_variables SET name = ?, description = ?, default_value = ?, user_viewable = ?, user_editable = ?, rules = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
                .bind(v.get("name").and_then(|x| x.as_str()).unwrap_or(""))
                .bind(v.get("description").and_then(|x| x.as_str()).unwrap_or(""))
                .bind(v.get("default_value").and_then(crate::error::as_str).unwrap_or_default())
                .bind(b("user_viewable") as u8)
                .bind(b("user_editable") as u8)
                .bind(rules_text(v.get("rules")))
                .bind(ex.id)
                .execute(&mut *conn)
                .await?;
        } else {
            insert_variables(conn, egg_id, Some(&json!([v]))).await?;
        }
    }
    for ex in existing.iter().filter(|e| !keep.contains(&e.id)) {
        if !vars.iter().any(|v| {
            v.get("env_variable").and_then(|x| x.as_str()) == Some(ex.env_variable.as_str())
        }) {
            sqlx::query("DELETE FROM egg_variables WHERE id = ?")
                .bind(ex.id)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

fn parse_json_text(s: &Option<String>) -> Value {
    match s {
        Some(t) if !t.is_empty() => {
            serde_json::from_str(t).unwrap_or_else(|_| Value::String(t.clone()))
        }
        _ => Value::Null,
    }
}

/// Export an egg as Pterodactyl's PTDL_v2 JSON.
pub async fn export(db: &Db, egg: &Egg) -> Result<Value> {
    let r = resolve(db, egg).await?;
    let vars: Vec<EggVariable> =
        sqlx::query_as("SELECT * FROM egg_variables WHERE egg_id = ? ORDER BY id")
            .bind(egg.id)
            .fetch_all(db)
            .await?;
    let variables: Vec<Value> = vars
        .iter()
        .map(|v| {
            json!({
                "name": v.name, "description": v.description, "env_variable": v.env_variable, "default_value": v.default_value,
                "user_viewable": v.user_viewable != 0, "user_editable": v.user_editable != 0, "rules": v.rules.clone().unwrap_or_default(), "field_type": "text",
            })
        })
        .collect();
    Ok(json!({
        "_comment": "DO NOT EDIT: FILE GENERATED AUTOMATICALLY BY PTERODACTYL PANEL - PTERODACTYL.IO",
        "meta": { "version": "PTDL_v2", "update_url": egg.update_url },
        "exported_at": crate::fractal::atom(&chrono::Utc::now()),
        "name": egg.name,
        "author": egg.author,
        "description": egg.description,
        "features": egg.features.as_ref().map(|j| j.0.clone()),
        "docker_images": egg.docker_images.as_ref().map(|j| j.0.clone()).unwrap_or(json!({})),
        "file_denylist": r.file_denylist,
        "startup": egg.startup,
        "config": {
            "files": parse_json_text(&r.config_files),
            "startup": parse_json_text(&r.config_startup),
            "logs": parse_json_text(&r.config_logs),
            "stop": r.config_stop,
        },
        "scripts": { "installation": { "script": r.script_install, "container": r.script_container, "entrypoint": r.script_entry } },
        "variables": variables,
    }))
}

/// The bundled eggs, `<folder>/<file>.json`: Pterodactyl's stock eggs and a
/// selection from github.com/pelican-eggs (both MIT, see NOTICE).
#[derive(rust_embed::RustEmbed)]
#[folder = "eggs"]
#[include = "*.json"]
struct EggFiles;

/// Nests of the bundled eggs: folder, name, description. The first four are
/// Pterodactyl's.
const NESTS: &[(&str, &str, &str)] = &[
    ("minecraft", "Minecraft", "Minecraft - the classic game from Mojang. With support for Vanilla MC, Spigot, and many others!"),
    ("source-engine", "Source Engine", "Includes support for most Source Dedicated Server games."),
    ("voice-servers", "Voice Servers", "Voice servers such as Mumble and Teamspeak 3."),
    ("rust", "Rust", "Rust - A game where you must fight to survive."),
    ("languages", "Languages", "Run your own code: Node.js, Python, Java, Go, Rust, Bun, Deno, C# and more. Also the place for a Discord bot you wrote yourself."),
    ("chat-bots", "Bots", "Ready-made bots for Discord, Twitch and TeamSpeak."),
    ("databases", "Databases", "MariaDB, PostgreSQL, MongoDB, Redis and other databases."),
    ("software", "Software", "Self-hosted apps and services: Git, monitoring, storage and tools."),
    ("steam-games", "Steam Games", "Dedicated servers installed through SteamCMD."),
    ("other-games", "Other Games", "Dedicated servers for games outside Steam, GTA multiplayer mods included."),
];

/// Pterodactyl's stock eggs in its own order, seeded first so that a new
/// panel gives them the ids they always had.
const STOCK: &[&str] = &[
    "minecraft/egg-bungeecord",
    "minecraft/egg-forge-minecraft",
    "minecraft/egg-sponge--sponge-vanilla",
    "minecraft/egg-vanilla-minecraft",
    "minecraft/egg-paper",
    "source-engine/egg-ark--survival-evolved",
    "source-engine/egg-custom-source-engine-game",
    "source-engine/egg-counter--strike--global-offensive",
    "source-engine/egg-insurgency",
    "source-engine/egg-garrys-mod",
    "source-engine/egg-team-fortress2",
    "voice-servers/egg-teamspeak3-server",
    "voice-servers/egg-mumble-server",
    "rust/egg-rust",
];

/// A bundled egg.
pub struct LibraryEgg {
    /// `folder/file`, how the API names it.
    pub key: String,
    pub nest: &'static str,
    pub nest_description: &'static str,
    /// The export, ready for `import`.
    pub egg: Value,
}

impl LibraryEgg {
    fn text(&self, field: &str) -> &str {
        self.egg.get(field).and_then(|v| v.as_str()).unwrap_or("")
    }
    pub fn name(&self) -> &str {
        self.text("name")
    }
    pub fn author(&self) -> &str {
        self.text("author")
    }
}

/// Whether an egg runs the user's own code (a language runtime) instead of a
/// fixed program: it has the `code` feature, or is one of the bundled ones.
pub fn runs_code(egg: &Egg) -> bool {
    static BUNDLED: once_cell::sync::Lazy<HashSet<(String, String)>> =
        once_cell::sync::Lazy::new(|| {
            library()
                .unwrap_or_default()
                .iter()
                .filter(|e| e.key.starts_with("languages/"))
                .map(|e| (e.name().to_string(), e.author().to_string()))
                .collect()
        });
    let feature = egg
        .features
        .as_ref()
        .and_then(|f| f.0.as_array())
        .is_some_and(|l| l.iter().any(|v| v == "code"));
    feature || BUNDLED.contains(&(egg.name.clone(), egg.author.clone()))
}

/// Every bundled egg: the stock ones first, then nest by nest.
pub fn library() -> Result<Vec<LibraryEgg>> {
    let rank = |key: &str| {
        let nest = key.split('/').next().unwrap_or("");
        (
            STOCK.iter().position(|k| *k == key).unwrap_or(STOCK.len()),
            NESTS.iter().position(|(f, _, _)| *f == nest),
        )
    };
    let mut keys: Vec<String> = EggFiles::iter()
        .filter_map(|p| p.strip_suffix(".json").map(String::from))
        .collect();
    keys.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    keys.into_iter()
        .map(|key| {
            let folder = key.split('/').next().unwrap_or("");
            let (_, nest, nest_description) = NESTS
                .iter()
                .find(|(f, _, _)| *f == folder)
                .ok_or_else(|| anyhow!("bundled egg {key} has no nest"))?;
            let file = EggFiles::get(&format!("{key}.json"))
                .ok_or_else(|| anyhow!("bundled egg {key} is missing"))?;
            let raw: Value = serde_json::from_slice(&file.data)
                .map_err(|e| anyhow!("bad bundled egg {key}: {e}"))?;
            Ok(LibraryEgg {
                egg: parse_export(&raw)?,
                key,
                nest,
                nest_description,
            })
        })
        .collect()
}

async fn create_nest(
    conn: &mut MySqlConnection,
    author: &str,
    name: &str,
    description: &str,
) -> Result<u32> {
    let res = sqlx::query("INSERT INTO nests (uuid, author, name, description, created_at, updated_at) VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(author)
        .bind(name)
        .bind(description)
        .execute(&mut *conn)
        .await?;
    Ok(res.last_insert_id() as u32)
}

/// Whether the panel already has this egg (same name and author), by library key.
pub async fn installed(db: &Db, library: &[LibraryEgg]) -> Result<HashSet<String>> {
    let have: HashSet<(String, String)> = sqlx::query_as("SELECT name, author FROM eggs")
        .fetch_all(db)
        .await?
        .into_iter()
        .collect();
    Ok(library
        .iter()
        .filter(|e| have.contains(&(e.name().to_string(), e.author().to_string())))
        .map(|e| e.key.clone())
        .collect())
}

/// Add bundled eggs to a running panel, each into the nest with its nest's
/// name (created if there is none). Eggs the panel already has are skipped.
pub async fn add_from_library(db: &Db, keys: &[String], author: &str) -> Result<usize> {
    let library = library()?;
    let have = installed(db, &library).await?;
    let mut tx = db.begin().await?;
    let mut nests: HashMap<&str, u32> = HashMap::new();
    let mut count = 0;
    for e in &library {
        if !keys.contains(&e.key) || have.contains(&e.key) {
            continue;
        }
        let nest_id = match nests.get(e.nest) {
            Some(id) => *id,
            None => {
                let found: Option<u32> =
                    sqlx::query_scalar("SELECT id FROM nests WHERE name = ? ORDER BY id LIMIT 1")
                        .bind(e.nest)
                        .fetch_optional(&mut *tx)
                        .await?;
                let id = match found {
                    Some(id) => id,
                    None => create_nest(&mut tx, author, e.nest, e.nest_description).await?,
                };
                nests.insert(e.nest, id);
                id
            }
        };
        import(&mut tx, nest_id, &e.egg).await?;
        count += 1;
    }
    tx.commit().await?;
    Ok(count)
}

/// The first install scripts of these eggs download from addresses that are gone.
/// Panels that still have one get the new script; one somebody changed stays.
pub async fn repair_scripts(db: &Db) -> Result<u64> {
    use sha2::Digest;
    const OLD: &[(&str, &str)] = &[
        (
            "minecraft/velocity",
            "bbffa30f00f61b26d673d7bb6d4ae43f61f1a37434d7d21c0d0a0c88b67a13fe",
        ),
        (
            "minecraft/folia",
            "3240a884848cf8bd06de668401819bc83ce2a10dd0a1a2a38a35a1361ed97dbd",
        ),
        (
            "minecraft/waterfall",
            "301c9a1cfe569ba64209c739e307aef6d6dae1edb72e6d529e6e065427d21e5e",
        ),
        (
            "minecraft/egg-bungeecord",
            "ca7132501a6267541cb4b268da92ffe64b417c6532b2cb589872e37e273003b1",
        ),
    ];
    let library = library()?;
    let mut fixed = 0;
    for (key, old) in OLD {
        let Some(e) = library.iter().find(|e| e.key == *key) else {
            continue;
        };
        let new = e
            .egg
            .pointer("/scripts/installation/script")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("the egg {key} has no install script"))?;
        let eggs: Vec<(u32, Option<String>)> =
            sqlx::query_as("SELECT id, script_install FROM eggs WHERE name = ? AND author = ?")
                .bind(e.name())
                .bind(e.author())
                .fetch_all(db)
                .await?;
        for (id, script) in eggs {
            let script = script.unwrap_or_default().replace('\r', "");
            if hex::encode(sha2::Sha256::digest(script.trim().as_bytes())) != *old {
                continue;
            }
            sqlx::query(
                "UPDATE eggs SET script_install = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?",
            )
            .bind(new)
            .bind(id)
            .execute(db)
            .await?;
            fixed += 1;
        }
    }
    Ok(fixed)
}

/// Lilac first came with an image whose glibc (2.28) is too old for it, so it
/// could never start there. Panels that have the egg get the new image, and so
/// do its servers; any other image is somebody's own choice and stays.
pub async fn repair(db: &Db) -> Result<u64> {
    const OLD: &str = "ghcr.io/pterodactyl/yolks:debian";
    let library = library()?;
    let Some(lilac) = library.iter().find(|e| e.key == "minecraft/lilac") else {
        return Ok(0);
    };
    let new = lilac.egg["docker_images"]
        .as_object()
        .and_then(|i| i.values().next())
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("the Lilac egg has no image"))?;
    let eggs: Vec<(u32, Option<sqlx::types::Json<Value>>)> =
        sqlx::query_as("SELECT id, docker_images FROM eggs WHERE name = ? AND author = ?")
            .bind(lilac.name())
            .bind(lilac.author())
            .fetch_all(db)
            .await?;
    let mut servers = 0;
    for (id, images) in eggs {
        if let Some(sqlx::types::Json(Value::Object(mut images))) = images {
            let mut changed = false;
            for image in images.values_mut().filter(|i| *i == OLD) {
                *image = new.into();
                changed = true;
            }
            if changed {
                sqlx::query(
                    "UPDATE eggs SET docker_images = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?",
                )
                .bind(Value::Object(images).to_string())
                .bind(id)
                .execute(db)
                .await?;
            }
        }
        servers += sqlx::query("UPDATE servers SET image = ?, updated_at = UTC_TIMESTAMP() WHERE egg_id = ? AND image = ?")
            .bind(new)
            .bind(id)
            .bind(OLD)
            .execute(db)
            .await?
            .rows_affected();
    }
    Ok(servers)
}

/// Seed the bundled nests and eggs when the nests table is empty.
pub async fn seed_defaults(db: &Db) -> Result<usize> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM nests")
        .fetch_one(db)
        .await?;
    if n > 0 {
        return Ok(0);
    }
    let mut tx = db.begin().await?;
    let mut nests: HashMap<&str, u32> = HashMap::new();
    for (_, name, description) in NESTS {
        let id = create_nest(&mut tx, "support@pterodactyl.io", name, description).await?;
        nests.insert(name, id);
    }
    let library = library()?;
    for e in &library {
        import(&mut tx, nests[e.nest], &e.egg).await?;
    }
    tx.commit().await?;
    Ok(library.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_eggs() {
        let library = library().unwrap();
        // Stock eggs first, in Pterodactyl's order, so their ids don't move.
        let first: Vec<&str> = library
            .iter()
            .take(STOCK.len())
            .map(|e| e.key.as_str())
            .collect();
        assert_eq!(first, STOCK);
        let mut seen = HashSet::new();
        for e in &library {
            let key = &e.key;
            assert!(
                seen.insert((e.nest, e.name().to_lowercase())),
                "{key}: name used twice"
            );
            assert!(
                e.name().len() <= 191 && !e.author().is_empty(),
                "{key}: name or author"
            );
            assert!(
                e.egg["startup"].as_str().is_some_and(|s| !s.is_empty()),
                "{key}: startup"
            );
            let images = e.egg["docker_images"].as_object().unwrap();
            assert!(!images.is_empty(), "{key}: images");
            assert!(
                images
                    .values()
                    .all(|i| i.as_str().is_some_and(|i| !i.is_empty())),
                "{key}: images"
            );
            for part in ["files", "startup"] {
                let text = json_text(e.egg.pointer(&format!("/config/{part}")));
                let v: Value = serde_json::from_str(&text.unwrap()).unwrap();
                assert!(
                    v.is_object() || v.as_array().is_some_and(|a| a.is_empty()),
                    "{key}: {part}"
                );
            }
            for v in e.egg["variables"].as_array().unwrap() {
                assert!(
                    v["env_variable"].as_str().is_some_and(|x| !x.is_empty()),
                    "{key}: variable"
                );
            }
        }
    }

    #[test]
    fn v1_converts() {
        let v = json!({ "meta": { "version": "PTDL_v1" }, "name": "X", "image": "img:1", "variables": [{ "name": "A" }] });
        let p = parse_export(&v).unwrap();
        assert_eq!(p["docker_images"]["img:1"], "img:1");
        assert_eq!(p["variables"][0]["field_type"], "text");
    }
}
