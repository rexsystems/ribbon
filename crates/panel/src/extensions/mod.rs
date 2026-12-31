//! Optional extensions for Minecraft servers, all off until an admin turns them
//! on. Settings live in the `settings` table under `ribbon:ext:`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use once_cell::sync::Lazy;
use parking_lot::RwLock;
use serde_json::{json, Map, Value};

use crate::api::application::common::{admin_only, Input};
use crate::api::client::common::{http_forbidden, no_content, ok, Srv};
use crate::auth::{Auth, KEY_TYPE_APPLICATION};
use crate::error::{as_bool, ApiError, ApiResult};
use crate::models::Server;
use crate::state::AppState;

mod content;
mod http;
mod jobs;
pub mod minecraft;
mod modpacks;
mod node;
pub mod players;
mod properties;
mod proxies;
mod sources;
mod versions;

use minecraft::Software;
use sources::Source;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ext {
    Content,
    Modpacks,
    Versions,
    Properties,
    Players,
}

const ALL: &[Ext] = &[
    Ext::Content,
    Ext::Modpacks,
    Ext::Versions,
    Ext::Properties,
    Ext::Players,
];

impl Ext {
    pub fn id(self) -> &'static str {
        match self {
            Ext::Content => "content",
            Ext::Modpacks => "modpacks",
            Ext::Versions => "versions",
            Ext::Properties => "properties",
            Ext::Players => "players",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Ext::Content => "Plugins and mods",
            Ext::Modpacks => "Modpacks",
            Ext::Versions => "Version changer",
            Ext::Properties => "Server properties",
            Ext::Players => "Player manager",
        }
    }
    fn description(self) -> &'static str {
        match self {
            Ext::Content => {
                "Search, install and update plugins and mods from the server's own page."
            }
            Ext::Modpacks => "Install a whole modpack with its mods and configs in one go.",
            Ext::Versions => {
                "Switch between Paper, Purpur, Folia, Fabric and Vanilla versions, or between Velocity, BungeeCord and Lilac on a proxy."
            }
            Ext::Properties => "Edit server.properties with a form instead of a text file.",
            Ext::Players => "See who is online and manage the whitelist, operators and bans.",
        }
    }
    fn has_sources(self) -> bool {
        matches!(self, Ext::Content | Ext::Modpacks)
    }
    /// Proxies have no worlds, properties or player lists.
    fn fits(self, sw: Software) -> bool {
        match self {
            Ext::Versions => true,
            // Lilac's plugins aren't jars and aren't on these sites.
            Ext::Content => sw != Software::Lilac,
            _ => !sw.is_proxy(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Switches {
    enabled: bool,
    fetch: bool,
    modrinth: bool,
}

type Config = [Switches; ALL.len()];

const PREFIX: &str = "ribbon:ext:";
static CONFIG: Lazy<RwLock<Option<(Instant, Config)>>> = Lazy::new(|| RwLock::new(None));

fn parse_config(rows: &[(String, String)]) -> Config {
    let get = |ext: Ext, field: &str, default: bool| {
        let key = format!("settings::{PREFIX}{}:{field}", ext.id());
        rows.iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v == "true")
            .unwrap_or(default)
    };
    let mut out = Config::default();
    for (i, ext) in ALL.iter().enumerate() {
        out[i] = Switches {
            enabled: get(*ext, "enabled", false),
            // Fetch comes with the extension, Modrinth is a choice of its own.
            fetch: ext.has_sources() && get(*ext, "fetch", true),
            modrinth: ext.has_sources() && get(*ext, "modrinth", false),
        };
    }
    out
}

async fn config(state: &AppState) -> ApiResult<Config> {
    if let Some((at, c)) = *CONFIG.read() {
        if at.elapsed() < Duration::from_secs(10) {
            return Ok(c);
        }
    }
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT `key`, value FROM settings WHERE `key` LIKE ? AND `key` NOT LIKE ?")
            .bind(format!("settings::{PREFIX}%"))
            .bind(format!("settings::{PREFIX}jar:%"))
            .fetch_all(&state.db)
            .await?;
    let c = parse_config(&rows);
    *CONFIG.write() = Some((Instant::now(), c));
    Ok(c)
}

fn of(c: &Config, ext: Ext) -> Switches {
    c[ALL.iter().position(|e| *e == ext).unwrap_or(0)]
}

/// Every server route starts here: the extension has to be on, and the server
/// has to be a Minecraft one it makes sense for.
async fn require(srv: &Srv, ext: Ext) -> ApiResult<Software> {
    if !of(&config(&srv.state).await?, ext).enabled {
        return Err(http_forbidden(
            "This extension is turned off on this panel.",
        ));
    }
    minecraft::quick(&srv.state, &srv.server)
        .await?
        .filter(|sw| ext.fits(*sw))
        .ok_or_else(|| http_forbidden("This extension doesn't work with this server."))
}

async fn enabled_sources(state: &AppState, ext: Ext) -> ApiResult<Vec<Source>> {
    let s = of(&config(state).await?, ext);
    Ok([(s.fetch, Source::Fetch), (s.modrinth, Source::Modrinth)]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, s)| s)
        .collect())
}

async fn require_source(state: &AppState, ext: Ext, source: &str) -> ApiResult<Source> {
    let source = Source::parse(source).ok_or_else(ApiError::not_found)?;
    if !enabled_sources(state, ext).await?.contains(&source) {
        return Err(http_forbidden(&format!(
            "{} is turned off on this panel.",
            source.name()
        )));
    }
    Ok(source)
}

/// Extension pages for a server's sidebar, None while everything is off (so the
/// server response stays exactly Pterodactyl's).
pub async fn pages(state: &AppState, server: &Server) -> Option<Value> {
    let c = config(state).await.ok()?;
    if !c.iter().any(|s| s.enabled) {
        return None;
    }
    let Some(sw) = minecraft::quick(state, server).await.ok()? else {
        return Some(json!([]));
    };
    Some(Value::Array(
        ALL.iter()
            .enumerate()
            .filter(|(i, e)| c[*i].enabled && e.fits(sw))
            .map(|(_, e)| {
                let label = match (e, sw.content()) {
                    (Ext::Content, Some("plugin")) => "Plugins",
                    (Ext::Content, Some(_)) => "Mods",
                    (Ext::Versions, _) => "Version",
                    (Ext::Properties, _) => "Properties",
                    (Ext::Players, _) => "Players",
                    _ => e.name(),
                };
                json!({ "id": e.id(), "label": label })
            })
            .collect(),
    ))
}

// ---------------------------------------------------------------- admin

fn admin_json(c: &Config) -> Value {
    let data: Vec<Value> = ALL
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let mut o = Map::new();
            o.insert("id".into(), json!(e.id()));
            o.insert("name".into(), json!(e.name()));
            o.insert("description".into(), json!(e.description()));
            o.insert("enabled".into(), json!(c[i].enabled));
            if e.has_sources() {
                o.insert(
                    "sources".into(),
                    json!({ "fetch": c[i].fetch, "modrinth": c[i].modrinth }),
                );
            }
            Value::Object(o)
        })
        .collect();
    json!({ "data": data })
}

pub async fn admin_index(State(st): State<AppState>, auth: Auth) -> ApiResult<Response> {
    admin_only(&auth)?;
    list(&st).await
}

async fn list(st: &AppState) -> ApiResult<Response> {
    let mut v = admin_json(&config(st).await?);
    if let Some(a) = v["data"].as_array_mut() {
        a.push(crate::assistant::card(st).await?);
    }
    Ok(ok(v))
}

pub async fn admin_update(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    admin_only(&auth)?;
    // Same rule as the panel settings: an application key needs write access.
    if auth
        .api_key()
        .is_some_and(|k| k.key_type == KEY_TYPE_APPLICATION && k.r_users & 2 == 0)
    {
        return Err(ApiError::forbidden());
    }
    if id == "assistant" {
        let on = body.get("enabled").and_then(as_bool).ok_or_else(|| {
            ApiError::field(
                "enabled",
                "boolean",
                "The enabled field must be true or false.",
            )
        })?;
        crate::assistant::switch(&st, on).await?;
        return list(&st).await;
    }
    let ext = *ALL
        .iter()
        .find(|e| e.id() == id)
        .ok_or_else(ApiError::not_found)?;
    let sources = body.get("sources");
    let fields = [
        ("enabled", body.get("enabled")),
        ("fetch", sources.and_then(|s| s.get("fetch"))),
        ("modrinth", sources.and_then(|s| s.get("modrinth"))),
    ];
    for (field, value) in fields {
        let Some(value) = value else { continue };
        if field != "enabled" && !ext.has_sources() {
            continue;
        }
        let on = as_bool(value).ok_or_else(|| {
            ApiError::field(
                field,
                "boolean",
                format!("The {field} field must be true or false."),
            )
        })?;
        let key = format!("{PREFIX}{}:{field}", ext.id());
        crate::db::set_setting(&st.db, &key, Some(if on { "true" } else { "false" })).await?;
    }
    *CONFIG.write() = None;
    list(&st).await
}

// ---------------------------------------------------------------- shared server routes

/// What the extension pages need to know about the server.
async fn overview(srv: Srv) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    let c = config(&srv.state).await?;
    if !c.iter().any(|s| s.enabled) {
        return Err(http_forbidden("Extensions are turned off on this panel."));
    }
    let Some(info) = minecraft::detect(&srv).await? else {
        return Err(http_forbidden("This isn't a Minecraft server."));
    };
    let versions = versions::game_versions().await.unwrap_or_default();
    let sources = |e| {
        let s = of(&c, e);
        let mut v = vec![];
        if s.enabled && s.fetch {
            v.push("fetch");
        }
        if s.enabled && s.modrinth {
            v.push("modrinth");
        }
        v
    };
    Ok(ok(json!({
        "software": info.software,
        "software_label": info.software.label(),
        "proxy": info.software.is_proxy(),
        "content": info.software.content(),
        "loaders": info.software.loaders(),
        "game_version": info.game_version,
        "build": info.build,
        "game_versions": versions,
        "sources": { "content": sources(Ext::Content), "modpacks": sources(Ext::Modpacks) },
    })))
}

async fn job(srv: Srv) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    Ok(ok(json!({ "job": jobs::current(&srv.server.uuid) })))
}

async fn job_cancel(srv: Srv) -> ApiResult<Response> {
    srv.authorize("file.create")?;
    if !jobs::cancel(&srv.server.uuid) {
        return Err(ApiError::conflict("This can't be cancelled anymore."));
    }
    Ok(no_content())
}

/// Installs start downloads on the node, so they get a limit of their own.
fn install_limit(srv: &Srv) -> ApiResult<()> {
    let key = format!("extensions:install:{}", srv.server.uuid);
    if srv.state.limiter.hit(&key, 60, Duration::from_secs(600)) {
        Ok(())
    } else {
        Err(ApiError::too_many(
            "Too many installs in a short time. Try again in a few minutes.",
        ))
    }
}

pub fn server_routes() -> Router<AppState> {
    Router::new()
        .route("/extensions", get(overview))
        .route("/extensions/job", get(job).delete(job_cancel))
        .route("/extensions/content/search", get(content::search))
        .route(
            "/extensions/content/installed",
            get(content::installed).delete(content::remove),
        )
        .route("/extensions/content/updates", get(content::updates))
        .route("/extensions/content/install", post(content::install))
        .route(
            "/extensions/content/{source}/{project}",
            get(content::project),
        )
        .route(
            "/extensions/content/{source}/{project}/versions",
            get(content::versions),
        )
        .route("/extensions/modpacks/search", get(modpacks::search))
        .route("/extensions/modpacks/install", post(modpacks::install))
        .route(
            "/extensions/modpacks/{source}/{project}",
            get(modpacks::project),
        )
        .route(
            "/extensions/modpacks/{source}/{project}/versions",
            get(modpacks::versions),
        )
        .route(
            "/extensions/modpacks/{source}/{project}/versions/{pack}/preview",
            get(modpacks::preview),
        )
        .route(
            "/extensions/versions",
            get(versions::index).post(versions::install),
        )
        .route("/extensions/versions/{software}", get(versions::list))
        .route(
            "/extensions/versions/{software}/{number}",
            get(versions::builds),
        )
        .route(
            "/extensions/properties",
            get(properties::index).post(properties::update),
        )
        .route(
            "/extensions/players",
            get(players::index).post(players::action),
        )
}

pub fn admin_routes() -> Router<AppState> {
    Router::new()
        .route("/extensions", get(admin_index))
        .route("/extensions/{id}", axum::routing::patch(admin_update))
}

// ---------------------------------------------------------------- icons

type Icon = (bytes::Bytes, &'static str);
/// Also remembers projects without a usable icon.
type CachedIcon = (Instant, Option<Arc<Icon>>);
static ICONS: Lazy<dashmap::DashMap<String, CachedIcon>> = Lazy::new(dashmap::DashMap::new);
const ICON_LIMIT: usize = 1 << 20;

/// The type comes from the bytes, not from what the site claims.
fn image_type(b: &[u8]) -> Option<&'static str> {
    match b {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        // Fetch draws SVG icons for projects without one.
        _ => {
            let start = String::from_utf8_lossy(&b[..b.len().min(200)]);
            let start = start.trim_start_matches('\u{feff}').trim_start();
            let svg =
                start.starts_with("<svg") || (start.starts_with("<?xml") && start.contains("<svg"));
            svg.then_some("image/svg+xml")
        }
    }
}

/// `/extensions/icon/{source}/{project}`: project icons through the panel, so
/// browsers never talk to the sites. Outside `/api/client`, because a page of
/// results would use up the client rate limit.
pub async fn icon(
    State(st): State<AppState>,
    auth: Option<axum::Extension<Auth>>,
    Path((source, project)): Path<(String, String)>,
) -> ApiResult<Response> {
    let auth = auth.ok_or_else(ApiError::unauthenticated)?;
    if !st.limiter.hit(
        &format!("extensions:icon:{}", auth.user.uuid),
        1200,
        Duration::from_secs(60),
    ) {
        return Err(ApiError::too_many("Too Many Attempts."));
    }
    let source = Source::parse(&source).ok_or_else(ApiError::not_found)?;
    let c = config(&st).await?;
    let on = |s: Switches| {
        s.enabled
            && match source {
                Source::Fetch => s.fetch,
                Source::Modrinth => s.modrinth,
            }
    };
    if !c.iter().any(|s| on(*s)) {
        return Err(ApiError::not_found());
    }
    let key = format!("{}:{project}", source.id());
    let cached = ICONS
        .get(&key)
        .filter(|e| e.0.elapsed() < Duration::from_secs(3600))
        .map(|e| e.1.clone());
    let icon = match cached {
        Some(i) => i,
        None => {
            let mut found = None;
            if let Some(url) = source.icon_url(&project).await? {
                if let Some((bytes, _)) = http::get_bytes(source.name(), &url, ICON_LIMIT).await? {
                    found = image_type(&bytes).map(|t| Arc::new((bytes, t)));
                }
            }
            let size: usize = ICONS
                .iter()
                .filter_map(|e| e.1.as_ref().map(|i| i.0.len()))
                .sum();
            if size > 32 << 20 || ICONS.len() > 5000 {
                ICONS.clear();
            }
            ICONS.insert(key, (Instant::now(), found.clone()));
            found
        }
    };
    let icon = icon.ok_or_else(ApiError::not_found)?;
    Ok((
        [
            (header::CONTENT_TYPE, icon.1),
            (header::CACHE_CONTROL, "private, max-age=86400"),
            // An SVG opened on its own must not run anything on the panel's origin.
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; style-src 'unsafe-inline'; sandbox",
            ),
        ],
        icon.0.clone(),
    )
        .into_response())
}

pub fn public_routes() -> Router<AppState> {
    Router::new().route("/extensions/icon/{source}/{project}", get(icon))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(k: &str, v: &str) -> (String, String) {
        (format!("settings::ribbon:ext:{k}"), v.into())
    }

    #[test]
    fn everything_is_off_by_default() {
        let c = parse_config(&[]);
        assert!(c.iter().all(|s| !s.enabled && !s.modrinth));
        // Fetch is on as soon as its extension is.
        assert!(of(&c, Ext::Content).fetch && of(&c, Ext::Modpacks).fetch);
        assert!(!of(&c, Ext::Players).fetch);
    }

    #[test]
    fn switches() {
        let c = parse_config(&[
            row("content:enabled", "true"),
            row("content:fetch", "false"),
            row("content:modrinth", "true"),
            row("players:enabled", "false"),
        ]);
        let s = of(&c, Ext::Content);
        assert!(s.enabled && !s.fetch && s.modrinth);
        assert!(!of(&c, Ext::Players).enabled && !of(&c, Ext::Modpacks).modrinth);
    }

    #[test]
    fn proxies() {
        assert!(Ext::Content.fits(Software::Velocity));
        assert!(!Ext::Players.fits(Software::Velocity));
        assert!(Ext::Versions.fits(Software::Lilac) && !Ext::Content.fits(Software::Lilac));
        assert!(Ext::Players.fits(Software::Paper));
    }

    #[test]
    fn icons_are_images() {
        assert_eq!(image_type(b"\x89PNG\r\n"), Some("image/png"));
        assert_eq!(image_type(b"RIFF1234WEBPVP8"), Some("image/webp"));
        assert_eq!(image_type(b"<svg xmlns='x'>"), Some("image/svg+xml"));
        assert_eq!(image_type(b"<html><svg>"), None);
        assert_eq!(image_type(b""), None);
    }
}
