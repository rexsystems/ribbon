//! Searches the names and the text of a server's files (Ribbon only). Everything in
//! there is up to the server's owner, so time, results and file sizes are bounded.

use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cap_std::fs::Dir;
use regex::bytes::{Regex, RegexBuilder};
use rustix::fs::{Mode, OFlags};
use serde::Serialize;

use super::{clean_abs, clean_rel, walk, FileInfo, Filesystem, FsError, FsResult, WalkAction};

/// Below the panel's own limit for an answer.
const MAX_TIME: Duration = Duration::from_secs(20);
const MAX_FILES: usize = 200;
const MAX_LINES_PER_FILE: usize = 20;
const MAX_FILE_SIZE: i64 = 16 * 1024 * 1024;
/// Characters shown of a line, and how many of them in front of the match.
const SNIPPET: usize = 220;
const BEFORE: usize = 60;
pub const MAX_QUERY: usize = 200;

#[derive(Debug, Serialize, PartialEq)]
pub struct Line {
    /// Counted from 1.
    pub line: usize,
    pub text: String,
    /// Where the match is in `text`, in characters.
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Serialize)]
pub struct Found {
    /// From the server's root.
    pub path: String,
    pub directory: bool,
    pub size: i64,
    /// Whether the name matches.
    pub name: bool,
    pub lines: Vec<Line>,
    pub more_lines: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct Results {
    pub files: Vec<Found>,
    /// Files whose text was looked at.
    pub searched: usize,
    /// Files left out because they are too big.
    pub too_big: usize,
    /// Why it stopped before the end: `time` or `results`.
    pub stopped: Option<&'static str>,
}

pub struct Search<'a> {
    pub directory: &'a str,
    pub query: &'a str,
    pub case_sensitive: bool,
    /// Whether to look into the files, or only at their names.
    pub text: bool,
}

pub fn search(fs: &Filesystem, what: &Search, cancel: &AtomicBool) -> FsResult<Results> {
    search_for(fs, what, cancel, MAX_TIME)
}

fn search_for(
    fs: &Filesystem,
    what: &Search,
    cancel: &AtomicBool,
    time: Duration,
) -> FsResult<Results> {
    let re = RegexBuilder::new(&regex::escape(what.query))
        .case_insensitive(!what.case_sensitive)
        .build()
        .map_err(|e| FsError::Other(e.to_string()))?;
    let base = clean_rel(what.directory);
    let prefix = clean_abs(what.directory);
    let dir = fs.root().open_dir(&base)?;
    let started = Instant::now();
    let mut out = Results::default();
    let mut buf = Vec::new();
    let walked = walk(&dir, Path::new(""), &mut |parent, name, rel, st| {
        if cancel.load(Ordering::Relaxed) || started.elapsed() > time {
            out.stopped = Some("time");
        } else if out.files.len() >= MAX_FILES {
            out.stopped = Some("results");
        }
        if out.stopped.is_some() {
            return Err(FsError::Other("stopped".into()));
        }
        let path = format!("{}/{}", prefix.trim_end_matches('/'), rel.to_string_lossy());
        let slash = if st.is_dir() { "/" } else { "" };
        if fs.is_ignored(&[&format!("{path}{slash}")]).is_err() {
            return Ok(WalkAction::Skip);
        }
        let mut found = Found {
            path,
            directory: st.is_dir(),
            size: st.size,
            name: re.is_match(name.as_bytes()),
            lines: vec![],
            more_lines: false,
        };
        if what.text && st.is_regular() {
            if st.size > MAX_FILE_SIZE {
                out.too_big += 1;
            } else if read_text(parent, name, st, &mut buf) {
                out.searched += 1;
                (found.lines, found.more_lines) = lines(&re, &buf);
            }
        }
        if found.name || !found.lines.is_empty() {
            out.files.push(found);
        }
        Ok(WalkAction::Continue)
    });
    match walked {
        Err(e) if out.stopped.is_none() => Err(e),
        _ => Ok(out),
    }
}

/// The whole file into `buf`; false when it can't be read or isn't text.
fn read_text(dir: &Dir, name: &str, st: &FileInfo, buf: &mut Vec<u8>) -> bool {
    buf.clear();
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let Ok(fd) = rustix::fs::openat(dir, name, flags, Mode::empty()) else {
        return false;
    };
    // It can have become something else since it was listed.
    let regular = rustix::fs::fstat(&fd).is_ok_and(|s| FileInfo::from_stat(name, &s).is_regular());
    if !regular {
        return false;
    }
    let mut f = std::fs::File::from(fd);
    let head = (&mut f).take(8192).read_to_end(buf);
    if head.is_err() || buf.contains(&0) {
        return false;
    }
    let rest = (MAX_FILE_SIZE - 8192)
        .min(st.size.saturating_add(65536))
        .max(0);
    f.take(rest as u64).read_to_end(buf).is_ok()
}

fn lines(re: &Regex, text: &[u8]) -> (Vec<Line>, bool) {
    let mut out: Vec<Line> = vec![];
    let (mut at, mut number, mut counted) = (0, 1, 0);
    while let Some(m) = re.find_at(text, at) {
        if out.len() >= MAX_LINES_PER_FILE {
            return (out, true);
        }
        number += text[counted..m.start()]
            .iter()
            .filter(|b| **b == b'\n')
            .count();
        let start = text[..m.start()]
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |i| i + 1);
        let end = text[m.end()..]
            .iter()
            .position(|b| *b == b'\n')
            .map_or(text.len(), |i| m.end() + i);
        out.push(snippet(
            number,
            &text[start..end],
            m.start() - start,
            m.end() - start,
        ));
        counted = m.start();
        // One match a line is enough to find it.
        at = end + 1;
        if at > text.len() {
            break;
        }
    }
    (out, false)
}

fn snippet(line: usize, text: &[u8], from: usize, to: usize) -> Line {
    let chars = |b: &[u8]| -> Vec<char> { String::from_utf8_lossy(b).chars().collect() };
    // A line can be the whole file, so only what is near the match is looked at.
    let near = from.saturating_sub(BEFORE * 4);
    let before = chars(&text[near..from]);
    let skip = before.len().saturating_sub(BEFORE);
    let mut out: Vec<char> = before[skip..].to_vec();
    let start = out.len();
    out.extend(chars(&text[from..to]));
    let end = out.len();
    let after = &text[to..text.len().min(to + SNIPPET * 4)];
    out.extend(chars(after).into_iter().take(SNIPPET.saturating_sub(end)));
    Line {
        line,
        text: out.into_iter().filter(|c| *c != '\r').collect(),
        start,
        end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn fs() -> (tempfile::TempDir, Arc<Filesystem>) {
        let tmp = tempfile::tempdir().unwrap();
        let deny = ["secret/".to_string()];
        let fs = Filesystem::new(tmp.path().join("root"), 0, &deny, 150, 0, 0).unwrap();
        (tmp, fs)
    }

    fn put(fs: &Filesystem, p: &str, data: &[u8]) {
        fs.write_sync(p, data, data.len() as i64, 0o644).unwrap();
    }

    fn find(fs: &Filesystem, directory: &str, query: &str, case_sensitive: bool) -> Results {
        let what = Search {
            directory,
            query,
            case_sensitive,
            text: true,
        };
        search(fs, &what, &AtomicBool::new(false)).unwrap()
    }

    fn paths(r: &Results) -> Vec<&str> {
        r.files.iter().map(|f| f.path.as_str()).collect()
    }

    #[test]
    fn finds_names_and_text_in_subfolders() {
        let (_t, fs) = fs();
        put(
            &fs,
            "server.properties",
            b"motd=hi\r\nmax-players=20\r\nMAX-PLAYERS again\r\n",
        );
        put(
            &fs,
            "plugins/Essentials/config.yml",
            "ops: țară\nmax-players: 5".as_bytes(),
        );
        put(&fs, "plugins/max-players.txt", b"nothing");
        put(&fs, "world/r.0.0.mca", b"max-players\0\0");
        put(&fs, "secret/max-players", b"max-players");
        let r = find(&fs, "/", "max-players", false);
        assert_eq!(
            paths(&r),
            [
                "/plugins/Essentials/config.yml",
                "/plugins/max-players.txt",
                "/server.properties"
            ]
        );
        assert!(r.files[1].name && r.files[1].lines.is_empty() && !r.files[2].name);
        let l = &r.files[2].lines;
        assert_eq!(
            (l[0].line, l[0].text.as_str(), l[0].start, l[0].end),
            (2, "max-players=20", 0, 11)
        );
        assert_eq!((l[1].line, l[1].text.as_str()), (3, "MAX-PLAYERS again"));
        assert_eq!(r.stopped, None);
        assert_eq!(find(&fs, "/", "max-players", true).files[2].lines.len(), 1);
        assert_eq!(
            paths(&find(&fs, "/plugins/Essentials", "OPS", false)),
            ["/plugins/Essentials/config.yml"]
        );
        let r = find(&fs, "/", "ȚARĂ", false);
        assert_eq!((r.files[0].lines[0].start, r.files[0].lines[0].end), (5, 9));
        // What is typed is text, not a pattern.
        assert!(find(&fs, "/", "max.players", false).files.is_empty());
        assert!(find(&fs, "../../", "nothing", false).files.len() == 1);
    }

    #[test]
    fn stays_inside_and_does_not_hang() {
        let (tmp, fs) = fs();
        std::fs::write(tmp.path().join("outside.txt"), b"needle").unwrap();
        std::os::unix::fs::symlink("../outside.txt", fs.path().join("link.txt")).unwrap();
        std::os::unix::fs::symlink("/", fs.path().join("all")).unwrap();
        let fifo = std::ffi::CString::new(fs.path().join("pipe").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0);
        assert!(find(&fs, "/", "needle", false).files.is_empty());
        let what = Search {
            directory: "all",
            query: "needle",
            case_sensitive: false,
            text: true,
        };
        assert!(search(&fs, &what, &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn is_bounded() {
        let (_t, fs) = fs();
        for i in 0..MAX_FILES + 5 {
            put(&fs, &format!("f/{i}.txt"), b"needle");
        }
        let r = find(&fs, "/", "needle", false);
        assert_eq!((r.files.len(), r.stopped), (MAX_FILES, Some("results")));
        fs.delete("f").unwrap();
        // One endless line, and more matches than anyone reads.
        let long = "x".repeat(100_000) + "needle" + &"y".repeat(100_000);
        put(&fs, "long.txt", long.as_bytes());
        put(&fs, "many.txt", "needle\n".repeat(1000).as_bytes());
        let r = find(&fs, "/", "needle", false);
        let l = &r.files[0].lines[0];
        assert!(l.text.chars().count() <= SNIPPET);
        assert_eq!(
            l.text
                .chars()
                .skip(l.start)
                .take(l.end - l.start)
                .collect::<String>(),
            "needle"
        );
        assert_eq!(
            (r.files[1].lines.len(), r.files[1].more_lines),
            (MAX_LINES_PER_FILE, true)
        );
        std::fs::File::create(fs.path().join("huge.log"))
            .unwrap()
            .set_len(MAX_FILE_SIZE as u64 + 1)
            .unwrap();
        assert_eq!(find(&fs, "/", "needle", false).too_big, 1);
        let what = Search {
            directory: "/",
            query: "needle",
            case_sensitive: false,
            text: true,
        };
        let r = search_for(&fs, &what, &AtomicBool::new(false), Duration::ZERO).unwrap();
        assert_eq!(r.stopped, Some("time"));
        assert_eq!(
            search(&fs, &what, &AtomicBool::new(true)).unwrap().stopped,
            Some("time")
        );
    }
}
