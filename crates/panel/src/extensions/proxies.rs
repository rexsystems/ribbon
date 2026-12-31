//! Velocity, BungeeCord and Lilac on one server. Each starts, listens and stops
//! in its own way (Lilac isn't even a jar), so going from one to another gives the
//! server that proxy's egg: its startup command, its image and its rules for the
//! config files. The files that are there stay, so going back works too.

use std::time::Duration;

use serde_json::{json, Map, Value};

use super::http;
use super::jobs::Job;
use super::minecraft::{self, Installed, Software};
use super::node::Files;
use super::sources::Hashes;
use super::versions::{image_list, Download};
use crate::api::client::common::Srv;
use crate::error::{ApiError, ApiResult};
use crate::models::{Egg, Server};
use crate::services::{eggs, servers};
use crate::state::AppState;
use crate::wings::Wings;

/// BungeeCord's class files; its own site only redirects to GitHub now.
pub const BUNGEECORD_JAVA: u32 = 17;
/// For when a version doesn't say what it needs.
const NEWEST_JAVA: u32 = 25;
const LILAC_BINARY: &str = "lilac";
const GITHUB_HOSTS: &[&str] = &[
    "github.com",
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
];

// ---------------------------------------------------------------- downloads

/// Where a proxy publishes its releases, and what comes before the number in its tags.
fn github(software: Software) -> Option<(&'static str, &'static str)> {
    match software {
        Software::Bungeecord => Some(("SpigotMC/BungeeCord", "build/b")),
        Software::Lilac => Some(("rexsystems/lilac-rust", "v")),
        _ => None,
    }
}

async fn releases(software: Software) -> ApiResult<std::sync::Arc<Value>> {
    let (repo, _) =
        github(software).ok_or_else(|| ApiError::display("This software has no releases."))?;
    let url = format!("https://api.github.com/repos/{repo}/releases?per_page=100");
    http::get_json("GitHub", &url, Duration::from_secs(600))
        .await?
        .ok_or_else(|| {
            ApiError::display(format!("{} has no releases right now.", software.label()))
        })
}

fn is_binary(software: Software, name: &str) -> bool {
    match software {
        Software::Lilac => name.starts_with("lilac-linux-"),
        _ => name == "BungeeCord.jar",
    }
}

fn number(software: Software, release: &Value) -> Option<&str> {
    let n = release["tag_name"]
        .as_str()?
        .strip_prefix(github(software)?.1)?;
    (http::valid_id(n) && n.starts_with(|c: char| c.is_ascii_digit())).then_some(n)
}

fn published(software: Software, list: &Value) -> Vec<(String, bool)> {
    let files = |r: &Value| r["assets"].as_array().cloned().unwrap_or_default();
    list.as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["draft"] != true)
        .filter(|r| {
            files(r)
                .iter()
                .any(|a| is_binary(software, a["name"].as_str().unwrap_or("")))
        })
        .filter_map(|r| Some((number(software, r)?.to_string(), r["prerelease"] != true)))
        .collect()
}

/// `(version, stable)`, newest first.
pub async fn list(software: Software) -> ApiResult<Vec<(String, bool)>> {
    let found = published(software, &*releases(software).await?);
    if found.is_empty() {
        return Err(ApiError::display(format!(
            "{} has no releases Ribbon can install right now.",
            software.label()
        )));
    }
    Ok(found)
}

/// The file of a release, by the node's processor for Lilac.
fn asset(software: Software, list: &Value, version: &str, arch: &str) -> ApiResult<Download> {
    let release = list
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| number(software, r) == Some(version))
        .ok_or_else(|| ApiError::display("This version doesn't exist."))?;
    let name = match (software, arch) {
        (Software::Lilac, "arm64" | "aarch64") => "lilac-linux-arm64",
        (Software::Lilac, _) => "lilac-linux-x86_64",
        _ => "BungeeCord.jar",
    };
    let file = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["name"] == name)
        .ok_or_else(|| {
            ApiError::display(format!(
                "{} {version} has no build for this node's processor ({arch}).",
                software.label()
            ))
        })?;
    let url = file["browser_download_url"].as_str().unwrap_or_default();
    Ok(Download {
        build: None,
        url: Some(http::check_url(url, &["github.com"])?),
        hashes: Hashes {
            sha256: file["digest"]
                .as_str()
                .and_then(|d| d.strip_prefix("sha256:"))
                .map(String::from),
            ..Default::default()
        },
    })
}

pub async fn download(srv: &Srv, software: Software, version: &str) -> ApiResult<Download> {
    let list = releases(software).await?;
    let arch = if software == Software::Lilac {
        let info = Wings::new(&srv.state, &srv.node)
            .probe()
            .await
            .map_err(ApiError::display)?;
        info["architecture"].as_str().unwrap_or("amd64").to_string()
    } else {
        String::new()
    };
    asset(software, &list, version, &arch)
}

/// GitHub answers with a redirect, which nodes don't follow. Asked right before
/// the download, because the address it gives only works for a short time.
pub async fn direct(url: &str) -> ApiResult<String> {
    if url.starts_with("https://github.com/") {
        http::resolve_redirects(url, GITHUB_HOSTS).await
    } else {
        Ok(url.to_string())
    }
}

// ---------------------------------------------------------------- the egg

/// What a server gets when it goes to another proxy.
#[derive(Debug, Clone)]
pub struct Plan {
    egg: Target,
    egg_name: String,
    startup: String,
    image: String,
    pub java: Option<u32>,
    /// The file it starts from.
    pub file: String,
}

#[derive(Debug, Clone)]
enum Target {
    /// An egg the panel has.
    Egg(u32),
    /// One from the library that has to be added first, by key.
    Library(&'static str),
}

fn library_key(software: Software) -> &'static str {
    match software {
        Software::Velocity => "minecraft/velocity",
        Software::Bungeecord => "minecraft/egg-bungeecord",
        _ => "minecraft/lilac",
    }
}

fn named(egg: &str, software: Software) -> bool {
    egg.trim().eq_ignore_ascii_case(software.label())
}

/// The panel's own egg for it: one with exactly its name first, and from the
/// server's nest first.
async fn find_egg(state: &AppState, software: Software, nest: u32) -> ApiResult<Option<Egg>> {
    let mut all: Vec<Egg> = sqlx::query_as::<_, Egg>("SELECT * FROM eggs ORDER BY id")
        .fetch_all(&state.db)
        .await?
        .into_iter()
        .filter(|e| {
            let startup = e.startup.as_deref().unwrap_or("");
            minecraft::from_egg(&e.name, None, startup) == Some(software)
        })
        .collect();
    all.sort_by_key(|e| (!named(&e.name, software), e.nest_id != nest, e.id));
    Ok(all.into_iter().next())
}

/// Keep the Java the server has when it is enough, or else take the newest one.
fn pick_image(images: &[String], current: &str, min: Option<u32>) -> Option<(String, Option<u32>)> {
    let Some(min) = min else {
        return images.first().map(|i| (i.clone(), None));
    };
    let fits: Vec<(&String, u32)> = images
        .iter()
        .filter_map(|i| Some((i, minecraft::image_java(i)?)))
        .filter(|(_, j)| *j >= min)
        .collect();
    let now = minecraft::image_java(current);
    fits.iter()
        .find(|(_, j)| Some(*j) == now)
        .or_else(|| fits.iter().max_by_key(|(_, j)| *j))
        .map(|(i, j)| (i.to_string(), Some(*j)))
}

/// The proxy the server's egg is for, whatever was installed on it since.
pub async fn of_egg(srv: &Srv) -> ApiResult<Option<Software>> {
    let (egg, features) = minecraft::egg_of(&srv.state, &srv.server).await?;
    Ok(minecraft::from_egg(
        &egg.name,
        features.as_ref(),
        &srv.server.startup,
    ))
}

pub async fn plan(srv: &Srv, software: Software, min_java: Option<u32>) -> ApiResult<Plan> {
    let st = &srv.state;
    let (egg, egg_name, startup, images, vars) =
        match find_egg(st, software, srv.server.nest_id).await? {
            Some(e) => {
                let mut on_it: Server = srv.server.clone();
                on_it.egg_id = e.id;
                let vars = minecraft::variables(st, &on_it).await?;
                let images = image_list(e.docker_images.as_ref().map(|j| &j.0));
                let startup = e.startup.unwrap_or_default();
                (Target::Egg(e.id), e.name, startup, images, vars)
            }
            None => {
                let key = library_key(software);
                let library = eggs::library().map_err(ApiError::Internal)?;
                let e = library.iter().find(|e| e.key == key).ok_or_else(|| {
                    ApiError::display(format!("This panel has no egg for {}.", software.label()))
                })?;
                let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
                let vars = e.egg["variables"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|v| (text(&v["env_variable"]), text(&v["default_value"])))
                    .collect();
                (
                    Target::Library(key),
                    e.name().to_string(),
                    text(&e.egg["startup"]),
                    image_list(e.egg.get("docker_images")),
                    vars,
                )
            }
        };
    let file = minecraft::starts_from(software, &startup, &vars).ok_or_else(|| {
        ApiError::display(format!(
            "The egg \"{egg_name}\" doesn't start from a single file, so Ribbon can't switch to it."
        ))
    })?;
    let min = (software != Software::Lilac).then(|| min_java.unwrap_or(NEWEST_JAVA));
    let (image, java) = pick_image(&images, &srv.server.image, min).ok_or_else(|| {
        ApiError::display(match min {
            Some(j) => format!(
                "This version needs Java {j}, and the egg \"{egg_name}\" has no image with it. An administrator can add one on the egg's page."
            ),
            None => format!("The egg \"{egg_name}\" has no Docker image."),
        })
    })?;
    Ok(Plan {
        egg,
        egg_name,
        startup,
        image,
        java,
        file,
    })
}

impl Plan {
    pub fn json(&self, server: &Server, from: &str, allowed: bool) -> Value {
        json!({
            "allowed": allowed,
            "adds_egg": matches!(self.egg, Target::Library(_)),
            "egg": { "from": from, "to": self.egg_name },
            "image": { "from": server.image, "to": self.image },
            "startup": { "from": server.startup, "to": self.startup },
            "file": self.file,
        })
    }

    /// Startup command and image, for the activity log.
    pub fn new_settings(&self) -> (&str, &str) {
        (&self.startup, &self.image)
    }

    /// Everything after the download: the server is this proxy's from here on.
    pub async fn apply(
        &self,
        job: &Job,
        files: &Files,
        server: &Server,
        software: Software,
        installed: &mut Installed,
    ) -> ApiResult<()> {
        let st = &files.state;
        starter_config(files, server, software).await?;
        // The download takes a while, and somebody may have started it since.
        stopped(files, software).await?;
        let egg = match self.egg {
            Target::Egg(id) => id,
            Target::Library(key) => {
                let author = st.config.raw.get("APP_SERVICE_AUTHOR").cloned();
                let author = author
                    .filter(|a| !a.is_empty())
                    .unwrap_or_else(|| "unknown@unknown.com".into());
                eggs::add_from_library(&st.db, &[key.to_string()], &author)
                    .await
                    .map_err(ApiError::Internal)?;
                find_egg(st, software, server.nest_id)
                    .await?
                    .map(|e| e.id)
                    .ok_or_else(|| {
                        ApiError::display(format!("The {} egg couldn't be added.", self.egg_name))
                    })?
            }
        };
        let now = servers::load(st, server.id).await?;
        let switched = servers::update_startup(
            st,
            &now,
            Some(self.startup.clone()),
            &Value::Object(Map::new()),
            Some(egg),
            Some(self.image.clone()),
            Some(now.skip_scripts),
        )
        .await?;
        servers::sync_quietly(st, &switched).await;
        installed.egg = egg;
        job.note(format!(
            "The server now uses the {} egg. The files of the old proxy are still there.",
            self.egg_name
        ));
        Ok(())
    }
}

/// The node has to know how to stop what is running, and that changes here.
pub async fn stopped(files: &Files, software: Software) -> ApiResult<()> {
    if files.power_state().await? == "offline" {
        return Ok(());
    }
    Err(ApiError::conflict(format!(
        "Stop the server first, then switch it to {}.",
        software.label()
    )))
}

/// Both Java proxies would listen on their own default port on the first start:
/// the egg's rules only change a config file that is there. Lilac gets its
/// address on the command line.
async fn starter_config(files: &Files, server: &Server, software: Software) -> ApiResult<()> {
    let there = files.list("/").await?;
    let has = |n: &str| there.iter().any(|e| e.name == n);
    let port: Option<u32> = sqlx::query_scalar("SELECT port FROM allocations WHERE id = ?")
        .bind(server.allocation_id)
        .fetch_optional(&files.state.db)
        .await?;
    let port = port.ok_or_else(|| ApiError::display("This server has no address."))?;
    match software {
        Software::Velocity => {
            if !has("velocity.toml") {
                files.write("velocity.toml", velocity_toml(port)).await?;
            }
            if !has("forwarding.secret") {
                let secret = uuid::Uuid::new_v4().simple().to_string();
                files.write("forwarding.secret", secret).await?;
            }
        }
        Software::Bungeecord if !has("config.yml") => {
            let text = format!("listeners:\n- host: 0.0.0.0:{port}\n  query_port: {port}\n");
            files.write("config.yml", text).await?;
        }
        _ => {}
    }
    Ok(())
}

fn velocity_toml(port: u32) -> String {
    format!(
        r##"# Made by Ribbon. All settings: https://docs.papermc.io/velocity/configuration
config-version = "2.7"

# Ribbon keeps the port the same as the server's address.
bind = "0.0.0.0:{port}"
motd = "<#09add3>A Velocity Server"
show-max-players = 500
online-mode = true

# How your servers learn a player's real name and address: "none", "legacy",
# "bungeeguard" or "modern". The last two use the secret in forwarding.secret.
player-info-forwarding-mode = "none"
forwarding-secret-file = "forwarding.secret"

[servers]
# Your Minecraft servers, and the order players try them in when they join.
lobby = "127.0.0.1:25566"
try = ["lobby"]

[forced-hosts]
"##
    )
}

/// Lilac is a program and not a jar, so the node has to be allowed to run it.
pub async fn make_executable(files: &Files, software: Software, file: &str) -> ApiResult<()> {
    if software == Software::Lilac {
        files.chmod(file, "755").await?;
    }
    Ok(())
}

/// The program in a startup command like `./lilac --config lilac.yml`.
pub fn program_from_startup(startup: &str) -> Option<String> {
    let first = startup.split_whitespace().next()?.strip_prefix("./")?;
    let plain = !first.is_empty()
        && !first.starts_with('.')
        && first
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    (plain && first.to_ascii_lowercase().contains(LILAC_BINARY)).then(|| first.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bungee() -> Value {
        let file = |n: &str| {
            json!({ "name": n, "digest": "sha256:ab",
            "browser_download_url": format!("https://github.com/SpigotMC/BungeeCord/releases/download/x/{n}") })
        };
        json!([
            { "tag_name": "build/b2122", "draft": false, "prerelease": false, "assets": [file("BungeeCord.jar")] },
            { "tag_name": "build/b2121", "draft": false, "prerelease": true, "assets": [file("BungeeCord.jar")] },
            { "tag_name": "build/b2120", "draft": false, "prerelease": false, "assets": [] },
            { "tag_name": "build/b2119", "draft": true, "prerelease": false, "assets": [file("BungeeCord.jar")] },
            { "tag_name": "something else", "draft": false, "prerelease": false, "assets": [file("BungeeCord.jar")] },
        ])
    }

    #[test]
    fn bungeecord_releases() {
        assert_eq!(
            published(Software::Bungeecord, &bungee()),
            [("2122".to_string(), true), ("2121".to_string(), false)]
        );
        let d = asset(Software::Bungeecord, &bungee(), "2122", "").unwrap();
        assert_eq!(d.hashes.sha256.as_deref(), Some("ab"));
        assert!(asset(Software::Bungeecord, &bungee(), "1", "").is_err());
    }

    #[test]
    fn lilac_by_processor() {
        let list = json!([{ "tag_name": "v0.1.0", "assets": [
            { "name": "lilac-windows-x86_64.exe", "browser_download_url": "https://github.com/w" },
            { "name": "lilac-linux-x86_64", "browser_download_url": "https://github.com/x" },
        ] }]);
        assert_eq!(
            published(Software::Lilac, &list),
            [("0.1.0".to_string(), true)]
        );
        let get = |arch| asset(Software::Lilac, &list, "0.1.0", arch);
        assert_eq!(
            get("amd64").unwrap().url.as_deref(),
            Some("https://github.com/x")
        );
        assert!(get("arm64").is_err());
    }

    #[test]
    fn images() {
        let list: Vec<String> = ["8", "17", "21", "25"]
            .iter()
            .map(|j| format!("ghcr.io/pterodactyl/yolks:java_{j}"))
            .collect();
        let java = |cur, min| pick_image(&list, cur, Some(min)).and_then(|(_, j)| j);
        assert_eq!(java("x:java_21", 17), Some(21));
        assert_eq!(java("x:java_21", 25), Some(25));
        assert_eq!(java("x:debian", 17), Some(25));
        assert_eq!(java("x:java_21", 26), None);
        let debian = ["ghcr.io/pelican-eggs/yolks:debian".to_string()];
        assert_eq!(
            pick_image(&debian, "x:java_21", None),
            Some((debian[0].clone(), None))
        );
    }

    #[test]
    fn programs() {
        let p = |s: &str| program_from_startup(s);
        assert_eq!(
            p("./lilac --config lilac.yml --data data").as_deref(),
            Some("lilac")
        );
        for bad in [
            "java -jar lilac.jar",
            "./../lilac",
            "./other",
            "",
            "./a/lilac",
        ] {
            assert_eq!(p(bad), None, "{bad:?}");
        }
    }

    /// Every egg a switch can add has to be in the library, and be recognised.
    #[test]
    fn library_eggs() {
        let library = eggs::library().unwrap();
        for s in [Software::Velocity, Software::Bungeecord, Software::Lilac] {
            let e = library.iter().find(|e| e.key == library_key(s)).unwrap();
            let startup = e.egg["startup"].as_str().unwrap();
            assert!(named(e.name(), s), "{}", e.name());
            assert_eq!(minecraft::from_egg(e.name(), None, startup), Some(s));
            assert!(!image_list(e.egg.get("docker_images")).is_empty());
        }
    }
}
