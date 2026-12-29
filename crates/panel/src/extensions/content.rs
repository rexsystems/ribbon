//! Plugins and mods: search, install, what's installed, updates, remove.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::extract::{Path, Query as Q};
use axum::response::Response;
use dashmap::DashMap;
use futures::StreamExt;
use once_cell::sync::Lazy;
use serde_json::{json, Value};

use super::http::safe_file_name;
use super::jobs::{self, Job};
use super::minecraft::{self, folder_for, Info, Software};
use super::node::{Entry, Files};
use super::sources::{self, channel_rank, fits, pick_version, Dependency, Source, Version};
use super::{enabled_sources, install_limit, require, require_source, Ext};
use crate::api::client::common::{no_content, ok, ClientInput, Srv};
use crate::error::{ApiError, ApiResult};

const FOLDERS: [&str; 2] = ["plugins", "mods"];
/// Reading a jar back to identify it isn't worth it above this size.
const HASH_LIMIT: u64 = 200 << 20;

pub(super) type Params = HashMap<String, String>;

pub(super) async fn run_search(
    source: Source,
    kind: &str,
    p: &Params,
    default_loaders: &[&str],
) -> ApiResult<Response> {
    let get = |k: &str| p.get(k).map(|s| s.trim()).filter(|s| !s.is_empty());
    let word = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
    };
    let loaders: Vec<String> = match get("loader") {
        // "auto" is whatever runs on this server.
        Some("auto") => default_loaders.iter().map(|s| s.to_string()).collect(),
        Some(l) if word(l) => vec![l.to_string()],
        _ => vec![],
    };
    let sort = get("sort")
        .filter(|s| ["relevance", "downloads", "follows", "newest", "updated"].contains(s))
        .unwrap_or("relevance");
    let page = get("page")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1u64)
        .clamp(1, 500);
    let q: String = get("q").unwrap_or("").chars().take(100).collect();
    let res = source
        .search(&sources::Query {
            kind,
            q: &q,
            loaders,
            game_version: get("version").filter(|v| word(v)),
            sort,
            page,
        })
        .await?;
    Ok(ok(json!({
        "data": res.projects,
        "meta": { "total": res.total, "page": page, "pages": res.pages },
    })))
}

pub async fn search(srv: Srv, Q(p): Q<Params>) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    let sw = require(&srv, Ext::Content).await?;
    let source = require_source(
        &srv.state,
        Ext::Content,
        p.get("source").map(String::as_str).unwrap_or("fetch"),
    )
    .await?;
    let kind = match (sw.content(), p.get("type").map(String::as_str)) {
        (None, Some("mod")) => "mod",
        (Some(k), _) => k,
        _ => "plugin",
    };
    let loaders = match minecraft::detect(&srv).await? {
        Some(i) if p.get("loader").is_some_and(|l| l == "auto") => i.software.loaders(),
        _ => sw.loaders(),
    };
    run_search(source, kind, &p, loaders).await
}

pub(super) async fn project_json(source: Source, id: &str) -> ApiResult<Response> {
    let (project, body) = source.project(id).await?;
    let body: String = body.chars().take(60_000).collect();
    Ok(ok(json!({ "project": project, "body": body })))
}

pub async fn project(
    srv: Srv,
    Path((_, source, project)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    require(&srv, Ext::Content).await?;
    let source = require_source(&srv.state, Ext::Content, &source).await?;
    project_json(source, &project).await
}

/// A project's versions, each marked with whether it fits this server, and the
/// one to offer first.
pub async fn versions(
    srv: Srv,
    Path((_, source, project)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    require(&srv, Ext::Content).await?;
    let source = require_source(&srv.state, Ext::Content, &source).await?;
    let info = info(&srv).await?;
    let list = source.versions(&project).await?;
    let loaders = info.software.loaders();
    let game = info.minecraft();
    let best = pick_version(&list, loaders, game);
    let allowed = enabled_sources(&srv.state, Ext::Content).await?;
    let mut names: HashMap<Source, HashSet<String>> = HashMap::new();
    for d in list.iter().flat_map(|v| &v.dependencies) {
        if let Some((from, p)) = target(d, source, &allowed) {
            names.entry(from).or_default().insert(p.to_string());
        }
    }
    // Links can name a project by its slug, so both lead to the id and title.
    let mut projects: HashMap<(Source, String), (String, String)> = HashMap::new();
    for (from, ids) in names {
        let mut ids: Vec<String> = ids.into_iter().collect();
        ids.sort();
        ids.truncate(200);
        for p in from.projects(&ids).await.unwrap_or_default() {
            let found = (p.id.clone(), p.title);
            projects.insert((from, p.slug), found.clone());
            projects.insert((from, p.id), found);
        }
    }
    let data: Vec<Value> = list
        .iter()
        .take(300)
        .map(|v| {
            let mut o = serde_json::to_value(v).unwrap_or_default();
            o["fits"] = json!(fits(v, loaders, game));
            for (i, d) in v.dependencies.iter().enumerate() {
                let shown = &mut o["dependencies"][i];
                let Some((from, p)) = target(d, source, &allowed) else {
                    // Its source is off here, so only the link is of use.
                    shown["source"] = Value::Null;
                    shown["project_id"] = Value::Null;
                    continue;
                };
                shown["source"] = json!(from);
                if let Some((id, title)) = projects.get(&(from, p.to_string())) {
                    shown["project_id"] = json!(id);
                    shown["name"] = json!(title);
                }
            }
            o
        })
        .collect();
    Ok(ok(
        json!({ "data": data, "meta": { "recommended": best.map(|v| &v.id) } }),
    ))
}

/// The project a dependency leads to, if it's on a source this panel uses.
fn target<'a>(d: &'a Dependency, parent: Source, allowed: &[Source]) -> Option<(Source, &'a str)> {
    let from = d.source.unwrap_or(parent);
    let project = d.project_id.as_deref()?;
    allowed.contains(&from).then_some((from, project))
}

async fn info(srv: &Srv) -> ApiResult<Info> {
    minecraft::detect(srv)
        .await?
        .ok_or_else(|| ApiError::display("This isn't a Minecraft server."))
}

// ---------------------------------------------------------------- installed files

/// Whether this software loads files from that folder.
fn runs_from(software: Software, folder: &str) -> bool {
    match software.content() {
        Some("mod") => folder == "mods",
        Some(_) => folder == "plugins",
        None => software == Software::Unknown,
    }
}

/// A file name the browser sent, as listed by `installed`.
fn listed_name(name: &str) -> Option<&str> {
    let base = name.strip_suffix(".disabled").unwrap_or(name);
    (safe_file_name(base, &["jar"]).as_deref() == Some(base)).then_some(name)
}

async fn jars(files: &Files) -> ApiResult<Vec<(&'static str, Entry)>> {
    let mut out = vec![];
    let root = files.list("/").await?;
    for folder in FOLDERS {
        if !root.iter().any(|e| !e.is_file && e.name == folder) {
            continue;
        }
        for e in files.list(&format!("/{folder}")).await? {
            if e.is_file && listed_name(&e.name).is_some() {
                out.push((folder, e));
            }
        }
    }
    out.sort_by_key(|(_, e)| e.name.to_ascii_lowercase());
    Ok(out)
}

pub async fn installed(srv: Srv) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    let sw = require(&srv, Ext::Content).await?;
    let files = Files::of(&srv);
    let data: Vec<Value> = jars(&files)
        .await?
        .into_iter()
        .map(|(folder, e)| {
            json!({ "folder": folder, "file": e.name, "size": e.size, "modified_at": e.modified,
                "loaded": runs_from(sw, folder) && !e.name.ends_with(".disabled") })
        })
        .collect();
    Ok(ok(json!({ "data": data })))
}

/// SHA-1 by server, path, size and modification time, so a jar is read once.
static HASHES: Lazy<DashMap<String, String>> = Lazy::new(DashMap::new);

async fn hash_all(files: &Files, list: &[(&'static str, Entry)]) -> HashMap<String, usize> {
    let mut found = HashMap::new();
    let mut unread: Vec<(usize, String, String)> = vec![];
    for (i, (folder, e)) in list.iter().enumerate() {
        let path = format!("{folder}/{}", e.name);
        let key = format!("{}/{path}/{}/{}", files.uuid, e.size, e.modified);
        if let Some(h) = HASHES.get(&key) {
            found.insert(h.clone(), i);
        } else if e.size <= HASH_LIMIT {
            unread.push((i, path, key));
        }
    }
    if HASHES.len() > 50_000 {
        HASHES.clear();
    }
    let read: Vec<Option<(String, usize)>> = futures::stream::iter(unread)
        .map(|(i, path, key)| {
            let files = files.clone();
            async move {
                let hash = files.hash(&path).await.ok()?.sha1?;
                HASHES.insert(key, hash.clone());
                Some((hash, i))
            }
        })
        .buffer_unordered(4)
        .collect()
        .await;
    found.extend(read.into_iter().flatten());
    found
}

struct Known {
    source: Source,
    version: Version,
    title: String,
    update: Option<Version>,
}

/// Look up installed jars by hash on the enabled sources. A source that doesn't
/// answer is skipped and named, the others still count.
async fn identify(
    files: &Files,
    list: &[(&'static str, Entry)],
    sources: &[Source],
    info: &Info,
) -> (HashMap<usize, Known>, Vec<&'static str>) {
    let hashes = hash_all(files, list).await;
    let mut out: HashMap<usize, Known> = HashMap::new();
    let mut failed = vec![];
    for source in sources {
        let ask: Vec<String> = hashes
            .iter()
            .filter(|(_, i)| !out.contains_key(i))
            .map(|(h, _)| h.clone())
            .collect();
        let res = async {
            let current = source.identify(&ask).await?;
            let known: Vec<String> = current.iter().map(|(h, _)| h.clone()).collect();
            let loaders = info.software.loaders();
            let newer = source.updates(&known, loaders, info.minecraft()).await?;
            let ids: Vec<String> = current.iter().map(|(_, v)| v.project_id.clone()).collect();
            Ok::<_, ApiError>((current, newer, source.projects(&ids).await?))
        }
        .await;
        let Ok((current, newer, projects)) = res else {
            failed.push(source.name());
            continue;
        };
        let mut newer: HashMap<String, Version> = newer.into_iter().collect();
        for (h, version) in current {
            let Some(&i) = hashes.get(&h) else { continue };
            let mut update = newer.remove(&h);
            // The sites answer with the newest version of any kind. Whoever runs a
            // release should only be offered the next release.
            if update
                .as_ref()
                .is_some_and(|n| channel_rank(&n.channel) > channel_rank(&version.channel))
            {
                let all = source.versions(&version.project_id).await;
                update = all.ok().and_then(|mut l| {
                    l.retain(|v| channel_rank(&v.channel) <= channel_rank(&version.channel));
                    let game = info.minecraft();
                    pick_version(&l, info.software.loaders(), game).cloned()
                });
            }
            // Leftovers from other software (plugins on a Fabric server) stay as they are.
            let update = update
                .filter(|_| runs_from(info.software, list[i].0))
                .filter(|n| n.id != version.id && n.published_at > version.published_at);
            let title = projects
                .iter()
                .find(|p| p.id == version.project_id)
                .map(|p| p.title.clone())
                .unwrap_or_default();
            out.insert(
                i,
                Known {
                    source: *source,
                    version,
                    title,
                    update,
                },
            );
        }
    }
    (out, failed)
}

/// Names, versions and updates for installed files. Slower than `installed`: new
/// jars are read once to get their hash.
pub async fn updates(srv: Srv) -> ApiResult<Response> {
    srv.authorize("file.read")?;
    srv.authorize("file.read-content")?;
    require(&srv, Ext::Content).await?;
    let info = info(&srv).await?;
    let files = Files::of(&srv);
    let list = jars(&files).await?;
    let sources = enabled_sources(&srv.state, Ext::Content).await?;
    let (known, failed) = identify(&files, &list, &sources, &info).await;
    let data: Vec<Value> = known
        .iter()
        .map(|(i, k)| {
            let (folder, e) = &list[*i];
            json!({
                "folder": folder, "file": e.name, "source": k.source, "project": k.version.project_id,
                "title": k.title, "version": k.version.number, "version_id": k.version.id,
                "update": k.update.as_ref().map(|u| json!({ "id": u.id, "number": u.number, "channel": u.channel })),
            })
        })
        .collect();
    Ok(ok(
        json!({ "data": data, "meta": { "unavailable": failed } }),
    ))
}

pub async fn remove(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.delete")?;
    require(&srv, Ext::Content).await?;
    let folder = input.str("folder").unwrap_or_default();
    let file = input.str("file").unwrap_or_default();
    let files = Files::of(&srv);
    let found = jars(&files)
        .await?
        .into_iter()
        .find(|(f, e)| *f == folder && e.name == file)
        .ok_or_else(|| ApiError::display("This file isn't on the server anymore."))?;
    files
        .delete(&[format!("{folder}/{}", found.1.name)])
        .await?;
    srv.activity("server:extension.content-remove")
        .prop("directory", format!("/{folder}"))
        .prop("files", json!([found.1.name]))
        .log(&srv.state)
        .await;
    Ok(no_content())
}

// ---------------------------------------------------------------- install

struct Item {
    source: Source,
    version: Version,
    title: String,
    replaces: Option<String>,
}

pub(super) fn file_of<'a>(
    source: Source,
    v: &'a Version,
    extensions: &[&str],
) -> ApiResult<(&'a sources::VersionFile, String, String)> {
    let none = || {
        ApiError::display(format!(
            "This version has no .{} file to install.",
            extensions[0]
        ))
    };
    let f = v.file.as_ref().ok_or_else(none)?;
    let name = safe_file_name(&f.name, extensions).ok_or_else(none)?;
    let url = super::http::check_url(&f.url, source.file_hosts())?;
    Ok((f, name, url))
}

/// Body: `{ "items": [{ "source", "version", "replaces"? }], "dependencies": true }`.
/// `replaces` is the installed file an update takes the place of.
pub async fn install(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("file.create")?;
    require(&srv, Ext::Content).await?;
    install_limit(&srv)?;
    let wanted = input
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if wanted.is_empty() || wanted.len() > 100 {
        return Err(ApiError::field(
            "items",
            "array",
            "Choose between 1 and 100 files to install.",
        ));
    }
    let info = info(&srv).await?;
    let files = Files::of(&srv);
    let mut items = vec![];
    for w in &wanted {
        let field = |k: &str| w.get(k).and_then(Value::as_str);
        let source =
            require_source(&srv.state, Ext::Content, field("source").unwrap_or("")).await?;
        let replaces = match field("replaces") {
            Some(r) => {
                Some(listed_name(r).ok_or_else(|| ApiError::display("Unknown file to replace."))?)
            }
            None => None,
        };
        let (version, _) = source.version(field("version").unwrap_or("")).await?;
        file_of(source, &version, &["jar"])?;
        let title = source
            .project(&version.project_id)
            .await
            .map(|(p, _)| p.title)
            .unwrap_or_else(|_| version.number.clone());
        items.push(Item {
            source,
            title,
            version,
            replaces: replaces.map(String::from),
        });
    }
    // Overwriting a jar deletes the old one, so that needs the delete permission too.
    let present: HashSet<String> = jars(&files)
        .await?
        .into_iter()
        .map(|(f, e)| format!("{f}/{}", e.name))
        .collect();
    let overwrites = items.iter().any(|i| {
        let folder = folder_for(info.software, &i.version.loaders);
        let name = file_of(i.source, &i.version, &["jar"]).map(|f| f.1);
        i.replaces.is_some() || name.is_ok_and(|n| present.contains(&format!("{folder}/{n}")))
    });
    if overwrites {
        srv.authorize("file.delete")?;
    }
    let with_deps = input.boolean("dependencies");
    let title = match items.as_slice() {
        [one] => format!("{} {}", one.title, one.version.number),
        many => format!("{} files", many.len()),
    };
    let names: Vec<String> = items
        .iter()
        .map(|i| format!("{} {}", i.title, i.version.number))
        .collect();
    let allowed = enabled_sources(&srv.state, Ext::Content).await?;
    let snap = jobs::start(&srv.server.uuid, "content", title, true, move |job| {
        run_install(job, files, info, items, with_deps, allowed)
    })?;
    srv.activity("server:extension.content-install")
        .prop("files", json!(names))
        .log(&srv.state)
        .await;
    Ok(ok(json!({ "job": snap })))
}

async fn run_install(
    job: Arc<Job>,
    files: Files,
    info: Info,
    mut items: Vec<Item>,
    with_deps: bool,
    sources: Vec<Source>,
) -> ApiResult<()> {
    if with_deps {
        job.step("Checking dependencies", 0, 0);
        add_dependencies(&job, &files, &info, &mut items, &sources).await?;
    }
    let total = items.len();
    for (i, item) in items.iter().enumerate() {
        job.check()?;
        job.step(
            format!("Downloading {} {}", item.title, item.version.number),
            i,
            total,
        );
        let (file, name, url) = file_of(item.source, &item.version, &["jar"])?;
        let folder = folder_for(info.software, &item.version.loaders);
        files
            .install(&url, &file.hashes, folder, &name, item.replaces.as_deref())
            .await?;
    }
    Ok(())
}

/// Whether a jar looks like it holds the plugin with this name: `Vault-1.7.jar` and
/// `EssentialsX.jar` for Vault and Essentials, but not `Tablist.jar` for TAB.
fn is_named(file: &str, name: &str) -> bool {
    let (low, name) = (file.to_ascii_lowercase(), name.to_ascii_lowercase());
    if name.is_empty() {
        return false;
    }
    let found = low.match_indices(&name).any(|(at, _)| {
        let before = file[..at].chars().next_back();
        let after = file[at + name.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric()) && !after.is_some_and(|c| c.is_lowercase())
    });
    found
}

/// Add what the chosen versions require and isn't on the server yet.
async fn add_dependencies(
    job: &Job,
    files: &Files,
    info: &Info,
    items: &mut Vec<Item>,
    sources: &[Source],
) -> ApiResult<()> {
    let required = |v: &Version| -> Vec<Dependency> {
        v.dependencies
            .iter()
            .filter(|d| d.required)
            .cloned()
            .collect()
    };
    if items.iter().all(|i| required(&i.version).is_empty()) {
        return Ok(());
    }
    let list = jars(files).await?;
    let (known, _) = identify(files, &list, sources, info).await;
    let mut have: HashSet<String> = known
        .values()
        .map(|k| k.version.project_id.clone())
        .collect();
    have.extend(items.iter().map(|i| i.version.project_id.clone()));
    let mut queue: Vec<(Source, String, Dependency)> = items
        .iter()
        .flat_map(|i| {
            required(&i.version)
                .into_iter()
                .map(|d| (i.source, i.title.clone(), d))
        })
        .collect();
    while let Some((parent_source, parent, dep)) = queue.pop() {
        job.check()?;
        let by_name = || {
            dep.name
                .as_ref()
                .is_some_and(|n| list.iter().any(|(_, e)| is_named(&e.name, n)))
        };
        let (source, version) = match (target(&dep, parent_source, sources), &dep.version_id) {
            (Some((_, p)), _) if have.contains(p) => continue,
            // Fetch gives the name in the jar. A copy from somewhere else counts too:
            // a second one would clash with it.
            (Some(_), _) if parent_source == Source::Fetch && by_name() => continue,
            (Some((from, p)), _) => {
                let versions = match from.versions(p).await {
                    Ok(v) => v,
                    // The author's link may be out of date, that shouldn't stop the rest.
                    Err(_) if dep.source.is_some() => vec![],
                    Err(e) => return Err(e),
                };
                let fitting = pick_version(&versions, info.software.loaders(), info.minecraft());
                (from, fitting.cloned())
            }
            (None, Some(v)) => (parent_source, Some(parent_source.version(v).await?.0)),
            (None, None) => {
                if let Some(name) = dep.name.as_ref().filter(|_| !by_name()) {
                    job.note(match &dep.link {
                        Some(link) => format!("{parent} also needs {name}. Get it from {link}"),
                        None => format!("{parent} also needs {name}. Install it yourself."),
                    });
                }
                continue;
            }
        };
        let title = match &dep.project_id {
            Some(p) => source.project(p).await.map(|(p, _)| p.title).ok(),
            None => None,
        };
        let Some(version) = version.filter(|v| file_of(source, v, &["jar"]).is_ok()) else {
            let name = title
                .or(dep.name)
                .unwrap_or_else(|| "another project".into());
            job.note(format!(
                "{parent} needs {name}, but no version of it fits this server."
            ));
            continue;
        };
        if !have.insert(version.project_id.clone()) {
            continue;
        }
        let title = title.unwrap_or_else(|| version.number.clone());
        queue.extend(
            required(&version)
                .into_iter()
                .map(|d| (source, title.clone(), d)),
        );
        // Dependencies first, so a failed one stops before the project itself.
        items.insert(
            0,
            Item {
                source,
                version,
                title,
                replaces: None,
            },
        );
        if items.len() > 150 {
            return Err(ApiError::display("This needs too many other projects."));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::sources::VersionFile;

    #[test]
    fn folders_that_load() {
        assert!(runs_from(Software::Paper, "plugins") && !runs_from(Software::Paper, "mods"));
        assert!(runs_from(Software::Fabric, "mods") && !runs_from(Software::Fabric, "plugins"));
        assert!(runs_from(Software::Unknown, "mods") && !runs_from(Software::Vanilla, "mods"));
    }

    #[test]
    fn names_in_files() {
        for (file, name) in [
            ("Vault.jar", "Vault"),
            ("vault-1.7.3.jar", "Vault"),
            ("EssentialsX-2.21.jar", "Essentials"),
            ("[Paper] PlaceholderAPI-2.11.jar", "placeholderapi"),
        ] {
            assert!(is_named(file, name), "{file}");
        }
        for (file, name) in [
            ("Tablist.jar", "TAB"),
            ("MyVault.jar", "Vault"),
            ("a.jar", ""),
        ] {
            assert!(!is_named(file, name), "{file}");
        }
    }

    #[test]
    fn dependency_targets() {
        let d = Dependency {
            source: Some(Source::Modrinth),
            project_id: Some("V".into()),
            ..Default::default()
        };
        let both = [Source::Fetch, Source::Modrinth];
        assert_eq!(
            target(&d, Source::Fetch, &both),
            Some((Source::Modrinth, "V"))
        );
        // Never from a source the admin left off.
        assert_eq!(target(&d, Source::Fetch, &both[..1]), None);
        let own = Dependency { source: None, ..d };
        assert_eq!(
            target(&own, Source::Fetch, &both[..1]),
            Some((Source::Fetch, "V"))
        );
        assert_eq!(target(&Dependency::default(), Source::Fetch, &both), None);
    }

    #[test]
    fn listed_names() {
        assert!(listed_name("A.jar").is_some() && listed_name("A.jar.disabled").is_some());
        for bad in [
            "../A.jar",
            "A.txt",
            ".jar",
            "x/A.jar",
            ".A.jar.ribbon-part",
            "A.disabled",
        ] {
            assert!(listed_name(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn only_trusted_jars() {
        let v = |name: &str, url: &str| Version {
            file: Some(VersionFile {
                name: name.into(),
                url: url.into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let ok = v("../a.jar", "https://fetch.rexsystems.me/dl/x/a.jar");
        assert_eq!(file_of(Source::Fetch, &ok, &["jar"]).unwrap().1, "a.jar");
        assert!(file_of(Source::Modrinth, &ok, &["jar"]).is_err());
        let zip = v("a.zip", "https://fetch.rexsystems.me/dl/x/a.zip");
        assert!(file_of(Source::Fetch, &zip, &["jar"]).is_err());
        assert!(file_of(Source::Fetch, &Version::default(), &["jar"]).is_err());
    }
}
