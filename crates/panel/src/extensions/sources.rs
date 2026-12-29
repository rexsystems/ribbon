//! Fetch (fetch.rexsystems.me) and Modrinth behind one shape.

use std::time::Duration;

use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde::Serialize;
use serde_json::{json, Value};

use super::http::{self, enc, valid_id};
use crate::error::{ApiError, ApiResult};

const FETCH: &str = "https://fetch.rexsystems.me";
const MODRINTH: &str = "https://api.modrinth.com/v2";
/// The most hashes Fetch takes in one request.
const FETCH_HASHES: usize = 200;
const SHORT: Duration = Duration::from_secs(120);
const LONG: Duration = Duration::from_secs(600);
const MODRINTH_PLUGIN_LOADERS: &[&str] = &[
    "paper",
    "purpur",
    "folia",
    "spigot",
    "bukkit",
    "velocity",
    "waterfall",
    "bungeecord",
    "sponge",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Fetch,
    Modrinth,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Project {
    pub id: String,
    pub slug: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub author: String,
    pub downloads: u64,
    pub follows: u64,
    pub has_icon: bool,
    pub categories: Vec<String>,
    pub loaders: Vec<String>,
    pub updated_at: String,
    pub license: String,
    /// Where it has to be installed: client, server, both or either.
    pub side: Option<String>,
    /// Fetch labels work made with AI: assisted or generated.
    pub ai: Option<String>,
    /// The newest release requires something that isn't on the source itself.
    pub requires_external: bool,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Dependency {
    /// Where `project_id` is, when that isn't the site that lists the dependency.
    pub source: Option<Source>,
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    pub name: Option<String>,
    pub required: bool,
    /// The author's link to a page outside the source.
    pub link: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Hashes {
    pub sha1: Option<String>,
    pub sha256: Option<String>,
    pub sha512: Option<String>,
    pub md5: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct VersionFile {
    pub name: String,
    pub size: u64,
    #[serde(skip)]
    pub url: String,
    #[serde(skip)]
    pub hashes: Hashes,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Version {
    pub id: String,
    pub project_id: String,
    pub number: String,
    pub channel: String,
    pub loaders: Vec<String>,
    pub game_versions: Vec<String>,
    pub published_at: String,
    pub downloads: u64,
    pub file: Option<VersionFile>,
    pub dependencies: Vec<Dependency>,
}

pub struct Query<'a> {
    /// plugin, mod or modpack
    pub kind: &'a str,
    pub q: &'a str,
    pub loaders: Vec<String>,
    pub game_version: Option<&'a str>,
    pub sort: &'a str,
    pub page: u64,
}

pub struct Page {
    pub projects: Vec<Project>,
    pub total: u64,
    pub pages: u64,
}

pub const PER_PAGE: u64 = 20;

/// Icon addresses seen in answers, so the icon route only needs an id.
static ICONS: Lazy<DashMap<(Source, String), String>> = Lazy::new(DashMap::new);

fn s(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}
fn opt(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|x| !x.is_empty())
        .map(String::from)
}
fn n(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}
fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}
fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Fetch gives its own project, or a link from the author, or only a name.
fn fetch_dependency(d: &Value) -> Dependency {
    let own = opt(d, "project_id").filter(|p| valid_id(p));
    let external = d.get("external").filter(|e| e.is_object());
    let link = external
        .and_then(|e| opt(e, "url"))
        .and_then(|u| url::Url::parse(&u).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"));
    let modrinth = external
        .filter(|e| own.is_none() && s(e, "source") == "modrinth")
        .and_then(|e| opt(e, "id").or_else(|| modrinth_slug(link.as_ref()?)))
        .filter(|p| valid_id(p));
    Dependency {
        source: modrinth.is_some().then_some(Source::Modrinth),
        project_id: own.or(modrinth),
        version_id: None,
        name: opt(d, "name"),
        required: d.get("required").and_then(Value::as_bool) == Some(true),
        link: link.map(String::from),
    }
}

/// The project in a link like `https://modrinth.com/plugin/vault`.
fn modrinth_slug(link: &url::Url) -> Option<String> {
    if !matches!(link.host_str(), Some("modrinth.com" | "www.modrinth.com")) {
        return None;
    }
    link.path_segments()?.nth(1).map(String::from)
}

fn missing(source: Source) -> ApiError {
    ApiError::new(
        axum::http::StatusCode::NOT_FOUND,
        "ExtensionNotFound",
        format!("This project isn't on {} anymore.", source.name()),
    )
}

impl Source {
    pub fn parse(v: &str) -> Option<Source> {
        match v {
            "fetch" => Some(Source::Fetch),
            "modrinth" => Some(Source::Modrinth),
            _ => None,
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Source::Fetch => "fetch",
            Source::Modrinth => "modrinth",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Source::Fetch => "Fetch",
            Source::Modrinth => "Modrinth",
        }
    }
    pub fn file_hosts(self) -> &'static [&'static str] {
        match self {
            Source::Fetch => &["fetch.rexsystems.me"],
            Source::Modrinth => &["cdn.modrinth.com"],
        }
    }

    fn remember_icon(self, id: &str, url: Option<String>) -> bool {
        let Some(url) = url.filter(|u| http::check_url(u, self.file_hosts()).is_ok()) else {
            return false;
        };
        if ICONS.len() > 20_000 {
            ICONS.clear();
        }
        ICONS.insert((self, id.to_string()), url);
        true
    }

    pub async fn icon_url(self, id: &str) -> ApiResult<Option<String>> {
        let known = || ICONS.get(&(self, id.to_string())).map(|u| u.clone());
        if let Some(u) = known() {
            return Ok(Some(u));
        }
        self.project(id).await?;
        Ok(known())
    }

    pub async fn search(self, q: &Query<'_>) -> ApiResult<Page> {
        match self {
            Source::Fetch => {
                let mut url = format!(
                    "{FETCH}/api/v1/search?q={}&type={}&sort={}&page={}&limit={PER_PAGE}",
                    enc(q.q),
                    enc(q.kind),
                    enc(q.sort),
                    q.page
                );
                if !q.loaders.is_empty() {
                    url += &format!("&loader={}", enc(&q.loaders.join(",")));
                }
                if let Some(v) = q.game_version {
                    url += &format!("&version={}", enc(v));
                }
                let v = http::get_json(self.name(), &url, SHORT)
                    .await?
                    .unwrap_or_default();
                Ok(Page {
                    projects: array(&v, "projects")
                        .iter()
                        .map(|p| self.fetch_project(p))
                        .collect(),
                    total: n(&v, "total"),
                    pages: n(&v, "pages").max(1),
                })
            }
            Source::Modrinth => {
                let url = format!(
                    "{MODRINTH}/search?query={}&index={}&limit={PER_PAGE}&offset={}&facets={}",
                    enc(q.q),
                    enc(q.sort),
                    (q.page - 1) * PER_PAGE,
                    enc(&modrinth_facets(q).to_string())
                );
                let v = http::get_json(self.name(), &url, SHORT)
                    .await?
                    .unwrap_or_default();
                let total = n(&v, "total_hits");
                Ok(Page {
                    projects: array(&v, "hits")
                        .iter()
                        .map(|p| self.modrinth_project(p, Some(q.kind)))
                        .collect(),
                    total,
                    pages: total.div_ceil(PER_PAGE).max(1),
                })
            }
        }
    }

    fn fetch_project(self, p: &Value) -> Project {
        let id = s(p, "id");
        let kind = s(p, "type");
        let slug = s(p, "slug");
        Project {
            has_icon: self.remember_icon(&id, opt(p, "icon")),
            url: format!("{FETCH}/{}/{}", enc(&kind), enc(&slug)),
            title: s(p, "title"),
            summary: s(p, "summary"),
            author: s(p, "author"),
            downloads: n(p, "downloads"),
            follows: n(p, "follows"),
            categories: strings(p, "categories"),
            loaders: strings(p, "loaders"),
            updated_at: s(p, "updated_at"),
            license: s(p, "license"),
            side: opt(p, "side"),
            ai: opt(p, "ai").filter(|a| a != "none"),
            requires_external: p.get("requires_external").and_then(Value::as_bool) == Some(true),
            id,
            slug,
            kind,
        }
    }

    /// Search hits and full projects name a few fields differently.
    fn modrinth_project(self, p: &Value, kind: Option<&str>) -> Project {
        let id = opt(p, "project_id").unwrap_or_else(|| s(p, "id"));
        let slug = opt(p, "slug").unwrap_or_else(|| id.clone());
        let mut categories = strings(p, "categories");
        let mut loaders = strings(p, "loaders");
        if loaders.is_empty() {
            let known = |c: &String| {
                MODRINTH_PLUGIN_LOADERS.contains(&c.as_str())
                    || matches!(c.as_str(), "fabric" | "forge" | "neoforge" | "quilt")
            };
            loaders = categories.iter().filter(|c| known(c)).cloned().collect();
            categories.retain(|c| !known(c));
        }
        let kind = kind.map(String::from).unwrap_or_else(|| {
            let own = s(p, "project_type");
            let plugin = !loaders.is_empty()
                && loaders
                    .iter()
                    .all(|l| MODRINTH_PLUGIN_LOADERS.contains(&l.as_str()));
            if own == "mod" && plugin {
                "plugin".into()
            } else {
                own
            }
        });
        let license = p.get("license");
        let side = |k| s(p, k);
        Project {
            has_icon: self.remember_icon(&id, opt(p, "icon_url")),
            url: format!("https://modrinth.com/{}/{}", enc(&kind), enc(&slug)),
            title: s(p, "title"),
            summary: s(p, "description"),
            author: s(p, "author"),
            downloads: n(p, "downloads"),
            follows: n(p, "follows").max(n(p, "followers")),
            categories,
            loaders,
            updated_at: opt(p, "date_modified").unwrap_or_else(|| s(p, "updated")),
            license: license
                .and_then(|l| l.as_str().map(String::from).or_else(|| opt(l, "id")))
                .unwrap_or_default(),
            side: match (side("client_side").as_str(), side("server_side").as_str()) {
                (_, "unsupported") => Some("client".into()),
                ("unsupported", _) => Some("server".into()),
                ("required", "required") => Some("both".into()),
                _ => None,
            },
            ai: None,
            requires_external: false,
            id,
            slug,
            kind,
        }
    }

    /// A project and its description (Markdown).
    pub async fn project(self, id: &str) -> ApiResult<(Project, String)> {
        if !valid_id(id) {
            return Err(missing(self));
        }
        let url = match self {
            Source::Fetch => format!("{FETCH}/api/v1/project/{}", enc(id)),
            Source::Modrinth => format!("{MODRINTH}/project/{}", enc(id)),
        };
        let v = http::get_json(self.name(), &url, LONG)
            .await?
            .ok_or_else(|| missing(self))?;
        Ok(match self {
            Source::Fetch => (self.fetch_project(&v), s(&v, "description")),
            Source::Modrinth => (self.modrinth_project(&v, None), s(&v, "body")),
        })
    }

    pub async fn versions(self, id: &str) -> ApiResult<Vec<Version>> {
        if !valid_id(id) {
            return Err(missing(self));
        }
        let url = match self {
            Source::Fetch => format!("{FETCH}/api/v1/project/{}/versions", enc(id)),
            Source::Modrinth => format!(
                "{MODRINTH}/project/{}/version?include_changelog=false",
                enc(id)
            ),
        };
        let v = http::get_json(self.name(), &url, SHORT)
            .await?
            .ok_or_else(|| missing(self))?;
        Ok(v.as_array()
            .map(|a| a.iter().filter_map(|x| self.parse_version(x)).collect())
            .unwrap_or_default())
    }

    /// One version and its changelog.
    pub async fn version(self, id: &str) -> ApiResult<(Version, String)> {
        if !valid_id(id) {
            return Err(missing(self));
        }
        let url = match self {
            Source::Fetch => format!("{FETCH}/api/v1/version/{}", enc(id)),
            Source::Modrinth => format!("{MODRINTH}/version/{}", enc(id)),
        };
        let v = http::get_json(self.name(), &url, SHORT)
            .await?
            .ok_or_else(|| missing(self))?;
        let version = self.parse_version(&v).ok_or_else(|| missing(self))?;
        Ok((version, s(&v, "changelog")))
    }

    pub fn parse_version(self, v: &Value) -> Option<Version> {
        let id = opt(v, "id")?;
        let file = match self {
            Source::Fetch => v
                .get("file")
                .filter(|f| f.is_object())
                .map(|f| VersionFile {
                    name: s(f, "name"),
                    size: n(f, "size"),
                    url: s(f, "url"),
                    hashes: Hashes {
                        sha1: opt(f, "sha1"),
                        sha512: opt(f, "sha512"),
                        ..Default::default()
                    },
                }),
            Source::Modrinth => {
                let files = array(v, "files");
                let main = |f: &&Value| f.get("primary").and_then(Value::as_bool) == Some(true);
                files
                    .iter()
                    .find(main)
                    .or_else(|| files.first())
                    .map(|f| VersionFile {
                        name: s(f, "filename"),
                        size: n(f, "size"),
                        url: s(f, "url"),
                        hashes: Hashes {
                            sha1: f.get("hashes").and_then(|h| opt(h, "sha1")),
                            sha512: f.get("hashes").and_then(|h| opt(h, "sha512")),
                            ..Default::default()
                        },
                    })
            }
        };
        let dependencies = match self {
            Source::Fetch => array(v, "depends").iter().map(fetch_dependency).collect(),
            Source::Modrinth => array(v, "dependencies")
                .iter()
                .filter(|d| matches!(s(d, "dependency_type").as_str(), "required" | "optional"))
                .map(|d| Dependency {
                    project_id: opt(d, "project_id"),
                    version_id: opt(d, "version_id"),
                    name: opt(d, "file_name"),
                    required: s(d, "dependency_type") == "required",
                    ..Default::default()
                })
                .collect(),
        };
        Some(Version {
            id,
            project_id: s(v, "project_id"),
            number: opt(v, "number").unwrap_or_else(|| s(v, "version_number")),
            channel: opt(v, "channel")
                .or_else(|| opt(v, "version_type"))
                .unwrap_or_else(|| "release".into()),
            loaders: strings(v, "loaders"),
            game_versions: strings(v, "game_versions"),
            published_at: opt(v, "published_at").unwrap_or_else(|| s(v, "date_published")),
            downloads: n(v, "downloads"),
            file,
            dependencies,
        })
    }

    /// Which versions these files are, by SHA-1.
    pub async fn identify(self, hashes: &[String]) -> ApiResult<Vec<(String, Version)>> {
        if hashes.is_empty() {
            return Ok(vec![]);
        }
        match self {
            Source::Modrinth => {
                let v = http::post_json(
                    self.name(),
                    &format!("{MODRINTH}/version_files"),
                    &json!({ "hashes": hashes, "algorithm": "sha1" }),
                )
                .await?;
                Ok(self.by_hash(&v))
            }
            Source::Fetch => {
                let mut out = vec![];
                for chunk in hashes.chunks(FETCH_HASHES) {
                    let v = http::post_json(
                        self.name(),
                        &format!("{FETCH}/api/v1/files"),
                        &json!({ "hashes": chunk }),
                    )
                    .await?;
                    out.extend(self.by_hash(v.get("files").unwrap_or(&Value::Null)));
                }
                Ok(out)
            }
        }
    }

    /// The newest version for each file that fits these loaders and this game version.
    pub async fn updates(
        self,
        hashes: &[String],
        loaders: &[&str],
        game_version: Option<&str>,
    ) -> ApiResult<Vec<(String, Version)>> {
        if hashes.is_empty() {
            return Ok(vec![]);
        }
        let mut body = json!({});
        if !loaders.is_empty() {
            body["loaders"] = json!(loaders);
        }
        if let Some(v) = game_version {
            body["game_versions"] = json!([v]);
        }
        let url = match self {
            Source::Fetch => format!("{FETCH}/api/v1/updates"),
            Source::Modrinth => {
                body["algorithm"] = json!("sha1");
                format!("{MODRINTH}/version_files/update")
            }
        };
        let mut out = vec![];
        for chunk in hashes.chunks(FETCH_HASHES) {
            body["hashes"] = json!(chunk);
            let v = http::post_json(self.name(), &url, &body).await?;
            out.extend(self.by_hash(&v));
        }
        Ok(out)
    }

    fn by_hash(self, v: &Value) -> Vec<(String, Version)> {
        v.as_object()
            .map(|o| {
                o.iter()
                    .filter_map(|(h, x)| Some((h.clone(), self.parse_version(x)?)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Titles for project ids, for installed files and dependencies.
    pub async fn projects(self, ids: &[String]) -> ApiResult<Vec<Project>> {
        let mut ids: Vec<&str> = ids
            .iter()
            .map(String::as_str)
            .filter(|i| valid_id(i))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        let mut out = vec![];
        for chunk in ids.chunks(100) {
            let url = match self {
                Source::Fetch => {
                    format!("{FETCH}/api/v1/projects?ids={}", enc(&chunk.join(",")))
                }
                Source::Modrinth => format!(
                    "{MODRINTH}/projects?ids={}",
                    enc(&serde_json::to_string(chunk).unwrap_or_default())
                ),
            };
            let Some(v) = http::get_json(self.name(), &url, LONG).await? else {
                continue;
            };
            let list = v.as_array().map(Vec::as_slice);
            for p in list.unwrap_or_else(|| array(&v, "projects")) {
                out.push(match self {
                    Source::Fetch => self.fetch_project(p),
                    Source::Modrinth => self.modrinth_project(p, None),
                });
            }
        }
        Ok(out)
    }
}

fn modrinth_facets(q: &Query<'_>) -> Value {
    let mut f = vec![json!([format!("project_type:{}", q.kind)])];
    if !q.loaders.is_empty() {
        f.push(json!(q
            .loaders
            .iter()
            .map(|l| format!("categories:{l}"))
            .collect::<Vec<_>>()));
    }
    if let Some(v) = q.game_version {
        f.push(json!([format!("versions:{v}")]));
    }
    if q.kind != "plugin" {
        f.push(json!(["server_side!=unsupported"]));
    }
    Value::Array(f)
}

pub fn channel_rank(c: &str) -> u8 {
    match c {
        "release" => 0,
        "beta" => 1,
        _ => 2,
    }
}

/// Whether a version runs on these loaders and this Minecraft version. An empty
/// loader list or no version means "don't know", which fits everything.
pub fn fits(v: &Version, loaders: &[&str], game_version: Option<&str>) -> bool {
    (loaders.is_empty() || v.loaders.iter().any(|l| loaders.contains(&l.as_str())))
        && game_version.is_none_or(|g| v.game_versions.iter().any(|x| x == g))
}

/// The version to install by default: the newest release that fits, then betas,
/// then alphas. When one release has a file per loader, the closest loader wins
/// (`loaders` is ordered from closest to loosest).
pub fn pick_version<'a>(
    versions: &'a [Version],
    loaders: &[&str],
    game_version: Option<&str>,
) -> Option<&'a Version> {
    let fitting = || {
        versions
            .iter()
            .filter(|v| v.file.is_some() && fits(v, loaders, game_version))
    };
    let best = fitting().min_by(|a, b| {
        channel_rank(&a.channel)
            .cmp(&channel_rank(&b.channel))
            .then_with(|| b.published_at.cmp(&a.published_at))
    })?;
    let closeness = |v: &Version| {
        loaders
            .iter()
            .position(|l| v.loaders.iter().any(|x| x == l))
            .unwrap_or(usize::MAX)
    };
    fitting()
        .filter(|v| v.number == best.number && v.channel == best.channel)
        .chain(std::iter::once(best))
        .min_by_key(|v| closeness(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ver(id: &str, channel: &str, date: &str, loaders: &[&str], games: &[&str]) -> Version {
        Version {
            id: id.into(),
            number: id.split('@').next().unwrap().into(),
            channel: channel.into(),
            published_at: date.into(),
            loaders: loaders.iter().map(|x| x.to_string()).collect(),
            game_versions: games.iter().map(|x| x.to_string()).collect(),
            file: Some(VersionFile::default()),
            ..Default::default()
        }
    }

    #[test]
    fn picks_newest_fitting_release() {
        let list = vec![
            ver("3.0", "beta", "2026-03", &["paper"], &["1.21.4"]),
            ver("2.1", "release", "2026-02", &["paper"], &["1.21.8"]),
            ver("2.0", "release", "2026-01", &["paper"], &["1.21.4"]),
            ver("1.0", "release", "2025-01", &["paper"], &["1.21.4"]),
        ];
        let pick = |l: &[&str], g| pick_version(&list, l, g).map(|v| v.id.as_str());
        assert_eq!(pick(&["paper"], Some("1.21.4")), Some("2.0"));
        assert_eq!(pick(&["paper"], None), Some("2.1"));
        assert_eq!(pick(&[], None), Some("2.1"));
        assert_eq!(pick(&["fabric"], None), None);
        assert_eq!(pick(&["paper"], Some("1.8")), None);
        // Only a beta fits.
        assert_eq!(
            pick_version(&list[..1], &["paper"], Some("1.21.4")).map(|v| v.id.as_str()),
            Some("3.0")
        );
    }

    #[test]
    fn prefers_the_closest_loader_of_one_release() {
        let list = vec![
            ver("5@bukkit", "release", "2026-02-02", &["bukkit"], &["1.21"]),
            ver("5@paper", "release", "2026-02-01", &["paper"], &["1.21"]),
            ver("4@paper", "release", "2026-01-01", &["paper"], &["1.21"]),
        ];
        let got = pick_version(&list, &["paper", "spigot", "bukkit"], Some("1.21"));
        assert_eq!(got.unwrap().id, "5@paper");
    }

    #[test]
    fn parses_fetch() {
        let v = json!({"id":"mOF","number":"1.0","channel":"beta","project_id":"9v","loaders":["folia","paper"],
            "game_versions":["1.21.4"],"published_at":"2026-12-22T19:03:51Z","downloads":2,
            "depends":[{"name":"Vault","required":false},{"name":"ProtocolLib","required":true}],
            "file":{"name":"R.jar","sha1":"aa","sha512":"bb","size":174500,"url":"https://fetch.rexsystems.me/dl/x/R.jar"}});
        let v = Source::Fetch.parse_version(&v).unwrap();
        assert_eq!((v.number.as_str(), v.channel.as_str()), ("1.0", "beta"));
        assert_eq!(
            v.file.as_ref().unwrap().hashes.sha512.as_deref(),
            Some("bb")
        );
        assert!(v.dependencies[1].required && !v.dependencies[0].required);
        // The download address and hashes stay on the panel.
        let shown = serde_json::to_string(&v).unwrap();
        assert!(!shown.contains("https://") && !shown.contains("hashes"));

        let p = Source::Fetch.fetch_project(
            &json!({"id":"9v","slug":"rex","type":"plugin","title":"Rex",
            "icon":"https://fetch.rexsystems.me/media/a.png","ai":"assisted","side":null}),
        );
        assert!(p.has_icon && p.ai.as_deref() == Some("assisted") && p.side.is_none());
        let evil = json!({"id":"e","icon":"http://169.254.169.254/"});
        assert!(!Source::Fetch.fetch_project(&evil).has_icon);
    }

    #[test]
    fn fetch_dependency_targets() {
        let dep = |project: Value, external: Value| {
            fetch_dependency(
                &json!({"name":"Vault","required":true,"project_id":project,"slug":null,"external":external}),
            )
        };
        let own = dep(json!("9v"), Value::Null);
        assert_eq!((own.source, own.project_id.as_deref()), (None, Some("9v")));
        assert!(own.required && own.link.is_none());

        let url = "https://modrinth.com/plugin/vault";
        let by_id = dep(
            Value::Null,
            json!({"source":"modrinth","id":"AbC","url":url}),
        );
        assert_eq!(by_id.source, Some(Source::Modrinth));
        assert_eq!(by_id.project_id.as_deref(), Some("AbC"));
        assert_eq!(by_id.link.as_deref(), Some(url));
        // Without an id the link itself names the project.
        let by_link = dep(
            Value::Null,
            json!({"source":"modrinth","id":null,"url":url}),
        );
        assert_eq!(by_link.project_id.as_deref(), Some("vault"));
        let elsewhere = dep(
            Value::Null,
            json!({"source":"modrinth","id":null,"url":"https://example.com/plugin/vault"}),
        );
        assert!(elsewhere.source.is_none() && elsewhere.project_id.is_none());

        let github = dep(
            Value::Null,
            json!({"source":"github","id":"x","url":"https://github.com/a/b"}),
        );
        assert!(github.project_id.is_none() && github.link.is_some());
        let script = dep(
            Value::Null,
            json!({"source":"web","id":null,"url":"javascript:alert(1)"}),
        );
        assert!(script.link.is_none());
        let unknown = dep(Value::Null, Value::Null);
        assert!(unknown.project_id.is_none() && unknown.link.is_none());
    }

    #[test]
    fn parses_modrinth() {
        let v = json!({"id":"k","project_id":"V","version_number":"v5","version_type":"release","loaders":["paper"],
            "game_versions":["1.21"],"date_published":"2026","files":[
              {"filename":"sources.jar","primary":false,"url":"u1","size":1,"hashes":{"sha1":"1"}},
              {"filename":"main.jar","primary":true,"url":"u2","size":2,"hashes":{"sha1":"2","sha512":"3"}}],
            "dependencies":[{"project_id":"dep","dependency_type":"required"},{"project_id":"no","dependency_type":"incompatible"},
              {"project_id":"emb","dependency_type":"embedded"}]});
        let v = Source::Modrinth.parse_version(&v).unwrap();
        assert_eq!(v.file.unwrap().name, "main.jar");
        assert_eq!(v.dependencies.len(), 1);
        assert_eq!(v.dependencies[0].project_id.as_deref(), Some("dep"));

        let hit = json!({"project_id":"V","slug":"luckperms","project_type":"mod","author":"lucko",
            "categories":["paper","fabric","utility"],"client_side":"unsupported","server_side":"required","license":"MIT"});
        let p = Source::Modrinth.modrinth_project(&hit, Some("plugin"));
        assert_eq!(p.url, "https://modrinth.com/plugin/luckperms");
        assert_eq!(p.categories, ["utility"]);
        assert_eq!(p.loaders, ["paper", "fabric"]);
        assert_eq!(p.side.as_deref(), Some("server"));
    }

    #[test]
    fn facets() {
        let q = Query {
            kind: "mod",
            q: "",
            loaders: vec!["fabric".into(), "quilt".into()],
            game_version: Some("1.21.1"),
            sort: "downloads",
            page: 1,
        };
        assert_eq!(
            modrinth_facets(&q).to_string(),
            r#"[["project_type:mod"],["categories:fabric","categories:quilt"],["versions:1.21.1"],["server_side!=unsupported"]]"#
        );
    }
}
