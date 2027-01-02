//! Modpack installer for `.mrpack` files (Modrinth's format, which Fetch uses
//! too). Everything is downloaded and checked in a staging folder first; the
//! server's own files are only touched once the whole pack is there.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Seek};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, Query as Q};
use axum::response::Response;
use futures::StreamExt;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::json;

use super::content::{file_of, project_json, run_search, Params};
use super::http::{self, safe_path};
use super::jobs::{self, Job};
use super::minecraft::{self, Info, Installed, Software};
use super::node::Files;
use super::sources::{pick_version, Hashes, Source, Version};
use super::{install_limit, require, require_source, versions, Ext};
use crate::api::client::common::{ok, ClientInput, Srv};
use crate::error::{ApiError, ApiResult};

const STAGING: &str = ".ribbon-modpack";
const PACK_LIMIT: u64 = 512 << 20;
const INDEX_LIMIT: u64 = 16 << 20;
/// The hosts the format allows, where GitHub's downloads redirect to, and Fetch.
const HOSTS: &[&str] = &[
    "cdn.modrinth.com",
    "github.com",
    "raw.githubusercontent.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "gitlab.com",
    "fetch.rexsystems.me",
];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Index {
    format_version: u32,
    #[serde(default)]
    game: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version_id: String,
    #[serde(default)]
    files: Vec<IndexFile>,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexFile {
    path: String,
    #[serde(default)]
    hashes: HashMap<String, String>,
    #[serde(default)]
    env: Option<HashMap<String, String>>,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default)]
    file_size: u64,
}

#[derive(Debug, Clone, PartialEq)]
struct PackFile {
    path: String,
    optional: bool,
    urls: Vec<String>,
    sha1: Option<String>,
    sha512: Option<String>,
    size: u64,
}

#[derive(Debug, Clone)]
struct Pack {
    name: String,
    version: String,
    game_version: Option<String>,
    /// Loader id as Fetch and Modrinth name it, and its version.
    loader: Option<(&'static str, String)>,
    files: Vec<PackFile>,
    /// Files for players only, left out.
    client_only: usize,
    /// Destination path to archive entry, server overrides on top of the common ones.
    overrides: BTreeMap<String, usize>,
}

fn broken(what: &str) -> ApiError {
    ApiError::display(format!("This modpack can't be installed: {what}"))
}

fn parse_index(bytes: &[u8]) -> ApiResult<Pack> {
    let index: Index =
        serde_json::from_slice(bytes).map_err(|_| broken("its index is damaged."))?;
    if index.format_version != 1 || (!index.game.is_empty() && index.game != "minecraft") {
        return Err(broken("it uses a format Ribbon doesn't know."));
    }
    let mut files = vec![];
    let mut client_only = 0;
    let mut seen = HashSet::new();
    for f in index.files {
        let side = f.env.as_ref().and_then(|e| e.get("server"));
        if side.is_some_and(|s| s == "unsupported") {
            client_only += 1;
            continue;
        }
        let path = safe_path(&f.path)
            .ok_or_else(|| broken("it wants to write outside the server's folder."))?;
        let urls: Vec<String> = f
            .downloads
            .iter()
            .filter_map(|u| http::check_url(u, HOSTS).ok())
            .collect();
        if urls.is_empty() {
            return Err(broken(&format!(
                "{path} comes from a site Ribbon doesn't trust."
            )));
        }
        let hash = |k: &str| f.hashes.get(k).filter(|h| !h.is_empty()).cloned();
        let (sha1, sha512) = (hash("sha1"), hash("sha512"));
        if sha1.is_none() && sha512.is_none() {
            return Err(broken(&format!("{path} has no checksum.")));
        }
        if seen.insert(path.clone()) {
            files.push(PackFile {
                path,
                optional: side.is_some_and(|s| s == "optional"),
                urls,
                sha1,
                sha512,
                size: f.file_size,
            });
        }
    }
    let loader = [
        ("fabric-loader", "fabric"),
        ("quilt-loader", "quilt"),
        ("neoforge", "neoforge"),
        ("forge", "forge"),
    ]
    .into_iter()
    .find_map(|(k, id)| Some((id, index.dependencies.get(k)?.clone())));
    Ok(Pack {
        name: index.name,
        version: index.version_id,
        game_version: index.dependencies.get("minecraft").cloned(),
        loader,
        files,
        client_only,
        overrides: BTreeMap::new(),
    })
}

fn read_pack<R: Read + Seek>(r: R) -> ApiResult<Pack> {
    let mut zip = zip::ZipArchive::new(r).map_err(|_| broken("the file isn't a modpack."))?;
    let mut bytes = vec![];
    {
        let entry = zip
            .by_name("modrinth.index.json")
            .map_err(|_| broken("it has no modrinth.index.json."))?;
        entry
            .take(INDEX_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| broken("its index is damaged."))?;
    }
    if bytes.len() as u64 > INDEX_LIMIT {
        return Err(broken("its index is too large."));
    }
    let mut pack = parse_index(&bytes)?;
    for folder in ["overrides/", "server-overrides/"] {
        for i in 0..zip.len() {
            let entry = zip
                .by_index_raw(i)
                .map_err(|_| broken("the file is damaged."))?;
            let name = entry.name().map_err(|_| broken("the file is damaged."))?;
            let Some(path) = name.strip_prefix(folder) else {
                continue;
            };
            if path.is_empty() || entry.is_dir() || entry.is_symlink() {
                continue;
            }
            let path = safe_path(path)
                .ok_or_else(|| broken("it wants to write outside the server's folder."))?;
            pack.overrides.insert(path, i);
        }
    }
    Ok(pack)
}

/// The overrides as a zip whose paths start at the server's folder, copied
/// without unpacking them.
fn write_overrides(from: &std::path::Path, pack: &Pack) -> anyhow::Result<tempfile::TempPath> {
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(from)?))?;
    let (file, path) = tempfile::NamedTempFile::new()?.into_parts();
    let mut out = zip::ZipWriter::new(std::io::BufWriter::new(file));
    for (name, i) in &pack.overrides {
        out.raw_copy_file_rename(zip.by_index_raw(*i)?, name.as_str())?;
    }
    use std::io::Write;
    out.finish()?.flush()?;
    Ok(path)
}

/// Packs read a moment ago, so installing after the preview doesn't download again.
type Opened = (Arc<Pack>, Arc<tempfile::TempPath>);
static RECENT: Lazy<Mutex<Vec<(String, Instant, Opened)>>> = Lazy::new(|| Mutex::new(vec![]));

async fn open(source: Source, version: &str) -> ApiResult<Opened> {
    let key = format!("{}:{version}", source.id());
    {
        let mut recent = RECENT.lock();
        recent.retain(|(_, at, _)| at.elapsed() < Duration::from_secs(900));
        if let Some((_, _, o)) = recent.iter().find(|(k, _, _)| *k == key) {
            return Ok(o.clone());
        }
    }
    let (v, _) = source.version(version).await?;
    let (_, _, url) = file_of(source, &v, &["mrpack"])?;
    let path = http::download(source.name(), &url, PACK_LIMIT).await?;
    let (pack, path) = tokio::task::spawn_blocking(move || {
        let f = std::fs::File::open(&path).map_err(|e| ApiError::Internal(e.into()))?;
        read_pack(std::io::BufReader::new(f)).map(|p| (p, path))
    })
    .await
    .map_err(|e| ApiError::Internal(e.into()))??;
    let opened = (Arc::new(pack), Arc::new(path));
    let mut recent = RECENT.lock();
    recent.push((key, Instant::now(), opened.clone()));
    if recent.len() > 4 {
        recent.remove(0);
    }
    Ok(opened)
}

// ---------------------------------------------------------------- routes

pub async fn search(srv: Srv, Q(p): Q<Params>) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    require(&srv, Ext::Modpacks).await?;
    let source = p.get("source").map(String::as_str).unwrap_or("fetch");
    let source = require_source(&srv.state, Ext::Modpacks, source).await?;
    run_search(source, "modpack", &p, &[]).await
}

pub async fn project(
    srv: Srv,
    Path((_, source, project)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    require(&srv, Ext::Modpacks).await?;
    let source = require_source(&srv.state, Ext::Modpacks, &source).await?;
    project_json(source, &project).await
}

pub async fn versions(
    srv: Srv,
    Path((_, source, project)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    require(&srv, Ext::Modpacks).await?;
    let source = require_source(&srv.state, Ext::Modpacks, &source).await?;
    let mut list = source.versions(&project).await?;
    list.truncate(200);
    let games = versions::game_versions().await.unwrap_or_default();
    let best = newest(&list, &games).map(|v| v.id.clone());
    Ok(ok(json!({ "data": list, "meta": { "recommended": best } })))
}

/// Packs often release one version per Minecraft version on the same day: of the
/// ones from the newest release, take the newest Minecraft version.
fn newest<'a>(list: &'a [Version], games: &[String]) -> Option<&'a Version> {
    let best = pick_version(list, &[], None)?;
    let day = |v: &Version| {
        chrono::DateTime::parse_from_rfc3339(&v.published_at)
            .map(|d| d.timestamp())
            .unwrap_or(0)
    };
    let game = |v: &Version| {
        v.game_versions
            .iter()
            .filter_map(|g| games.iter().position(|x| x == g))
            .min()
            .unwrap_or(usize::MAX)
    };
    list.iter()
        .filter(|v| v.file.is_some() && v.channel == best.channel && day(best) - day(v) < 3 * 86400)
        .min_by_key(|v| (game(v), -day(v)))
}

/// Files on the server that the pack would replace.
async fn conflicts(files: &Files, pack: &Pack, optional: bool) -> ApiResult<Vec<String>> {
    let paths: Vec<&str> = pack
        .files
        .iter()
        .filter(|f| optional || !f.optional)
        .map(|f| f.path.as_str())
        .chain(pack.overrides.keys().map(String::as_str))
        .collect();
    let split = |p: &str| -> (String, String) {
        match p.rsplit_once('/') {
            Some((d, n)) => (d.to_string(), n.to_string()),
            None => (String::new(), p.to_string()),
        }
    };
    let top: BTreeSet<String> = files
        .list("/")
        .await?
        .into_iter()
        .filter(|e| !e.is_file)
        .map(|e| e.name)
        .collect();
    // Only look into folders the server can have.
    let dirs: BTreeSet<String> = paths
        .iter()
        .map(|p| split(p).0)
        .filter(|d| d.is_empty() || top.contains(d.split('/').next().unwrap_or("")))
        .take(300)
        .collect();
    let there: Vec<Vec<String>> = futures::stream::iter(dirs)
        .map(|d| async move {
            let list = files.list(&format!("/{d}")).await?;
            Ok::<_, ApiError>(
                list.into_iter()
                    .filter(|e| e.is_file)
                    .map(|e| {
                        if d.is_empty() {
                            e.name
                        } else {
                            format!("{d}/{}", e.name)
                        }
                    })
                    .collect(),
            )
        })
        .buffer_unordered(8)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<ApiResult<_>>()?;
    let there: HashSet<String> = there.into_iter().flatten().collect();
    let mut out: Vec<String> = paths
        .iter()
        .filter(|p| there.contains(**p))
        .map(|p| p.to_string())
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

async fn mods(files: &Files) -> ApiResult<Vec<String>> {
    Ok(files
        .list("/mods")
        .await?
        .into_iter()
        .filter(|e| e.is_file && e.name.ends_with(".jar"))
        .map(|e| format!("mods/{}", e.name))
        .collect())
}

fn loader_label(id: &str) -> &'static str {
    match id {
        "fabric" => "Fabric",
        "quilt" => "Quilt",
        "neoforge" => "NeoForge",
        _ => "Forge",
    }
}

/// How the pack's loader gets onto the server:
/// - ready: the server already runs that loader and Minecraft version
/// - install: Ribbon can put it there (Fabric, which is a single jar)
/// - manual: it needs an installer to run, so the egg has to do it
fn loader_plan(pack: &Pack, info: &Info) -> (&'static str, Option<String>) {
    let Some((loader, version)) = &pack.loader else {
        return ("ready", None);
    };
    let game = pack.game_version.as_deref().unwrap_or("");
    let runs = info.software.loaders().first() == Some(loader);
    let same_game = info.game_version.as_deref() == Some(game);
    if *loader == "fabric" && info.jar.is_some() && !game.is_empty() {
        if runs && same_game && info.build.as_deref() == Some(version.as_str()) {
            return ("ready", None);
        }
        return ("install", None);
    }
    if runs && same_game {
        return ("ready", None);
    }
    let has = |k: &str| info.vars.iter().any(|(n, _)| n == k);
    let var = match *loader {
        "neoforge" => "NEOFORGE_VERSION",
        "forge" => "FORGE_VERSION",
        _ => "LOADER_VERSION",
    };
    let label = loader_label(loader);
    let hint = if runs && has("MC_VERSION") {
        let loader_var = if has(var) {
            format!(" and {var} to {version}")
        } else {
            String::new()
        };
        format!("On the Startup page set MC_VERSION to {game}{loader_var}, reinstall the server from Settings, then install the pack.")
    } else {
        format!("Ask an admin to switch this server to a {label} egg for Minecraft {game} first.")
    };
    ("manual", Some(hint))
}

pub async fn preview(
    srv: Srv,
    Path((_, source, _project, version)): Path<(String, String, String, String)>,
) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    require(&srv, Ext::Modpacks).await?;
    let source = require_source(&srv.state, Ext::Modpacks, &source).await?;
    let info = minecraft::detect(&srv)
        .await?
        .ok_or_else(|| ApiError::display("This isn't a Minecraft server."))?;
    // The panel downloads the pack to look into it, which can be hundreds of megabytes.
    install_limit(&srv)?;
    let (pack, _) = open(source, &version).await?;
    let files = Files::of(&srv);
    let replaced = conflicts(&files, &pack, true).await?;
    let mods = mods(&files).await?;
    let (plan, hint) = loader_plan(&pack, &info);
    let java = match &pack.game_version {
        Some(g) => Some(versions::java_for(&srv, Software::Fabric, g).await?.json()),
        None => None,
    };
    let optional: Vec<&PackFile> = pack.files.iter().filter(|f| f.optional).collect();
    Ok(ok(json!({
        "name": pack.name,
        "version": pack.version,
        "game_version": pack.game_version,
        "loader": pack.loader.as_ref().map(|(id, v)| json!({ "id": id, "label": loader_label(id), "version": v })),
        "loader_plan": plan,
        "loader_hint": hint,
        "java": java,
        "server": { "label": info.software.label(), "game_version": info.game_version },
        "files": pack.files.len() - optional.len(),
        "optional_files": optional.iter().map(|f| &f.path).collect::<Vec<_>>(),
        "client_only": pack.client_only,
        "overrides": pack.overrides.len(),
        "size": pack.files.iter().map(|f| f.size).sum::<u64>(),
        "replaced": replaced.iter().take(200).collect::<Vec<_>>(),
        "replaced_total": replaced.len(),
        "existing_mods": mods.len(),
    })))
}

/// Body: `{ "source", "version", "clean_mods", "optional", "loader", "switch_java" }`.
pub async fn install(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.create")?;
    // Replacing files deletes the ones that were there.
    srv.authorize("file.delete")?;
    require(&srv, Ext::Modpacks).await?;
    install_limit(&srv)?;
    let source = input.str("source").unwrap_or_default();
    let source = require_source(&srv.state, Ext::Modpacks, &source).await?;
    let version = input.str("version").unwrap_or_default();
    let info = minecraft::detect(&srv)
        .await?
        .ok_or_else(|| ApiError::display("This isn't a Minecraft server."))?;
    let (v, _) = source.version(&version).await?;
    file_of(source, &v, &["mrpack"])?;
    let title = source
        .project(&v.project_id)
        .await
        .map(|(p, _)| format!("{} {}", p.title, v.number))
        .unwrap_or_else(|_| v.number.clone());
    let mut image = None;
    if input.boolean("switch_java") {
        srv.authorize("startup.docker-image")?;
        let (pack, _) = open(source, &v.id).await?;
        if let Some(g) = &pack.game_version {
            image = versions::java_for(&srv, Software::Fabric, g)
                .await?
                .switch_to;
        }
    }
    let new_image = image.clone();
    let server_id = srv.server.id;
    let opts = Options {
        clean_mods: input.boolean("clean_mods"),
        optional: input.boolean("optional"),
        loader: input.boolean("loader"),
        egg: srv.server.egg_id,
    };
    let files = Files::of(&srv);
    let id = v.id.clone();
    let snap = jobs::start(
        &srv.server.uuid,
        "modpack",
        title.clone(),
        true,
        move |job| async move {
            let mut in_trash = false;
            let res = run_install(&job, &files, source, &id, &info, opts, &mut in_trash).await;
            if res.is_err() {
                clear_staging(&files).await;
                if in_trash {
                    job.note("The files it replaced are in the trash on the Files page, you can bring them back.");
                }
            }
            res?;
            if let Some((image, java)) = new_image {
                versions::switch_image(&files, server_id, &image).await?;
                job.note(format!("The server now uses Java {java}."));
            }
            Ok(())
        },
    )?;
    srv.activity("server:extension.modpack-install")
        .prop("name", title)
        .log(&srv.state)
        .await;
    if let Some((new, _)) = image {
        srv.activity("server:startup.image")
            .props(json!({ "old": srv.server.image, "new": new }))
            .log(&srv.state)
            .await;
    }
    Ok(ok(json!({ "job": snap })))
}

#[derive(Clone, Copy)]
struct Options {
    clean_mods: bool,
    optional: bool,
    loader: bool,
    egg: u32,
}

async fn clear_staging(files: &Files) {
    if let Ok(root) = files.list("/").await {
        if root.iter().any(|e| e.name == STAGING) {
            let _ = files.delete(&[STAGING.to_string()]).await;
        }
    }
}

async fn run_install(
    job: &Arc<Job>,
    files: &Files,
    source: Source,
    version: &str,
    info: &Info,
    opts: Options,
    in_trash: &mut bool,
) -> ApiResult<()> {
    job.step("Reading the modpack", 0, 0);
    let (pack, archive) = open(source, version).await?;
    clear_staging(files).await;
    let list: Vec<PackFile> = pack
        .files
        .iter()
        .filter(|f| opts.optional || !f.optional)
        .cloned()
        .collect();
    job.step("Downloading files", 0, list.len());

    let mut downloads = futures::stream::iter(list.clone())
        .map(|f| {
            let (job, files) = (job.clone(), files.clone());
            async move {
                job.check()?;
                stage(&files, &f).await.map(|()| f)
            }
        })
        .buffer_unordered(3);
    while let Some(res) = downloads.next().await {
        let f = res?;
        job.advance(format!(
            "Downloaded {}",
            f.path.rsplit('/').next().unwrap_or(&f.path)
        ));
    }
    drop(downloads);

    let overrides = if pack.overrides.is_empty() {
        None
    } else {
        job.step("Uploading configs", list.len(), list.len());
        let (p, a) = (pack.clone(), archive.clone());
        let zip = tokio::task::spawn_blocking(move || write_overrides(&a, &p))
            .await
            .map_err(|e| ApiError::Internal(e.into()))??;
        let at = format!("{STAGING}/overrides.zip");
        files.upload(&at, &zip).await?;
        Some(at)
    };

    // Everything is on the node: from here on the server's own files change.
    job.no_way_back()?;
    job.step("Moving files into place", list.len(), list.len());
    let mut old: BTreeSet<String> = conflicts(files, &pack, opts.optional)
        .await?
        .into_iter()
        .filter(|p| !pack.overrides.contains_key(p) || list.iter().any(|f| f.path == *p))
        .collect();
    if opts.clean_mods {
        old.extend(mods(files).await?);
    }
    let old: Vec<String> = old.into_iter().collect();
    for chunk in old.chunks(200) {
        *in_trash |= files.discard(chunk).await?;
    }
    let moves: Vec<(String, String)> = list
        .iter()
        .map(|f| (format!("{STAGING}/files/{}", f.path), f.path.clone()))
        .collect();
    for chunk in moves.chunks(200) {
        files.rename(chunk).await?;
    }
    if let Some(zip) = overrides {
        files
            .rename(&[(zip, ".ribbon-overrides.zip".into())])
            .await?;
        let res = files.decompress(".ribbon-overrides.zip").await;
        files.delete(&[".ribbon-overrides.zip".into()]).await?;
        res?;
    }
    clear_staging(files).await;

    if opts.loader && loader_plan(&pack, info).0 == "install" {
        if let (Some((_, loader)), Some(game), Some(jar)) =
            (&pack.loader, &pack.game_version, &info.jar)
        {
            job.step(
                format!("Installing Fabric {loader} for Minecraft {game}"),
                list.len(),
                list.len(),
            );
            let size = versions::put_fabric(files, game, loader, jar).await?;
            minecraft::remember(
                &files.state,
                &files.uuid,
                &Installed {
                    software: Software::Fabric,
                    version: game.clone(),
                    build: Some(loader.clone()),
                    jar: jar.clone(),
                    size,
                    egg: opts.egg,
                },
            )
            .await?;
        }
    }
    Ok(())
}

/// Download one file to the staging folder and check it.
async fn stage(files: &Files, f: &PackFile) -> ApiResult<()> {
    let staged = format!("{STAGING}/files/{}", f.path);
    let (dir, name) = staged.rsplit_once('/').unwrap_or(("", &staged));
    let want = Hashes {
        sha1: f.sha1.clone(),
        sha512: f.sha512.clone(),
        ..Default::default()
    };
    let mut last = broken("a file has no download.");
    for url in &f.urls {
        let res = async {
            let url = http::resolve_redirects(url, HOSTS).await?;
            files.pull(&url, &format!("/{dir}"), name).await?;
            files.verify(&staged, &want, name).await
        }
        .await;
        match res {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(match last {
        ApiError::Http { detail, .. } => ApiError::display(format!("{name}: {detail}")),
        e => e,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::io::{Cursor, Write};

    fn index(files: Value) -> Vec<u8> {
        json!({ "formatVersion": 1, "game": "minecraft", "versionId": "1.2", "name": "Pack", "files": files,
            "dependencies": { "minecraft": "1.21.1", "fabric-loader": "0.16.9" } })
        .to_string()
        .into_bytes()
    }
    fn file(path: &str, server: &str, url: &str) -> Value {
        json!({ "path": path, "hashes": { "sha1": "aa", "sha512": "bb" }, "downloads": [url], "fileSize": 10,
            "env": { "client": "required", "server": server } })
    }
    const URL: &str = "https://cdn.modrinth.com/data/a/versions/b/a.jar";

    fn mrpack(index: &[u8], entries: &[(&str, &str)]) -> Cursor<Vec<u8>> {
        let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
        let o = zip::write::SimpleFileOptions::default();
        z.start_file("modrinth.index.json", o).unwrap();
        z.write_all(index).unwrap();
        for (name, body) in entries {
            z.start_file(*name, o).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap()
    }

    #[test]
    fn leaves_out_client_files() {
        let mut plain = file("mods/c.jar", "required", URL);
        plain.as_object_mut().unwrap().remove("env");
        let p = parse_index(&index(json!([
            file("mods/a.jar", "required", URL),
            file("mods/shader.jar", "unsupported", URL),
            file("mods/b.jar", "optional", URL),
            plain,
        ])))
        .unwrap();
        let names: Vec<&str> = p.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(names, ["mods/a.jar", "mods/b.jar", "mods/c.jar"]);
        assert_eq!(p.client_only, 1);
        assert!(p.files[1].optional && !p.files[0].optional && !p.files[2].optional);
        assert_eq!(p.loader, Some(("fabric", "0.16.9".into())));
        assert_eq!(p.game_version.as_deref(), Some("1.21.1"));
    }

    #[test]
    fn refuses_unsafe_packs() {
        for bad in [
            file("../../etc/cron.d/x", "required", URL),
            file("/abs.jar", "required", URL),
            file("C:/x.jar", "required", URL),
            file("mods/a.jar", "required", "https://evil.example/a.jar"),
            file("mods/a.jar", "required", "http://cdn.modrinth.com/a.jar"),
            json!({ "path": "mods/a.jar", "downloads": [URL], "hashes": {} }),
        ] {
            assert!(parse_index(&index(json!([bad.clone()]))).is_err(), "{bad}");
        }
        assert!(parse_index(br#"{"formatVersion":2}"#).is_err());
        assert!(parse_index(b"nope").is_err());
        assert!(read_pack(Cursor::new(b"not a zip".to_vec())).is_err());
    }

    #[test]
    fn overrides_are_layered() {
        let zip = mrpack(
            &index(json!([])),
            &[
                ("overrides/config/a.toml", "common"),
                ("overrides/config/b.toml", "both"),
                ("server-overrides/config/a.toml", "server"),
                ("client-overrides/options.txt", "client"),
                ("readme.txt", "x"),
            ],
        );
        let pack = read_pack(zip.clone()).unwrap();
        let paths: Vec<&str> = pack.overrides.keys().map(String::as_str).collect();
        assert_eq!(paths, ["config/a.toml", "config/b.toml"]);

        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        tmp.write_all(zip.get_ref()).unwrap();
        let out = write_overrides(tmp.path(), &pack).unwrap();
        let mut z = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        assert_eq!(z.len(), 2);
        let mut body = String::new();
        z.by_name("config/a.toml")
            .unwrap()
            .read_to_string(&mut body)
            .unwrap();
        assert_eq!(body, "server");
    }

    #[test]
    fn overrides_cannot_escape() {
        let zip = mrpack(&index(json!([])), &[("overrides/../../evil.sh", "x")]);
        assert!(read_pack(zip).is_err());
    }

    #[test]
    fn newest_pack() {
        let v = |id: &str, game: &str, date: &str| Version {
            id: id.into(),
            channel: "release".into(),
            game_versions: vec![game.into()],
            published_at: format!("2026-12-{date}T10:00:00Z"),
            file: Some(Default::default()),
            ..Default::default()
        };
        let games: Vec<String> = ["26.4.1", "26.3", "1.21.1"].map(String::from).into();
        let list = [
            v("a", "26.3", "20"),
            v("b", "26.4.1", "20"),
            v("c", "1.21.1", "20"),
        ];
        assert_eq!(newest(&list, &games).unwrap().id, "b");
        // An old build for a newer Minecraft doesn't beat the current release.
        let list = [v("a", "26.3", "20"), v("b", "26.4.1", "02")];
        assert_eq!(newest(&list, &games).unwrap().id, "a");
        assert!(newest(&[], &games).is_none());
    }

    #[test]
    fn plans_the_loader() {
        let info = |software, game: Option<&str>, build: Option<&str>, vars: &[&str]| Info {
            software,
            game_version: game.map(String::from),
            build: build.map(String::from),
            jar: Some("server.jar".into()),
            vars: vars
                .iter()
                .map(|v| (v.to_string(), String::new()))
                .collect(),
        };
        let mut pack = parse_index(&index(json!([]))).unwrap();
        let plan = |p: &Pack, i: &Info| loader_plan(p, i).0;
        assert_eq!(
            plan(&pack, &info(Software::Paper, Some("1.21.1"), None, &[])),
            "install"
        );
        let ready = info(Software::Fabric, Some("1.21.1"), Some("0.16.9"), &[]);
        assert_eq!(plan(&pack, &ready), "ready");

        pack.loader = Some(("neoforge", "21.1.77".into()));
        let neo = info(
            Software::Neoforge,
            Some("1.20.4"),
            None,
            &["MC_VERSION", "NEOFORGE_VERSION"],
        );
        let (p, hint) = loader_plan(&pack, &neo);
        assert_eq!(p, "manual");
        assert!(hint.unwrap().contains("NEOFORGE_VERSION to 21.1.77"));
        let paper = info(
            Software::Paper,
            Some("1.21.1"),
            None,
            &["MINECRAFT_VERSION"],
        );
        assert!(loader_plan(&pack, &paper)
            .1
            .unwrap()
            .contains("NeoForge egg"));
    }
}
