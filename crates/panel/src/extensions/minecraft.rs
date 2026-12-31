//! What kind of Minecraft server this is: the software, the Minecraft version,
//! the loaders its plugins or mods need, and the jar it starts from.

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{node, proxies};
use crate::api::client::common::Srv;
use crate::error::ApiResult;
use crate::models::{Egg, Server};
use crate::state::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Software {
    Paper,
    Purpur,
    Folia,
    Spigot,
    Velocity,
    Waterfall,
    Bungeecord,
    /// Not a jar: a program of its own, written in Rust.
    Lilac,
    Fabric,
    Quilt,
    Forge,
    Neoforge,
    Sponge,
    Vanilla,
    /// A Minecraft server, but which one isn't clear yet.
    Unknown,
}

use Software::*;

impl Software {
    pub fn label(self) -> &'static str {
        match self {
            Paper => "Paper",
            Purpur => "Purpur",
            Folia => "Folia",
            Spigot => "Spigot",
            Velocity => "Velocity",
            Waterfall => "Waterfall",
            Bungeecord => "BungeeCord",
            Lilac => "Lilac",
            Fabric => "Fabric",
            Quilt => "Quilt",
            Forge => "Forge",
            Neoforge => "NeoForge",
            Sponge => "Sponge",
            Vanilla => "Vanilla",
            Unknown => "Minecraft",
        }
    }

    pub fn is_proxy(self) -> bool {
        matches!(self, Velocity | Waterfall | Bungeecord | Lilac)
    }

    /// Loaders whose files run here, from the closest to the loosest match.
    pub fn loaders(self) -> &'static [&'static str] {
        match self {
            Paper => &["paper", "spigot", "bukkit"],
            Purpur => &["purpur", "paper", "spigot", "bukkit"],
            Folia => &["folia"],
            Spigot => &["spigot", "bukkit"],
            Velocity => &["velocity"],
            Waterfall => &["waterfall", "bungeecord"],
            Bungeecord => &["bungeecord"],
            Fabric => &["fabric"],
            Quilt => &["quilt", "fabric"],
            Forge => &["forge"],
            Neoforge => &["neoforge"],
            Sponge => &["sponge"],
            Vanilla | Lilac | Unknown => &[],
        }
    }

    /// "plugin", "mod", or None when either could be right.
    pub fn content(self) -> Option<&'static str> {
        match self {
            Fabric | Quilt | Forge | Neoforge => Some("mod"),
            Vanilla | Unknown => None,
            _ => Some("plugin"),
        }
    }
}

/// The folder a version's file goes to, from the loaders it supports.
pub fn folder_for(software: Software, loaders: &[String]) -> &'static str {
    let is_mod = |l: &String| {
        matches!(
            l.as_str(),
            "fabric" | "quilt" | "forge" | "neoforge" | "rift"
        )
    };
    match software.content() {
        Some("mod") => "mods",
        Some(_) => "plugins",
        None if !loaders.is_empty() && loaders.iter().all(is_mod) => "mods",
        None => "plugins",
    }
}

fn by_name(text: &str) -> Option<Software> {
    // Longer names first: "neoforge" contains "forge".
    [
        ("velocity", Velocity),
        ("waterfall", Waterfall),
        ("bungee", Bungeecord),
        ("purpur", Purpur),
        ("folia", Folia),
        ("paper", Paper),
        ("spigot", Spigot),
        ("bukkit", Spigot),
        ("neoforge", Neoforge),
        ("forge", Forge),
        ("fabric", Fabric),
        ("quilt", Quilt),
        ("sponge", Sponge),
        ("vanilla", Vanilla),
    ]
    .into_iter()
    .find(|(k, _)| text.contains(k))
    .map(|(_, v)| v)
}

/// Classify from the egg alone. None when it isn't a Java Minecraft server, or a proxy for one.
pub fn from_egg(name: &str, features: Option<&Value>, startup: &str) -> Option<Software> {
    let name = name.to_ascii_lowercase().replace("curseforge", "");
    if name.contains("lilac") && proxies::program_from_startup(startup).is_some() {
        return Some(Lilac);
    }
    if !startup.contains("java") {
        return None;
    }
    if [
        "limbo",
        "viaproxy",
        "bedrock",
        "nukkit",
        "geyser standalone",
    ]
    .iter()
    .any(|x| name.contains(x))
    {
        return None;
    }
    let eula = features.is_some_and(|f| match f {
        Value::Array(a) => a.iter().any(|x| x == "eula"),
        Value::Object(o) => o.values().any(|x| x == "eula"),
        _ => false,
    });
    by_name(&name).or(eula.then_some(Unknown))
}

/// Remembered after Ribbon installs a server jar, so the panel knows the version
/// before the server has started once. Only trusted while the jar has that size.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installed {
    pub software: Software,
    pub version: String,
    pub build: Option<String>,
    pub jar: String,
    pub size: u64,
    /// The egg back then: another egg means another kind of server.
    pub egg: u32,
}

const JAR_KEY: &str = "ribbon:ext:jar:";

async fn remembered(state: &AppState, server: &Server) -> ApiResult<Option<Installed>> {
    Ok(
        crate::db::setting(&state.db, &format!("{JAR_KEY}{}", server.uuid))
            .await?
            .and_then(|v| serde_json::from_str::<Installed>(&v).ok())
            .filter(|i| i.egg == server.egg_id),
    )
}

/// What a jar or log says only counts while it matches the egg: a proxy's egg
/// doesn't start a Paper server, whatever is left in the folder. BungeeCord and
/// Lilac write no such log, so one next to them is from the proxy before.
fn agrees(egg: Software, found: Software) -> bool {
    let kind = |s| match s {
        Velocity | Lilac => Some(s),
        Waterfall | Bungeecord => Some(Bungeecord),
        _ => None,
    };
    egg == Unknown || kind(egg) == kind(found)
}

pub async fn remember(state: &AppState, uuid: &str, jar: &Installed) -> anyhow::Result<()> {
    let value = serde_json::to_string(jar)?;
    crate::db::set_setting(&state.db, &format!("{JAR_KEY}{uuid}"), Some(&value)).await?;
    // Forget servers that were deleted since.
    sqlx::query("DELETE FROM settings WHERE `key` LIKE ? AND SUBSTRING(`key`, ?) NOT IN (SELECT uuid FROM servers)")
        .bind(format!("settings::{JAR_KEY}%"))
        .bind(("settings::".len() + JAR_KEY.len() + 1) as i64)
        .execute(&state.db)
        .await?;
    Ok(())
}

pub async fn egg_of(state: &AppState, server: &Server) -> ApiResult<(Egg, Option<Value>)> {
    let egg: Egg = sqlx::query_as("SELECT * FROM eggs WHERE id = ?")
        .bind(server.egg_id)
        .fetch_one(&state.db)
        .await?;
    let mut features = egg.features.as_ref().map(|f| f.0.clone());
    if let (None, Some(parent)) = (&features, egg.config_from) {
        features = sqlx::query_as::<_, Egg>("SELECT * FROM eggs WHERE id = ?")
            .bind(parent)
            .fetch_optional(&state.db)
            .await?
            .and_then(|e| e.features.map(|f| f.0));
    }
    Ok((egg, features))
}

/// Without asking the node; what the sidebar is built from.
pub async fn quick(state: &AppState, server: &Server) -> ApiResult<Option<Software>> {
    let (egg, features) = egg_of(state, server).await?;
    let Some(sw) = from_egg(&egg.name, features.as_ref(), &server.startup) else {
        return Ok(None);
    };
    Ok(Some(match remembered(state, server).await? {
        Some(i) => i.software,
        None => sw,
    }))
}

/// Environment variables of a server, with the egg's defaults filled in.
pub async fn variables(state: &AppState, server: &Server) -> ApiResult<Vec<(String, String)>> {
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT v.env_variable, v.default_value, s.variable_value FROM egg_variables v LEFT JOIN server_variables s ON s.variable_id = v.id AND s.server_id = ? WHERE v.egg_id = ?",
    )
    .bind(server.id)
    .bind(server.egg_id)
    .fetch_all(&state.db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(k, d, v)| (k, v.unwrap_or(d)))
        .collect())
}

/// The jar the startup command runs, relative to the server's folder.
pub fn jar_from_startup(startup: &str, vars: &[(String, String)]) -> Option<String> {
    static JAR: Lazy<Regex> = Lazy::new(|| Regex::new(r"-jar\s+([^\s)]+)").unwrap());
    let mut cmd = startup.to_string();
    for (k, v) in vars {
        cmd = cmd.replace(&format!("{{{{{k}}}}}"), v);
    }
    let jar = JAR.captures(&cmd)?.get(1)?.as_str().trim_matches('"');
    let jar = super::http::safe_path(jar.trim_start_matches("./"))?;
    let plain = !jar.contains(['*', '$', '{', '`', '/']) && jar.ends_with(".jar");
    plain.then_some(jar)
}

/// The file a startup command runs: the jar, or the program itself for Lilac.
pub fn starts_from(software: Software, startup: &str, vars: &[(String, String)]) -> Option<String> {
    if software == Lilac {
        proxies::program_from_startup(startup)
    } else {
        jar_from_startup(startup, vars)
    }
}

/// Software and version from the first lines of `logs/latest.log`.
pub fn from_log(log: &str) -> (Option<Software>, Option<String>) {
    static MC: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"(?:Starting minecraft server version|Loading Minecraft|\(MC:|for MC|Minecraft version|--fml\.mcVersion,?) ?([0-9][0-9A-Za-z.\-]*)").unwrap()
    });
    static BRAND: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"(?i)(?:with (Fabric|Quilt) Loader|This server is running (\w+)|Booting up (Velocity|Waterfall|BungeeCord)|Loading (Paper|Purpur|Folia) |(NeoForge) mod loading|(Forge) mod loading|--fml\.(neoForge|forge)Version|Enabled (Waterfall|BungeeCord) version)").unwrap()
    });
    let version = MC
        .captures(log)
        .map(|c| c[1].trim_end_matches(['.', '-']).to_string());
    let software = BRAND.captures(log).and_then(|c| {
        let name = c.iter().skip(1).flatten().next()?.as_str();
        match name.to_ascii_lowercase().as_str() {
            "craftbukkit" => Some(Spigot),
            other => by_name(other),
        }
    });
    (software, version)
}

fn looks_like_version(v: &str) -> bool {
    v.starts_with(|c: char| c.is_ascii_digit()) && v.contains('.')
}

#[derive(Debug, Clone)]
pub struct Info {
    pub software: Software,
    pub game_version: Option<String>,
    pub build: Option<String>,
    pub jar: Option<String>,
    pub vars: Vec<(String, String)>,
}

impl Info {
    /// The Minecraft version plugins and mods have to support. A proxy takes
    /// players from any, and has a version number of its own.
    pub fn minecraft(&self) -> Option<&str> {
        self.game_version
            .as_deref()
            .filter(|_| !self.software.is_proxy())
    }
}

/// The full picture, asking the node for the jar and the last log.
pub async fn detect(srv: &Srv) -> ApiResult<Option<Info>> {
    let (egg, features) = egg_of(&srv.state, &srv.server).await?;
    let Some(guess) = from_egg(&egg.name, features.as_ref(), &srv.server.startup) else {
        return Ok(None);
    };
    let vars = variables(&srv.state, &srv.server).await?;
    let jar = starts_from(guess, &srv.server.startup, &vars);
    let mut info = Info {
        software: guess,
        game_version: None,
        build: None,
        jar,
        vars,
    };
    let node = node::Files::of(srv);
    if let Some(i) = remembered(&srv.state, &srv.server).await? {
        if Some(&i.jar) == info.jar.as_ref() {
            let root = node.list("/").await?;
            if root
                .iter()
                .any(|f| f.is_file && f.name == i.jar && f.size == i.size)
            {
                info.software = i.software;
                info.game_version = Some(i.version);
                info.build = i.build;
                return Ok(Some(info));
            }
            // Replaced since, by a reinstall or by hand.
            let key = format!("{JAR_KEY}{}", srv.server.uuid);
            crate::db::set_setting(&srv.state.db, &key, None).await?;
        }
    }
    if let Some(log) = node.read_head("/logs/latest.log", 64 << 10).await? {
        let (sw, mut ver) = from_log(&String::from_utf8_lossy(&log));
        let sw = match sw {
            Some(s) if !agrees(guess, s) => {
                ver = None;
                None
            }
            s => s,
        };
        if let Some(sw) = sw {
            info.software = sw;
        } else if ver.is_some() && info.software == Unknown {
            info.software = Vanilla;
        }
        if !info.software.is_proxy() {
            info.game_version = ver;
        }
    }
    if info.game_version.is_none() && !info.software.is_proxy() {
        info.game_version = info
            .vars
            .iter()
            .find(|(k, v)| {
                matches!(
                    k.as_str(),
                    "MINECRAFT_VERSION" | "MC_VERSION" | "VANILLA_VERSION" | "DL_VERSION"
                ) && looks_like_version(v)
            })
            .map(|(_, v)| v.clone());
    }
    Ok(Some(info))
}

/// The Java version of an image like `ghcr.io/pterodactyl/yolks:java_21`.
pub fn image_java(image: &str) -> Option<u32> {
    static JAVA: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"(?i)(?:java|jdk|jre)[_\-:]?(\d{1,2})").unwrap());
    JAVA.captures(image)?.get(1)?.as_str().parse().ok()
}

/// Paper before 1.17 refuses to start on Java 17 and newer.
pub fn max_java(game_version: &str) -> Option<u32> {
    let mut p = game_version.split(['.', '-']).map(|x| x.parse::<u32>());
    match (p.next(), p.next()) {
        (Some(Ok(1)), Some(Ok(minor))) if minor < 17 => Some(16),
        _ => None,
    }
}

/// The egg image to switch to when the current one has the wrong Java, if there is one.
pub fn better_image(
    images: &[String],
    current: &str,
    min: Option<u32>,
    max: Option<u32>,
) -> Option<(String, u32)> {
    let ok = |j: u32| min.is_none_or(|m| j >= m) && max.is_none_or(|m| j <= m);
    if image_java(current).is_none_or(ok) {
        return None;
    }
    images
        .iter()
        .filter_map(|i| Some((i.clone(), image_java(i)?)))
        .filter(|(_, j)| ok(*j))
        .min_by_key(|(_, j)| if min.is_some() { *j } else { u32::MAX - *j })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifies_eggs() {
        let eula = json!(["eula", "java_version"]);
        let java = "java -Xms128M -jar {{SERVER_JARFILE}}";
        let f = |n: &str| from_egg(n, Some(&eula), java);
        assert_eq!(f("Paper"), Some(Paper));
        assert_eq!(f("NeoForge"), Some(Neoforge));
        assert_eq!(f("Forge Minecraft"), Some(Forge));
        assert_eq!(f("Purpur-Geyser-Floodgate"), Some(Purpur));
        assert_eq!(f("Vanilla Minecraft"), Some(Vanilla));
        assert_eq!(f("CurseForge Generic"), Some(Unknown));
        assert_eq!(f("Our own pack"), Some(Unknown));
        assert_eq!(f("NanoLimbo"), None);
        assert_eq!(from_egg("Velocity", None, java), Some(Velocity));
        let lilac = "./lilac --config lilac.yml --data data --bind 0.0.0.0:{{SERVER_PORT}}";
        assert_eq!(from_egg("Lilac", None, lilac), Some(Lilac));
        assert_eq!(from_egg("Lilac", None, java), None);
        assert_eq!(starts_from(Lilac, lilac, &[]).as_deref(), Some("lilac"));
        assert_eq!(from_egg("Lavalink", None, java), None);
        assert_eq!(from_egg("Cuberite", Some(&eula), "./Cuberite"), None);
        assert_eq!(from_egg("Vanilla Bedrock", None, "./bedrock_server"), None);
        assert_eq!(from_egg("Forgejo", None, "./forgejo web"), None);
    }

    #[test]
    fn finds_the_jar() {
        let vars = vec![("SERVER_JARFILE".to_string(), "paper.jar".to_string())];
        let j = |s: &str| jar_from_startup(s, &vars);
        assert_eq!(
            j("java -Xms128M -jar {{SERVER_JARFILE}} nogui").as_deref(),
            Some("paper.jar")
        );
        assert_eq!(j("java -jar Tekkit.jar").as_deref(), Some("Tekkit.jar"));
        assert_eq!(
            j(r#"java $( [[ ! -f unix_args.txt ]] && printf %s "-jar {{SERVER_JARFILE}}" )"#)
                .as_deref(),
            Some("paper.jar")
        );
        assert_eq!(j("java -jar FTBserv*.jar"), None);
        assert_eq!(j("java @unix_args.txt"), None);
        assert_eq!(j("java -jar ../../x.jar"), None);
    }

    #[test]
    fn reads_logs() {
        let paper = "[ServerMain/INFO]: Loading Paper 1.21.4-232-ver/1.21.4@12d8fe0 (2025) for Minecraft 1.21.4\n[INFO]: Starting minecraft server version 1.21.4\n";
        assert_eq!(from_log(paper), (Some(Paper), Some("1.21.4".into())));
        let fabric = "[main/INFO]: Loading Minecraft 1.21.1 with Fabric Loader 0.16.9\n";
        assert_eq!(from_log(fabric), (Some(Fabric), Some("1.21.1".into())));
        let purpur = "[Server thread/INFO]: This server is running Purpur version 1.20.1-2062 (MC: 1.20.1) (Implementing API)";
        assert_eq!(from_log(purpur), (Some(Purpur), Some("1.20.1".into())));
        let velocity = "[INFO]: Booting up Velocity 3.4.0-SNAPSHOT (git-1234)...";
        assert_eq!(from_log(velocity).0, Some(Velocity));
        let vanilla = "[Server thread/INFO]: Starting minecraft server version 26.4.1";
        assert_eq!(from_log(vanilla), (None, Some("26.4.1".into())));
        assert_eq!(from_log("nothing"), (None, None));
    }

    #[test]
    fn java_images() {
        let images: Vec<String> = ["8", "11", "16", "17", "21", "25"]
            .iter()
            .map(|j| format!("ghcr.io/pterodactyl/yolks:java_{j}"))
            .collect();
        let pick =
            |cur: &str, min, mc| better_image(&images, cur, min, max_java(mc)).map(|(_, j)| j);
        assert_eq!(pick("ghcr.io/x:java_17", Some(21), "1.21.4"), Some(21));
        assert_eq!(pick("ghcr.io/x:java_25", Some(21), "1.21.4"), None);
        assert_eq!(pick("ghcr.io/x:java_21", Some(8), "1.12.2"), Some(8));
        assert_eq!(pick("ghcr.io/x:java_21", None, "1.16.5"), Some(16));
        assert_eq!(pick("custom/image:latest", Some(21), "1.21.4"), None);
        assert_eq!(pick("ghcr.io/x:java_21", Some(30), "27.1"), None);
    }

    #[test]
    fn proxies_have_no_minecraft_version() {
        let info = |software| Info {
            software,
            game_version: Some("4.4.1".into()),
            build: None,
            jar: None,
            vars: vec![],
        };
        assert_eq!(info(Velocity).minecraft(), None);
        assert_eq!(info(Paper).minecraft(), Some("4.4.1"));
    }

    #[test]
    fn the_egg_decides_proxy_or_server() {
        assert!(agrees(Paper, Fabric) && agrees(Bungeecord, Waterfall));
        assert!(!agrees(Bungeecord, Velocity) && !agrees(Lilac, Velocity));
        assert!(!agrees(Velocity, Paper) && !agrees(Paper, Velocity));
        assert!(agrees(Unknown, Velocity));
    }

    #[test]
    fn folders() {
        let l = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(folder_for(Paper, &l(&["paper", "fabric"])), "plugins");
        assert_eq!(folder_for(Fabric, &l(&["paper", "fabric"])), "mods");
        assert_eq!(folder_for(Unknown, &l(&["neoforge"])), "mods");
        assert_eq!(folder_for(Unknown, &l(&["paper"])), "plugins");
    }
}
