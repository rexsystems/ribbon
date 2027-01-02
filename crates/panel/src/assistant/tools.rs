//! What the assistant can do. Every tool goes through the panel's own API as
//! the person asking, so it can never do more than they could themselves, and
//! what it does shows up in the activity log under their name.

use std::time::Duration;

use axum::body::Body;
use axum::extract::Request as HttpRequest;
use axum::http::{header, Method, StatusCode};
use once_cell::sync::{Lazy, OnceCell};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::providers::Spec;
use super::Level;
use crate::auth::Auth;
use crate::state::AppState;

/// Marks the assistant's own requests, which don't use up the person's API limit.
#[derive(Clone, Copy)]
pub struct Internal;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    /// Only looks.
    #[default]
    Read,
    /// Changes something that can be changed back.
    Change,
    /// Deletes, replaces, or decides who has access.
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    /// Names, status, usage and activity. Always there.
    Servers,
    Console,
    Power,
    Files,
    Backups,
    Schedules,
    Databases,
    Network,
    Startup,
    Users,
    Settings,
    Extensions,
    /// The admin area: nodes, users, every server.
    Admin,
}

impl Group {
    /// The ones an admin can turn off, with what they cover.
    pub const CHOICES: &'static [(Group, &'static str, &'static str)] = &[
        (
            Group::Console,
            "Console",
            "Read the console and send commands",
        ),
        (Group::Power, "Power", "Start, stop and restart"),
        (Group::Files, "Files", "Read, write and delete files"),
        (
            Group::Backups,
            "Backups",
            "Make, restore and delete backups",
        ),
        (
            Group::Schedules,
            "Schedules",
            "Make and change scheduled tasks",
        ),
        (
            Group::Databases,
            "Databases",
            "Make databases and change their passwords",
        ),
        (Group::Network, "Network", "Assign addresses and ports"),
        (
            Group::Startup,
            "Startup",
            "Change startup variables and the Docker image",
        ),
        (Group::Users, "Server users", "Invite people to a server"),
        (
            Group::Settings,
            "Server settings",
            "Rename and reinstall a server",
        ),
        (
            Group::Extensions,
            "Minecraft extensions",
            "Install plugins, mods, modpacks and versions",
        ),
        (
            Group::Admin,
            "Admin area",
            "For admins only: nodes, users and every server",
        ),
    ];
}

/// What happens to a call at a level: None runs it, Some(true) asks first,
/// Some(false) refuses.
pub fn gate(level: Level, risk: Risk) -> Option<bool> {
    match (level, risk) {
        (_, Risk::Read) | (Level::Full, _) | (Level::Edit, Risk::Change) => None,
        (Level::Look, _) => Some(false),
        _ => Some(true),
    }
}

// ---------------------------------------------------------------- definitions

fn schema(props: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}

pub static SPECS: Lazy<Vec<Spec>> = Lazy::new(|| {
    let server = json!({ "type": "string", "description": "The server's id, like 1a2b3c4d. Leave out for the server the user is looking at." });
    let path = |d: &str| json!({ "type": "string", "description": d });
    vec![
        Spec {
            name: "list_servers",
            description: "List the servers the user has access to, with their ids. Use it when the user names a server or isn't looking at one.",
            schema: schema(json!({ "search": path("Only servers with this in their name."), "all": { "type": "boolean", "description": "Admins only: every server on the panel, not just the user's own." } }), &[]),
        },
        Spec {
            name: "server_status",
            description: "A server's state (running, starting, stopping, offline), address, limits, current CPU, memory and disk use, Docker image and startup variables.",
            schema: schema(json!({ "server": server }), &[]),
        },
        Spec {
            name: "read_console",
            description: "The last lines of a server's console, up to 100. For older output or a crash, read the files in logs/ or crash-reports/ instead. With wait_seconds it waits first, to see what a server does next.",
            schema: schema(json!({ "server": server, "lines": { "type": "integer", "minimum": 1, "maximum": 100 }, "wait_seconds": { "type": "integer", "minimum": 0, "maximum": 30 } }), &[]),
        },
        Spec {
            name: "send_command",
            description: "Type a command in a running server's console, as an operator would, without a leading slash. Returns what the console printed right after.",
            schema: schema(json!({ "server": server, "command": { "type": "string" } }), &["command"]),
        },
        Spec {
            name: "power",
            description: "Start, stop, restart or kill a server. Waits up to a minute for it to get there and returns its state and the last console lines, so problems on startup show up here. kill ends it without saving: only when stop doesn't work.",
            schema: schema(json!({ "server": server, "action": { "type": "string", "enum": ["start", "stop", "restart", "kill"] } }), &["action"]),
        },
        Spec {
            name: "list_files",
            description: "List a folder of a server, with sizes and dates.",
            schema: schema(json!({ "server": server, "directory": path("The folder, like / or /plugins. / if left out.") }), &[]),
        },
        Spec {
            name: "read_file",
            description: "Read a text file of a server. Long files come in parts: offset is the first line to return, counted from 1.",
            schema: schema(json!({ "server": server, "path": path("Like /server.properties"), "offset": { "type": "integer", "minimum": 1 }, "limit": { "type": "integer", "minimum": 1, "maximum": 2000 } }), &["path"]),
        },
        Spec {
            name: "search_files",
            description: "Find text in a server's config and text files, or files by name. Looks through subfolders; skips worlds, archives and big files. Returns path, line number and line.",
            schema: schema(json!({ "server": server, "query": { "type": "string", "description": "Text to look for, capital letters don't matter." }, "directory": path("Where to start. / if left out.") }), &["query"]),
        },
        Spec {
            name: "edit_file",
            description: "Change part of a text file: replaces old_text with new_text. old_text has to be exactly what's in the file, with enough around it to appear once. Read the file first.",
            schema: schema(json!({ "server": server, "path": path("The file"), "old_text": { "type": "string" }, "new_text": { "type": "string" }, "replace_all": { "type": "boolean", "description": "Replace every place it appears." } }), &["path", "old_text", "new_text"]),
        },
        Spec {
            name: "write_file",
            description: "Write a whole text file, making it and its folders if needed. Replaces what was there: to change part of a file use edit_file.",
            schema: schema(json!({ "server": server, "path": path("The file"), "content": { "type": "string" } }), &["path", "content"]),
        },
        Spec {
            name: "delete_files",
            description: "Delete files or folders for good.",
            schema: schema(json!({ "server": server, "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1 } }), &["paths"]),
        },
        Spec {
            name: "panel_api",
            description: API_HELP,
            schema: schema(json!({ "method": { "type": "string", "enum": ["GET", "POST", "PUT", "PATCH", "DELETE"] }, "path": { "type": "string" }, "query": { "type": "object", "description": "Query parameters" }, "body": { "type": "object", "description": "JSON body" } }), &["method", "path"]),
        },
    ]
});

const API_HELP: &str = "Everything else the panel can do, through its API (the same as Pterodactyl's). Prefer the other tools where one fits.

For a server, under /api/client/servers/{id}:
GET /backups; POST /backups {name, ignored, is_locked}; POST /backups/{uuid}/restore {truncate}; POST /backups/{uuid}/lock; DELETE /backups/{uuid}
GET /schedules; POST /schedules {name, minute, hour, day_of_month, month, day_of_week, is_active, only_when_online}; POST /schedules/{id} (same body); POST /schedules/{id}/execute; DELETE /schedules/{id}; POST /schedules/{id}/tasks {action: command|power|backup, payload, time_offset}; DELETE /schedules/{id}/tasks/{task}
GET /databases; POST /databases {database, remote: \"%\"}; POST /databases/{id}/rotate-password; DELETE /databases/{id}. GET /databases with query include=password shows passwords.
GET /network/allocations; POST /network/allocations; POST /network/allocations/{id} {notes}; POST /network/allocations/{id}/primary; DELETE /network/allocations/{id}
GET /startup; PUT /startup/variable {key, value}; PUT /settings/docker-image {docker_image}
GET /users; POST /users {email, permissions: []}; POST /users/{uuid} {permissions}; DELETE /users/{uuid}
POST /settings/rename {name, description}; POST /settings/reinstall
PUT /files/rename {root, files: [{from, to}]}; POST /files/copy {location}; POST /files/create-folder {root, name}; POST /files/compress {root, files}; POST /files/decompress {root, file}; POST /files/pull {url, directory, filename}
GET /activity

For a Minecraft server, if the panel has these extensions on, under /api/client/servers/{id}/extensions:
GET / (software, version and which sources are on)
GET /content/search with query {source: fetch|modrinth, q, loader, version, page}; GET /content/{source}/{project}/versions; POST /content/install {items: [{source, version}], dependencies: true} (version is a version's id); GET /content/installed; GET /content/updates; DELETE /content/installed {folder, file}
GET /modpacks/search, /modpacks/{source}/{project}/versions, /modpacks/{source}/{project}/versions/{version}/preview; POST /modpacks/install {source, version, clean_mods, optional, loader, switch_java}
GET /versions; GET /versions/{software}; GET /versions/{software}/{version}; POST /versions {software, version, build, switch_java} (a proxy going to another proxy gets that one's egg, image and startup command: GET of the version says which under switch, the server has to be stopped, administrators only)
GET /properties; POST /properties {values: {key: value}}
GET /players; POST /players {action, name, reason}
GET /job (progress of an install)

For admins, under /api/application: /servers, /servers/{id}/details|build|startup|suspend|unsuspend|reinstall, /users, /nodes, /nodes/{id}/allocations, /locations, /nests, /nests/{id}/eggs, /database-hosts, /mounts, /overview. Look with GET before you change something.";

// ---------------------------------------------------------------- what a call would do

/// A call that has been understood: what it touches and how careful to be.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub group: Group,
    pub risk: Risk,
    pub server: Option<String>,
    pub title: String,
}

fn valid_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Where a path of the panel's API belongs. Only what is listed here can be
/// reached: not the person's own account, keys, tokens for nodes, signed
/// download links or the assistant's own settings.
fn classify(
    method: &Method,
    path: &str,
    secret: bool,
) -> Result<(Group, Risk, Option<String>), String> {
    use Risk::*;
    let no = || Err(format!("{method} {path} can't be used here."));
    // Plain segments only, so what is checked here is what the router sees.
    let plain = path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b':' | b'+'));
    let path = path.trim_end_matches('/');
    let seg: Vec<&str> = path.split('/').skip(1).collect();
    if !plain
        || !path.starts_with('/')
        || seg
            .iter()
            .any(|s| s.is_empty() || s.bytes().all(|b| b == b'.'))
    {
        return no();
    }
    let read = method == Method::GET;
    let write = |r: Risk| if read { Read } else { r };
    let or_delete = |r: Risk| {
        if method == Method::DELETE {
            Danger
        } else {
            write(r)
        }
    };
    let rest = match seg.as_slice() {
        ["api", "client"] | ["api", "client", "permissions"] if read => {
            return Ok((Group::Servers, Read, None))
        }
        ["api", "client", "servers", id, rest @ ..] if valid_id(id) => rest,
        ["api", "application", what, rest @ ..] => {
            let hidden = match *what {
                "servers" | "users" | "locations" | "nests" | "egg-library" | "database-hosts"
                | "mounts" => false,
                // A node's configuration holds its token.
                "nodes" => rest
                    .iter()
                    .any(|s| matches!(*s, "configuration" | "reset-token")),
                "overview" | "update" | "theme" => !read,
                _ => true,
            };
            return if hidden {
                no()
            } else if read && secret {
                Ok((Group::Admin, Change, None))
            } else {
                Ok((Group::Admin, write(Danger), None))
            };
        }
        _ => return no(),
    };
    let id = Some(seg[3].to_string());
    let (group, risk) = match rest {
        [] | ["resources"] | ["activity"] if read => (Group::Servers, Read),
        ["console"] if read => (Group::Console, Read),
        ["command"] => (Group::Console, write(Change)),
        ["power"] => (Group::Power, write(Change)),
        ["files", "upload" | "download"] => return no(),
        // For good, unlike what goes into the trash.
        ["files", "delete"] | ["files", "trash", "delete"] => (Group::Files, write(Danger)),
        ["files", ..] => (Group::Files, write(Change)),
        ["backups", _, "download"] => return no(),
        ["backups", _, "restore"] => (Group::Backups, Danger),
        ["backups", ..] => (Group::Backups, or_delete(Change)),
        // They run commands later, when nobody is asked.
        ["schedules", ..] => (Group::Schedules, or_delete(Change)),
        ["databases", _, "rotate-password"] => (Group::Databases, Danger),
        ["databases", ..] if read && secret => (Group::Databases, Change),
        ["databases", ..] => (Group::Databases, or_delete(Change)),
        ["network", ..] => (Group::Network, or_delete(Change)),
        ["users", ..] => (Group::Users, write(Danger)),
        ["startup", "command"] => (Group::Startup, Danger),
        ["startup", ..] | ["settings", "docker-image"] => (Group::Startup, write(Change)),
        ["settings", "rename"] => (Group::Settings, Change),
        ["settings", "reinstall"] => (Group::Settings, Danger),
        ["extensions", "modpacks", "install"] => (Group::Extensions, Danger),
        ["extensions", "versions"] => (Group::Extensions, write(Danger)),
        ["extensions", ..] => (Group::Extensions, or_delete(Change)),
        _ => return no(),
    };
    Ok((group, risk, id))
}

fn text<'a>(input: &'a Value, key: &str) -> Result<&'a str, String> {
    input[key]
        .as_str()
        .ok_or_else(|| format!("{key} is missing or isn't text."))
}

fn short(s: &str) -> String {
    let line = s.trim().lines().next().unwrap_or("");
    let cut: String = line.chars().take(90).collect();
    if cut.len() < s.trim().len() {
        format!("{cut}...")
    } else {
        cut
    }
}

fn tidy(path: &str) -> String {
    let p = path.trim().trim_start_matches("./").trim_start_matches('/');
    format!("/{p}")
}

type Query = Vec<(String, String)>;

fn api_parts(input: &Value) -> Result<(Method, String, Query), String> {
    let method: Method = text(input, "method")?
        .to_ascii_uppercase()
        .parse()
        .map_err(|_| "That method doesn't exist.")?;
    if !["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&method.as_str()) {
        return Err("That method can't be used.".into());
    }
    let full = text(input, "path")?.trim();
    let (path, q) = full.split_once('?').unwrap_or((full, ""));
    let mut query: Query = url::form_urlencoded::parse(q.as_bytes())
        .into_owned()
        .collect();
    for (k, v) in input["query"].as_object().into_iter().flatten() {
        let v = v
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| v.to_string());
        query.push((k.clone(), v));
    }
    Ok((method, path.trim_end_matches('/').to_string(), query))
}

/// Understand a call before anything happens. `current` is the server the
/// person is looking at.
pub fn plan(name: &str, input: &Value, current: Option<&str>) -> Result<Plan, String> {
    if name == "panel_api" {
        let (method, path, query) = api_parts(input)?;
        // Database passwords only come when asked for by name.
        let asks = |s: &str| s.to_ascii_lowercase().contains("password");
        let secret = query.iter().any(|(k, v)| asks(k) || asks(v))
            || (method == Method::GET && asks(&input["body"].to_string()));
        let (group, mut risk, server) = classify(&method, &path, secret)?;
        if path.ends_with("/power") && input["body"]["signal"] == "kill" {
            risk = Risk::Danger;
        }
        let shown = path
            .strip_prefix("/api/client/servers/")
            .and_then(|p| p.split_once('/'))
            .map(|(_, p)| p.to_string())
            .unwrap_or_else(|| path.trim_start_matches("/api/").to_string());
        return Ok(Plan {
            group,
            risk,
            server,
            title: format!("{method} {}", short(&shown)),
        });
    }
    let (group, risk, title) = match name {
        "list_servers" => {
            return Ok(Plan {
                group: Group::Servers,
                risk: Risk::Read,
                server: None,
                title: "List servers".into(),
            })
        }
        "server_status" => (Group::Servers, Risk::Read, "Check the server".into()),
        "read_console" => (Group::Console, Risk::Read, "Read the console".into()),
        "send_command" => (
            Group::Console,
            Risk::Change,
            format!("Run {}", short(text(input, "command")?)),
        ),
        "power" => match text(input, "action")? {
            "start" => (Group::Power, Risk::Change, "Start the server".into()),
            "stop" => (Group::Power, Risk::Change, "Stop the server".into()),
            "restart" => (Group::Power, Risk::Change, "Restart the server".into()),
            "kill" => (Group::Power, Risk::Danger, "Kill the server".into()),
            _ => return Err("action is start, stop, restart or kill.".into()),
        },
        "list_files" => (
            Group::Files,
            Risk::Read,
            format!(
                "List {}",
                short(&tidy(input["directory"].as_str().unwrap_or("/")))
            ),
        ),
        "read_file" => (
            Group::Files,
            Risk::Read,
            format!("Read {}", short(&tidy(text(input, "path")?))),
        ),
        "search_files" => (
            Group::Files,
            Risk::Read,
            format!("Search for {}", short(text(input, "query")?)),
        ),
        "edit_file" => {
            text(input, "new_text")?;
            if text(input, "old_text")?.is_empty() {
                return Err("old_text is empty. Use write_file for a new file.".into());
            }
            (
                Group::Files,
                Risk::Change,
                format!("Edit {}", short(&tidy(text(input, "path")?))),
            )
        }
        "write_file" => {
            text(input, "content")?;
            (
                Group::Files,
                Risk::Change,
                format!("Write {}", short(&tidy(text(input, "path")?))),
            )
        }
        "delete_files" => {
            let list = paths(input)?;
            let more = list.len() - 1;
            (
                Group::Files,
                Risk::Danger,
                match more {
                    0 => format!("Delete {}", short(&list[0])),
                    n => format!("Delete {} and {n} more", short(&list[0])),
                },
            )
        }
        _ => return Err(format!("There is no tool called {}.", short(name))),
    };
    let server = input["server"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(current)
        .ok_or(
            "The user isn't looking at a server. Say which one with its id; list_servers has them.",
        )?;
    if !valid_id(server) {
        return Err("That isn't a server's id. list_servers has them.".into());
    }
    Ok(Plan {
        group,
        risk,
        server: Some(server.to_string()),
        title,
    })
}

fn paths(input: &Value) -> Result<Vec<String>, String> {
    let list: Vec<String> = input["paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str())
        .map(tidy)
        .collect();
    if list.is_empty() {
        return Err("paths is empty.".into());
    }
    // "/", "/." and "/plugins/.." would all delete the whole server.
    if list
        .iter()
        .any(|p| p.split('/').all(|s| s.is_empty() || s == ".") || p.split('/').any(|s| s == ".."))
    {
        return Err("Name the files or folders to delete, not the server's root.".into());
    }
    Ok(list)
}

// ---------------------------------------------------------------- running

/// Most of an answer a model gets to see. The end usually matters as much as
/// the start.
const MAX_OUTPUT: usize = 24_000;

pub fn trim_output(s: &str) -> String {
    let n = s.chars().count();
    if n <= MAX_OUTPUT {
        return s.to_string();
    }
    let part = |skip: usize, take: usize| s.chars().skip(skip).take(take).collect::<String>();
    format!(
        "{}\n\n[{} characters left out here]\n\n{}",
        part(0, MAX_OUTPUT * 2 / 3),
        n - MAX_OUTPUT,
        part(n - MAX_OUTPUT / 3, MAX_OUTPUT / 3)
    )
}

/// Console lines without their color codes.
fn plain(s: &str) -> String {
    static ANSI: Lazy<regex::Regex> = Lazy::new(|| {
        regex::Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07]*\x07|[\x00-\x08\x0b-\x1f]")
            .unwrap()
    });
    ANSI.replace_all(s, "").trim_end().to_string()
}

static ROUTER: OnceCell<axum::Router> = OnceCell::new();

struct Api<'a> {
    state: &'a AppState,
    auth: &'a Auth,
}

fn encode(q: &[(String, String)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(q)
        .finish()
}

impl Api<'_> {
    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        ctype: &str,
        body: Vec<u8>,
    ) -> Result<Vec<u8>, String> {
        let router = ROUTER.get_or_init(|| crate::server::router(self.state.clone()));
        let uri = if query.is_empty() {
            path.to_string()
        } else {
            format!("{path}?{}", encode(query))
        };
        let mut req = HttpRequest::builder()
            .method(method)
            .uri(uri)
            .header(header::ACCEPT, "application/json")
            .header(header::CONTENT_TYPE, ctype)
            .body(Body::from(body))
            .map_err(|_| "That path isn't valid.")?;
        req.extensions_mut().insert(self.auth.clone());
        req.extensions_mut().insert(Internal);
        let resp = router
            .clone()
            .oneshot(req)
            .await
            .map_err(|_| "The panel couldn't do this.")?;
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 8 << 20)
            .await
            .map_err(|_| "The answer is too big.")?
            .to_vec();
        if status.is_success() {
            return Ok(bytes);
        }
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let said: Vec<&str> = v["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e["detail"].as_str())
            .collect();
        Err(match (status, said.is_empty()) {
            (StatusCode::FORBIDDEN, _)
                if said.is_empty() || said == ["This action is unauthorized."] =>
            {
                "The user doesn't have permission for this.".into()
            }
            (_, false) => said.join(" "),
            _ => format!("The panel answered with an error ({status})."),
        })
    }

    async fn json(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let body = body.map(|b| b.to_string().into_bytes()).unwrap_or_default();
        let bytes = self
            .send(method, path, &[], "application/json", body)
            .await?;
        Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn console(&self, server: &str, lines: usize) -> Result<(String, Vec<String>), String> {
        let v = self
            .json(
                Method::GET,
                &format!("/api/client/servers/{server}/console"),
                None,
            )
            .await?;
        let mut out: Vec<String> = v["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| l.as_str())
            .map(plain)
            .collect();
        out.drain(..out.len().saturating_sub(lines));
        Ok((v["state"].as_str().unwrap_or("unknown").to_string(), out))
    }

    async fn read(&self, server: &str, path: &str) -> Result<String, String> {
        let bytes = self
            .send(
                Method::GET,
                &format!("/api/client/servers/{server}/files/contents"),
                &[("file".into(), path.into())],
                "application/json",
                vec![],
            )
            .await?;
        if bytes.contains(&0) {
            return Err("This isn't a text file.".into());
        }
        String::from_utf8(bytes).map_err(|_| "This isn't a UTF-8 text file.".into())
    }

    async fn write(&self, server: &str, path: &str, content: &str) -> Result<(), String> {
        self.send(
            Method::POST,
            &format!("/api/client/servers/{server}/files/write"),
            &[("file".into(), path.into())],
            "text/plain",
            content.as_bytes().to_vec(),
        )
        .await
        .map(|_| ())
    }

    async fn list(&self, server: &str, dir: &str) -> Result<Vec<Value>, String> {
        let bytes = self
            .send(
                Method::GET,
                &format!("/api/client/servers/{server}/files/list"),
                &[("directory".into(), dir.into())],
                "application/json",
                vec![],
            )
            .await?;
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Ok(v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| f["attributes"].clone())
            .collect())
    }

    async fn search(&self, server: &str, dir: &str, query: &str) -> Result<String, String> {
        const TEXT: &[&str] = &[
            "yml",
            "yaml",
            "json",
            "json5",
            "properties",
            "toml",
            "conf",
            "cfg",
            "ini",
            "txt",
            "log",
            "lua",
            "sh",
            "js",
            "py",
            "xml",
            "env",
            "md",
            "sk",
            "lang",
            "config",
        ];
        // Worlds and libraries are thousands of files that no one searches.
        const SKIP: &[&str] = &[
            "region",
            "entities",
            "poi",
            "playerdata",
            "stats",
            "advancements",
            "libraries",
            "cache",
            "node_modules",
            ".git",
            "versions",
            "DIM1",
            "DIM-1",
        ];
        let want = query.to_lowercase();
        let mut dirs = std::collections::VecDeque::from([tidy(dir)]);
        let (mut found, mut listed, mut read) = (vec![], 0, 0);
        let mut cut = false;
        while let Some(d) = dirs.pop_front() {
            if listed >= 150 || read >= 250 || found.len() >= 100 {
                cut = true;
                break;
            }
            let files = match self.list(server, &d).await {
                Ok(f) => f,
                Err(e) if listed == 0 => return Err(e),
                Err(_) => continue,
            };
            listed += 1;
            for f in files {
                let name = f["name"].as_str().unwrap_or("");
                let path = format!("{}/{name}", d.trim_end_matches('/'));
                if name.to_lowercase().contains(&want) {
                    found.push(path.clone());
                }
                if f["is_file"] == false {
                    if !SKIP.contains(&name) {
                        dirs.push_back(path);
                    }
                    continue;
                }
                let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
                if !TEXT.contains(&ext.as_str())
                    || f["size"].as_u64().unwrap_or(u64::MAX) > 512 * 1024
                    || read >= 250
                    || found.len() >= 100
                {
                    continue;
                }
                read += 1;
                let Ok(t) = self.read(server, &path).await else {
                    continue;
                };
                for (n, l) in t.lines().enumerate() {
                    if l.to_lowercase().contains(&want) && found.len() < 100 {
                        found.push(format!("{path}:{}: {}", n + 1, short(l)));
                    }
                }
            }
        }
        let mut out = if found.is_empty() {
            format!("Nothing found in {read} files.")
        } else {
            found.join("\n")
        };
        if cut {
            out.push_str("\n[There is more. Search a smaller folder.]");
        }
        Ok(out)
    }

    async fn power(&self, server: &str, action: &str) -> Result<String, String> {
        self.json(
            Method::POST,
            &format!("/api/client/servers/{server}/power"),
            Some(json!({ "signal": action })),
        )
        .await?;
        let want = if matches!(action, "start" | "restart") {
            "running"
        } else {
            "offline"
        };
        let (mut state, mut lines) = (String::new(), vec![]);
        let mut was_starting = false;
        for i in 0..30 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            (state, lines) = self.console(server, 40).await?;
            was_starting |= state == "starting";
            // A restart is still "running" for a moment before it stops.
            if state == want && (action != "restart" || was_starting || i > 10) {
                break;
            }
            // It started and went away again.
            if want == "running"
                && state == "offline"
                && (was_starting && action == "start" || i > 10)
            {
                break;
            }
        }
        let note = match (want, state.as_str()) {
            ("running", "offline") => " It didn't stay up: the console should say why.",
            (w, s) if w != s => " It's taking longer than a minute. Check again with read_console.",
            _ => "",
        };
        Ok(format!(
            "The server is {state} now.{note}\n\nConsole:\n{}",
            lines.join("\n")
        ))
    }

    async fn status(&self, server: &str) -> Result<String, String> {
        let base = format!("/api/client/servers/{server}");
        let v = self.json(Method::GET, &base, None).await?;
        let a = &v["attributes"];
        let mut out = json!({
            "id": a["identifier"], "name": a["name"], "description": a["description"], "node": a["node"], "status": a["status"],
            "suspended": a["is_suspended"], "limits": a["limits"], "feature_limits": a["feature_limits"],
            "docker_image": a["docker_image"], "egg": a["egg"],
            "addresses": a["relationships"]["allocations"]["data"].as_array().into_iter().flatten().map(|x| {
                let x = &x["attributes"];
                json!({ "ip": x["ip"], "alias": x["ip_alias"], "port": x["port"], "primary": x["is_default"] })
            }).collect::<Vec<_>>(),
        });
        // Each of these can fail on its own: an offline node, a missing permission.
        match self
            .json(Method::GET, &format!("{base}/resources"), None)
            .await
        {
            Ok(r) => {
                out["state"] = r["attributes"]["current_state"].clone();
                out["usage"] = r["attributes"]["resources"].clone();
            }
            Err(e) => out["state"] = json!(e),
        }
        if let Ok(s) = self
            .json(Method::GET, &format!("{base}/startup"), None)
            .await
        {
            out["startup"] = s["meta"]["startup_command"].clone();
            out["variables"] = s["data"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|x| {
                    let x = &x["attributes"];
                    json!({ "key": x["env_variable"], "value": x["server_value"], "name": x["name"], "editable": x["is_editable"] })
                })
                .collect();
        }
        Ok(out.to_string())
    }
}

fn number(input: &Value, key: &str, default: usize, max: usize) -> usize {
    input[key]
        .as_u64()
        .map(|n| (n as usize).clamp(0, max))
        .unwrap_or(default)
}

/// Do it. The caller has checked the plan against the level and the groups.
pub async fn run(
    state: &AppState,
    auth: &Auth,
    name: &str,
    input: &Value,
    plan: &Plan,
) -> Result<String, String> {
    let api = Api { state, auth };
    let server = plan.server.as_deref().unwrap_or("");
    let base = format!("/api/client/servers/{server}");
    let out = match name {
        "list_servers" => {
            let mut q = vec![("per_page".to_string(), "100".to_string())];
            if input["all"] == true && auth.is_admin() {
                q.push(("type".into(), "admin-all".into()));
            }
            if let Some(s) = input["search"].as_str().filter(|s| !s.is_empty()) {
                q.push(("filter[*]".into(), s.into()));
            }
            let b = api
                .send(Method::GET, "/api/client", &q, "application/json", vec![])
                .await?;
            let v: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
            let list: Vec<String> = v["data"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|s| {
                    let a = &s["attributes"];
                    let note = match a["status"].as_str() {
                        Some(s) => format!(" ({s})"),
                        None => String::new(),
                    };
                    format!(
                        "{} {}{note}, on {}",
                        a["identifier"].as_str().unwrap_or(""),
                        a["name"].as_str().unwrap_or(""),
                        a["node"].as_str().unwrap_or("")
                    )
                })
                .collect();
            if list.is_empty() {
                "No servers.".into()
            } else {
                let total = v["meta"]["pagination"]["total"].as_u64().unwrap_or(0);
                format!("{total} servers:\n{}", list.join("\n"))
            }
        }
        "server_status" => api.status(server).await?,
        "read_console" => {
            let wait = number(input, "wait_seconds", 0, 30) as u64;
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let (state, lines) = api
                .console(server, number(input, "lines", 60, 100).max(1))
                .await?;
            format!("The server is {state}.\n\n{}", lines.join("\n"))
        }
        "send_command" => {
            let cmd = text(input, "command")?.trim().trim_start_matches('/');
            let (_, before) = api.console(server, 100).await?;
            api.json(
                Method::POST,
                &format!("{base}/command"),
                Some(json!({ "command": cmd })),
            )
            .await?;
            tokio::time::sleep(Duration::from_millis(1800)).await;
            let (_, after) = api.console(server, 100).await?;
            let new = new_lines(&before, &after);
            if new.is_empty() {
                "Sent. The console printed nothing.".into()
            } else {
                format!("Sent. The console printed:\n{}", new.join("\n"))
            }
        }
        "power" => api.power(server, text(input, "action")?).await?,
        "list_files" => {
            let dir = tidy(input["directory"].as_str().unwrap_or("/"));
            let list: Vec<String> = api
                .list(server, &dir)
                .await?
                .iter()
                .map(|f| {
                    let name = f["name"].as_str().unwrap_or("");
                    let at = f["modified_at"].as_str().unwrap_or("");
                    if f["is_file"] == false {
                        format!("{name}/")
                    } else {
                        format!("{name}  {} bytes  {}", f["size"], at)
                    }
                })
                .collect();
            if list.is_empty() {
                "The folder is empty.".into()
            } else {
                list.join("\n")
            }
        }
        "read_file" => {
            let t = api.read(server, &tidy(text(input, "path")?)).await?;
            let total = t.lines().count();
            let from = number(input, "offset", 1, usize::MAX).max(1);
            let limit = number(input, "limit", 1000, 2000).max(1);
            let part: Vec<&str> = t.lines().skip(from - 1).take(limit).collect();
            let end = from - 1 + part.len();
            if t.is_empty() {
                "The file is empty.".into()
            } else if part.is_empty() {
                return Err(format!("The file has only {total} lines."));
            } else if from == 1 && end == total {
                t
            } else {
                format!("[Lines {from} to {end} of {total}]\n{}", part.join("\n"))
            }
        }
        "search_files" => {
            api.search(
                server,
                input["directory"].as_str().unwrap_or("/"),
                text(input, "query")?,
            )
            .await?
        }
        "edit_file" => {
            let path = tidy(text(input, "path")?);
            let (old, new) = (text(input, "old_text")?, text(input, "new_text")?);
            let t = api.read(server, &path).await?;
            let t = replace(&t, old, new, input["replace_all"] == true)?;
            api.write(server, &path, &t).await?;
            format!("Saved {path}.")
        }
        "write_file" => {
            let path = tidy(text(input, "path")?);
            api.write(server, &path, text(input, "content")?).await?;
            format!("Saved {path}.")
        }
        "delete_files" => {
            let files: Vec<String> = paths(input)?
                .iter()
                .map(|p| p.trim_start_matches('/').to_string())
                .collect();
            api.json(
                Method::POST,
                &format!("{base}/files/delete"),
                Some(json!({ "root": "/", "files": files })),
            )
            .await?;
            "Deleted.".into()
        }
        "panel_api" => {
            let (method, path, query) = api_parts(input)?;
            let body = match &input["body"] {
                Value::Null => vec![],
                b => b.to_string().into_bytes(),
            };
            let b = api
                .send(method, &path, &query, "application/json", body)
                .await?;
            if b.is_empty() {
                "Done.".into()
            } else {
                String::from_utf8_lossy(&b).into_owned()
            }
        }
        _ => return Err("There is no such tool.".into()),
    };
    Ok(trim_output(&out))
}

fn replace(t: &str, old: &str, new: &str, all: bool) -> Result<String, String> {
    // Models write \n; the file may have been made on Windows.
    let crlf = t.contains("\r\n") && !old.contains('\r');
    let fix = |s: &str| {
        if crlf {
            s.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            s.to_string()
        }
    };
    let (old, new) = (fix(old), fix(new));
    match t.matches(old.as_str()).count() {
        0 => Err("old_text isn't in the file. Read the file again and copy it exactly.".into()),
        n if n > 1 && !all => Err(format!(
            "old_text is in the file {n} times. Add more of the text around it, or set replace_all."
        )),
        _ => Ok(t.replace(&old, &new)),
    }
}

/// What `after` has that `before` didn't, both being the end of one log.
fn new_lines<'a>(before: &[String], after: &'a [String]) -> &'a [String] {
    if before.is_empty() {
        return after;
    }
    for skip in 0..after.len() {
        // The largest overlap: the end of `before` is the start of `after`.
        let have = after.len() - skip;
        if have <= before.len() && before[before.len() - have..] == after[..have] {
            return &after[have..];
        }
    }
    after
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(method: &str, path: &str) -> Result<Plan, String> {
        plan(
            "panel_api",
            &json!({ "method": method, "path": path }),
            None,
        )
    }

    #[test]
    fn levels() {
        use Level::*;
        assert_eq!(gate(Look, Risk::Read), None);
        assert_eq!(gate(Look, Risk::Change), Some(false));
        assert_eq!(gate(Ask, Risk::Change), Some(true));
        assert_eq!(gate(Edit, Risk::Change), None);
        assert_eq!(gate(Edit, Risk::Danger), Some(true));
        assert_eq!(gate(Full, Risk::Danger), None);
    }

    #[test]
    fn out_of_reach() {
        for (m, p) in [
            ("GET", "/api/client/account"),
            ("POST", "/api/client/account/api-keys"),
            ("PUT", "/api/client/account/password"),
            ("GET", "/api/client/servers/abc/websocket"),
            ("GET", "/api/client/servers/abc/files/download"),
            ("GET", "/api/client/servers/abc/files/upload"),
            ("GET", "/api/client/servers/abc/backups/x/download"),
            ("GET", "/api/client/assistant"),
            ("PATCH", "/api/application/assistant"),
            ("PATCH", "/api/application/extensions/assistant"),
            ("GET", "/api/application/settings"),
            ("POST", "/api/application/api-keys"),
            ("GET", "/api/application/nodes/1/configuration"),
            ("POST", "/api/application/nodes/1/reset-token"),
            ("POST", "/api/application/update"),
            ("GET", "/api/remote/servers"),
            ("GET", "/auth/login"),
            // Ways to make the check and the router disagree.
            ("GET", "/api/client/servers/abc/../../account"),
            ("GET", "/api/client/servers/abc/%2e%2e/x"),
            ("GET", "/api/client/servers/abc//websocket"),
            ("GET", "/api/client/servers/abc/files%2Fdownload"),
            ("GET", "/api/client/servers/abc/web socket"),
            ("GET", "api/client"),
            ("GET", "https://example.com/api/client"),
            ("TRACE", "/api/client"),
        ] {
            assert!(api(m, p).is_err(), "{m} {p}");
        }
    }

    #[test]
    fn risks() {
        let s = "/api/client/servers/1a2b3c4d";
        for (m, p, g, r) in [
            ("GET", "/backups", Group::Backups, Risk::Read),
            ("POST", "/backups", Group::Backups, Risk::Change),
            ("POST", "/backups/u/restore", Group::Backups, Risk::Danger),
            ("DELETE", "/backups/u", Group::Backups, Risk::Danger),
            ("POST", "/files/delete", Group::Files, Risk::Danger),
            ("POST", "/files/trash", Group::Files, Risk::Change),
            ("POST", "/files/trash/restore", Group::Files, Risk::Change),
            ("POST", "/files/trash/delete", Group::Files, Risk::Danger),
            ("PUT", "/files/rename", Group::Files, Risk::Change),
            ("POST", "/users", Group::Users, Risk::Danger),
            ("POST", "/settings/reinstall", Group::Settings, Risk::Danger),
            ("PUT", "/startup/variable", Group::Startup, Risk::Change),
            ("PUT", "/startup/command", Group::Startup, Risk::Danger),
            ("DELETE", "/schedules/1", Group::Schedules, Risk::Danger),
            (
                "POST",
                "/extensions/content/install",
                Group::Extensions,
                Risk::Change,
            ),
            (
                "POST",
                "/extensions/versions",
                Group::Extensions,
                Risk::Danger,
            ),
        ] {
            let got = api(m, &format!("{s}{p}")).unwrap();
            assert_eq!((got.group, got.risk), (g, r), "{m} {p}");
            assert_eq!(got.server.as_deref(), Some("1a2b3c4d"));
        }
        assert_eq!(
            api("GET", "/api/application/nodes").unwrap().risk,
            Risk::Read
        );
        let a = api("PATCH", "/api/application/users/1").unwrap();
        assert_eq!((a.group, a.risk), (Group::Admin, Risk::Danger));
        // Passwords don't count as just looking.
        for p in [
            "/databases?include=password",
            "/databases?include=x,Password",
        ] {
            assert_eq!(api("GET", &format!("{s}{p}")).unwrap().risk, Risk::Change);
            let admin = api("GET", &format!("/api/application/servers/1{p}")).unwrap();
            assert_eq!((admin.group, admin.risk), (Group::Admin, Risk::Change));
        }
        let kill =
            json!({ "method": "POST", "path": format!("{s}/power"), "body": { "signal": "kill" } });
        assert_eq!(plan("panel_api", &kill, None).unwrap().risk, Risk::Danger);
    }

    #[test]
    fn plans() {
        let p = plan("power", &json!({ "action": "stop" }), Some("aaaa")).unwrap();
        assert_eq!((p.server.as_deref(), p.risk), (Some("aaaa"), Risk::Change));
        assert_eq!(
            plan(
                "power",
                &json!({ "action": "stop", "server": "bbbb" }),
                Some("aaaa")
            )
            .unwrap()
            .server
            .as_deref(),
            Some("bbbb")
        );
        assert!(plan("power", &json!({ "action": "stop" }), None).is_err());
        assert!(plan(
            "power",
            &json!({ "action": "stop", "server": "a/../b" }),
            None
        )
        .is_err());
        assert!(plan("rm", &json!({}), Some("a")).is_err());
        assert!(plan("write_file", &json!({ "path": "/a" }), Some("a")).is_err());
        for bad in ["/", "", ".", "/./", "/plugins/..", "../x"] {
            assert!(
                plan("delete_files", &json!({ "paths": ["/ok", bad] }), Some("a")).is_err(),
                "{bad}"
            );
        }
        assert_eq!(
            plan(
                "delete_files",
                &json!({ "paths": ["logs/a.log"] }),
                Some("a")
            )
            .unwrap()
            .title,
            "Delete /logs/a.log"
        );
    }

    #[test]
    fn every_tool_is_understood() {
        let all = json!({ "command": "x", "action": "start", "path": "/a", "query": "q", "old_text": "a", "new_text": "b", "content": "c", "paths": ["/a"], "method": "GET" });
        for s in SPECS.iter() {
            let mut input = all.clone();
            if s.name == "panel_api" {
                input["path"] = json!("/api/client");
                input["query"] = json!({});
            }
            assert!(plan(s.name, &input, Some("abc")).is_ok(), "{}", s.name);
        }
    }

    #[test]
    fn edits() {
        assert_eq!(
            replace("a=1\nb=2", "a=1", "a=3", false).unwrap(),
            "a=3\nb=2"
        );
        assert!(replace("x x", "x", "y", false).is_err());
        assert_eq!(replace("x x", "x", "y", true).unwrap(), "y y");
        assert!(replace("x", "z", "y", false).is_err());
        assert_eq!(
            replace("a\r\nb\r\nc", "a\nb", "a\nB", false).unwrap(),
            "a\r\nB\r\nc"
        );
    }

    #[test]
    fn console_diff() {
        let v = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(new_lines(&v("a b c"), &v("a b c d e")), v("d e"));
        assert_eq!(new_lines(&v("a b c"), &v("b c d")), v("d"));
        assert_eq!(new_lines(&v("a b"), &v("a b")).len(), 0);
        assert_eq!(new_lines(&v("a b"), &v("x y")), v("x y"));
        assert_eq!(plain("\x1b[32mhi\x1b[0m\r"), "hi");
    }

    #[test]
    fn long_output_keeps_both_ends() {
        let s = format!("start{}end", "é".repeat(MAX_OUTPUT * 2));
        let t = trim_output(&s);
        assert!(t.starts_with("start") && t.ends_with("end") && t.contains("left out"));
    }
}
