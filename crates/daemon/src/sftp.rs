//! Built-in SFTP server. Usernames are `{panel user}.{server short id}` and are validated
//! against the panel (`POST /api/remote/sftp/auth`); sessions are jailed to the server root.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use regex::Regex;
use russh::keys::PrivateKey;
use russh::server::{Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status,
    StatusCode, Version,
};
use russh_sftp::server::StatusReply;
use serde_json::{json, Map, Value};

use crate::activity;
use crate::filesystem::{clean_abs, FileInfo, Filesystem, FsError};
use crate::remote::SftpAuthRequest;
use crate::server::manager::Manager;
use crate::server::Server;

const PERM_READ: &str = "file.read";
const PERM_READ_CONTENT: &str = "file.read-content";
const PERM_CREATE: &str = "file.create";
const PERM_UPDATE: &str = "file.update";
const PERM_DELETE: &str = "file.delete";
const MAX_OPEN_FILES: usize = 64;

fn username_regex() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?i)(.+)\.([a-z0-9]{8})$").unwrap())
}

pub fn host_key_path(data_dir: &str) -> std::path::PathBuf {
    std::path::Path::new(data_dir).join(".sftp/id_ed25519")
}

/// Loads the Wings host key (PKCS#8 PEM ed25519) or generates one in the same format.
pub fn load_or_create_host_key(data_dir: &str) -> anyhow::Result<PrivateKey> {
    let p = host_key_path(data_dir);
    if !p.exists() {
        let seed: [u8; 32] = rand::random();
        let key = PrivateKey::from(russh::keys::ssh_key::private::Ed25519Keypair::from_seed(
            &seed,
        ));
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
            crate::config::set_mode(dir, 0o700);
        }
        let mut pem = Vec::new();
        russh::keys::encode_pkcs8_pem(&key, &mut pem)?;
        std::fs::write(&p, pem)?;
        crate::config::set_mode(&p, 0o600);
    }
    let raw = std::fs::read_to_string(&p)?;
    Ok(russh::keys::decode_secret_key(&raw, None)?)
}

pub fn authorized_key(k: &russh::keys::PublicKey) -> String {
    let s = k.to_openssh().unwrap_or_default();
    let mut parts = s.split_whitespace();
    format!(
        "{} {}\n",
        parts.next().unwrap_or(""),
        parts.next().unwrap_or("")
    )
}

#[derive(Clone)]
pub struct SftpServer {
    manager: Arc<Manager>,
}

impl SftpServer {
    pub async fn run(manager: Arc<Manager>) -> anyhow::Result<()> {
        let cfg = manager.app.config.get();
        let key = load_or_create_host_key(&cfg.system.data)?;
        let public = authorized_key(key.public_key());
        let listen = format!(
            "{}:{}",
            cfg.system.sftp.bind_address, cfg.system.sftp.bind_port
        );
        let mut config = russh::server::Config::default();
        config.auth_rejection_time = Duration::from_secs(1);
        config.auth_rejection_time_initial = Some(Duration::from_secs(0));
        config.keys = vec![key];
        config.max_auth_attempts = 6;
        config.inactivity_timeout = None;
        config.keepalive_interval = Some(Duration::from_secs(60));
        tracing::info!(listen = %listen, public_key = %public.trim(), "sftp server listening for connections");
        let mut srv = SftpServer { manager };
        srv.run_on_address(Arc::new(config), listen.as_str())
            .await?;
        Ok(())
    }
}

impl russh::server::Server for SftpServer {
    type Handler = SshSession;

    fn new_client(&mut self, addr: Option<SocketAddr>) -> SshSession {
        SshSession {
            manager: self.manager.clone(),
            addr: addr.map(|a| a.to_string()).unwrap_or_default(),
            auth: None,
            channels: HashMap::new(),
        }
    }
}

#[derive(Clone)]
struct AuthInfo {
    server: String,
    user: String,
    permissions: Vec<String>,
}

pub struct SshSession {
    manager: Arc<Manager>,
    addr: String,
    auth: Option<AuthInfo>,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

impl SshSession {
    async fn credentials(&mut self, user: &str, kind: &str, pass: String) -> Auth {
        if !username_regex().is_match(user) {
            tracing::warn!(subsystem = "sftp", username = user, ip = %self.addr, "failed to validate user credentials (invalid format)");
            return Auth::reject();
        }
        let req = SftpAuthRequest {
            kind: kind.into(),
            username: user.into(),
            password: pass,
            ip: self.addr.clone(),
            session_id: String::new(),
            client_version: String::new(),
        };
        match self
            .manager
            .app
            .client
            .validate_sftp_credentials(&req)
            .await
        {
            Ok(r) => {
                tracing::debug!(subsystem = "sftp", username = user, server = %r.server, "credentials validated and matched to server instance");
                self.auth = Some(AuthInfo {
                    server: r.server,
                    user: r.user,
                    permissions: r.permissions,
                });
                Auth::Accept
            }
            Err(e) => {
                if e.status().map(|s| (400..500).contains(&s)).unwrap_or(false) {
                    tracing::warn!(subsystem = "sftp", username = user, ip = %self.addr, "failed to validate user credentials (invalid username or password)");
                } else {
                    tracing::error!(subsystem = "sftp", username = user, error = %e, "encountered an error while trying to validate user credentials");
                }
                Auth::reject()
            }
        }
    }
}

impl russh::server::Handler for SshSession {
    type Error = anyhow::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(self
            .credentials(user, "password", password.to_string())
            .await)
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: russh::server::VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let k = authorized_key(key.public_key);
        Ok(self.credentials(user, "public_key", k).await)
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let exists = self
            .auth
            .as_ref()
            .map(|a| self.manager.get(&a.server).is_some())
            .unwrap_or(false);
        if !exists {
            reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        }
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn channel_eof(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.close(channel)?;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel_id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let (Some(auth), Some(channel)) = (self.auth.clone(), self.channels.remove(&channel_id))
        else {
            session.channel_failure(channel_id)?;
            return Ok(());
        };
        let Some(server) = self.manager.get(&auth.server) else {
            session.channel_failure(channel_id)?;
            return Ok(());
        };
        if name != "sftp" {
            session.channel_failure(channel_id)?;
            return Ok(());
        }
        session.channel_success(channel_id)?;
        let ctx = server.sftp.context(&auth.user);
        let handle = session.handle();
        let ro = self.manager.app.config.get().system.sftp.read_only;
        let handler = SftpHandler {
            fs: server.fs.clone(),
            server: server.clone(),
            perms: auth.permissions.clone(),
            user: auth.user.clone(),
            ip: self.addr.clone(),
            ro,
            handles: HashMap::new(),
            next: AtomicU64::new(1),
            ctx: ctx.clone(),
        };
        tokio::spawn(async move {
            ctx.cancelled().await;
            tracing::info!(server = %server.id(), user = %auth.user, "sftp: terminating active session");
            let _ = handle
                .disconnect(
                    russh::Disconnect::ByApplication,
                    "session terminated".into(),
                    "en".into(),
                )
                .await;
        });
        russh_sftp::server::run(channel.into_stream(), handler).await;
        Ok(())
    }
}

enum OpenHandle {
    File {
        file: std::fs::File,
        path: String,
        writable: bool,
    },
    Dir {
        entries: Vec<File>,
        sent: bool,
    },
}

pub struct SftpHandler {
    fs: Arc<Filesystem>,
    server: Arc<Server>,
    perms: Vec<String>,
    user: String,
    ip: String,
    ro: bool,
    handles: HashMap<String, OpenHandle>,
    next: AtomicU64,
    ctx: tokio_util::sync::CancellationToken,
}

fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".into(),
        language_tag: "en-US".into(),
    }
}

fn path_str(p: &SftpString) -> String {
    clean_abs(p)
}

fn map_err(e: FsError) -> StatusReply {
    match e {
        FsError::NotExist => StatusCode::NoSuchFile.into(),
        FsError::Denylist(_) | FsError::PathResolution(_) => StatusCode::PermissionDenied.into(),
        FsError::DiskSpace => StatusCode::Failure.with_message("Quota exceeded"),
        _ => StatusCode::Failure.into(),
    }
}

pub fn attrs_from(info: &FileInfo) -> FileAttributes {
    FileAttributes {
        size: Some(info.size.max(0) as u64),
        uid: Some(0),
        user: None,
        gid: Some(0),
        group: None,
        permissions: Some(info.mode),
        atime: Some(info.mtime.0.max(0) as u32),
        mtime: Some(info.mtime.0.max(0) as u32),
    }
}

impl SftpHandler {
    fn can(&self, perm: &str) -> bool {
        if self.server.is_suspended() || self.server.is_protected() {
            return false;
        }
        self.perms.iter().any(|p| p == perm || p == "*")
    }

    fn denied(&self, p: &str) -> bool {
        self.fs.is_ignored(&[p]).is_err()
    }

    fn check_alive(&self) -> Result<(), StatusReply> {
        if self.ctx.is_cancelled() {
            return Err(StatusCode::ConnectionLost.into());
        }
        Ok(())
    }

    fn log(&self, event: &str, files: Value) {
        let mut meta = Map::new();
        meta.insert("files".into(), files);
        self.server
            .new_activity(Some(&self.user), &self.ip, event, meta);
    }

    fn new_handle(&mut self, h: OpenHandle) -> Result<String, StatusReply> {
        if self.handles.len() >= MAX_OPEN_FILES {
            return Err(StatusCode::Failure.into());
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed).to_string();
        self.handles.insert(id.clone(), h);
        Ok(id)
    }

    fn setstat_mode(attrs: &FileAttributes) -> Result<u32, StatusReply> {
        let Some(perm) = attrs.permissions else {
            return Err(StatusCode::BadMessage.into());
        };
        let mut mode = perm & 0o777;
        if mode == 0 {
            mode = 0o644;
        }
        if perm & 0o170000 == 0o040000 {
            mode = 0o755;
        }
        Ok(mode)
    }
}

impl russh_sftp::server::Handler for SftpHandler {
    type Error = StatusReply;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported.into()
    }

    async fn init(
        &mut self,
        _version: u32,
        _ext: HashMap<String, String>,
    ) -> Result<Version, Self::Error> {
        Ok(Version::new())
    }

    async fn open(
        &mut self,
        id: u32,
        filename: SftpString,
        pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        self.check_alive()?;
        let p = path_str(&filename);
        let write = pflags.intersects(
            OpenFlags::WRITE | OpenFlags::APPEND | OpenFlags::CREATE | OpenFlags::TRUNCATE,
        );
        if write {
            if self.ro {
                return Err(StatusCode::OpUnsupported.into());
            }
            if self.denied(&p) {
                return Err(StatusCode::PermissionDenied.into());
            }
            let fs = self.fs.clone();
            let has_space = tokio::task::spawn_blocking(move || fs.has_space_available(false))
                .await
                .unwrap_or(true);
            if !has_space {
                return Err(StatusCode::Failure.with_message("Quota exceeded"));
            }
            let exists = match self.fs.stat(&p) {
                Ok(_) => true,
                Err(FsError::NotExist) => false,
                Err(e) => {
                    tracing::error!(source = %p, error = %e, "error while getting file reader");
                    return Err(StatusCode::Failure.into());
                }
            };
            let perm = if exists { PERM_UPDATE } else { PERM_CREATE };
            if !self.can(perm) {
                return Err(StatusCode::PermissionDenied.into());
            }
            let file = self.fs.touch(&p).map_err(map_err)?;
            let prev = file.metadata().map(|m| m.len() as i64).unwrap_or(0);
            file.set_len(0)
                .map_err(|_| StatusReply::from(StatusCode::Failure))?;
            self.fs.adjust_usage(-prev);
            let _ = self.fs.chown(&p);
            let event = if exists {
                activity::SFTP_WRITE
            } else {
                activity::SFTP_CREATE
            };
            self.log(event, json!([p]));
            let h = self.new_handle(OpenHandle::File {
                file,
                path: p,
                writable: true,
            })?;
            return Ok(Handle {
                id,
                handle: h.into(),
            });
        }
        if !self.can(PERM_READ_CONTENT) || self.denied(&p) {
            return Err(StatusCode::PermissionDenied.into());
        }
        let (file, st) = self.fs.file(&p).map_err(map_err)?;
        if st.info.is_dir() {
            return Err(StatusCode::Failure.into());
        }
        let h = self.new_handle(OpenHandle::File {
            file,
            path: p,
            writable: false,
        })?;
        Ok(Handle {
            id,
            handle: h.into(),
        })
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        if let Some(OpenHandle::File {
            path,
            writable: true,
            ..
        }) = self.handles.remove(&key)
        {
            let _ = self.fs.chown(&path);
        }
        Ok(ok(id))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        self.check_alive()?;
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        let Some(OpenHandle::File { file, .. }) = self.handles.get(&key) else {
            return Err(StatusCode::Failure.into());
        };
        let mut buf = vec![0u8; len.min(256 * 1024) as usize];
        let n = file
            .read_at(&mut buf, offset)
            .map_err(|_| StatusReply::from(StatusCode::Failure))?;
        if n == 0 {
            return Err(StatusCode::Eof.into());
        }
        buf.truncate(n);
        Ok(Data { id, data: buf })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        self.check_alive()?;
        if self.server.is_protected() {
            return Err(StatusCode::PermissionDenied.into());
        }
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        let Some(OpenHandle::File {
            file,
            writable: true,
            ..
        }) = self.handles.get(&key)
        else {
            return Err(StatusCode::PermissionDenied.into());
        };
        let current = file.metadata().map(|m| m.len()).unwrap_or(0);
        let end = offset + data.len() as u64;
        let growth = end.saturating_sub(current) as i64;
        if growth > 0 && !self.fs.can_fit(growth) {
            return Err(StatusCode::Failure.with_message("Quota exceeded"));
        }
        file.write_all_at(&data, offset)
            .map_err(|_| StatusReply::from(StatusCode::Failure))?;
        if growth > 0 {
            self.fs.adjust_usage(growth);
        }
        Ok(ok(id))
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        self.stat(id, path).await
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        self.check_alive()?;
        if !self.can(PERM_READ) {
            return Err(StatusCode::PermissionDenied.into());
        }
        let p = path_str(&path);
        let st = self.fs.stat(&p).map_err(map_err)?;
        Ok(Attrs {
            id,
            attrs: attrs_from(&st.info),
        })
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        match self.handles.get(&key) {
            Some(OpenHandle::File { file, path, .. }) => {
                let st =
                    rustix::fs::fstat(file).map_err(|_| StatusReply::from(StatusCode::Failure))?;
                Ok(Attrs {
                    id,
                    attrs: attrs_from(&FileInfo::from_stat(path, &st)),
                })
            }
            _ => Err(StatusCode::Failure.into()),
        }
    }

    async fn setstat(
        &mut self,
        id: u32,
        path: SftpString,
        attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        self.check_alive()?;
        if self.ro {
            return Err(StatusCode::OpUnsupported.into());
        }
        let p = path_str(&path);
        if self.denied(&p) {
            return Err(StatusCode::PermissionDenied.into());
        }
        if !self.can(PERM_UPDATE) {
            return Err(StatusCode::PermissionDenied.into());
        }
        // Clients often send size/time only setstat calls after uploads; accept those.
        if attrs.permissions.is_none() {
            return Ok(ok(id));
        }
        let mode = Self::setstat_mode(&attrs)?;
        self.fs.chmod(&p, mode).map_err(map_err)?;
        let _ = self.fs.chown(&p);
        Ok(ok(id))
    }

    async fn fsetstat(
        &mut self,
        id: u32,
        handle: SftpHandle,
        attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        let path = match self.handles.get(&key) {
            Some(OpenHandle::File { path, .. }) => path.clone(),
            _ => return Err(StatusCode::Failure.into()),
        };
        self.setstat(id, path, attrs).await
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
        self.check_alive()?;
        if !self.can(PERM_READ) {
            return Err(StatusCode::PermissionDenied.into());
        }
        let p = path_str(&path);
        let infos = self.fs.read_dir_info(&p).map_err(|e| {
            tracing::error!(source = %p, error = %e, "error while listing directory");
            map_err(e)
        })?;
        let mut entries = Vec::new();
        for info in infos {
            let mut child = format!("{}/{}", p.trim_end_matches('/'), info.name);
            if info.is_dir() {
                child.push('/');
            }
            if self.denied(&child) {
                continue;
            }
            entries.push(File::new(info.name.clone(), attrs_from(&info)));
        }
        let h = self.new_handle(OpenHandle::Dir {
            entries,
            sent: false,
        })?;
        Ok(Handle {
            id,
            handle: h.into(),
        })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        match self.handles.get_mut(&key) {
            Some(OpenHandle::Dir { entries, sent }) if !*sent => {
                *sent = true;
                Ok(Name {
                    id,
                    files: std::mem::take(entries),
                })
            }
            Some(OpenHandle::Dir { .. }) => Err(StatusCode::Eof.into()),
            _ => Err(StatusCode::Failure.into()),
        }
    }

    async fn remove(&mut self, id: u32, filename: SftpString) -> Result<Status, Self::Error> {
        self.check_alive()?;
        if self.ro {
            return Err(StatusCode::OpUnsupported.into());
        }
        let p = path_str(&filename);
        if self.denied(&p) || !self.can(PERM_DELETE) {
            return Err(StatusCode::PermissionDenied.into());
        }
        self.fs.delete(&p).map_err(map_err)?;
        self.log(activity::SFTP_DELETE, json!([p]));
        Ok(ok(id))
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: SftpString,
        _attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        self.check_alive()?;
        if self.ro {
            return Err(StatusCode::OpUnsupported.into());
        }
        let p = path_str(&path);
        if self.denied(&p) || !self.can(PERM_CREATE) {
            return Err(StatusCode::PermissionDenied.into());
        }
        self.fs.mkdir_all(&p).map_err(|e| {
            tracing::error!(source = %p, error = %e, "failed to create directory");
            StatusReply::from(StatusCode::Failure)
        })?;
        self.log(activity::SFTP_CREATE_DIRECTORY, json!([p]));
        let _ = self.fs.chown(&p);
        Ok(ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, Self::Error> {
        self.check_alive()?;
        if self.ro {
            return Err(StatusCode::OpUnsupported.into());
        }
        let p = path_str(&path);
        if self.denied(&p) || !self.can(PERM_DELETE) {
            return Err(StatusCode::PermissionDenied.into());
        }
        self.fs
            .delete(&p)
            .map_err(|_| StatusReply::from(StatusCode::Failure))?;
        self.log(activity::SFTP_DELETE, json!([p]));
        Ok(ok(id))
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, Self::Error> {
        let p = path_str(&path);
        Ok(Name {
            id,
            files: vec![File::dummy(p)],
        })
    }

    async fn rename(
        &mut self,
        id: u32,
        oldpath: SftpString,
        newpath: SftpString,
    ) -> Result<Status, Self::Error> {
        self.check_alive()?;
        if self.ro {
            return Err(StatusCode::OpUnsupported.into());
        }
        let (from, to) = (path_str(&oldpath), path_str(&newpath));
        if self.denied(&from) || self.denied(&to) || !self.can(PERM_UPDATE) {
            return Err(StatusCode::PermissionDenied.into());
        }
        self.fs.rename(&from, &to).map_err(|e| match e {
            FsError::NotExist => StatusReply::from(StatusCode::NoSuchFile),
            other => {
                tracing::error!(source = %from, target = %to, error = %other, "failed to rename file");
                StatusReply::from(StatusCode::Failure)
            }
        })?;
        self.log(activity::SFTP_RENAME, json!([{"from": from, "to": to}]));
        let _ = self.fs.chown(&to);
        Ok(ok(id))
    }

    async fn readlink(&mut self, id: u32, path: SftpString) -> Result<Name, Self::Error> {
        if !self.can(PERM_READ) {
            return Err(StatusCode::PermissionDenied.into());
        }
        let p = path_str(&path);
        let rel = crate::filesystem::clean_rel(&p);
        let target = self
            .fs
            .root()
            .read_link_contents(&rel)
            .map_err(|_| StatusReply::from(StatusCode::NoSuchFile))?;
        Ok(Name {
            id,
            files: vec![File::dummy(target.to_string_lossy().to_string())],
        })
    }

    async fn symlink(
        &mut self,
        id: u32,
        linkpath: SftpString,
        targetpath: SftpString,
    ) -> Result<Status, Self::Error> {
        self.check_alive()?;
        if self.ro {
            return Err(StatusCode::OpUnsupported.into());
        }
        let link = path_str(&linkpath);
        let target = targetpath.clone();
        if self.denied(&link) || self.denied(&clean_abs(&target)) || !self.can(PERM_CREATE) {
            return Err(StatusCode::PermissionDenied.into());
        }
        self.fs
            .symlink(&target, &link)
            .map_err(|_| StatusReply::from(StatusCode::Failure))?;
        Ok(ok(id))
    }
}
