//! Deleted files that can be brought back (Ribbon only; Pterodactyl's delete stays
//! for good). They are moved out of the server's folder, next to the folders of all
//! servers: `.ribbon-trash/<server>/<entry>/data`, with where they were in
//! `meta.json`. So the game, SFTP, listings, backups and transfers never see them.
//!
//! They count toward the server's disk limit, or it would be no limit. When
//! something doesn't fit, the oldest go first, and after a week they go anyway.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use rustix::fs::{AtFlags, Mode, OFlags};
use serde::{Deserialize, Serialize};

use super::{clean_abs, clean_rel, split_parent, walk, Filesystem, FsError, FsResult, WalkAction};

pub const KEEP_DAYS: u64 = 7;
const FOLDER: &str = ".ribbon-trash";
const DATA: &str = "data";
const META: &str = "meta.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Meta {
    path: String,
    size: i64,
    directory: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub id: String,
    /// Where it was, from the server's root.
    pub path: String,
    pub size: i64,
    pub directory: bool,
    /// Unix time in seconds.
    pub deleted_at: i64,
}

pub fn path_for(root: &Path) -> PathBuf {
    let name = root.file_name().unwrap_or_default();
    root.parent()
        .unwrap_or(Path::new("/"))
        .join(FOLDER)
        .join(name)
}

fn now_ms() -> u64 {
    let d = SystemTime::now().duration_since(UNIX_EPOCH);
    d.unwrap_or_default().as_millis() as u64
}

/// When an entry was deleted is the first part of its id, so ids sort by age.
fn deleted_ms(id: &str) -> Option<u64> {
    let (ms, rest) = id.split_once('-')?;
    let ok = ms.len() == 13 && rest.len() == 8 && rest.bytes().all(|b| b.is_ascii_hexdigit());
    ms.parse().ok().filter(|_| ok)
}

impl Filesystem {
    fn trash_dir(&self) -> io::Result<Dir> {
        Dir::open_ambient_dir(&self.trash_path, ambient_authority())
    }

    fn make_trash_dir(&self) -> io::Result<Dir> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(&self.trash_path)?;
        let own = Some(self.trash_path.as_path());
        for p in [self.trash_path.parent(), own].into_iter().flatten() {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))?;
        }
        self.trash_dir()
    }

    /// Bytes in the trash; part of `cached_usage`.
    pub fn trash_size(&self) -> i64 {
        self.trash_size.load(Ordering::Relaxed)
    }

    fn change_trash_size(&self, delta: i64) {
        let size = self.trash_size().saturating_add(delta).max(0);
        self.trash_size.store(size, Ordering::Relaxed);
    }

    /// Oldest first.
    pub fn trash_entries(&self) -> Vec<Entry> {
        let Ok(dir) = self.trash_dir() else {
            return vec![];
        };
        let Ok(list) = dir.entries() else {
            return vec![];
        };
        let ids = list
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok());
        let mut out: Vec<Entry> = ids.filter_map(|id| read_entry(&dir, &id)).collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Moves a file or folder into the trash. What the server uses stays the same.
    pub fn trash(&self, p: &str) -> FsResult<Entry> {
        let rel = clean_rel(p);
        if rel == Path::new(".") {
            return Err(FsError::PathResolution(p.to_string()));
        }
        let st = self.lstat_rel(&rel)?;
        let size = if st.is_dir() {
            // Nested too deeply to look through.
            self.directory_size(&rel.to_string_lossy())
                .map_err(|_| FsError::NoTrash)?
        } else if st.is_regular() {
            st.size
        } else {
            0
        };
        let meta = Meta {
            path: clean_abs(p),
            size,
            directory: st.is_dir(),
        };
        let _g = self.trash_lock.lock();
        let trash = self.make_trash_dir()?;
        let id = format!("{:013}-{:08x}", now_ms(), rand::random::<u32>());
        trash.create_dir(&id)?;
        let moved = (|| -> FsResult<()> {
            let entry = trash.open_dir(&id)?;
            entry.write(META, serde_json::to_vec(&meta).unwrap_or_default())?;
            self.root.rename(&rel, &entry, DATA).map_err(|e| {
                // The server's folder is a disk of its own.
                if e.raw_os_error() == Some(libc::EXDEV) {
                    FsError::NoTrash
                } else {
                    e.into()
                }
            })
        })();
        if let Err(e) = moved {
            let _ = remove_entry(&trash, &id);
            return Err(e);
        }
        self.change_trash_size(size);
        // The game wrote it and it wasn't counted yet: count again at the next look.
        if self.trash_size() > self.cached_usage() {
            self.mark_stale();
        }
        read_entry(&trash, &id).ok_or(FsError::NotExist)
    }

    /// Brings an entry back to where it was, under another name when that one is
    /// taken. Gives the path it has now.
    pub fn restore_from_trash(&self, id: &str) -> FsResult<String> {
        let _g = self.trash_lock.lock();
        let trash = self.trash_dir()?;
        let e = read_entry(&trash, id).ok_or(FsError::NotExist)?;
        let slash = if e.directory { "/" } else { "" };
        self.is_ignored(&[&format!("{}{slash}", e.path)])?;
        let rel = clean_rel(&e.path);
        let (parent, name) = split_parent(&rel);
        self.mkdir_all_rel(&parent)?;
        let dir = self.root.open_dir(&parent)?;
        let name = free_name(&dir, &name, e.directory).ok_or(FsError::Exists)?;
        let target = format!("{}/{name}", clean_abs(&parent.to_string_lossy()));
        self.is_ignored(&[&format!("{target}{slash}")])?;
        trash.open_dir(id)?.rename(DATA, &dir, &name)?;
        self.change_trash_size(-e.size);
        if let Err(err) = remove_entry(&trash, id) {
            tracing::warn!(error = %err, "failed to remove an empty trash entry");
        }
        Ok(clean_abs(&target))
    }

    /// Deletes these entries for good, or all of them.
    pub fn empty_trash(&self, ids: Option<&[String]>) -> FsResult<()> {
        let _g = self.trash_lock.lock();
        for e in self.trash_entries() {
            if ids.is_none_or(|ids| ids.contains(&e.id)) {
                self.drop_entry(&e)?;
            }
        }
        Ok(())
    }

    fn drop_entry(&self, e: &Entry) -> FsResult<()> {
        remove_entry(&self.trash_dir()?, &e.id)?;
        self.change_trash_size(-e.size);
        self.add_usage(-e.size);
        Ok(())
    }

    /// Whether `size` more bytes fit once the trash is given up. Gives up nothing.
    pub fn could_fit(&self, size: i64) -> bool {
        let limit = self.max_disk();
        let kept = self.cached_usage().saturating_sub(self.trash_size());
        limit <= 0 || kept.saturating_add(size) <= limit
    }

    /// Deletes the oldest entries until `size` more bytes fit. Leaves the trash alone
    /// when that wouldn't be enough.
    pub(super) fn make_room(&self, size: i64) -> bool {
        let over = || {
            self.cached_usage()
                .saturating_add(size)
                .saturating_sub(self.max_disk())
        };
        if self.trash_size() <= 0 || !self.could_fit(size) {
            return false;
        }
        let _g = self.trash_lock.lock();
        for e in self.trash_entries() {
            if over() <= 0 {
                break;
            }
            tracing::info!(path = %self.root_path.display(), size = e.size, "deleting from the trash to make room");
            if let Err(err) = self.drop_entry(&e) {
                tracing::warn!(error = %err, "failed to delete from the trash");
                break;
            }
        }
        over() <= 0
    }

    /// Deletes what is older than a week, and what an interrupted delete left behind.
    pub fn expire_trash(&self) {
        self.expire_trash_before(now_ms().saturating_sub(KEEP_DAYS * 86_400_000));
    }

    fn expire_trash_before(&self, before: u64) {
        let Ok(dir) = self.trash_dir() else { return };
        let _g = self.trash_lock.lock();
        for e in self.trash_entries() {
            if deleted_ms(&e.id).is_some_and(|t| t < before) {
                if let Err(err) = self.drop_entry(&e) {
                    tracing::warn!(error = %err, "failed to delete from the trash");
                }
            }
        }
        let Ok(list) = dir.entries() else { return };
        for id in list
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
        {
            if deleted_ms(&id).is_some() && read_entry(&dir, &id).is_none() {
                let _ = remove_entry(&dir, &id);
            }
        }
    }

    /// Walks the trash: a process of the server can still write to a file it had open.
    pub(super) fn measure_trash(&self) -> i64 {
        let Ok(dir) = self.trash_dir() else {
            self.trash_size.store(0, Ordering::Relaxed);
            return 0;
        };
        let mut seen = std::collections::HashSet::new();
        let mut total = 0i64;
        let walked = walk(&dir, Path::new(""), &mut |_, _, rel, st| {
            let counts = st.is_regular()
                && rel
                    .components()
                    .nth(1)
                    .is_some_and(|c| c.as_os_str() == DATA);
            if counts && (st.nlink <= 1 || seen.insert(st.ino)) {
                total += st.size;
            }
            Ok(WalkAction::Continue)
        });
        if walked.is_err() {
            total = self.trash_entries().iter().map(|e| e.size).sum();
        }
        self.trash_size.store(total, Ordering::Relaxed);
        total
    }

    /// For a server that is deleted.
    pub fn remove_trash_folder(&self) -> io::Result<()> {
        let _g = self.trash_lock.lock();
        match self.trash_dir() {
            Ok(dir) => clear(&dir)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
        std::fs::remove_dir(&self.trash_path)
    }
}

fn read_entry(trash: &Dir, id: &str) -> Option<Entry> {
    let deleted = deleted_ms(id)?;
    let dir = trash.open_dir(id).ok()?;
    let meta: Meta = serde_json::from_slice(&dir.read(META).ok()?).ok()?;
    dir.symlink_metadata(DATA).ok()?;
    Some(Entry {
        id: id.to_string(),
        path: meta.path,
        size: meta.size,
        directory: meta.directory,
        deleted_at: (deleted / 1000) as i64,
    })
}

/// `config.yml`, or `config restored.yml` when there is one again.
fn free_name(dir: &Dir, name: &str, directory: bool) -> Option<String> {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && !directory => name.split_at(i),
        _ => (name, ""),
    };
    let mut names = std::iter::once(name.to_string())
        .chain(std::iter::once(format!("{stem} restored{ext}")))
        .chain((1..100).map(|i| format!("{stem} restored {i}{ext}")));
    names.find(|n| dir.symlink_metadata(n).is_err())
}

fn remove_entry(trash: &Dir, id: &str) -> io::Result<()> {
    let dir = trash.open_dir(id)?;
    // Without the note it is no entry any more: what is half deleted can't be restored.
    match dir.remove_file(META) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => clear(&dir)?,
    }
    trash.remove_dir(id)
}

/// Empties a directory without going down into it: folders inside folders are moved
/// up first. A server can nest folders deeper than a recursive delete survives, and
/// this runs by itself.
fn clear(top: &Dir) -> io::Result<()> {
    let tag = format!("{:016x}", rand::random::<u64>());
    let mut moved = 0u64;
    let mut stuck = 0;
    loop {
        let names = names_in(top)?;
        if names.is_empty() {
            return Ok(());
        }
        let before = moved;
        let mut removed = false;
        for (name, is_dir) in names {
            if !is_dir {
                rustix::fs::unlinkat(top, name.as_os_str(), AtFlags::empty())?;
                removed = true;
                continue;
            }
            let fd = rustix::fs::openat(
                top,
                name.as_os_str(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?;
            let sub = Dir::from_std_file(std::fs::File::from(fd));
            for (child, child_is_dir) in names_in(&sub)? {
                if child_is_dir {
                    moved += 1;
                    rustix::fs::renameat(&sub, child.as_os_str(), top, format!("{tag}-{moved}"))?;
                } else {
                    rustix::fs::unlinkat(&sub, child.as_os_str(), AtFlags::empty())?;
                }
            }
            match rustix::fs::unlinkat(top, name.as_os_str(), AtFlags::REMOVEDIR) {
                Ok(()) => removed = true,
                // Something was put in meanwhile: next round.
                Err(e) if e == rustix::io::Errno::NOTEMPTY => {}
                Err(e) => return Err(e.into()),
            }
        }
        stuck = if removed || moved > before {
            0
        } else {
            stuck + 1
        };
        if stuck > 10 {
            return Err(io::Error::other("the folder keeps filling up"));
        }
    }
}

fn names_in(dir: &Dir) -> io::Result<Vec<(OsString, bool)>> {
    let mut out = vec![];
    for e in dir.entries()? {
        let e = e?;
        out.push((e.file_name(), e.file_type()?.is_dir()));
    }
    Ok(out)
}

/// Looks at the trash of every server once an hour.
pub fn spawn_cleaner(
    manager: std::sync::Arc<crate::server::manager::Manager>,
    shutdown: tokio_util::sync::CancellationToken,
) {
    tokio::spawn(async move {
        let mut t = tokio::time::interval(Duration::from_secs(3600));
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = t.tick() => for s in manager.all() {
                    let fs = s.fs.clone();
                    let _ = tokio::task::spawn_blocking(move || fs.expire_trash()).await;
                },
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn fs(limit: i64) -> (tempfile::TempDir, Arc<Filesystem>) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("volumes/server-1");
        let fs = Filesystem::new(root, limit, &["denied.txt".into()], 150, 0, 0).unwrap();
        (tmp, fs)
    }

    fn put(fs: &Filesystem, p: &str, data: &[u8]) {
        fs.write_sync(p, data, data.len() as i64, 0o640).unwrap();
    }

    fn read(fs: &Filesystem, p: &str) -> Vec<u8> {
        std::fs::read(fs.path().join(p)).unwrap()
    }

    #[test]
    fn deleted_files_come_back_as_they_were() {
        use std::os::unix::fs::PermissionsExt;
        let (tmp, fs) = fs(0);
        put(&fs, "plugins/a/config.yml", b"one: 1");
        put(&fs, "plugins/a/deep/b.bin", &[7; 100]);
        fs.symlink("config.yml", "plugins/a/link").unwrap();
        let e = fs.trash("/plugins/a").unwrap();
        assert_eq!(
            (e.path.as_str(), e.size, e.directory),
            ("/plugins/a", 106, true)
        );
        assert!(!fs.path().join("plugins/a").exists());
        // Outside the server's folder, for nobody but the daemon.
        let folder = tmp.path().join("volumes/.ribbon-trash");
        assert!(folder.join("server-1").join(&e.id).exists());
        assert_eq!(
            folder.metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(fs.cached_usage(), 106);

        assert_eq!(fs.restore_from_trash(&e.id).unwrap(), "/plugins/a");
        assert_eq!(read(&fs, "plugins/a/config.yml"), b"one: 1");
        assert_eq!(read(&fs, "plugins/a/deep/b.bin"), [7; 100]);
        assert_eq!(read(&fs, "plugins/a/link"), b"one: 1");
        let m = std::fs::metadata(fs.path().join("plugins/a/config.yml")).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o640);
        assert!(fs.trash_entries().is_empty());
        assert_eq!((fs.trash_size(), fs.cached_usage()), (0, 106));
        assert_eq!(fs.disk_usage(false), 106);
    }

    #[test]
    fn a_restore_never_overwrites() {
        let (_t, fs) = fs(0);
        put(&fs, "a/config.yml", b"old");
        let first = fs.trash("a/config.yml").unwrap();
        put(&fs, "a/config.yml", b"new");
        let second = fs.trash("a/config.yml").unwrap();
        put(&fs, "a/config.yml", b"newest");
        assert_eq!(
            fs.restore_from_trash(&first.id).unwrap(),
            "/a/config restored.yml"
        );
        assert_eq!(
            fs.restore_from_trash(&second.id).unwrap(),
            "/a/config restored 1.yml"
        );
        assert_eq!(read(&fs, "a/config.yml"), b"newest");
        assert_eq!(read(&fs, "a/config restored.yml"), b"old");
        assert_eq!(read(&fs, "a/config restored 1.yml"), b"new");
        // The folder it was in is gone too: it is made again.
        let e = fs.trash("a/config.yml").unwrap();
        fs.delete("a").unwrap();
        assert_eq!(fs.restore_from_trash(&e.id).unwrap(), "/a/config.yml");
        assert_eq!(read(&fs, "a/config.yml"), b"newest");
    }

    #[test]
    fn the_oldest_make_room_and_only_when_it_helps() {
        let (_t, fs) = fs(1000);
        put(&fs, "one", &[1; 300]);
        put(&fs, "two", &[2; 300]);
        put(&fs, "live", &[3; 300]);
        let one = fs.trash("one").unwrap();
        std::thread::sleep(Duration::from_millis(5));
        let two = fs.trash("two").unwrap();
        let left = |fs: &Filesystem| -> Vec<String> {
            fs.trash_entries().into_iter().map(|e| e.id).collect()
        };
        assert_eq!(left(&fs), [one.id.clone(), two.id.clone()]);
        assert_eq!(fs.cached_usage(), 900);
        // It could never fit, so nothing is given up for it.
        assert!(!fs.could_fit(800));
        let big = [0u8; 800];
        assert!(fs.write_sync("big", &big[..], 800, 0o644).is_err());
        assert_eq!(left(&fs).len(), 2);
        // 300 bytes need one of the two.
        put(&fs, "next", &[4; 300]);
        assert_eq!(left(&fs), std::slice::from_ref(&two.id));
        assert_eq!((fs.cached_usage(), fs.trash_size()), (900, 300));
        assert_eq!(fs.disk_usage(false), 900);
        assert_eq!(read(&fs, "live"), [3; 300]);
        // A server over its limit starts again when the trash is all that is too much.
        fs.set_disk_limit(700);
        assert!(fs.has_space_available(true));
        assert!(left(&fs).is_empty());
        assert_eq!(fs.cached_usage(), 600);
    }

    #[test]
    fn deleting_for_good_and_after_a_week() {
        let (tmp, fs) = fs(0);
        for f in ["a", "b", "c"] {
            put(&fs, f, b"12345");
        }
        let a = fs.trash("a").unwrap();
        fs.trash("b").unwrap();
        fs.empty_trash(Some(std::slice::from_ref(&a.id))).unwrap();
        assert_eq!(fs.trash_entries().len(), 1);
        assert!(matches!(
            fs.restore_from_trash(&a.id),
            Err(FsError::NotExist)
        ));
        assert_eq!(fs.cached_usage(), 10);
        fs.expire_trash();
        assert_eq!(fs.trash_entries().len(), 1, "it isn't a week old");
        // What a crash in the middle of a delete leaves.
        let half = tmp
            .path()
            .join("volumes/.ribbon-trash/server-1/1000000000000-00000000");
        std::fs::create_dir(&half).unwrap();
        fs.expire_trash_before(now_ms() + 1000);
        assert!(fs.trash_entries().is_empty() && !half.exists());
        assert_eq!((fs.cached_usage(), fs.trash_size()), (5, 0));
        assert_eq!(read(&fs, "c"), b"12345");
        fs.trash("c").unwrap();
        fs.empty_trash(None).unwrap();
        assert!(fs.trash_entries().is_empty());
        fs.trash("c").unwrap_err();
        fs.remove_trash_folder().unwrap();
        assert!(!tmp.path().join("volumes/.ribbon-trash/server-1").exists());
        fs.remove_trash_folder().unwrap();
    }

    #[test]
    fn only_entries_can_be_named() {
        let (tmp, fs) = fs(0);
        put(&fs, "a", b"x");
        std::fs::write(tmp.path().join("volumes/secret"), b"s").unwrap();
        fs.trash("a").unwrap();
        for id in [
            "..",
            "../..",
            ".",
            "",
            "../../volumes",
            "1000000000000-../../x",
        ] {
            assert!(fs.restore_from_trash(id).is_err(), "{id}");
            fs.empty_trash(Some(&[id.to_string()])).unwrap();
        }
        assert!(fs.trash("/").is_err() && fs.trash("../..").is_err());
        assert_eq!(fs.trash_entries().len(), 1);
        assert!(tmp.path().join("volumes/secret").exists());
        assert!(fs.path().exists());
    }

    #[test]
    fn a_link_is_moved_and_not_followed() {
        let (tmp, fs) = fs(0);
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), b"k").unwrap();
        put(&fs, "dir/file", b"f");
        std::os::unix::fs::symlink(&outside, fs.path().join("dir/out")).unwrap();
        fs.trash("dir").unwrap();
        fs.empty_trash(None).unwrap();
        assert!(outside.join("keep").exists());
        // A parent that leads out of the server.
        std::os::unix::fs::symlink(&outside, fs.path().join("out")).unwrap();
        assert!(fs.trash("out/keep").is_err());
        assert!(outside.join("keep").exists());
    }

    #[test]
    fn a_tree_that_got_very_deep_is_still_deleted() {
        let (_t, fs) = fs(0);
        put(&fs, "deep/f", b"x");
        let e = fs.trash("deep").unwrap();
        // A process of the server that was in the folder goes on nesting.
        let mut dir = fs
            .trash_dir()
            .unwrap()
            .open_dir(&e.id)
            .unwrap()
            .open_dir(DATA)
            .unwrap();
        for _ in 0..3000 {
            dir.create_dir("d").unwrap();
            dir.write("f", b"y").unwrap();
            dir = dir.open_dir("d").unwrap();
        }
        drop(dir);
        fs.empty_trash(None).unwrap();
        assert!(fs.trash_entries().is_empty());
        assert_eq!(names_in(&fs.trash_dir().unwrap()).unwrap().len(), 0);
    }

    #[test]
    fn a_backup_does_not_take_the_trash() {
        use super::super::archive;
        let (_t, fs) = fs(0);
        put(&fs, "keep.txt", b"k");
        put(&fs, "gone.txt", b"g");
        fs.trash("gone.txt").unwrap();
        let opts = archive::ArchiveOptions {
            base_dir: "/".into(),
            files: vec![],
            ignore: None,
            skip_denylisted: false,
            compression: archive::CompressionLevel::BestSpeed,
        };
        let out = archive::stream_archive(&fs, &opts, Vec::new(), None, None).unwrap();
        // Restoring with all files deleted first leaves the trash as it is.
        fs.truncate_root().unwrap();
        assert_eq!(fs.cached_usage(), 1);
        archive::restore_tar_gz(&fs, io::Cursor::new(out), |_| {}).unwrap();
        assert!(fs.path().join("keep.txt").exists() && !fs.path().join("gone.txt").exists());
        assert_eq!(fs.trash_entries().len(), 1);
    }
}
