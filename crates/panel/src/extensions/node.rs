//! A server's files through its node, with the same daemon calls the file
//! manager uses, so this works with stock Wings too.

use std::time::Duration;

use bytes::Bytes;
use futures::StreamExt;
use md5::Digest;
use reqwest::Method;
use serde_json::{json, Value};

use super::http::enc;
use super::sources::Hashes;
use crate::api::client::common::{Daemon, DaemonFailure, Srv};
use crate::error::{ApiError, ApiResult};
use crate::models::Node;
use crate::state::AppState;

/// Owns what it needs, so installs can keep running after the request ends.
#[derive(Clone)]
pub struct Files {
    pub state: AppState,
    node: Node,
    pub uuid: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub modified: String,
    pub is_file: bool,
}

const SLOW: Duration = Duration::from_secs(900);

impl Files {
    pub fn of(srv: &Srv) -> Self {
        Files {
            state: srv.state.clone(),
            node: srv.node.clone(),
            uuid: srv.server.uuid.clone(),
        }
    }

    fn daemon(&self) -> Daemon<'_> {
        Daemon {
            state: &self.state,
            node: &self.node,
        }
    }

    fn path(&self, tail: &str) -> String {
        format!("/api/servers/{}{tail}", self.uuid)
    }

    /// Entries of a folder, empty when it doesn't exist.
    pub async fn list(&self, dir: &str) -> ApiResult<Vec<Entry>> {
        let path = self.path(&format!("/files/list-directory?directory={}", enc(dir)));
        let v = match self.daemon().call_raw(Method::GET, &path, None).await {
            Ok(v) => v,
            // Stock Wings answers 500 for a folder that isn't there.
            Err(f) if f.status == Some(404) || missing(&f) => return Ok(vec![]),
            Err(f) => return Err(f.into_api(true)),
        };
        Ok(v.as_array()
            .map(|a| {
                a.iter()
                    .map(|e| Entry {
                        name: e["name"].as_str().unwrap_or_default().into(),
                        size: e["size"].as_u64().unwrap_or(0),
                        modified: e["modified"].as_str().unwrap_or_default().into(),
                        is_file: e["file"].as_bool().unwrap_or(false),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn open(&self, file: &str, timeout: Duration) -> ApiResult<Option<reqwest::Response>> {
        let d = self.daemon();
        let rb = d
            .request(
                Method::GET,
                &self.path(&format!("/files/contents?file={}", enc(file))),
            )?
            .timeout(timeout);
        match d.send(rb).await {
            Ok(r) => Ok(Some(r)),
            Err(f) if f.status == Some(404) || missing(&f) => Ok(None),
            Err(f) => Err(f.into_api(true)),
        }
    }

    /// The first bytes of a file, None when it doesn't exist.
    pub async fn read_head(&self, file: &str, limit: usize) -> ApiResult<Option<Vec<u8>>> {
        let Some(resp) = self.open(file, Duration::from_secs(20)).await? else {
            return Ok(None);
        };
        let mut out = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            out.extend_from_slice(&chunk.map_err(|_| lost())?);
            if out.len() >= limit {
                out.truncate(limit);
                break;
            }
        }
        Ok(Some(out))
    }

    /// A small text file. Refuses to return half of a bigger one.
    pub async fn read_text(&self, file: &str) -> ApiResult<Option<String>> {
        const LIMIT: usize = 4 << 20;
        match self.read_head(file, LIMIT + 1).await? {
            None => Ok(None),
            Some(b) if b.len() > LIMIT => Err(ApiError::display(format!(
                "{file} is too large to open here."
            ))),
            Some(b) => Ok(Some(String::from_utf8_lossy(&b).into_owned())),
        }
    }

    pub async fn read_json(&self, file: &str) -> ApiResult<Option<Value>> {
        let Some(text) = self.read_text(file).await? else {
            return Ok(None);
        };
        if text.trim().is_empty() {
            return Ok(None);
        }
        serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map(Some)
            .map_err(|_| ApiError::display(format!("{file} isn't valid JSON.")))
    }

    pub async fn hash(&self, file: &str) -> ApiResult<Hashes> {
        let resp = self
            .open(file, SLOW)
            .await?
            .ok_or_else(|| ApiError::display(format!("{file} doesn't exist.")))?;
        let (mut s1, mut s256, mut s512, mut md) = (
            sha1::Sha1::new(),
            sha2::Sha256::new(),
            sha2::Sha512::new(),
            md5::Md5::new(),
        );
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| lost())?;
            s1.update(&chunk);
            s256.update(&chunk);
            s512.update(&chunk);
            md.update(&chunk);
        }
        Ok(Hashes {
            sha1: Some(hex::encode(s1.finalize())),
            sha256: Some(hex::encode(s256.finalize())),
            sha512: Some(hex::encode(s512.finalize())),
            md5: Some(hex::encode(md.finalize())),
        })
    }

    pub async fn write(&self, file: &str, body: impl Into<Bytes>) -> ApiResult<()> {
        let d = self.daemon();
        let rb = d
            .request(
                Method::POST,
                &self.path(&format!("/files/write?file={}", enc(file))),
            )?
            .timeout(SLOW)
            .body(body.into());
        d.send(rb).await.map_err(|f| f.into_api(true))?;
        Ok(())
    }

    /// Upload a file from the panel's disk without loading it into memory.
    pub async fn upload(&self, file: &str, from: &std::path::Path) -> ApiResult<()> {
        let io = |e: std::io::Error| ApiError::Internal(e.into());
        let f = tokio::fs::File::open(from).await.map_err(io)?;
        let len = f.metadata().await.map_err(io)?.len();
        let d = self.daemon();
        let rb = d
            .request(
                Method::POST,
                &self.path(&format!("/files/write?file={}", enc(file))),
            )?
            .timeout(SLOW)
            .header("Content-Length", len)
            .body(f);
        d.send(rb).await.map_err(|f| f.into_api(true))?;
        Ok(())
    }

    /// Remote download by the node, waiting for it to finish. A node runs at most
    /// three per server, so wait for a free place when the user has some running.
    pub async fn pull(&self, url: &str, dir: &str, name: &str) -> ApiResult<()> {
        let body = json!({ "url": url, "root": dir, "file_name": name, "foreground": true });
        let d = self.daemon();
        for attempt in 0.. {
            let rb = d
                .request(Method::POST, &self.path("/files/pull"))?
                .timeout(SLOW)
                .body(body.to_string());
            let Err(f) = d.send(rb).await else {
                return Ok(());
            };
            let msg = f.body["error"].as_str().unwrap_or_default().to_string();
            if msg.contains("simultaneous") && attempt < 100 {
                tokio::time::sleep(Duration::from_secs(3)).await;
                continue;
            }
            if msg.contains("not currently enabled") {
                return Err(ApiError::display(
                    "Remote downloads are turned off on this node (api.disable_remote_download).",
                ));
            }
            return Err(f.into_api(true));
        }
        unreachable!()
    }

    /// Delete paths relative to the server's folder. They have to exist.
    pub async fn delete(&self, files: &[String]) -> ApiResult<()> {
        if files.is_empty() {
            return Ok(());
        }
        self.slow_call(
            Method::POST,
            "/files/delete",
            json!({ "root": "/", "files": files }),
        )
        .await
    }

    async fn exists(&self, file: &str) -> ApiResult<bool> {
        let (dir, name) = file.rsplit_once('/').unwrap_or(("/", file));
        Ok(self.list(dir).await?.iter().any(|e| e.name == name))
    }

    /// Like `delete`, but they can be brought back for a week where the node has a trash.
    /// Whether all of them can.
    pub async fn discard(&self, files: &[String]) -> ApiResult<bool> {
        if files.is_empty() {
            return Ok(true);
        }
        let d = self.daemon();
        let rb = d
            .request(Method::POST, &self.path("/files/trash"))?
            .timeout(SLOW)
            .body(json!({ "root": "/", "files": files }).to_string());
        match d.send(rb).await {
            Ok(_) => Ok(true),
            // Nothing to bring them back from there: what is left goes for good.
            Err(f) if f.status.is_some() => {
                let mut left = vec![];
                for file in files {
                    if self.exists(file).await? {
                        left.push(file.clone());
                    }
                }
                self.delete(&left).await?;
                Ok(false)
            }
            Err(f) => Err(f.into_api(true)),
        }
    }

    pub async fn rename(&self, files: &[(String, String)]) -> ApiResult<()> {
        if files.is_empty() {
            return Ok(());
        }
        let files: Vec<Value> = files
            .iter()
            .map(|(from, to)| json!({ "from": from, "to": to }))
            .collect();
        self.slow_call(
            Method::PUT,
            "/files/rename",
            json!({ "root": "/", "files": files }),
        )
        .await
    }

    pub async fn chmod(&self, file: &str, mode: &str) -> ApiResult<()> {
        self.slow_call(
            Method::POST,
            "/files/chmod",
            json!({ "root": "/", "files": [{ "file": file, "mode": mode }] }),
        )
        .await
    }

    pub async fn decompress(&self, file: &str) -> ApiResult<()> {
        self.slow_call(
            Method::POST,
            "/files/decompress",
            json!({ "root": "/", "file": file }),
        )
        .await
    }

    async fn slow_call(&self, method: Method, path: &str, body: Value) -> ApiResult<()> {
        let d = self.daemon();
        let rb = d
            .request(method, &self.path(path))?
            .timeout(SLOW)
            .body(body.to_string());
        d.send(rb).await.map_err(|f| f.into_api(true))?;
        Ok(())
    }

    pub async fn command(&self, commands: &[String]) -> ApiResult<()> {
        self.daemon()
            .call(
                Method::POST,
                &self.path("/commands"),
                Some(&json!({ "commands": commands })),
            )
            .await?;
        Ok(())
    }

    /// offline, starting, running or stopping
    pub async fn power_state(&self) -> ApiResult<String> {
        let v = self
            .daemon()
            .call(Method::GET, &self.path(""), None)
            .await?;
        Ok(v["state"].as_str().unwrap_or("offline").to_string())
    }

    /// Download `url` next to its destination, check it, then swap it in. The old
    /// file stays until the new one is complete, and a running server keeps the
    /// one it has open.
    pub async fn install(
        &self,
        url: &str,
        want: &Hashes,
        dir: &str,
        name: &str,
        replaces: Option<&str>,
    ) -> ApiResult<()> {
        let tmp = format!(".{name}.ribbon-part");
        let dir = dir.trim_matches('/');
        let at = |n: &str| {
            if dir.is_empty() {
                n.to_string()
            } else {
                format!("{dir}/{n}")
            }
        };
        let done = async {
            self.pull(url, &format!("/{dir}"), &tmp).await?;
            self.verify(&at(&tmp), want, name).await
        }
        .await;
        let existing = self.list(&format!("/{dir}")).await?;
        let has = |n: &str| existing.iter().any(|e| e.name == n);
        if let Err(e) = done {
            if has(&tmp) {
                let _ = self.delete(&[at(&tmp)]).await;
            }
            return Err(e);
        }
        let mut old: Vec<String> = vec![];
        if has(name) {
            old.push(at(name));
        }
        if let Some(r) = replaces.filter(|r| *r != name && has(r)) {
            old.push(at(r));
        }
        self.delete(&old).await?;
        self.rename(&[(at(&tmp), at(name))]).await
    }

    /// Compare a file on the node with the hashes its source gives.
    pub async fn verify(&self, file: &str, want: &Hashes, name: &str) -> ApiResult<()> {
        if !has_any(want) {
            return Ok(());
        }
        let got = self.hash(file).await?;
        if matches(want, &got) {
            Ok(())
        } else {
            Err(ApiError::display(format!(
                "{name} arrived damaged: its checksum doesn't match. Nothing was changed, try again."
            )))
        }
    }
}

fn missing(f: &DaemonFailure) -> bool {
    f.body["error"]
        .as_str()
        .is_some_and(|e| e.contains("does not exist") || e.contains("not found"))
}

fn lost() -> ApiError {
    ApiError::daemon("The connection to the node was lost.")
}

fn has_any(h: &Hashes) -> bool {
    h.sha1.is_some() || h.sha256.is_some() || h.sha512.is_some() || h.md5.is_some()
}

fn matches(want: &Hashes, got: &Hashes) -> bool {
    let same = |w: &Option<String>, g: &Option<String>| match (w, g) {
        (Some(w), Some(g)) => w.eq_ignore_ascii_case(g),
        (Some(_), None) => false,
        (None, _) => true,
    };
    same(&want.sha1, &got.sha1)
        && same(&want.sha256, &got.sha256)
        && same(&want.sha512, &got.sha512)
        && same(&want.md5, &got.md5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_check() {
        let got = Hashes {
            sha1: Some("ab".into()),
            sha512: Some("cd".into()),
            ..Default::default()
        };
        let want = |sha1: &str, sha512: Option<&str>| Hashes {
            sha1: Some(sha1.into()),
            sha512: sha512.map(String::from),
            ..Default::default()
        };
        assert!(matches(&want("AB", None), &got));
        assert!(matches(&want("ab", Some("cd")), &got));
        assert!(!matches(&want("ab", Some("ce")), &got));
        assert!(!has_any(&Hashes::default()));
    }
}
