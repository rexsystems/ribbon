//! Eggs: import/export in Pterodactyl's PTDL_v1/PTDL_v2 format, inheritance
//! (`config_from`, `copy_script_from`) and seeding of the default nests.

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

/// Default nests and eggs (Pterodactyl's stock eggs, MIT licensed).
static DEFAULT_EGGS: &[(&str, &str, &str, &[&str])] = &[
    ("Minecraft", "Minecraft - the classic game from Mojang. With support for Vanilla MC, Spigot, and many others!", "minecraft", &[
        include_str!("../../eggs/minecraft/egg-bungeecord.json"),
        include_str!("../../eggs/minecraft/egg-forge-minecraft.json"),
        include_str!("../../eggs/minecraft/egg-sponge--sponge-vanilla.json"),
        include_str!("../../eggs/minecraft/egg-vanilla-minecraft.json"),
        include_str!("../../eggs/minecraft/egg-paper.json"),
    ]),
    ("Source Engine", "Includes support for most Source Dedicated Server games.", "source-engine", &[
        include_str!("../../eggs/source-engine/egg-ark--survival-evolved.json"),
        include_str!("../../eggs/source-engine/egg-custom-source-engine-game.json"),
        include_str!("../../eggs/source-engine/egg-counter--strike--global-offensive.json"),
        include_str!("../../eggs/source-engine/egg-insurgency.json"),
        include_str!("../../eggs/source-engine/egg-garrys-mod.json"),
        include_str!("../../eggs/source-engine/egg-team-fortress2.json"),
    ]),
    ("Voice Servers", "Voice servers such as Mumble and Teamspeak 3.", "voice-servers", &[
        include_str!("../../eggs/voice-servers/egg-teamspeak3-server.json"),
        include_str!("../../eggs/voice-servers/egg-mumble-server.json"),
    ]),
    ("Rust", "Rust - A game where you must fight to survive.", "rust", &[include_str!("../../eggs/rust/egg-rust.json")]),
];

/// Seed default nests/eggs when the nests table is empty.
pub async fn seed_defaults(db: &Db) -> Result<usize> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM nests")
        .fetch_one(db)
        .await?;
    if n > 0 {
        return Ok(0);
    }
    let mut tx = db.begin().await?;
    let mut count = 0;
    for (name, desc, _, eggs) in DEFAULT_EGGS {
        let res = sqlx::query("INSERT INTO nests (uuid, author, name, description, created_at, updated_at) VALUES (?, 'support@pterodactyl.io', ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(name)
            .bind(desc)
            .execute(&mut *tx)
            .await?;
        let nest_id = res.last_insert_id() as u32;
        for raw in eggs.iter() {
            let v: Value =
                serde_json::from_str(raw).map_err(|e| anyhow!("bad bundled egg: {e}"))?;
            let parsed = parse_export(&v)?;
            import(&mut tx, nest_id, &parsed).await?;
            count += 1;
        }
    }
    tx.commit().await?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_eggs_parse() {
        for (_, _, _, eggs) in DEFAULT_EGGS {
            for raw in eggs.iter() {
                let v: Value = serde_json::from_str(raw).unwrap();
                parse_export(&v).unwrap();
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
