//! Jailed per-server filesystem. Every operation goes through a `cap_std::fs::Dir`
//! handle for the server root, so `..` traversal and symlinks pointing outside the
//! root are refused by the kernel (openat2 RESOLVE_BENEATH) or cap-std's checks.

pub mod archive;
pub mod ignore;
pub mod search;
mod size;
pub mod stat;
pub mod trash;

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};
use parking_lot::{Mutex, RwLock};
use rustix::fs::{AtFlags, Mode, OFlags};

pub use stat::{FileInfo, Stat};

#[derive(Debug, thiserror::Error)]
pub enum FsError {
    #[error("filesystem: does not exist")]
    NotExist,
    #[error("filesystem: cannot perform action: [{0}] is a directory")]
    IsDirectory(String),
    #[error("filesystem: not enough disk space")]
    DiskSpace,
    #[error("filesystem: unknown archive format")]
    UnknownArchive,
    #[error("filesystem: server path [{0}] resolves to a location outside the server root")]
    PathResolution(String),
    #[error("filesystem: file access prohibited: [{0}] is on the denylist")]
    Denylist(String),
    #[error("filesystem: destination already exists")]
    Exists,
    #[error("filesystem: not a directory")]
    NotDirectory,
    #[error("filesystem: file name too long")]
    NameTooLong,
    #[error("filesystem: cannot be kept in the trash")]
    NoTrash,
    #[error("filesystem: an error occurred: {0}")]
    Io(io::Error),
    #[error("{0}")]
    Other(String),
}

impl FsError {
    /// What to tell the person who asked; None for what only the node's log should say.
    pub fn message(&self) -> Option<&'static str> {
        Some(match self {
            Self::NotExist | Self::PathResolution(_) => {
                "The requested resources was not found on the system."
            }
            Self::Denylist(_) => "This file cannot be modified: present in egg denylist.",
            Self::IsDirectory(_) => "Cannot perform that action: file is a directory.",
            Self::DiskSpace => "There is not enough disk space available to perform that action.",
            Self::NameTooLong => "Cannot perform that action: file name is too long.",
            Self::NotDirectory => "The requested directory does not exist.",
            Self::NoTrash => {
                "This can't be kept in the trash on this node. It can only be deleted permanently."
            }
            _ => return None,
        })
    }
}

impl From<io::Error> for FsError {
    fn from(e: io::Error) -> Self {
        let msg = e.to_string();
        if msg.contains("outside of the filesystem") || msg.contains("escape") {
            return FsError::PathResolution(msg);
        }
        match e.raw_os_error() {
            Some(libc::ENOENT) => return FsError::NotExist,
            Some(libc::EEXIST) => return FsError::Exists,
            Some(libc::ENOTDIR) => return FsError::NotDirectory,
            Some(libc::EISDIR) => return FsError::IsDirectory(String::new()),
            Some(libc::ENAMETOOLONG) => return FsError::NameTooLong,
            Some(libc::EXDEV) | Some(libc::ELOOP) => return FsError::PathResolution(msg),
            Some(libc::EDQUOT) | Some(libc::ENOSPC) => return FsError::DiskSpace,
            _ => {}
        }
        match e.kind() {
            io::ErrorKind::NotFound => FsError::NotExist,
            io::ErrorKind::AlreadyExists => FsError::Exists,
            io::ErrorKind::PermissionDenied if msg.contains("outside") => {
                FsError::PathResolution(msg)
            }
            _ => FsError::Io(e),
        }
    }
}

impl From<rustix::io::Errno> for FsError {
    fn from(e: rustix::io::Errno) -> Self {
        FsError::from(io::Error::from(e))
    }
}

pub type FsResult<T> = Result<T, FsError>;

/// Lexically cleans a user supplied path into a path relative to the server root.
/// `..` can never climb above the root, matching Go's `filepath.Clean("/" + p)`.
pub fn clean_rel(p: &str) -> PathBuf {
    let mut parts: Vec<&str> = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(parts.join("/"))
    }
}

/// Returns the cleaned absolute ("/a/b") representation used for denylist checks.
pub fn clean_abs(p: &str) -> String {
    let rel = clean_rel(p);
    if rel == Path::new(".") {
        "/".into()
    } else {
        format!("/{}", rel.display())
    }
}

fn split_parent(rel: &Path) -> (PathBuf, String) {
    let parent = rel
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let name = rel
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| ".".into());
    (parent, name)
}

const COPY_PIECE: u64 = 16 * 1024 * 1024;

pub struct Filesystem {
    root_path: PathBuf,
    root: Dir,
    limit: AtomicI64,
    usage: AtomicI64,
    reserved: Mutex<i64>,
    last_lookup: Mutex<Option<Instant>>,
    lookup_lock: Mutex<()>,
    lookup_in_progress: AtomicBool,
    disk_check_interval: Duration,
    denylist: RwLock<ignore::Matcher>,
    uid: AtomicU32,
    gid: AtomicU32,
    chown_enabled: AtomicBool,
    trash_path: PathBuf,
    trash_size: AtomicI64,
    /// Held while entries come and go. Never take `reserved` while holding it.
    trash_lock: Mutex<()>,
}

impl Filesystem {
    pub fn new(
        root: impl Into<PathBuf>,
        limit_bytes: i64,
        denylist: &[String],
        disk_check_interval: i64,
        uid: u32,
        gid: u32,
    ) -> io::Result<Arc<Self>> {
        let root_path: PathBuf = root.into();
        std::fs::create_dir_all(&root_path)?;
        let dir = Dir::open_ambient_dir(&root_path, ambient_authority())?;
        Ok(Arc::new(Self {
            trash_path: trash::path_for(&root_path),
            trash_size: AtomicI64::new(0),
            trash_lock: Mutex::new(()),
            root_path,
            root: dir,
            limit: AtomicI64::new(limit_bytes),
            usage: AtomicI64::new(0),
            reserved: Mutex::new(0),
            last_lookup: Mutex::new(None),
            lookup_lock: Mutex::new(()),
            lookup_in_progress: AtomicBool::new(false),
            disk_check_interval: Duration::from_secs(disk_check_interval.max(0) as u64),
            denylist: RwLock::new(ignore::Matcher::new(denylist)),
            uid: AtomicU32::new(uid),
            gid: AtomicU32::new(gid),
            chown_enabled: AtomicBool::new(rustix::process::geteuid().is_root()),
        }))
    }

    pub fn path(&self) -> &Path {
        &self.root_path
    }

    pub fn root(&self) -> &Dir {
        &self.root
    }

    pub fn set_denylist(&self, denylist: &[String]) {
        *self.denylist.write() = ignore::Matcher::new(denylist);
    }

    // ---------------------------------------------------------------- quota

    pub fn max_disk(&self) -> i64 {
        self.limit.load(Ordering::Relaxed)
    }

    pub fn set_disk_limit(&self, bytes: i64) {
        self.limit.store(bytes, Ordering::Relaxed);
    }

    pub fn cached_usage(&self) -> i64 {
        self.usage.load(Ordering::Relaxed)
    }

    /// Whether `size` more bytes fit, after emptying the trash as far as needed.
    pub fn can_fit(&self, size: i64) -> bool {
        let limit = self.max_disk();
        limit <= 0 || self.cached_usage().saturating_add(size) <= limit || self.make_room(size)
    }

    /// Adds to the cached usage, never going below zero. Files the game writes
    /// itself aren't in the count until the next walk, so freeing one of them
    /// can subtract more than was counted: then the count is clamped and a new
    /// walk is due right away. Clamping only ever counts more, never less, so it
    /// can't let a write past the disk limit.
    fn add_usage(&self, delta: i64) -> i64 {
        let mut cur = self.usage.load(Ordering::Relaxed);
        loop {
            let want = cur.saturating_add(delta);
            let next = want.max(0);
            match self
                .usage
                .compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => {
                    if want < 0 {
                        self.mark_stale();
                    }
                    return next;
                }
                Err(actual) => cur = actual,
            }
        }
    }

    /// Adjusts the cached usage (used by writers outside this module, e.g. SFTP).
    pub fn adjust_usage(&self, delta: i64) -> i64 {
        self.add_usage(delta)
    }

    /// The next `disk_usage` walks the files again (after an install, a start,
    /// or when the count turned out to be behind).
    pub fn mark_stale(&self) {
        *self.last_lookup.lock() = None;
    }

    fn reserve(&self, size: i64) -> FsResult<()> {
        if size <= 0 {
            return Ok(());
        }
        let mut reserved = self.reserved.lock();
        if !self.can_fit(size) {
            return Err(FsError::DiskSpace);
        }
        self.add_usage(size);
        *reserved += size;
        Ok(())
    }

    fn release(&self, reserved_bytes: i64, used: i64) {
        let reserved_bytes = reserved_bytes.max(0);
        let mut reserved = self.reserved.lock();
        *reserved -= reserved_bytes;
        self.add_usage(used - reserved_bytes);
    }

    pub fn has_space_available(self: &Arc<Self>, allow_stale: bool) -> bool {
        let size = self.disk_usage(allow_stale);
        let limit = self.max_disk();
        limit == 0 || size <= limit || self.make_room(0)
    }

    pub fn has_space_err(self: &Arc<Self>, allow_stale: bool) -> FsResult<()> {
        if self.has_space_available(allow_stale) {
            Ok(())
        } else {
            Err(FsError::DiskSpace)
        }
    }

    /// Returns the current disk usage, refreshing it by walking the tree if the cached
    /// value is older than `disk_check_interval` (asynchronously when stale is allowed).
    pub fn disk_usage(self: &Arc<Self>, allow_stale: bool) -> i64 {
        if self.disk_check_interval.is_zero() {
            return 0;
        }
        let fresh = self
            .last_lookup
            .lock()
            .map(|t| t.elapsed() < self.disk_check_interval)
            .unwrap_or(false);
        if !fresh {
            if !allow_stale {
                return self.refresh_disk_usage();
            } else if self
                .lookup_in_progress
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                let me = self.clone();
                std::thread::spawn(move || {
                    me.refresh_disk_usage();
                    me.lookup_in_progress.store(false, Ordering::SeqCst);
                });
            }
        }
        self.cached_usage()
    }

    fn refresh_disk_usage(&self) -> i64 {
        let _g = self.lookup_lock.lock();
        if let Some(t) = *self.last_lookup.lock() {
            if t.elapsed() < self.disk_check_interval {
                return self.cached_usage();
            }
        }
        self.walk_disk_usage()
    }

    fn walk_disk_usage(&self) -> i64 {
        let size = self.measured_usage(self.measure(self.root.as_fd()));
        *self.last_lookup.lock() = Some(Instant::now());
        let trash = self.measure_trash();
        let reserved = (*self.reserved.lock()).max(0);
        let total = size.max(0) + trash + reserved;
        self.usage.store(total, Ordering::Relaxed);
        total
    }

    fn measure(&self, dir: BorrowedFd<'_>) -> io::Result<size::Measured> {
        let mut size = size::Size::default();
        size.add_dir(dir)?;
        Ok(size.done())
    }

    /// What the files take, never less than is known when not everything could be read:
    /// the limit must not stop counting because of what a server put in its folder.
    fn measured_usage(&self, measured: io::Result<size::Measured>) -> i64 {
        let known = self.cached_usage() - self.trash_size();
        match measured {
            Ok(m) if m.complete => m.bytes,
            Ok(m) => m.bytes.max(known),
            Err(_) => known,
        }
    }

    /// Total size of regular files below `p`, counting hard links once.
    pub fn directory_size(&self, p: &str) -> FsResult<i64> {
        let dir = self.root.open_dir(clean_rel(p))?;
        Ok(self.measure(dir.as_fd())?.bytes)
    }

    // ----------------------------------------------------------- denylist

    pub fn is_ignored(&self, paths: &[&str]) -> FsResult<()> {
        let matcher = self.denylist.read();
        for p in paths {
            let mut cleaned = clean_abs(p);
            if p.ends_with('/') && cleaned != "/" {
                cleaned.push('/');
            }
            if matcher.matches(&cleaned) {
                return Err(FsError::Denylist(p.to_string()));
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------- basics

    fn chown_path(&self, rel: &Path) -> FsResult<()> {
        if !self.chown_enabled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let (parent, name) = split_parent(rel);
        let dir = self.root.open_dir(&parent)?;
        let uid = rustix::fs::Uid::from_raw(self.uid.load(Ordering::Relaxed));
        let gid = rustix::fs::Gid::from_raw(self.gid.load(Ordering::Relaxed));
        if name == "." {
            rustix::fs::fchown(readable_dir_fd(&dir)?, Some(uid), Some(gid))?;
        } else {
            rustix::fs::chownat(
                &dir,
                name.as_str(),
                Some(uid),
                Some(gid),
                AtFlags::SYMLINK_NOFOLLOW,
            )?;
        }
        Ok(())
    }

    /// Recursively chowns a path to the configured container user, never following links.
    pub fn chown(&self, p: &str) -> FsResult<()> {
        if !self.chown_enabled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let rel = clean_rel(p);
        self.chown_path(&rel)?;
        let st = self.lstat_rel(&rel)?;
        if !st.is_dir() {
            return Ok(());
        }
        let uid = rustix::fs::Uid::from_raw(self.uid.load(Ordering::Relaxed));
        let gid = rustix::fs::Gid::from_raw(self.gid.load(Ordering::Relaxed));
        let dir = self.root.open_dir(&rel)?;
        walk(&dir, Path::new(""), &mut |d, name, _rel, _st| {
            rustix::fs::chownat(d, name, Some(uid), Some(gid), AtFlags::SYMLINK_NOFOLLOW)
                .map_err(FsError::from)?;
            Ok(WalkAction::Continue)
        })?;
        Ok(())
    }

    fn lstat_rel(&self, rel: &Path) -> FsResult<FileInfo> {
        let (parent, name) = split_parent(rel);
        let dir = self.root.open_dir(&parent)?;
        let st = rustix::fs::statat(&dir, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)?;
        Ok(FileInfo::from_stat(&name, &st))
    }

    pub fn lstat(&self, p: &str) -> FsResult<FileInfo> {
        self.lstat_rel(&clean_rel(p))
    }

    /// Opens a file (following in-root symlinks) for reading.
    pub fn open(&self, p: &str) -> FsResult<(std::fs::File, FileInfo)> {
        let rel = clean_rel(p);
        let f = open_read(&self.root, &rel)?;
        let st = rustix::fs::fstat(&f)?;
        let name = rel
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| ".".into());
        let info = FileInfo::from_stat(&name, &st);
        if !(info.is_dir() || info.is_regular()) {
            return Err(special_file());
        }
        Ok((f, info))
    }

    /// Opens a file and returns it with its Stat (including mime type).
    pub fn file(&self, p: &str) -> FsResult<(std::fs::File, Stat)> {
        let (mut f, info) = self.open(p)?;
        let mime = if info.is_dir() {
            "inode/directory".to_string()
        } else if info.is_regular() {
            let m = stat::detect_mime_reader(&mut f);
            use std::io::Seek;
            f.seek(io::SeekFrom::Start(0))?;
            m
        } else {
            "application/octet-stream".to_string()
        };
        Ok((f, Stat { info, mime }))
    }

    pub fn stat(&self, p: &str) -> FsResult<Stat> {
        self.file(p).map(|(_, s)| s)
    }

    pub fn read_dir_info(&self, p: &str) -> FsResult<Vec<FileInfo>> {
        let rel = clean_rel(p);
        let dir = self.root.open_dir(&rel)?;
        let mut out = Vec::new();
        for entry in dir.entries()? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            match rustix::fs::statat(&dir, name.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
                Ok(st) => out.push(FileInfo::from_stat(&name, &st)),
                Err(e) if e == rustix::io::Errno::NOENT => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(out)
    }

    /// Lists a directory the way Wings does: directories first, then files, each
    /// alphabetically, with a detected mime type per entry.
    pub fn list_directory(&self, p: &str) -> FsResult<Vec<Stat>> {
        let rel = clean_rel(p);
        let dir = self.root.open_dir(&rel)?;
        let mut out = Vec::new();
        for entry in dir.entries()? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            let st = match rustix::fs::statat(&dir, name.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
                Ok(st) => st,
                Err(e) if e == rustix::io::Errno::NOENT => continue,
                Err(e) => return Err(e.into()),
            };
            let info = FileInfo::from_stat(&name, &st);
            let mime = if info.is_dir() {
                "inode/directory".to_string()
            } else if info.is_regular() {
                match open_regular(&dir, &name) {
                    Ok(mut f) => stat::detect_mime_reader(&mut f),
                    Err(_) => "application/octet-stream".to_string(),
                }
            } else {
                "application/octet-stream".to_string()
            };
            out.push(Stat { info, mime });
        }
        out.sort_by(|a, b| a.info.name.as_bytes().cmp(b.info.name.as_bytes()));
        out.sort_by_key(|s| !s.info.is_dir());
        Ok(out)
    }

    /// Creates every missing directory in `rel`, chowning the ones that were created.
    fn mkdir_all_rel(&self, rel: &Path) -> FsResult<()> {
        if rel == Path::new(".") {
            return Ok(());
        }
        let mut cur = PathBuf::new();
        for comp in rel.components() {
            cur.push(comp);
            match self.root.symlink_metadata(&cur) {
                Ok(m) if m.is_dir() => continue,
                Ok(m) if m.file_type().is_symlink() => match self.root.metadata(&cur) {
                    Ok(t) if t.is_dir() => continue,
                    Ok(_) => return Err(FsError::NotDirectory),
                    Err(e) => return Err(e.into()),
                },
                Ok(_) => return Err(FsError::NotDirectory),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    match self.root.create_dir(&cur) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                        Err(e) => return Err(e.into()),
                    }
                    let _ = self.set_mode_rel(&cur, 0o755);
                    self.chown_path(&cur)?;
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    pub fn mkdir_all(&self, p: &str) -> FsResult<()> {
        self.mkdir_all_rel(&clean_rel(p))
    }

    pub fn create_directory(&self, name: &str, p: &str) -> FsResult<()> {
        self.mkdir_all(&format!("{p}/{name}"))
    }

    fn set_mode_rel(&self, rel: &Path, mode: u32) -> FsResult<()> {
        let (parent, name) = split_parent(rel);
        let dir = self.root.open_dir(&parent)?;
        if name == "." {
            rustix::fs::fchmod(readable_dir_fd(&dir)?, Mode::from_raw_mode(mode))?;
        } else {
            // Through the folder itself: by name, a link put in its place would be followed.
            rustix::fs::fchmod(open_dir_nofollow(&dir, &name)?, Mode::from_raw_mode(mode))?;
        }
        Ok(())
    }

    pub fn chmod(&self, p: &str, mode: u32) -> FsResult<()> {
        use std::os::unix::fs::PermissionsExt;
        let rel = clean_rel(p);
        let perms =
            cap_std::fs::Permissions::from_std(std::fs::Permissions::from_mode(mode & 0o7777));
        self.root.set_permissions(&rel, perms)?;
        Ok(())
    }

    fn check_not_directory(&self, rel: &Path) -> FsResult<()> {
        if let Ok(m) = self.root.symlink_metadata(rel) {
            if m.is_dir() {
                return Err(FsError::IsDirectory(String::new()));
            }
        }
        Ok(())
    }

    /// Opens (creating when needed) a file for writing without truncating it, returning
    /// the handle plus its current size.
    fn open_for_write(&self, rel: &Path, mode: u32) -> FsResult<(std::fs::File, i64)> {
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true);
        {
            use cap_std::fs::OpenOptionsExt;
            opts.mode(mode);
            opts.custom_flags(OFlags::NONBLOCK.bits() as i32);
        }
        let f = self.root.open_with(rel, &opts)?.into_std();
        let st = rustix::fs::fstat(&f)?;
        let info = FileInfo::from_stat("", &st);
        if info.is_dir() {
            return Err(FsError::IsDirectory(String::new()));
        }
        if !info.is_regular() {
            return Err(special_file());
        }
        Ok((f, info.size))
    }

    /// Opens a file for updating config values (O_RDWR|O_CREATE), creating parents.
    pub fn touch(&self, p: &str) -> FsResult<std::fs::File> {
        let rel = clean_rel(p);
        if let Some(parent) = rel.parent().filter(|x| !x.as_os_str().is_empty()) {
            self.mkdir_all_rel(parent)?;
        }
        let (f, _) = self.open_for_write(&rel, 0o644)?;
        Ok(f)
    }

    /// Writes exactly `new_size` bytes from `r` into `p` (Wings `Write`), reserving the
    /// size difference against the disk quota before writing anything.
    pub async fn write_async<R>(&self, p: &str, mut r: R, new_size: i64, mode: u32) -> FsResult<()>
    where
        R: tokio::io::AsyncRead + Unpin,
    {
        let rel = clean_rel(p);
        if rel == Path::new(".") {
            return Err(FsError::IsDirectory(String::new()));
        }
        self.check_not_directory(&rel)?;
        if let Some(parent) = rel.parent().filter(|x| !x.as_os_str().is_empty()) {
            self.mkdir_all_rel(parent)?;
        }
        let existed = self.root.symlink_metadata(&rel).is_ok();
        let (file, current) = self.open_for_write(&rel, mode)?;
        if let Err(e) = self.reserve(new_size - current) {
            if !existed {
                let _ = self.root.remove_file(&rel);
            }
            return Err(e);
        }
        let reserved = (new_size - current).max(0);
        file.set_len(0)?;
        let mut used = -current;
        let mut tf = tokio::fs::File::from_std(file);
        let res = if new_size > 0 {
            use tokio::io::AsyncReadExt;
            let mut limited = (&mut r).take(new_size as u64);
            tokio::io::copy(&mut limited, &mut tf).await
        } else {
            Ok(0)
        };
        use tokio::io::AsyncWriteExt;
        let _ = tf.flush().await;
        let n = *res.as_ref().unwrap_or(&0) as i64;
        used = if res.is_ok() { n - current } else { used };
        self.release(reserved, used);
        self.chown_path(&rel)?;
        res.map(|_| ()).map_err(FsError::from)
    }

    /// Synchronous variant of `write_async` used by archive extraction and restores.
    pub fn write_sync<R: Read>(&self, p: &str, r: R, new_size: i64, mode: u32) -> FsResult<()> {
        let rel = clean_rel(p);
        if rel == Path::new(".") {
            return Err(FsError::IsDirectory(String::new()));
        }
        self.check_not_directory(&rel)?;
        if let Some(parent) = rel.parent().filter(|x| !x.as_os_str().is_empty()) {
            self.mkdir_all_rel(parent)?;
        }
        let existed = self.root.symlink_metadata(&rel).is_ok();
        let (mut file, current) = self.open_for_write(&rel, mode)?;
        if let Err(e) = self.reserve(new_size - current) {
            if !existed {
                let _ = self.root.remove_file(&rel);
            }
            return Err(e);
        }
        let reserved = (new_size - current).max(0);
        file.set_len(0)?;
        let res = if new_size > 0 {
            io::copy(&mut r.take(new_size as u64), &mut file)
        } else {
            Ok(0)
        };
        let used = match &res {
            Ok(n) => *n as i64 - current,
            Err(_) => -current,
        };
        self.release(reserved, used);
        // Preserve mode bits from the archive (open() only applies them on creation).
        let _ = rustix::fs::fchmod(&file, Mode::from_raw_mode(mode & 0o7777));
        self.chown_path(&rel)?;
        res.map(|_| ()).map_err(FsError::from)
    }

    /// Truncates and writes a stream of unknown length into a file while enforcing the
    /// quota on every write (Wings `WriteFrom`, used for uploads). Removes the file on error.
    pub async fn write_from_async<R>(&self, p: &str, mut r: R) -> FsResult<i64>
    where
        R: tokio::io::AsyncRead + Unpin,
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let rel = clean_rel(p);
        if rel == Path::new(".") {
            return Err(FsError::IsDirectory(String::new()));
        }
        self.check_not_directory(&rel)?;
        if let Some(parent) = rel.parent().filter(|x| !x.as_os_str().is_empty()) {
            self.mkdir_all_rel(parent)?;
        }
        let (file, current) = self.open_for_write(&rel, 0o644)?;
        file.set_len(0)?;
        self.add_usage(-current);
        let mut tf = tokio::fs::File::from_std(file);
        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0i64;
        let result: FsResult<()> = async {
            loop {
                let n = r.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                if !self.can_fit(n as i64) {
                    return Err(FsError::DiskSpace);
                }
                tf.write_all(&buf[..n]).await?;
                self.add_usage(n as i64);
                total += n as i64;
            }
            tf.flush().await?;
            Ok(())
        }
        .await;
        drop(tf);
        if let Err(e) = result {
            let _ = self.root.remove_file(&rel);
            self.add_usage(-total);
            return Err(e);
        }
        self.chown_path(&rel)?;
        Ok(total)
    }

    pub fn write_from_sync<R: Read>(&self, p: &str, mut r: R) -> FsResult<i64> {
        let rel = clean_rel(p);
        if rel == Path::new(".") {
            return Err(FsError::IsDirectory(String::new()));
        }
        self.check_not_directory(&rel)?;
        if let Some(parent) = rel.parent().filter(|x| !x.as_os_str().is_empty()) {
            self.mkdir_all_rel(parent)?;
        }
        let (mut file, current) = self.open_for_write(&rel, 0o644)?;
        file.set_len(0)?;
        self.add_usage(-current);
        let mut w = QuotaWriter {
            fs: self,
            inner: &mut file,
            written: 0,
        };
        let res = io::copy(&mut r, &mut w);
        let written = w.written;
        match res {
            Ok(n) => {
                self.chown_path(&rel)?;
                Ok(n as i64)
            }
            Err(e) => {
                let _ = self.root.remove_file(&rel);
                self.add_usage(-written);
                if e.kind() == io::ErrorKind::StorageFull {
                    Err(FsError::DiskSpace)
                } else {
                    Err(e.into())
                }
            }
        }
    }

    pub fn rename(&self, from: &str, to: &str) -> FsResult<()> {
        let from_rel = clean_rel(from);
        let to_rel = clean_rel(to);
        if from_rel == to_rel {
            return Ok(());
        }
        if from_rel == Path::new(".") || to_rel == Path::new(".") {
            return Err(FsError::PathResolution(from.to_string()));
        }
        self.root.symlink_metadata(&from_rel)?;
        if let Some(parent) = to_rel.parent().filter(|x| !x.as_os_str().is_empty()) {
            self.mkdir_all_rel(parent)?;
        }
        if self.root.symlink_metadata(&to_rel).is_ok() {
            return Err(FsError::Exists);
        }
        self.root.rename(&from_rel, &self.root, &to_rel)?;
        Ok(())
    }

    pub fn symlink(&self, target: &str, link: &str) -> FsResult<()> {
        let rel = clean_rel(link);
        let (parent, name) = split_parent(&rel);
        let dir = self.root.open_dir(&parent)?;
        rustix::fs::symlinkat(target, &dir, name.as_str())?;
        Ok(())
    }

    pub fn delete(&self, p: &str) -> FsResult<()> {
        let rel = clean_rel(p);
        if rel == Path::new(".") {
            return Err(FsError::PathResolution(p.to_string()));
        }
        let st = self.lstat_rel(&rel)?;
        let freed = if st.is_dir() {
            self.directory_size(&rel.to_string_lossy()).unwrap_or(0)
        } else if st.is_regular() {
            st.size
        } else {
            0
        };
        if st.is_dir() {
            self.root.remove_dir_all(&rel)?;
        } else {
            self.root.remove_file(&rel)?;
        }
        self.add_usage(-freed);
        if self.cached_usage() < 0 {
            self.usage.store(0, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Removes everything inside the server root (used by truncating restores).
    pub fn truncate_root(&self) -> FsResult<()> {
        for entry in self.root.entries()? {
            let entry = entry?;
            let name = entry.file_name();
            let ft = entry.file_type()?;
            if ft.is_dir() {
                self.root.remove_dir_all(&name)?;
            } else {
                self.root.remove_file(&name)?;
            }
        }
        let reserved = *self.reserved.lock();
        self.usage
            .store(reserved + self.trash_size(), Ordering::Relaxed);
        Ok(())
    }

    /// Duplicates a file next to itself as "name copy.ext", "name copy 1.ext", …
    /// Gives the name of the copy.
    pub fn copy(&self, p: &str, progress: &archive::Progress) -> FsResult<String> {
        let rel = clean_rel(p);
        let (parent, name) = split_parent(&rel);
        let dir = self.root.open_dir(&parent)?;
        let mut src = open_read(&dir, &name)?;
        let st = FileInfo::from_stat(&name, &rustix::fs::fstat(&src)?);
        if st.is_dir() || !st.is_regular() {
            return Err(FsError::NotExist);
        }
        let size = st.size;
        self.reserve(size)?;
        progress.start(size.max(0) as u64, false);
        let base = st.name.clone();
        let (mut stem, mut ext) = match base.rfind('.') {
            Some(i) if i > 0 => (base[..i].to_string(), base[i..].to_string()),
            _ => (base.clone(), String::new()),
        };
        if stem.ends_with(".tar") {
            ext = format!(".tar{ext}");
            stem = stem.trim_end_matches(".tar").to_string();
        }
        let mut new_name = String::new();
        for i in 0..=50 {
            let suffix = if i == 0 {
                " copy".to_string()
            } else {
                format!(" copy {i}")
            };
            let candidate = format!("{stem}{suffix}{ext}");
            if dir.symlink_metadata(&candidate).is_err() {
                new_name = candidate;
                break;
            }
            if i == 50 {
                new_name = format!(
                    "{stem}copy.{}{ext}",
                    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                );
            }
        }
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        {
            use cap_std::fs::OpenOptionsExt;
            opts.mode(st.mode & 0o7777);
        }
        let res = (|| -> FsResult<i64> {
            let mut dst = dir.open_with(&new_name, &opts)?.into_std();
            // In pieces, to tell how far it is. The kernel still does the copying.
            let copied = (|| {
                let mut left = size.max(0) as u64;
                while left > 0 {
                    let n = io::copy(&mut (&mut src).take(left.min(COPY_PIECE)), &mut dst)?;
                    if n == 0 {
                        break;
                    }
                    left -= n;
                    progress.add(n);
                }
                Ok::<_, io::Error>(size - left as i64)
            })();
            // Part of a file under a name that looks finished helps nobody.
            if copied.is_err() {
                let _ = dir.remove_file(&new_name);
            }
            copied.map_err(FsError::from)
        })();
        let used = *res.as_ref().unwrap_or(&0);
        self.release(size, used);
        res?;
        let new_rel = if parent == Path::new(".") {
            PathBuf::from(&new_name)
        } else {
            parent.join(&new_name)
        };
        self.chown_path(&new_rel)?;
        Ok(new_name)
    }

    pub fn set_times(&self, p: &str, mtime: SystemTime) -> FsResult<()> {
        let rel = clean_rel(p);
        if let Ok(f) = self.root.open(&rel) {
            let f = f.into_std();
            let times = std::fs::FileTimes::new()
                .set_accessed(mtime)
                .set_modified(mtime);
            let _ = f.set_times(times);
        }
        Ok(())
    }
}

/// Writer that enforces the filesystem quota on every write.
struct QuotaWriter<'a, W: Write> {
    fs: &'a Filesystem,
    inner: W,
    written: i64,
}

impl<W: Write> Write for QuotaWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if !self.fs.can_fit(buf.len() as i64) {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "filesystem: not enough disk space",
            ));
        }
        let n = self.inner.write(buf)?;
        self.fs.add_usage(n as i64);
        self.written += n as i64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn special_file() -> FsError {
    FsError::Other("filesystem: cannot open files of this type".into())
}

/// Opens for reading without ever waiting. A server can put a named pipe where a file
/// is expected, and opening one the usual way holds the thread until somebody writes
/// to it. The caller still has to look at what it opened.
fn open_read(dir: &Dir, path: impl AsRef<Path>) -> io::Result<std::fs::File> {
    use cap_std::fs::OpenOptionsExt;
    let mut opts = OpenOptions::new();
    opts.read(true).custom_flags(OFlags::NONBLOCK.bits() as i32);
    Ok(dir.open_with(path, &opts)?.into_std())
}

/// Like [`open_read`], and refuses everything that isn't a regular file.
pub(crate) fn open_regular(dir: &Dir, path: impl AsRef<Path>) -> FsResult<std::fs::File> {
    let f = open_read(dir, path)?;
    if !FileInfo::from_stat("", &rustix::fs::fstat(&f)?).is_regular() {
        return Err(special_file());
    }
    Ok(f)
}

/// Opens a direct child directory without following a symlink in its place.
pub fn open_dir_nofollow(dir: &Dir, name: &str) -> FsResult<Dir> {
    let fd = rustix::fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    Ok(Dir::from_std_file(std::fs::File::from(fd)))
}

/// cap-std opens directories with `O_PATH`, which `fchown`/`fchmod` reject; reopen it
/// as a regular read-only descriptor.
fn readable_dir_fd(dir: &Dir) -> FsResult<std::os::fd::OwnedFd> {
    Ok(rustix::fs::openat(
        dir,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?)
}

pub enum WalkAction {
    Continue,
    /// Don't look inside this directory.
    Skip,
}

/// Depth-first walk that never follows symlinks. The callback receives the parent
/// directory handle, the entry name, its path relative to the walk root and its stat.
pub fn walk<F>(dir: &Dir, prefix: &Path, f: &mut F) -> FsResult<()>
where
    F: FnMut(&Dir, &str, &Path, &FileInfo) -> FsResult<WalkAction>,
{
    walk_at(dir, prefix, 0, f)
}

/// How deep the recursive walk will go before giving up. A server can nest
/// directories arbitrarily (one `mkdir` per level over SFTP, or a crafted
/// archive), and an unbounded recursion overflows the stack and aborts the
/// whole node. 256 is far deeper than any real server layout. The disk usage is
/// measured by [`size`], which has no such limit.
const MAX_WALK_DEPTH: usize = 256;

fn walk_at<F>(dir: &Dir, prefix: &Path, depth: usize, f: &mut F) -> FsResult<()>
where
    F: FnMut(&Dir, &str, &Path, &FileInfo) -> FsResult<WalkAction>,
{
    if depth >= MAX_WALK_DEPTH {
        return Err(FsError::Other(
            "filesystem: directory tree is nested too deeply".into(),
        ));
    }
    let mut entries: Vec<String> = Vec::new();
    for e in dir.entries()? {
        let e = e?;
        entries.push(e.file_name().to_string_lossy().to_string());
    }
    entries.sort();
    for name in entries {
        let st = match rustix::fs::statat(dir, name.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => FileInfo::from_stat(&name, &st),
            Err(e) if e == rustix::io::Errno::NOENT => continue,
            Err(e) => return Err(e.into()),
        };
        let rel = prefix.join(&name);
        let action = f(dir, &name, &rel, &st)?;
        if st.is_dir() && matches!(action, WalkAction::Continue) {
            let sub = match open_dir_nofollow(dir, &name) {
                Ok(d) => d,
                Err(FsError::NotExist) => continue,
                Err(e) => return Err(e),
            };
            walk_at(&sub, &rel, depth + 1, f)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fs_with_limit(limit: i64) -> (tempfile::TempDir, Arc<Filesystem>) {
        let tmp = tempfile::tempdir().unwrap();
        let fs = Filesystem::new(tmp.path().join("root"), limit, &[], 150, 0, 0).unwrap();
        (tmp, fs)
    }

    fn pipe(fs: &Filesystem, name: &str) {
        let path = fs.path().join(name);
        let path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o644) }, 0);
    }

    /// Fails instead of hanging when `f` waits for somebody at the other end.
    fn in_time<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| panic!("{what} blocked the thread"))
    }

    #[test]
    fn nothing_waits_for_a_named_pipe() {
        // A server can make one in its own files. Waiting for its other end would
        // hold one of the threads that all servers on the node share.
        let (_t, fs) = fs_with_limit(1 << 20);
        pipe(&fs, "pipe");
        pipe(&fs, "a.zip");
        type Try = fn(&Filesystem) -> bool;
        let tries: [(&str, Try); 7] = [
            ("reading", |fs| fs.file("pipe").is_err()),
            ("copying", |fs| {
                fs.copy("pipe", &archive::Progress::default()).is_err()
            }),
            ("extracting", |fs| {
                archive::decompress_file(fs, "/", "a.zip", &Default::default()).is_err()
            }),
            ("looking into an archive", |fs| {
                archive::space_available_for_decompression(fs, "/", "a.zip", &Default::default())
                    .is_err()
            }),
            ("opening a config file", |fs| fs.touch("pipe").is_err()),
            ("writing", |fs| {
                fs.write_sync("pipe", &b"x"[..], 1, 0o644).is_err()
            }),
            ("uploading", |fs| {
                fs.write_from_sync("pipe", &b"x"[..]).is_err()
            }),
        ];
        for (what, attempt) in tries {
            let fs = fs.clone();
            assert!(in_time(what, move || attempt(&fs)), "{what} a pipe worked");
        }
        let listing = fs.clone();
        in_time("listing", move || listing.list_directory("/").unwrap());
    }

    #[test]
    fn deep_folders_dont_stop_the_disk_limit() {
        let (_t, fs) = fs_with_limit(10 << 20);
        assert!(fs.has_space_available(false));
        // What a game server can do in its own folder.
        let deep = vec!["d"; MAX_WALK_DEPTH + 10].join("/");
        std::fs::create_dir_all(fs.path().join(&deep)).unwrap();
        std::fs::write(fs.path().join("world.dat"), vec![1u8; 12 << 20]).unwrap();
        fs.mark_stale();
        assert!(!fs.has_space_available(false));
        assert_eq!(fs.cached_usage(), 12 << 20);
    }

    #[test]
    fn usage_is_never_less_than_known_when_something_is_unreadable() {
        let (_t, fs) = fs_with_limit(0);
        fs.add_usage(5000);
        let m = |bytes, complete| Ok(size::Measured { bytes, complete });
        assert_eq!(fs.measured_usage(m(100, true)), 100);
        assert_eq!(fs.measured_usage(m(100, false)), 5000);
        assert_eq!(fs.measured_usage(m(9000, false)), 9000);
        let failed = Err(io::ErrorKind::PermissionDenied.into());
        assert_eq!(fs.measured_usage(failed), 5000);
    }

    #[test]
    fn a_new_folders_mode_is_set_on_the_folder_itself() {
        use std::os::unix::fs::PermissionsExt;
        let (t, fs) = fs_with_limit(0);
        let outside = t.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&outside, fs.path().join("link")).unwrap();
        assert!(fs.set_mode_rel(Path::new("link"), 0o755).is_err());
        let mode = std::fs::metadata(&outside).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn deep_tree_errors_instead_of_overflowing() {
        let (_t, fs) = fs_with_limit(0);
        // Build a tree deeper than the walk limit, one level at a time.
        let mut built = 0usize;
        while built < MAX_WALK_DEPTH + 40 {
            if fs.create_directory("a", &"a/".repeat(built)).is_ok() {
                built += 1;
            } else {
                break;
            }
        }
        assert!(built > MAX_WALK_DEPTH, "only built {built} deep");
        let dir = fs.root.open_dir(".").unwrap();
        let err = walk(&dir, Path::new(""), &mut |_, _, _, _| {
            Ok(WalkAction::Continue)
        })
        .unwrap_err();
        assert!(
            matches!(err, FsError::Other(ref m) if m.contains("nested too deeply")),
            "expected a depth error, got {err:?}"
        );
        // The disk usage still counts.
        assert_eq!(fs.directory_size(".").unwrap(), 0);
        // Remove the tree leaf-first so the test's own cleanup can't recurse too deep.
        let mut p = fs.path().to_path_buf();
        let mut dirs = Vec::new();
        for _ in 0..built {
            p = p.join("a");
            dirs.push(p.clone());
        }
        for d in dirs.into_iter().rev() {
            let _ = std::fs::remove_dir(&d);
        }
    }

    #[test]
    fn usage_never_goes_negative() {
        let (_t, fs) = fs_with_limit(1 << 20);
        // The game writes a file the daemon never saw: not in the cached count.
        std::fs::write(fs.path().join("world.dat"), vec![7u8; 4096]).unwrap();
        assert_eq!(fs.cached_usage(), 0);
        // Overwritten through the daemon with a smaller file, then deleted.
        fs.write_sync("world.dat", &[1u8; 100][..], 100, 0o644)
            .unwrap();
        assert!(
            fs.cached_usage() >= 0,
            "after overwrite: {}",
            fs.cached_usage()
        );
        fs.delete("world.dat").unwrap();
        assert!(
            fs.cached_usage() >= 0,
            "after delete: {}",
            fs.cached_usage()
        );
        assert_eq!(fs.adjust_usage(-1_000_000), 0);
        // The count was behind, so the next look walks the files again.
        std::fs::write(fs.path().join("other.dat"), vec![1u8; 2048]).unwrap();
        assert_eq!(fs.disk_usage(false), 2048);
    }

    #[test]
    fn clamped_count_still_enforces_the_limit() {
        let (_t, fs) = fs_with_limit(1000);
        std::fs::write(fs.path().join("big.dat"), vec![0u8; 900]).unwrap();
        fs.adjust_usage(-5000);
        // A fresh walk sees the 900 bytes, so a 200 byte write doesn't fit.
        assert_eq!(fs.disk_usage(false), 900);
        assert!(fs.write_sync("x.bin", &[0u8; 200][..], 200, 0o644).is_err());
    }

    #[test]
    fn clean_paths_never_escape() {
        assert_eq!(clean_rel("../../etc/passwd"), PathBuf::from("etc/passwd"));
        assert_eq!(clean_rel("/a/./b/../c"), PathBuf::from("a/c"));
        assert_eq!(clean_rel("/"), PathBuf::from("."));
        assert_eq!(clean_rel(""), PathBuf::from("."));
        assert_eq!(clean_abs("a//b/"), "/a/b");
    }

    #[test]
    fn symlink_escape_is_refused() {
        let (tmp, fs) = fs_with_limit(0);
        std::fs::write(tmp.path().join("secret"), b"nope").unwrap();
        std::os::unix::fs::symlink(tmp.path().join("secret"), fs.path().join("abs_link")).unwrap();
        std::os::unix::fs::symlink("../secret", fs.path().join("rel_link")).unwrap();
        std::os::unix::fs::symlink("/", fs.path().join("root_link")).unwrap();
        assert!(fs.open("abs_link").is_err());
        assert!(fs.open("rel_link").is_err());
        assert!(fs.list_directory("root_link").is_err());
        assert!(fs.write_sync("rel_link", &b"x"[..], 1, 0o644).is_err());
        assert_eq!(std::fs::read(tmp.path().join("secret")).unwrap(), b"nope");
        // Inside-root links still work.
        std::fs::write(fs.path().join("real.txt"), b"hi").unwrap();
        std::os::unix::fs::symlink("real.txt", fs.path().join("ok_link")).unwrap();
        let (mut f, _) = fs.open("ok_link").unwrap();
        let mut s = String::new();
        f.read_to_string(&mut s).unwrap();
        assert_eq!(s, "hi");
        // `..` is clamped lexically to the root.
        fs.write_sync("../../escape.txt", &b"z"[..], 1, 0o644)
            .unwrap();
        assert!(fs.path().join("escape.txt").exists());
        assert!(!tmp.path().join("escape.txt").exists());
    }

    #[test]
    fn quota_is_enforced() {
        let (_tmp, fs) = fs_with_limit(10);
        fs.write_sync("a.txt", &b"12345"[..], 5, 0o644).unwrap();
        assert_eq!(fs.cached_usage(), 5);
        assert!(matches!(
            fs.write_sync("b.txt", &b"1234567890"[..], 10, 0o644),
            Err(FsError::DiskSpace)
        ));
        assert!(fs.root.symlink_metadata("b.txt").is_err());
        assert!(matches!(
            fs.write_from_sync("c.txt", &[0u8; 20][..]),
            Err(FsError::DiskSpace)
        ));
        fs.delete("a.txt").unwrap();
        assert_eq!(fs.cached_usage(), 0);
    }

    #[test]
    fn rename_copy_delete() {
        let (_tmp, fs) = fs_with_limit(0);
        fs.write_sync("dir/file.tar.gz", &b"abc"[..], 3, 0o644)
            .unwrap();
        let p = archive::Progress::default();
        let copy = |f: &str| fs.copy(f, &p);
        assert_eq!(copy("dir/file.tar.gz").unwrap(), "file copy.tar.gz");
        assert!(fs.path().join("dir/file copy.tar.gz").exists());
        copy("dir/file.tar.gz").unwrap();
        assert!(fs.path().join("dir/file copy 1.tar.gz").exists());
        fs.rename("dir/file.tar.gz", "other/moved.tar.gz").unwrap();
        assert!(fs.path().join("other/moved.tar.gz").exists());
        assert!(matches!(
            fs.rename("dir/file copy.tar.gz", "other/moved.tar.gz"),
            Err(FsError::Exists)
        ));
        fs.delete("dir").unwrap();
        assert!(!fs.path().join("dir").exists());
        assert!(fs.delete("/").is_err());
    }

    #[test]
    fn copies_a_big_file_whole_and_counts_it() {
        let (_tmp, fs) = fs_with_limit(100 << 20);
        let size = COPY_PIECE as usize * 2 + 12345;
        let data: Vec<u8> = (0..size).map(|i| (i / 7 % 251) as u8).collect();
        fs.write_sync("world.zip", &data[..], size as i64, 0o600)
            .unwrap();
        let p = archive::Progress::default();
        assert_eq!(fs.copy("world.zip", &p).unwrap(), "world copy.zip");
        assert!(std::fs::read(fs.path().join("world copy.zip")).unwrap() == data);
        assert!(std::fs::read(fs.path().join("world.zip")).unwrap() == data);
        assert_eq!(p.total.load(Ordering::Relaxed), size as u64);
        assert_eq!(p.done.load(Ordering::Relaxed), size as u64);
        assert_eq!(fs.cached_usage(), 2 * size as i64);
        // No room for another one: nothing is left behind.
        fs.set_disk_limit(2 * size as i64 + 10);
        assert!(matches!(fs.copy("world.zip", &p), Err(FsError::DiskSpace)));
        assert!(!fs.path().join("world copy 1.zip").exists());
        assert_eq!(fs.cached_usage(), 2 * size as i64);
    }

    #[test]
    fn listing_shape_and_order() {
        let (_tmp, fs) = fs_with_limit(0);
        fs.write_sync("b.txt", &b"hello"[..], 5, 0o644).unwrap();
        fs.write_sync("a.json", &br#"{"a":1}"#[..], 7, 0o644)
            .unwrap();
        fs.mkdir_all("zdir").unwrap();
        fs.mkdir_all("adir").unwrap();
        let list = fs.list_directory("/").unwrap();
        let names: Vec<_> = list.iter().map(|s| s.info.name.clone()).collect();
        assert_eq!(names, vec!["adir", "zdir", "a.json", "b.txt"]);
        let v = serde_json::to_value(&list[3]).unwrap();
        let obj = v.as_object().unwrap();
        for key in [
            "name",
            "created",
            "modified",
            "mode",
            "mode_bits",
            "size",
            "directory",
            "file",
            "symlink",
            "mime",
        ] {
            assert!(obj.contains_key(key), "missing {key}");
        }
        assert_eq!(obj.len(), 10);
        assert_eq!(v["name"], "b.txt");
        assert_eq!(v["mode"], "-rw-r--r--");
        assert_eq!(v["mode_bits"], "644");
        assert_eq!(v["size"], 5);
        assert_eq!(v["file"], true);
        assert_eq!(v["directory"], false);
        assert_eq!(v["mime"], "text/plain; charset=utf-8");
        let d = serde_json::to_value(&list[0]).unwrap();
        assert_eq!(d["mime"], "inode/directory");
        assert!(d["mode"].as_str().unwrap().starts_with('d'));
        assert_eq!(
            serde_json::to_value(&list[2]).unwrap()["mime"],
            "application/json"
        );
    }

    #[test]
    fn denylist_matches_like_wings() {
        let tmp = tempfile::tempdir().unwrap();
        let fs = Filesystem::new(
            tmp.path().join("root"),
            0,
            &[
                "config.yml".into(),
                "secret/".into(),
                "*.jar".into(),
                "!allowed.jar".into(),
            ],
            150,
            0,
            0,
        )
        .unwrap();
        assert!(fs.is_ignored(&["config.yml"]).is_err());
        assert!(fs.is_ignored(&["/plugins/config.yml"]).is_err());
        assert!(fs.is_ignored(&["/secret/"]).is_err());
        assert!(fs.is_ignored(&["/secret/a.txt"]).is_err());
        assert!(fs.is_ignored(&["server.jar"]).is_err());
        assert!(fs.is_ignored(&["allowed.jar"]).is_ok());
        assert!(fs.is_ignored(&["server.properties"]).is_ok());
    }
}
