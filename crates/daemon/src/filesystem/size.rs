//! How many bytes a folder's files take, whatever a server made of it.
//!
//! The disk limit rests on this, so nothing in the folder may end the count early:
//! there is no limit to how deeply it is nested, names don't have to be valid text,
//! and what can't be read is skipped and reported instead of stopping everything.

use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;

/// Folders kept open on the way down. Deeper ones are left through `..`, so that the
/// depth costs no file descriptors.
const KEEP_OPEN: usize = 64;

pub struct Measured {
    pub bytes: i64,
    /// False when something was there that couldn't be looked into.
    pub complete: bool,
}

#[derive(Default)]
pub struct Size {
    bytes: i64,
    incomplete: bool,
    /// Files with several names, counted once.
    seen: HashSet<(u64, u64)>,
}

struct Level {
    id: (u64, u64),
    fd: Option<OwnedFd>,
    /// Folders in it that are still to be counted.
    left: Vec<CString>,
}

// st_dev and st_ino have other types on other architectures.
#[allow(clippy::unnecessary_cast)]
fn id(st: &rustix::fs::Stat) -> (u64, u64) {
    (st.st_dev as u64, st.st_ino as u64)
}

fn open_dir(at: BorrowedFd<'_>, name: &CStr) -> Result<OwnedFd, Errno> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    rustix::fs::openat(at, name, flags, Mode::empty())
}

impl Size {
    pub fn done(self) -> Measured {
        Measured {
            bytes: self.bytes,
            complete: !self.incomplete,
        }
    }

    /// Counts `name` in `dir`: a file, or a folder with all that is in it.
    pub fn add(&mut self, dir: BorrowedFd<'_>, name: &str) {
        let Ok(name) = CString::new(name) else { return };
        if self.add_entry(dir, &name) {
            match open_dir(dir, &name) {
                Ok(fd) => self.add_below(fd),
                Err(e) => self.missed(e),
            }
        }
    }

    /// Counts all that is in `dir`.
    pub fn add_dir(&mut self, dir: BorrowedFd<'_>) -> io::Result<()> {
        self.add_below(open_dir(dir, c".")?);
        Ok(())
    }

    fn missed(&mut self, e: Errno) {
        // Deleted or replaced while this was looking.
        if !matches!(e, Errno::NOENT | Errno::NOTDIR | Errno::LOOP) {
            self.incomplete = true;
        }
    }

    /// Counts a file. True for a folder.
    fn add_entry(&mut self, dir: BorrowedFd<'_>, name: &CStr) -> bool {
        let st = match rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => st,
            Err(e) => {
                self.missed(e);
                return false;
            }
        };
        match FileType::from_raw_mode(st.st_mode) {
            FileType::Directory => return true,
            FileType::RegularFile if st.st_nlink <= 1 || self.seen.insert(id(&st)) => {
                self.bytes = self.bytes.saturating_add(st.st_size);
            }
            _ => {}
        }
        false
    }

    /// Counts the files right in `fd` and gives the folders in it.
    fn read(&mut self, fd: BorrowedFd<'_>) -> Level {
        let mut left = vec![];
        let listed = (|| {
            for e in rustix::fs::Dir::read_from(fd)? {
                let e = e?;
                let name = e.file_name();
                if name != c"." && name != c".." && self.add_entry(fd, name) {
                    left.push(name.to_owned());
                }
            }
            rustix::fs::fstat(fd)
        })();
        let id = match listed {
            Ok(st) => id(&st),
            Err(e) => {
                self.missed(e);
                rustix::fs::fstat(fd).map_or((0, 0), |st| id(&st))
            }
        };
        Level { id, fd: None, left }
    }

    fn add_below(&mut self, top: OwnedFd) {
        let mut levels = vec![self.read(top.as_fd())];
        let mut at = top;
        while let Some(level) = levels.last_mut() {
            if let Some(name) = level.left.pop() {
                match open_dir(at.as_fd(), &name) {
                    Ok(fd) => {
                        let below = self.read(fd.as_fd());
                        let above = std::mem::replace(&mut at, fd);
                        let depth = levels.len();
                        if let Some(level) = levels.last_mut().filter(|_| depth <= KEEP_OPEN) {
                            level.fd = Some(above);
                        }
                        levels.push(below);
                    }
                    Err(e) => self.missed(e),
                }
                continue;
            }
            levels.pop();
            let Some(level) = levels.last_mut() else {
                break;
            };
            if let Some(fd) = level.fd.take() {
                at = fd;
                continue;
            }
            let above = open_dir(at.as_fd(), c"..")
                .ok()
                .filter(|fd| rustix::fs::fstat(fd).is_ok_and(|st| id(&st) == level.id));
            if let Some(fd) = above {
                at = fd;
                continue;
            }
            // It was moved somewhere else meanwhile: go on from the nearest folder that
            // is still open.
            self.incomplete = true;
            while let Some(level) = levels.last_mut() {
                if let Some(fd) = level.fd.take() {
                    at = fd;
                    break;
                }
                levels.pop();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    fn measure(p: &std::path::Path) -> Measured {
        let mut s = Size::default();
        s.add_dir(std::fs::File::open(p).unwrap().as_fd()).unwrap();
        s.done()
    }

    /// Goes down one folder at a time, as a game server can: the path is far too long
    /// to be opened at once.
    fn nest(top: &std::path::Path, depth: usize, each: &[u8]) {
        let mut at = OwnedFd::from(std::fs::File::open(top).unwrap());
        for _ in 0..depth {
            rustix::fs::mkdirat(&at, c"d", Mode::from_raw_mode(0o755)).unwrap();
            at = open_dir(at.as_fd(), c"d").unwrap();
            let flags = OFlags::WRONLY | OFlags::CREATE;
            let f = rustix::fs::openat(&at, c"f", flags, Mode::from_raw_mode(0o644)).unwrap();
            rustix::io::write(&f, each).unwrap();
        }
    }

    #[test]
    fn counts_however_deep_it_goes() {
        let tmp = tempfile::tempdir().unwrap();
        nest(tmp.path(), 3000, b"12345");
        // Beside the deep one, found before or after it.
        for name in ["a", "z"] {
            std::fs::create_dir(tmp.path().join(name)).unwrap();
            std::fs::write(tmp.path().join(name).join("f"), b"1234567890").unwrap();
        }
        let m = measure(tmp.path());
        assert!(m.complete);
        assert_eq!(m.bytes, 3000 * 5 + 20);
        // Nothing else can delete it by its path.
        let ok = std::process::Command::new("rm")
            .arg("-rf")
            .arg(tmp.path())
            .status()
            .unwrap();
        assert!(ok.success());
    }

    #[test]
    fn counts_every_name_and_links_once() {
        let tmp = tempfile::tempdir().unwrap();
        let odd = tmp.path().join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
        std::fs::create_dir(&odd).unwrap();
        std::fs::write(odd.join("big"), vec![0u8; 1000]).unwrap();
        std::fs::hard_link(odd.join("big"), tmp.path().join("same")).unwrap();
        std::os::unix::fs::symlink("/", tmp.path().join("link")).unwrap();
        let m = measure(tmp.path());
        assert!(m.complete);
        assert_eq!(m.bytes, 1000);
    }
}
