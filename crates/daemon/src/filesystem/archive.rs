//! tar.gz archive creation (compress, backups, transfers) and archive extraction
//! (decompress, restores, incoming transfers).

use std::io::{self, BufReader, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cap_std::fs::{Dir, OpenOptions};

use super::ignore::Matcher;
use super::{
    clean_rel, open_read, open_regular, walk, FileInfo, Filesystem, FsError, FsResult, WalkAction,
};

#[derive(Clone, Copy, Debug)]
pub enum CompressionLevel {
    None,
    BestSpeed,
    BestCompression,
}

impl CompressionLevel {
    pub fn from_config(s: &str) -> Self {
        match s {
            "none" => Self::None,
            "best_compression" => Self::BestCompression,
            _ => Self::BestSpeed,
        }
    }

    fn flate(self) -> flate2::Compression {
        match self {
            Self::None => flate2::Compression::none(),
            Self::BestSpeed => flate2::Compression::fast(),
            Self::BestCompression => flate2::Compression::best(),
        }
    }
}

pub struct ArchiveOptions {
    /// Directory (relative to the server root) the archive is rooted at.
    pub base_dir: String,
    /// When non-empty only these paths (relative to `base_dir`) are included.
    pub files: Vec<String>,
    /// Backup ignore patterns (applied only when `files` is empty).
    pub ignore: Option<Matcher>,
    pub skip_denylisted: bool,
    pub compression: CompressionLevel,
}

/// How far making or unpacking an archive is, in bytes read. `total` stays 0
/// while it isn't known. Longer work has stages, each counted from its start.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    /// An archive is read through once to see whether it fits before anything
    /// is unpacked.
    pub checking: AtomicBool,
    pub stage: parking_lot::Mutex<&'static str>,
}

impl Progress {
    pub fn stage(&self, name: &'static str, total: u64) {
        *self.stage.lock() = name;
        self.start(total, false);
    }

    pub fn add(&self, bytes: u64) {
        self.done.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn start(&self, total: u64, checking: bool) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        self.checking.store(checking, Ordering::Relaxed);
    }
}

/// Counts what is read from an archive that is being unpacked.
pub struct Counted<R> {
    inner: R,
    progress: Arc<Progress>,
}

impl<R> Counted<R> {
    pub fn new(inner: R, progress: Arc<Progress>) -> Self {
        Self { inner, progress }
    }
}

impl Counted<std::fs::File> {
    /// The archive itself: how much of it was read is how far it is.
    fn archive(f: std::fs::File, progress: &Arc<Progress>, checking: bool) -> io::Result<Self> {
        progress.start(f.metadata()?.len(), checking);
        Ok(Self {
            inner: f,
            progress: progress.clone(),
        })
    }
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.progress.done.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// Which files under `base_dir` go into an archive.
struct Picked<'a> {
    fs: &'a Filesystem,
    opts: &'a ArchiveOptions,
    files: Vec<String>,
    base: String,
}

impl<'a> Picked<'a> {
    fn new(fs: &'a Filesystem, opts: &'a ArchiveOptions) -> Self {
        let root = fs.path().to_string_lossy().to_string();
        let files = opts
            .files
            .iter()
            .map(|f| {
                let f = f.strip_prefix(&root).unwrap_or(f);
                f.trim_start_matches('/').trim_end_matches('/').to_string()
            })
            .collect();
        let base = clean_rel(&opts.base_dir);
        let base = if base == Path::new(".") {
            String::new()
        } else {
            base.to_string_lossy().to_string()
        };
        Self {
            fs,
            opts,
            files,
            base,
        }
    }

    fn takes(&self, rel: &str) -> bool {
        if !self.files.is_empty() {
            let r = format!("{}/", rel.trim_end_matches('/'));
            if !self
                .files
                .iter()
                .any(|f| f == rel || r.starts_with(&format!("{f}/")))
            {
                return false;
            }
        } else if self.opts.ignore.as_ref().is_some_and(|m| m.matches(rel)) {
            return false;
        }
        if self.opts.skip_denylisted {
            let full = if self.base.is_empty() {
                rel.to_string()
            } else {
                format!("{}/{rel}", self.base)
            };
            if self.fs.is_ignored(&[&full]).is_err() {
                return false;
            }
        }
        true
    }

    /// Whether anything inside this directory can be among the picked files.
    fn enters(&self, dir: &str) -> WalkAction {
        let d = format!("{dir}/");
        if self.files.is_empty()
            || self
                .files
                .iter()
                .any(|f| d.starts_with(&format!("{f}/")) || f.starts_with(&d))
        {
            WalkAction::Continue
        } else {
            WalkAction::Skip
        }
    }
}

/// How many bytes of files `stream_archive` will read.
pub fn archive_size(fs: &Filesystem, opts: &ArchiveOptions) -> FsResult<u64> {
    let picked = Picked::new(fs, opts);
    let base_dir = fs.root().open_dir(clean_rel(&opts.base_dir))?;
    let mut size = 0u64;
    walk(&base_dir, Path::new(""), &mut |_, _, rel, st| {
        let rel = rel.to_string_lossy();
        if st.is_dir() {
            return Ok(picked.enters(&rel));
        }
        if st.is_regular() && picked.takes(&rel) {
            size = size.saturating_add(st.size.max(0) as u64);
        }
        Ok(WalkAction::Continue)
    })?;
    Ok(size)
}

/// Writes a gzip compressed tarball of the server files into `w`.
pub fn stream_archive<W: Write>(
    fs: &Filesystem,
    opts: &ArchiveOptions,
    w: W,
    cancel: Option<&AtomicBool>,
    progress: Option<&AtomicU64>,
) -> FsResult<W> {
    let picked = Picked::new(fs, opts);
    let base_dir = fs.root().open_dir(clean_rel(&opts.base_dir))?;
    let gz = flate2::write::GzEncoder::new(w, opts.compression.flate());
    let mut builder = tar::Builder::new(gz);
    builder.follow_symlinks(false);

    walk(&base_dir, Path::new(""), &mut |dir, name, rel, st| {
        if let Some(c) = cancel {
            if c.load(Ordering::Relaxed) {
                return Err(FsError::Other("context canceled".into()));
            }
        }
        let rel_str = rel.to_string_lossy().to_string();
        if st.is_dir() {
            return Ok(picked.enters(&rel_str));
        }
        if picked.takes(&rel_str) {
            add_entry(&mut builder, dir, name, &rel_str, st, progress).map_err(FsError::from)?;
        }
        Ok(WalkAction::Continue)
    })?;
    let gz = builder.into_inner()?;
    let w = gz.finish()?;
    Ok(w)
}

fn add_entry<W: Write>(
    builder: &mut tar::Builder<W>,
    dir: &Dir,
    name: &str,
    rel: &str,
    st: &FileInfo,
    progress: Option<&AtomicU64>,
) -> io::Result<()> {
    if st.is_socket() {
        return Ok(());
    }
    let mut header = tar::Header::new_gnu();
    header.set_mode(st.mode & 0o7777);
    header.set_mtime(st.mtime.0.max(0) as u64);
    header.set_uid(0);
    header.set_gid(0);
    if st.is_symlink() {
        let target = match dir.read_link_contents(name) {
            Ok(t) => t,
            Err(_) => return Ok(()),
        };
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        builder.append_link(&mut header, rel, target)?;
        return Ok(());
    }
    if !st.is_regular() {
        return Ok(());
    }
    let f = match open_read(dir, name) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    header.set_entry_type(tar::EntryType::Regular);
    header.set_size(st.size.max(0) as u64);
    let reader = ProgressReader {
        inner: f.take(st.size.max(0) as u64),
        progress,
    };
    builder.append_data(&mut header, rel, reader)?;
    Ok(())
}

struct ProgressReader<'a, R: Read> {
    inner: R,
    progress: Option<&'a AtomicU64>,
}

impl<R: Read> Read for ProgressReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if let Some(p) = self.progress {
            p.fetch_add(n as u64, Ordering::Relaxed);
        }
        Ok(n)
    }
}

/// Byte-rate limited writer (backups.write_limit, in MiB/s).
pub struct RateLimitedWriter<W: Write> {
    inner: W,
    bytes_per_sec: u64,
    window_start: Instant,
    window_bytes: u64,
}

impl<W: Write> RateLimitedWriter<W> {
    pub fn new(inner: W, bytes_per_sec: u64) -> Self {
        Self {
            inner,
            bytes_per_sec,
            window_start: Instant::now(),
            window_bytes: 0,
        }
    }

    pub fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: Write> Write for RateLimitedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.bytes_per_sec > 0 {
            let elapsed = self.window_start.elapsed();
            if elapsed >= Duration::from_secs(1) {
                self.window_start = Instant::now();
                self.window_bytes = 0;
            } else if self.window_bytes >= self.bytes_per_sec {
                std::thread::sleep(Duration::from_secs(1) - elapsed);
                self.window_start = Instant::now();
                self.window_bytes = 0;
            }
        }
        let n = self.inner.write(buf)?;
        self.window_bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Byte-rate limited reader (restores).
pub struct RateLimitedReader<R: Read> {
    inner: R,
    bytes_per_sec: u64,
    window_start: Instant,
    window_bytes: u64,
}

impl<R: Read> RateLimitedReader<R> {
    pub fn new(inner: R, bytes_per_sec: u64) -> Self {
        Self {
            inner,
            bytes_per_sec,
            window_start: Instant::now(),
            window_bytes: 0,
        }
    }
}

impl<R: Read> Read for RateLimitedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.bytes_per_sec > 0 {
            let elapsed = self.window_start.elapsed();
            if elapsed >= Duration::from_secs(1) {
                self.window_start = Instant::now();
                self.window_bytes = 0;
            } else if self.window_bytes >= self.bytes_per_sec {
                std::thread::sleep(Duration::from_secs(1) - elapsed);
                self.window_start = Instant::now();
                self.window_bytes = 0;
            }
        }
        let n = self.inner.read(buf)?;
        self.window_bytes += n as u64;
        Ok(n)
    }
}

/// Writer used for archives created inside the server root; it charges the quota.
struct FsQuotaWriter<'a> {
    fs: &'a Filesystem,
    file: std::fs::File,
    written: i64,
}

impl Write for FsQuotaWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if !self.fs.can_fit(buf.len() as i64) {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "filesystem: not enough disk space",
            ));
        }
        let n = self.file.write(buf)?;
        self.fs.usage.fetch_add(n as i64, Ordering::Relaxed);
        self.written += n as i64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Wings `CompressFiles`: writes `archive-<RFC3339 without colons>.tar.gz` into `dir`.
pub fn compress_files(
    fs: &Filesystem,
    dir: &str,
    files: &[String],
    level: CompressionLevel,
    progress: &Progress,
) -> FsResult<FileInfo> {
    let stamp = chrono::Local::now()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        .replace(':', "");
    let name = format!("archive-{stamp}");
    let dir_rel = clean_rel(dir);
    let target_dir = fs.root().open_dir(&dir_rel)?;
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    {
        use cap_std::fs::OpenOptionsExt;
        opts.mode(0o644);
    }
    let mut chosen = None;
    for i in 0..=100 {
        let candidate = if i == 0 {
            format!("{name}.tar.gz")
        } else {
            format!("{name}-{i}.tar.gz")
        };
        match target_dir.open_with(&candidate, &opts) {
            Ok(f) => {
                chosen = Some((candidate, f.into_std()));
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && i < 100 => continue,
            Err(e) => return Err(e.into()),
        }
    }
    let (fname, file) = chosen.ok_or(FsError::Exists)?;
    let writer = FsQuotaWriter {
        fs,
        file,
        written: 0,
    };
    let a = ArchiveOptions {
        base_dir: dir.to_string(),
        files: files.to_vec(),
        ignore: None,
        skip_denylisted: true,
        compression: level,
    };
    let rel_path = if dir_rel == Path::new(".") {
        PathBuf::from(&fname)
    } else {
        dir_rel.join(&fname)
    };
    let made = archive_size(fs, &a).and_then(|total| {
        progress.start(total, false);
        stream_archive(fs, &a, writer, None, Some(&progress.done))
    });
    match made {
        Ok(mut w) => {
            w.flush()?;
            let st = rustix::fs::fstat(&w.file)?;
            let _ = fs.chown(&rel_path.to_string_lossy());
            Ok(FileInfo::from_stat(&fname, &st))
        }
        Err(e) => {
            let _ = fs.delete(&rel_path.to_string_lossy());
            Err(match e {
                FsError::Io(ref io) if io.kind() == io::ErrorKind::StorageFull => {
                    FsError::DiskSpace
                }
                other => other,
            })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Compression {
    None,
    Gzip,
    Bzip2,
    Xz,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Zip,
    Tar(Compression),
    Single(Compression),
}

fn sniff_compression(head: &[u8]) -> Compression {
    if head.starts_with(b"\x1f\x8b") {
        Compression::Gzip
    } else if head.starts_with(b"BZh") {
        Compression::Bzip2
    } else if head.starts_with(b"\xfd7zXZ\x00") {
        Compression::Xz
    } else {
        Compression::None
    }
}

fn is_tar_header(b: &[u8]) -> bool {
    if b.len() >= 262 && &b[257..262] == b"ustar" {
        return true;
    }
    // Old v7 tars: validate the header checksum.
    if b.len() < 512 {
        return false;
    }
    let stored = std::str::from_utf8(&b[148..156])
        .ok()
        .map(|s| s.trim_matches(|c: char| c == '\0' || c == ' '))
        .and_then(|s| u32::from_str_radix(s, 8).ok());
    let Some(stored) = stored else { return false };
    let mut sum: u32 = 0;
    for (i, c) in b[..512].iter().enumerate() {
        sum += if (148..156).contains(&i) {
            32
        } else {
            *c as u32
        };
    }
    sum == stored && b[0] != 0
}

fn decoder<R: Read + Send + 'static>(c: Compression, r: R) -> io::Result<Box<dyn Read + Send>> {
    Ok(match c {
        Compression::None => Box::new(r),
        Compression::Gzip => Box::new(flate2::read::MultiGzDecoder::new(r)),
        Compression::Bzip2 => Box::new(bzip2::read::MultiBzDecoder::new(r)),
        Compression::Xz => {
            // lzma-rs has no streaming Read adapter; decode on a helper thread into a pipe.
            let (reader, mut writer) = io::pipe()?;
            let handle = std::thread::spawn(move || {
                let mut input = BufReader::new(r);
                lzma_rs::xz_decompress(&mut input, &mut writer)
                    .map_err(|e| io::Error::other(e.to_string()))
            });
            Box::new(XzPipe {
                reader,
                handle: Some(handle),
            })
        }
    })
}

/// Reader side of an xz decompression running on a helper thread.
struct XzPipe {
    reader: io::PipeReader,
    handle: Option<std::thread::JoinHandle<io::Result<()>>>,
}

impl Read for XzPipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.reader.read(buf)?;
        if n == 0 {
            if let Some(h) = self.handle.take() {
                match h.join() {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => return Err(e),
                    Err(_) => return Err(io::Error::other("xz decoder panicked")),
                }
            }
        }
        Ok(n)
    }
}

/// Reads the first bytes of `r` and returns them together with a reader that replays
/// them before continuing with the rest of the stream.
/// A reader with its first bytes replayed in front of it.
type Peeked<R> = io::Chain<Cursor<Vec<u8>>, R>;

fn peek<R: Read>(mut r: R, n: usize) -> io::Result<(Vec<u8>, Peeked<R>)> {
    let mut buf = vec![0u8; n];
    let mut got = 0;
    while got < n {
        let k = r.read(&mut buf[got..])?;
        if k == 0 {
            break;
        }
        got += k;
    }
    buf.truncate(got);
    Ok((buf.clone(), Cursor::new(buf).chain(r)))
}

fn identify(fs: &Filesystem, rel: &Path) -> FsResult<Kind> {
    let mut f = open_regular(fs.root(), rel)?;
    let mut head = vec![0u8; 512];
    let n = read_full(&mut f, &mut head)?;
    head.truncate(n);
    if head.starts_with(b"LZIP") {
        return Err(FsError::UnknownArchive);
    }
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        return Ok(Kind::Zip);
    }
    let c = sniff_compression(&head);
    if c == Compression::None {
        return if is_tar_header(&head) {
            Ok(Kind::Tar(Compression::None))
        } else {
            Err(FsError::UnknownArchive)
        };
    }
    use std::io::Seek;
    f.seek(io::SeekFrom::Start(0))?;
    let mut dec = decoder(c, f)?;
    let mut inner = vec![0u8; 512];
    let n = read_full(&mut dec, &mut inner).unwrap_or(0);
    inner.truncate(n);
    let name = rel.to_string_lossy().to_lowercase();
    if is_tar_header(&inner)
        || name.contains(".tar")
        || name.ends_with(".tgz")
        || name.ends_with(".tbz2")
        || name.ends_with(".txz")
    {
        Ok(Kind::Tar(c))
    } else {
        Ok(Kind::Single(c))
    }
}

fn read_full<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..])? {
            0 => break,
            k => got += k,
        }
    }
    Ok(got)
}

const MAX_ENTRY_NAME: usize = 4096;

/// Wings `SpaceAvailableForDecompression`: sums the uncompressed size of all entries
/// and checks it against the quota.
pub fn space_available_for_decompression(
    fs: &Filesystem,
    dir: &str,
    file: &str,
    progress: &Arc<Progress>,
) -> FsResult<()> {
    let rel = clean_rel(&format!("{dir}/{file}"));
    let kind = identify(fs, &rel)?;
    if fs.max_disk() <= 0 {
        return Ok(());
    }
    let mut size: i64 = 0;
    let mut add = |name_len: usize, n: i64| -> FsResult<()> {
        if name_len > MAX_ENTRY_NAME {
            return Err(FsError::Other(
                "filesystem: archive contains an entry with a name that is too long".into(),
            ));
        }
        if n <= 0 {
            return Ok(());
        }
        size = size.checked_add(n).ok_or(FsError::DiskSpace)?;
        if !fs.could_fit(size) {
            return Err(FsError::DiskSpace);
        }
        Ok(())
    };
    let f = open_regular(fs.root(), &rel)?;
    match kind {
        Kind::Zip => {
            let mut z = zip::ZipArchive::new(f).map_err(|e| FsError::Other(e.to_string()))?;
            for i in 0..z.len() {
                let e = z
                    .by_index_raw(i)
                    .map_err(|e| FsError::Other(e.to_string()))?;
                add(e.name_raw().len(), e.size().min(i64::MAX as u64) as i64)?;
            }
        }
        Kind::Tar(c) => {
            let f = Counted::archive(f, progress, true)?;
            let mut ar = tar::Archive::new(decoder(c, f)?);
            for e in ar.entries()? {
                let e = e?;
                let len = e.path_bytes().len();
                add(len, e.header().size().unwrap_or(0) as i64)?;
            }
        }
        Kind::Single(_) => {
            let st = rustix::fs::fstat(&f)?;
            add(file.len(), st.st_size)?;
        }
    }
    Ok(())
}

/// Wings `DecompressFile`: extracts an archive into `dir`, skipping denylisted entries.
pub fn decompress_file(
    fs: &Filesystem,
    dir: &str,
    file: &str,
    progress: &Arc<Progress>,
) -> FsResult<()> {
    let rel = clean_rel(&format!("{dir}/{file}"));
    let kind = identify(fs, &rel)?;
    let f = open_regular(fs.root(), &rel)?;
    match kind {
        Kind::Zip => extract_zip(fs, dir, f, progress),
        Kind::Tar(c) => extract_tar(
            fs,
            dir,
            decoder(c, Counted::archive(f, progress, false)?)?,
            false,
        ),
        Kind::Single(c) => {
            let base = Path::new(file)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let stripped = base
                .strip_suffix(".gz")
                .or_else(|| base.strip_suffix(".bz2"))
                .or_else(|| base.strip_suffix(".xz"))
                .unwrap_or(&base)
                .to_string();
            let parent = Path::new(file)
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let target = format!("{dir}/{parent}/{stripped}");
            if fs.is_ignored(&[&target]).is_err() {
                return Ok(());
            }
            fs.write_from_sync(&target, decoder(c, Counted::archive(f, progress, false)?)?)?;
            Ok(())
        }
    }
}

/// Extracts a tar.gz stream into the server root (incoming transfers keep denylisted files).
pub fn extract_transfer<R: Read + Send + 'static>(fs: &Filesystem, r: R) -> FsResult<()> {
    let (head, r) = peek(r, 4)?;
    let c = sniff_compression(&head);
    extract_tar(fs, "/", decoder(c, r)?, true)
}

pub fn extract_tar<R: Read>(fs: &Filesystem, dir: &str, r: R, keep_denylist: bool) -> FsResult<()> {
    let mut ar = tar::Archive::new(r);
    for entry in ar.entries()? {
        let mut entry = entry?;
        let name = String::from_utf8_lossy(&entry.path_bytes()).to_string();
        let p = format!("{}/{}", dir.trim_end_matches('/'), name);
        if !keep_denylist && fs.is_ignored(&[&p]).is_err() {
            continue;
        }
        let header = entry.header();
        let et = header.entry_type();
        let mode = header.mode().unwrap_or(0o644);
        let mtime = header.mtime().unwrap_or(0);
        match et {
            tar::EntryType::Directory => {
                fs.mkdir_all(&p)?;
            }
            tar::EntryType::Symlink => {
                let target = entry
                    .link_name_bytes()
                    .map(|b| String::from_utf8_lossy(&b).to_string())
                    .unwrap_or_default();
                if target.is_empty() {
                    continue;
                }
                let rel = clean_rel(&p);
                if let Some(parent) = rel.parent().filter(|x| !x.as_os_str().is_empty()) {
                    fs.mkdir_all(&parent.to_string_lossy())?;
                }
                match fs.symlink(&target, &p) {
                    Ok(()) | Err(FsError::Exists) => {}
                    Err(e) => return Err(e),
                }
            }
            tar::EntryType::Regular | tar::EntryType::Continuous | tar::EntryType::GNUSparse => {
                let size = entry.size() as i64;
                fs.write_sync(&p, &mut entry, size, mode)?;
                let _ = fs.set_times(&p, std::time::UNIX_EPOCH + Duration::from_secs(mtime));
            }
            _ => continue,
        }
    }
    Ok(())
}

fn extract_zip(
    fs: &Filesystem,
    dir: &str,
    f: std::fs::File,
    progress: &Arc<Progress>,
) -> FsResult<()> {
    let mut z = zip::ZipArchive::new(f).map_err(|e| FsError::Other(e.to_string()))?;
    let mut total = 0u64;
    for i in 0..z.len() {
        let e = z
            .by_index_raw(i)
            .map_err(|e| FsError::Other(e.to_string()))?;
        total = total.saturating_add(e.size());
    }
    progress.start(total, false);
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| FsError::Other(e.to_string()))?;
        let name = e.name().map_err(|e| FsError::Other(e.to_string()))?;
        let p = format!("{}/{}", dir.trim_end_matches('/'), name);
        if fs.is_ignored(&[&p]).is_err() {
            progress.done.fetch_add(e.size(), Ordering::Relaxed);
            continue;
        }
        if e.is_dir() {
            fs.mkdir_all(&p)?;
            continue;
        }
        let mode = e.unix_mode().unwrap_or(0o644);
        if mode & 0o170000 == 0o120000 {
            // A symlink target is a path; cap it so a crafted entry that declares
            // a huge size can't be read fully into memory (a symlink path longer
            // than this is invalid anyway).
            let mut target = String::new();
            e.take(4096).read_to_string(&mut target)?;
            match fs.symlink(&target, &p) {
                Ok(()) | Err(FsError::Exists) => {}
                Err(e) => return Err(e),
            }
            continue;
        }
        let size = e.size() as i64;
        let read = Counted {
            inner: &mut e,
            progress: progress.clone(),
        };
        fs.write_sync(&p, read, size, mode & 0o7777)?;
        if let Some(dt) = e.last_modified() {
            if let Ok(t) = time_from_zip(dt) {
                let _ = fs.set_times(&p, t);
            }
        }
    }
    Ok(())
}

fn time_from_zip(dt: zip::DateTime) -> Result<std::time::SystemTime, ()> {
    use chrono::{NaiveDate, TimeZone};
    let d =
        NaiveDate::from_ymd_opt(dt.year() as i32, dt.month() as u32, dt.day() as u32).ok_or(())?;
    let t = d
        .and_hms_opt(dt.hour() as u32, dt.minute() as u32, dt.second() as u32)
        .ok_or(())?;
    let local = chrono::Local.from_local_datetime(&t).single().ok_or(())?;
    Ok(std::time::UNIX_EPOCH + Duration::from_secs(local.timestamp().max(0) as u64))
}

/// Restores a backup tarball, calling `on_entry` with each path for progress messages.
pub fn restore_tar_gz<R: Read, F: FnMut(&str)>(
    fs: &Filesystem,
    r: R,
    mut on_entry: F,
) -> FsResult<()> {
    let mut ar = tar::Archive::new(flate2::read::MultiGzDecoder::new(r));
    for entry in ar.entries()? {
        let mut entry = entry?;
        let name = String::from_utf8_lossy(&entry.path_bytes()).to_string();
        on_entry(&name);
        let header = entry.header();
        let mode = header.mode().unwrap_or(0o644);
        let mtime = header.mtime().unwrap_or(0);
        match header.entry_type() {
            tar::EntryType::Directory => fs.create_directory(&name, "/")?,
            tar::EntryType::Symlink => {
                let target = entry
                    .link_name_bytes()
                    .map(|b| String::from_utf8_lossy(&b).to_string())
                    .unwrap_or_default();
                if target.is_empty() {
                    continue;
                }
                let parent = Path::new(&name)
                    .parent()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default();
                fs.create_directory(&parent, "/")?;
                match fs.symlink(&target, &name) {
                    Ok(()) | Err(FsError::Exists) => {}
                    Err(e) => return Err(e),
                }
            }
            tar::EntryType::Regular | tar::EntryType::Continuous => {
                let size = entry.size() as i64;
                fs.write_sync(&name, &mut entry, size, mode)?;
                let _ = fs.set_times(&name, std::time::UNIX_EPOCH + Duration::from_secs(mtime));
            }
            _ => continue,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fs() -> (tempfile::TempDir, Arc<Filesystem>) {
        let tmp = tempfile::tempdir().unwrap();
        let fs = Filesystem::new(
            tmp.path().join("root"),
            0,
            &["denied.txt".to_string()],
            150,
            0,
            0,
        )
        .unwrap();
        (tmp, fs)
    }

    #[test]
    fn compress_then_decompress_round_trip() {
        let (_t, fs) = fs();
        fs.write_sync("data/a.txt", &b"alpha"[..], 5, 0o644)
            .unwrap();
        fs.write_sync("data/sub/b.bin", &[1u8, 2, 3, 4][..], 4, 0o755)
            .unwrap();
        fs.write_sync("data/denied.txt", &b"no"[..], 2, 0o644)
            .unwrap();
        fs.symlink("a.txt", "data/link").unwrap();
        let p = Arc::new(Progress::default());
        let info =
            compress_files(&fs, "/", &["data".into()], CompressionLevel::BestSpeed, &p).unwrap();
        assert!(info.name.starts_with("archive-") && info.name.ends_with(".tar.gz"));
        assert!(!info.name.contains(':'));
        // Only what goes in is counted: not the denied file.
        assert_eq!(p.total.load(Ordering::Relaxed), 9);
        assert_eq!(p.done.load(Ordering::Relaxed), 9);
        fs.rename("data", "old").unwrap();
        space_available_for_decompression(&fs, "/", &info.name, &p).unwrap();
        decompress_file(&fs, "/", &info.name, &p).unwrap();
        assert_eq!(p.total.load(Ordering::Relaxed), info.size as u64);
        let read = p.done.load(Ordering::Relaxed);
        assert!(read > 0 && read <= info.size as u64, "{read}");
        assert_eq!(
            std::fs::read(fs.path().join("data/a.txt")).unwrap(),
            b"alpha"
        );
        assert_eq!(
            std::fs::read(fs.path().join("data/sub/b.bin")).unwrap(),
            [1, 2, 3, 4]
        );
        assert!(!fs.path().join("data/denied.txt").exists());
        assert_eq!(
            std::fs::read_link(fs.path().join("data/link")).unwrap(),
            Path::new("a.txt")
        );
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(fs.path().join("data/sub/b.bin"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(m & 0o777, 0o755);
    }

    #[test]
    fn only_the_picked_folders_are_entered() {
        let (_t, fs) = fs();
        for f in ["a/b/c.txt", "a/bb/d.txt", "ab/e.txt", "top.txt"] {
            fs.write_sync(f, &b"1234"[..], 4, 0o644).unwrap();
        }
        let size = |base: &str, files: &[&str]| {
            let opts = ArchiveOptions {
                base_dir: base.into(),
                files: files.iter().map(|f| f.to_string()).collect(),
                ignore: None,
                skip_denylisted: true,
                compression: CompressionLevel::BestSpeed,
            };
            let done = AtomicU64::new(0);
            stream_archive(&fs, &opts, Vec::new(), None, Some(&done)).unwrap();
            let size = archive_size(&fs, &opts).unwrap();
            assert_eq!(done.load(Ordering::Relaxed), size);
            size
        };
        assert_eq!(size("/", &["a"]), 8);
        assert_eq!(size("/", &["a/b"]), 4);
        assert_eq!(size("/", &["/a/bb/", "top.txt"]), 8);
        assert_eq!(size("/a", &["b"]), 4);
        assert_eq!(size("/", &["nothing"]), 0);
        assert_eq!(size("/", &[]), 16);
    }

    #[test]
    fn zip_and_single_gzip_extraction() {
        let (_t, fs) = fs();
        let p = Arc::new(Progress::default());
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            z.add_directory("plugins/", o).unwrap();
            z.start_file("plugins/x.yml", o).unwrap();
            z.write_all(b"key: value\n").unwrap();
            z.start_file("../../evil.txt", o).unwrap();
            z.write_all(b"evil").unwrap();
            z.finish().unwrap();
        }
        fs.write_sync(
            "pack.zip",
            Cursor::new(buf.get_ref().clone()),
            buf.get_ref().len() as i64,
            0o644,
        )
        .unwrap();
        decompress_file(&fs, "/", "pack.zip", &p).unwrap();
        // "key: value\n" and "evil".
        assert_eq!(p.total.load(Ordering::Relaxed), 15);
        assert_eq!(p.done.load(Ordering::Relaxed), 15);
        assert_eq!(
            std::fs::read(fs.path().join("plugins/x.yml")).unwrap(),
            b"key: value\n"
        );
        assert!(fs.path().join("evil.txt").exists());
        assert!(!fs.path().parent().unwrap().join("evil.txt").exists());

        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(b"plain gz").unwrap();
        let data = gz.finish().unwrap();
        fs.write_sync(
            "note.txt.gz",
            Cursor::new(data.clone()),
            data.len() as i64,
            0o644,
        )
        .unwrap();
        decompress_file(&fs, "/", "note.txt.gz", &p).unwrap();
        assert_eq!(
            std::fs::read(fs.path().join("note.txt")).unwrap(),
            b"plain gz"
        );

        fs.write_sync("not-an-archive.txt", &b"hello there"[..], 11, 0o644)
            .unwrap();
        assert!(matches!(
            decompress_file(&fs, "/", "not-an-archive.txt", &p),
            Err(FsError::UnknownArchive)
        ));
    }

    #[test]
    fn zip_links_lead_nowhere_outside() {
        let (t, fs) = fs();
        let outside = t.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            z.add_symlink("link", outside.to_str().unwrap(), o).unwrap();
            z.start_file("link/evil.txt", o).unwrap();
            z.write_all(b"evil").unwrap();
            z.finish().unwrap();
        }
        let data = buf.into_inner();
        fs.write_sync("a.zip", &data[..], data.len() as i64, 0o644)
            .unwrap();
        let _ = decompress_file(&fs, "/", "a.zip", &Arc::new(Progress::default()));
        assert!(!outside.join("evil.txt").exists());
    }

    #[test]
    fn backup_stream_honours_ignore_and_restores() {
        let (_t, fs) = fs();
        fs.write_sync("world/level.dat", &b"lvl"[..], 3, 0o644)
            .unwrap();
        fs.write_sync("logs/latest.log", &b"log"[..], 3, 0o644)
            .unwrap();
        let opts = ArchiveOptions {
            base_dir: "/".into(),
            files: vec![],
            ignore: Some(Matcher::from_str("logs/\n")),
            skip_denylisted: false,
            compression: CompressionLevel::BestSpeed,
        };
        let out = stream_archive(&fs, &opts, Vec::new(), None, None).unwrap();
        fs.truncate_root().unwrap();
        let mut seen = vec![];
        let p = Arc::new(Progress::default());
        p.stage("restoring", out.len() as u64);
        let input = Counted::new(Cursor::new(out.clone()), p.clone());
        restore_tar_gz(&fs, input, |n| seen.push(n.to_string())).unwrap();
        assert_eq!(p.done.load(Ordering::Relaxed), out.len() as u64);
        assert_eq!(seen, vec!["world/level.dat"]);
        assert!(fs.path().join("world/level.dat").exists());
        assert!(!fs.path().join("logs").exists());
        assert_eq!(
            std::fs::read(fs.path().join("world/level.dat")).unwrap(),
            b"lvl"
        );
        // A backup that was cut short is an error, not a restore that looks fine.
        let cut = Cursor::new(out[..out.len() / 2].to_vec());
        assert!(restore_tar_gz(&fs, cut, |_| {}).is_err());
    }
}
