//! Version changer: Paper, Folia and Velocity (PaperMC's Fill API v3), Purpur,
//! Fabric and Vanilla from their own APIs, BungeeCord and Lilac from GitHub.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::Path;
use axum::response::Response;
use serde_json::{json, Value};

use super::http;
use super::jobs::{self, Job};
use super::minecraft::{self, better_image, max_java, Info, Installed, Software};
use super::node::Files;
use super::proxies;
use super::sources::Hashes;
use super::{install_limit, require, Ext};
use crate::api::client::common::{http_forbidden, ok, ClientInput, Srv};
use crate::error::{ApiError, ApiResult};

const FILL: &str = "https://fill.papermc.io/v3/projects";
const PURPUR: &str = "https://api.purpurmc.org/v2/purpur";
const FABRIC: &str = "https://meta.fabricmc.net/v2/versions";
const MOJANG: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const FILE_HOSTS: &[&str] = &[
    "fill-data.papermc.io",
    "api.purpurmc.org",
    "piston-data.mojang.com",
    "launcher.mojang.com",
];
const TTL: Duration = Duration::from_secs(600);

const SERVERS: &[(Software, &str)] = &[
    (
        Software::Paper,
        "Fast, runs Bukkit, Spigot and Paper plugins. A good default.",
    ),
    (Software::Purpur, "Paper with many more gameplay options."),
    (
        Software::Folia,
        "Paper split over many threads, for very busy servers. Few plugins support it.",
    ),
    (
        Software::Fabric,
        "Light mod loader. Mods go in the mods folder.",
    ),
    (
        Software::Vanilla,
        "Mojang's own server. No plugins or mods.",
    ),
];
const PROXIES: &[(Software, &str)] = &[
    (
        Software::Velocity,
        "The modern proxy for connecting several servers. A good default.",
    ),
    (
        Software::Bungeecord,
        "The classic proxy, for networks that need BungeeCord plugins.",
    ),
    (
        Software::Lilac,
        "A light proxy written in Rust, with antibot, AntiVPN and a firewall built in.",
    ),
];

fn choices(proxy: bool) -> &'static [(Software, &'static str)] {
    if proxy {
        PROXIES
    } else {
        SERVERS
    }
}

fn id(s: Software) -> String {
    s.label().to_ascii_lowercase()
}

fn parse_software(v: &str, proxy: bool) -> ApiResult<Software> {
    choices(proxy)
        .iter()
        .map(|(s, _)| *s)
        .find(|s| id(*s) == v)
        .ok_or_else(|| ApiError::display("This software can't be installed on this server."))
}

async fn get(name: &str, url: &str) -> ApiResult<Arc<Value>> {
    http::get_json(name, url, TTL)
        .await?
        .ok_or_else(|| ApiError::display(format!("{name} doesn't have this version.")))
}

/// Minecraft releases, newest first.
pub async fn game_versions() -> ApiResult<Vec<String>> {
    let v = get("Mojang", MOJANG).await?;
    Ok(v["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| x["type"] == "release")
        .filter_map(|x| x["id"].as_str().map(String::from))
        .collect())
}

async fn mojang_version(version: &str) -> ApiResult<Arc<Value>> {
    let v = get("Mojang", MOJANG).await?;
    let url = v["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|x| x["id"] == version)
        .and_then(|x| x["url"].as_str())
        .ok_or_else(|| ApiError::display("Mojang doesn't have this version."))?;
    let url = http::check_url(url, &["piston-meta.mojang.com"])?;
    get("Mojang", &url).await
}

async fn min_java(software: Software, version: &str) -> Option<u32> {
    match software {
        Software::Bungeecord => return Some(proxies::BUNGEECORD_JAVA),
        Software::Lilac => return None,
        _ => {}
    }
    if matches!(
        software,
        Software::Paper | Software::Folia | Software::Velocity
    ) {
        let v = get(
            "PaperMC",
            &format!("{FILL}/{}/versions/{version}", id(software)),
        )
        .await
        .ok()?;
        return v["version"]["java"]["version"]["minimum"]
            .as_u64()
            .map(|j| j as u32);
    }
    let v = mojang_version(version).await.ok()?;
    v["javaVersion"]["majorVersion"].as_u64().map(|j| j as u32)
}

fn is_stable(version: &str) -> bool {
    let v = version.to_ascii_lowercase();
    ![
        "-pre",
        "-rc",
        "snapshot",
        "w",
        "alpha",
        "beta",
        "experimental",
    ]
    .iter()
    .any(|x| v.contains(x))
}

/// `(version, stable)` newest first.
async fn list_versions(software: Software) -> ApiResult<Vec<(String, bool)>> {
    let mark = |v: String| {
        let stable = is_stable(&v);
        (v, stable)
    };
    Ok(match software {
        Software::Paper | Software::Folia | Software::Velocity => {
            let v = get("PaperMC", &format!("{FILL}/{}/versions", id(software))).await?;
            fill_versions(&v).into_iter().map(mark).collect()
        }
        Software::Bungeecord | Software::Lilac => proxies::list(software).await?,
        Software::Purpur => {
            let v = get("Purpur", PURPUR).await?;
            let list = v["versions"].as_array().cloned().unwrap_or_default();
            list.iter()
                .rev()
                .filter_map(|x| x.as_str().map(|s| mark(s.to_string())))
                .collect()
        }
        Software::Fabric => {
            let v = get("Fabric", &format!("{FABRIC}/game")).await?;
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| Some((x["version"].as_str()?.to_string(), x["stable"] == true)))
                .collect()
        }
        _ => {
            let v = get("Mojang", MOJANG).await?;
            v["versions"]
                .as_array()
                .into_iter()
                .flatten()
                // Older ones have no server download.
                .take_while(|x| x["id"] != "1.2.4")
                .filter_map(|x| Some((x["id"].as_str()?.to_string(), x["type"] == "release")))
                .collect()
        }
    })
}

fn fill_versions(v: &Value) -> Vec<String> {
    v["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| x["builds"].as_array().is_some_and(|b| !b.is_empty()))
        .filter_map(|x| x["version"]["id"].as_str().map(String::from))
        .collect()
}

fn check_known(list: &[(String, bool)], version: &str) -> ApiResult<()> {
    if list.iter().any(|(v, _)| v == version) {
        Ok(())
    } else {
        Err(ApiError::display("This version doesn't exist."))
    }
}

/// What to download for one build. `url` is None for Fabric, whose jar the panel
/// writes itself.
#[derive(Debug)]
pub struct Download {
    pub build: Option<String>,
    pub url: Option<String>,
    pub hashes: Hashes,
}

fn fill_download(build: &Value) -> Option<Download> {
    let file = &build["downloads"]["server:default"];
    Some(Download {
        build: Some(build["id"].as_u64()?.to_string()),
        url: Some(http::check_url(file["url"].as_str()?, FILE_HOSTS).ok()?),
        hashes: Hashes {
            sha256: Some(file["checksums"]["sha256"].as_str()?.to_string()),
            ..Default::default()
        },
    })
}

async fn download_for(
    srv: &Srv,
    software: Software,
    version: &str,
    build: Option<&str>,
) -> ApiResult<Download> {
    let gone = || ApiError::display("This build doesn't exist.");
    let number = build.filter(|b| !b.is_empty() && b.bytes().all(|c| c.is_ascii_digit()));
    match software {
        Software::Paper | Software::Folia | Software::Velocity => {
            let url = format!(
                "{FILL}/{}/versions/{version}/builds/{}",
                id(software),
                number.unwrap_or("latest")
            );
            let v = http::get_json("PaperMC", &url, Duration::from_secs(60))
                .await?
                .ok_or_else(gone)?;
            fill_download(&v).ok_or_else(gone)
        }
        Software::Bungeecord | Software::Lilac => proxies::download(srv, software, version).await,
        Software::Purpur => {
            let url = format!("{PURPUR}/{version}/{}", number.unwrap_or("latest"));
            let v = http::get_json("Purpur", &url, Duration::from_secs(60))
                .await?
                .ok_or_else(gone)?;
            let build = v["build"].as_str().ok_or_else(gone)?;
            if v["result"] != "SUCCESS" {
                return Err(ApiError::display(
                    "This Purpur build failed, choose another one.",
                ));
            }
            Ok(Download {
                build: Some(build.to_string()),
                url: Some(format!("{PURPUR}/{version}/{build}/download")),
                hashes: Hashes {
                    md5: v["md5"].as_str().map(String::from),
                    ..Default::default()
                },
            })
        }
        Software::Fabric => {
            let loaders = fabric_loaders(version).await?;
            let loader = match build {
                Some(b) => loaders.iter().find(|(v, _)| v == b),
                None => loaders
                    .iter()
                    .find(|(_, stable)| *stable)
                    .or(loaders.first()),
            };
            Ok(Download {
                build: Some(loader.ok_or_else(gone)?.0.clone()),
                url: None,
                hashes: Hashes::default(),
            })
        }
        _ => {
            let v = mojang_version(version).await?;
            let file = &v["downloads"]["server"];
            let url = file["url"]
                .as_str()
                .ok_or_else(|| ApiError::display("Mojang has no server for this version."))?;
            Ok(Download {
                build: None,
                url: Some(http::check_url(url, FILE_HOSTS)?),
                hashes: Hashes {
                    sha1: file["sha1"].as_str().map(String::from),
                    ..Default::default()
                },
            })
        }
    }
}

async fn fabric_loaders(game: &str) -> ApiResult<Vec<(String, bool)>> {
    let v = get("Fabric", &format!("{FABRIC}/loader/{game}")).await?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| {
            let l = &x["loader"];
            Some((l["version"].as_str()?.to_string(), l["stable"] == true))
        })
        .collect())
}

/// Fabric builds its small launcher jar on request and sends it without a length,
/// which nodes refuse, so the panel fetches it and writes it.
pub async fn put_fabric(files: &Files, game: &str, loader: &str, jar: &str) -> ApiResult<u64> {
    if ![game, loader].iter().all(|v| http::valid_id(v)) {
        return Err(ApiError::display("Unknown Fabric version."));
    }
    let v = get("Fabric", &format!("{FABRIC}/installer")).await?;
    let installer = v
        .as_array()
        .into_iter()
        .flatten()
        .find(|x| x["stable"] == true)
        .and_then(|x| x["version"].as_str())
        .ok_or_else(|| ApiError::display("Fabric has no installer right now."))?;
    let url = format!("{FABRIC}/loader/{game}/{loader}/{installer}/server/jar");
    let (bytes, _) = http::get_bytes("Fabric", &url, 20 << 20)
        .await?
        .filter(|(b, _)| b.starts_with(b"PK"))
        .ok_or_else(|| ApiError::display("Fabric doesn't have this version."))?;
    let size = bytes.len() as u64;
    let tmp = format!(".{jar}.ribbon-part");
    files.write(&tmp, bytes).await?;
    if files.list("/").await?.iter().any(|e| e.name == jar) {
        files.delete(&[jar.to_string()]).await?;
    }
    files.rename(&[(tmp, jar.to_string())]).await?;
    Ok(size)
}

// ---------------------------------------------------------------- routes

async fn info(srv: &Srv) -> ApiResult<Info> {
    minecraft::detect(srv)
        .await?
        .ok_or_else(|| ApiError::display("This isn't a Minecraft server."))
}

pub async fn index(srv: Srv) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    require(&srv, Ext::Versions).await?;
    let info = info(&srv).await?;
    let egg = proxies::of_egg(&srv).await?;
    let software: Vec<Value> = choices(info.software.is_proxy())
        .iter()
        .map(|(s, d)| {
            let mut v = json!({ "id": id(*s), "name": s.label(), "description": d });
            if changes_egg(egg, info.software, *s) {
                v["changes_egg"] = json!(true);
                v["locked"] = json!(!srv.auth.is_admin());
            }
            v
        })
        .collect();
    Ok(ok(json!({
        "current": {
            "id": info.software, "software": info.software.label(),
            "version": info.game_version, "build": info.build, "jar": info.jar,
            "java": minecraft::image_java(&srv.server.image),
            "proxy": info.software.is_proxy(),
        },
        "software": software,
    })))
}

pub async fn list(srv: Srv, Path((_, software)): Path<(String, String)>) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    let sw = running(&srv, require(&srv, Ext::Versions).await?).await?;
    let software = parse_software(&software, sw.is_proxy())?;
    let data: Vec<Value> = list_versions(software)
        .await?
        .into_iter()
        .map(|(v, stable)| json!({ "id": v, "stable": stable }))
        .collect();
    Ok(ok(json!({ "data": data })))
}

/// A proxy only works as another one with that one's egg. Servers all start the
/// same way, so there only the jar changes, and so does a newer version of what
/// already runs.
fn changes_egg(egg: Option<Software>, running: Software, to: Software) -> bool {
    to.is_proxy() && running != to && egg != Some(to)
}

/// What the server runs. A general egg doesn't say, so its log is asked.
async fn running(srv: &Srv, egg: Software) -> ApiResult<Software> {
    if egg == Software::Unknown {
        Ok(info(srv).await?.software)
    } else {
        Ok(egg)
    }
}

async fn images(srv: &Srv) -> ApiResult<Vec<String>> {
    let (egg, _) = minecraft::egg_of(&srv.state, &srv.server).await?;
    Ok(image_list(egg.docker_images.as_ref().map(|j| &j.0)))
}

/// Egg images as stored (`{"Java 21": "image"}` or a plain list).
pub fn image_list(images: Option<&Value>) -> Vec<String> {
    match images {
        Some(Value::Object(o)) => o
            .values()
            .filter_map(|v| v.as_str().map(String::from))
            .collect(),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect(),
        _ => vec![],
    }
}

pub struct Java {
    minimum: Option<u32>,
    current: Option<u32>,
    fits: bool,
    pub switch_to: Option<(String, u32)>,
    can_switch: bool,
}

impl Java {
    pub fn json(&self) -> Value {
        json!({ "minimum": self.minimum, "current": self.current, "fits": self.fits,
            "switch_to": self.switch_to.as_ref().map(|(_, j)| j), "can_switch": self.can_switch })
    }
}

/// The image to switch to for this version, when the current Java can't run it.
pub async fn java_for(srv: &Srv, software: Software, version: &str) -> ApiResult<Java> {
    let min = min_java(software, version).await;
    let max = if software.is_proxy() {
        None
    } else {
        max_java(version)
    };
    let current = minecraft::image_java(&srv.server.image);
    let fits = current.is_none_or(|j| min.is_none_or(|m| j >= m) && max.is_none_or(|m| j <= m));
    let images = images(srv).await?;
    // An image an admin set by hand stays, like on the Startup page.
    let better = if images.contains(&srv.server.image) {
        better_image(&images, &srv.server.image, min, max)
    } else {
        None
    };
    Ok(Java {
        minimum: min,
        current,
        fits,
        switch_to: better,
        can_switch: srv.can("startup.docker-image"),
    })
}

/// Give the server another of its egg's images, like the Startup page does.
pub async fn switch_image(files: &Files, server: u32, image: &str) -> ApiResult<()> {
    sqlx::query("UPDATE servers SET image = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(image)
        .bind(server)
        .execute(&files.state.db)
        .await?;
    Ok(())
}

pub async fn builds(
    srv: Srv,
    Path((_, software, version)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    let sw = running(&srv, require(&srv, Ext::Versions).await?).await?;
    let software = parse_software(&software, sw.is_proxy())?;
    check_known(&list_versions(software).await?, &version)?;
    let first_line = |s: Option<&str>| {
        s.unwrap_or("")
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(160)
            .collect::<String>()
    };
    let builds: Vec<Value> = match software {
        Software::Paper | Software::Folia | Software::Velocity => {
            let url = format!("{FILL}/{}/versions/{version}/builds", id(software));
            let v = get("PaperMC", &url).await?;
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| {
                    Some(json!({ "id": b["id"].as_u64()?.to_string(), "channel": b["channel"].as_str()?.to_ascii_lowercase(),
                        "time": b["time"], "note": first_line(b["commits"][0]["message"].as_str()) }))
                })
                .take(50)
                .collect()
        }
        Software::Purpur => {
            let v = get("Purpur", &format!("{PURPUR}/{version}")).await?;
            let all = v["builds"]["all"].as_array().cloned().unwrap_or_default();
            all.iter()
                .rev()
                .filter_map(|b| b.as_str().map(|b| json!({ "id": b, "channel": "stable" })))
                .take(50)
                .collect()
        }
        Software::Fabric => fabric_loaders(&version)
            .await?
            .into_iter()
            .take(50)
            .map(|(v, s)| json!({ "id": v, "channel": if s { "stable" } else { "beta" } }))
            .collect(),
        _ => vec![],
    };
    let egg = proxies::of_egg(&srv).await?;
    if changes_egg(egg, sw, software) {
        let min = min_java(software, &version).await;
        let plan = proxies::plan(&srv, software, min).await?;
        let from = minecraft::egg_of(&srv.state, &srv.server).await?.0.name;
        let java = json!({ "minimum": min, "current": plan.java, "fits": true, "switch_to": null, "can_switch": false });
        return Ok(ok(json!({
            "builds": builds, "java": java,
            "switch": plan.json(&srv.server, &from, srv.auth.is_admin()),
        })));
    }
    let java = java_for(&srv, software, &version).await?;
    Ok(ok(json!({ "builds": builds, "java": java.json() })))
}

/// Body: `{ "software", "version", "build"?, "switch_java"? }`.
pub async fn install(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.create")?;
    // The old jar is replaced.
    srv.authorize("file.delete")?;
    let sw = running(&srv, require(&srv, Ext::Versions).await?).await?;
    install_limit(&srv)?;
    let software = parse_software(&input.str("software").unwrap_or_default(), sw.is_proxy())?;
    let version = input.str("version").unwrap_or_default();
    check_known(&list_versions(software).await?, &version)?;
    let build = input.str("build");
    let files = Files::of(&srv);
    let mut plan = None;
    if changes_egg(proxies::of_egg(&srv).await?, sw, software) {
        // The egg, the image and the startup command are an administrator's to set.
        if !srv.auth.is_admin() {
            return Err(http_forbidden(&format!(
                "Only an administrator of this panel can switch this server to {}.",
                software.label()
            )));
        }
        proxies::stopped(&files, software).await?;
        let min = min_java(software, &version).await;
        plan = Some(proxies::plan(&srv, software, min).await?);
    }
    let jar = match &plan {
        Some(p) => p.file.clone(),
        None => info(&srv).await?.jar.ok_or_else(|| {
            ApiError::display(
                "This server doesn't start from a single jar, so its version can't be changed here.",
            )
        })?,
    };
    let dl = download_for(&srv, software, &version, build.as_deref()).await?;
    let mut image = None;
    if plan.is_none() && input.boolean("switch_java") {
        srv.authorize("startup.docker-image")?;
        image = java_for(&srv, software, &version).await?.switch_to;
    }
    let title = match &dl.build {
        Some(b) if software == Software::Fabric => {
            format!("{} {version} (loader {b})", software.label())
        }
        Some(b) => format!("{} {version} build {b}", software.label()),
        None => format!("{} {version}", software.label()),
    };
    let (server, name) = (srv.server.clone(), title.clone());
    let new_image = image.clone();
    let switch = plan.clone();
    let snap = jobs::start(
        &srv.server.uuid,
        "version",
        title.clone(),
        false,
        move |job| async move {
            let mut done = run_install(&job, &files, software, &version, dl, &jar, &name).await?;
            done.egg = server.egg_id;
            if let Some(plan) = switch {
                job.step("Switching the server over", 0, 1);
                plan.apply(&job, &files, &server, software, &mut done)
                    .await?;
            }
            minecraft::remember(&files.state, &files.uuid, &done).await?;
            if let Some((image, java)) = new_image {
                switch_image(&files, server.id, &image).await?;
                job.note(format!("The server now uses Java {java}."));
            }
            Ok(())
        },
    )?;
    srv.activity("server:extension.version-change")
        .prop("name", title)
        .log(&srv.state)
        .await;
    if let Some(p) = plan {
        let (startup, image) = p.new_settings();
        srv.activity("server:startup.command")
            .props(json!({ "old": srv.server.startup, "new": startup }))
            .log(&srv.state)
            .await;
        srv.activity("server:startup.image")
            .props(json!({ "old": srv.server.image, "new": image }))
            .log(&srv.state)
            .await;
    }
    if let Some((new, _)) = image {
        srv.activity("server:startup.image")
            .props(json!({ "old": srv.server.image, "new": new }))
            .log(&srv.state)
            .await;
    }
    Ok(ok(json!({ "job": snap })))
}

async fn run_install(
    job: &Job,
    files: &Files,
    software: Software,
    version: &str,
    dl: Download,
    jar: &str,
    title: &str,
) -> ApiResult<Installed> {
    job.step(format!("Downloading {title}"), 0, 1);
    let mut size = 0;
    match &dl.url {
        Some(url) => {
            let url = proxies::direct(url).await?;
            files.install(&url, &dl.hashes, "", jar, None).await?;
            proxies::make_executable(files, software, jar).await?;
        }
        None => size = put_fabric(files, version, dl.build.as_deref().unwrap_or(""), jar).await?,
    }
    if size == 0 {
        size = files
            .list("/")
            .await?
            .iter()
            .find(|e| e.name == jar)
            .map(|e| e.size)
            .unwrap_or(0);
    }
    Ok(Installed {
        software,
        version: version.to_string(),
        build: dl.build,
        jar: jar.to_string(),
        size,
        egg: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_versions() {
        for v in ["1.21.4", "26.4.1", "4.4.1", "1.8.8"] {
            assert!(is_stable(v), "{v}");
        }
        for v in [
            "26.4-rc-2",
            "1.21.11-pre5",
            "4.4.2-SNAPSHOT",
            "24w14a",
            "1.13-pre7",
        ] {
            assert!(!is_stable(v), "{v}");
        }
    }

    #[test]
    fn fill() {
        let v = json!({ "versions": [
            { "version": { "id": "26.4.1" }, "builds": [1, 2] },
            { "version": { "id": "26.5" }, "builds": [] },
            { "version": { "id": "1.21.4" }, "builds": [232] },
        ] });
        assert_eq!(fill_versions(&v), ["26.4.1", "1.21.4"]);
        let build = |url: &str| {
            json!({ "id": 232, "downloads": { "server:default": { "name": "paper.jar", "url": url,
                "checksums": { "sha256": "ab" } } } })
        };
        let d = fill_download(&build(
            "https://fill-data.papermc.io/v1/objects/x/paper.jar",
        ))
        .unwrap();
        assert_eq!(d.build.as_deref(), Some("232"));
        assert_eq!(d.hashes.sha256.as_deref(), Some("ab"));
        assert!(fill_download(&build("https://evil.example/paper.jar")).is_none());
        assert!(fill_download(&json!({ "id": 1 })).is_none());
    }

    #[test]
    fn only_proxies_change_their_egg() {
        use Software::*;
        assert!(!changes_egg(Some(Paper), Paper, Purpur));
        assert!(!changes_egg(Some(Velocity), Velocity, Velocity));
        assert!(changes_egg(Some(Velocity), Velocity, Lilac));
        assert!(changes_egg(Some(Waterfall), Waterfall, Bungeecord));
        // Installed on another egg before Ribbon changed eggs, or on a general one.
        assert!(!changes_egg(Some(Waterfall), Velocity, Velocity));
        assert!(!changes_egg(Some(Unknown), Velocity, Velocity));
        assert!(changes_egg(Some(Unknown), Velocity, Bungeecord));
    }

    #[test]
    fn software_by_server_kind() {
        assert_eq!(parse_software("paper", false).unwrap(), Software::Paper);
        assert_eq!(
            parse_software("velocity", true).unwrap(),
            Software::Velocity
        );
        assert_eq!(parse_software("lilac", true).unwrap(), Software::Lilac);
        assert!(parse_software("velocity", false).is_err());
        assert!(parse_software("paper", true).is_err());
        assert!(parse_software("../x", false).is_err());
    }
}
