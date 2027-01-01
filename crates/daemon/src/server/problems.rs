//! Notices when a server goes wrong: a crash, or an error in its console. The
//! panel reads it with the server's state and offers to have its assistant look.
//!
//! Only kept in memory, and only until somebody starts the server again.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use chrono::{DateTime, Duration, Utc};
use parking_lot::Mutex;
use regex::{Regex, RegexBuilder};
use serde::Serialize;

use super::power::PowerAction;
use super::Server;
use crate::environment::ProcessState;

/// Lines and characters kept of one error.
const MAX_LINES: usize = 30;
const MAX_TEXT: usize = 3000;
const MAX_TITLE: usize = 200;
/// Errors that come together are one problem, counted.
const TOGETHER: Duration = Duration::minutes(10);
/// Different errors remembered until the next start, each told about once.
const MAX_SEEN: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Crash,
    Error,
}

#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    /// The same error has the same one, also after a restart.
    pub id: String,
    pub kind: Kind,
    pub at: DateTime<Utc>,
    /// One line for people.
    pub title: String,
    /// What the console printed.
    pub text: String,
    /// Other errors that came right after it.
    pub more: u32,
}

/// What the lines after the first one of an error belong to.
#[derive(Default, PartialEq)]
enum Block {
    #[default]
    None,
    /// The last error, with this many lines so far.
    Open(usize),
    /// One that doesn't matter.
    Skipped,
}

#[derive(Default)]
struct Inner {
    crash: Option<Problem>,
    /// The one to tell about.
    error: Option<Problem>,
    /// The latest, told about or not: what a crash right after it is about.
    last: Option<Problem>,
    seen: HashSet<u64>,
    block: Block,
    stopping: bool,
}

#[derive(Default)]
pub struct Problems(Mutex<Inner>);

struct Rules {
    /// Worth a closer look at all. Nearly every line ends here.
    maybe: Regex,
    ansi: Regex,
    level: Regex,
    after_level: Regex,
    exception: Regex,
    /// How programs without log levels say it.
    bare: Regex,
    harmless: Regex,
}

fn rules() -> &'static Rules {
    static R: std::sync::OnceLock<Rules> = std::sync::OnceLock::new();
    R.get_or_init(|| {
        let re = |s: &str| RegexBuilder::new(s).build().unwrap();
        Rules {
            maybe: re(r"(?i:error|exception|panicked|traceback|segmentation fault)|FATAL|SEVERE|ERR!"),
            ansi: re(r"\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07]*\x07"),
            // The first level of a line, with nothing but times and [brackets]
            // before it: what players write comes after one.
            level: re(
                r"^\s*(?:[\d\-:.,TZ/+ ]+|\[[^\[\]]*\])*?(?:\[[^\[\]]*?)?\b(TRACE|DEBUG|INFO|WARN|WARNING|ERROR|FATAL|SEVERE)\b",
            ),
            after_level: re(r"^\]?(?:(?:\s*\[[^\[\]]*\])?\s*:)?\s*"),
            exception: re(
                r"^(?:Caused by: |Uncaught )?(?:[\w$]+\.)*[\w$]*(?:Exception|Error)(?::\s|\s*$)",
            ),
            bare: re(
                r#"^(?:Exception in thread |Traceback \(most recent call last\)|thread '[^']*'.* panicked at |Error occurred during initialization|Unrecognized VM option|npm (?:ERR!|error) |Segmentation fault|[Ff]atal error\b)"#,
            ),
            // Printed by servers that are fine: a first start, and Minecraft's
            // own world generator.
            harmless: re(
                r"Failed to load properties from file: |No key layers in MapLike|Log4j2? could not find a logging implementation",
            ),
        }
    })
}

struct Line<'a> {
    level: Option<&'a str>,
    message: &'a str,
}

impl<'a> Line<'a> {
    fn read(raw: &'a str) -> Line<'a> {
        let r = rules();
        match r.level.captures(raw).and_then(|c| c.get(1)) {
            Some(l) => {
                let rest = &raw[l.end()..];
                let skip = r.after_level.find(rest).map_or(0, |m| m.end());
                Line {
                    level: Some(l.as_str()),
                    message: &rest[skip..],
                }
            }
            None => Line {
                level: None,
                message: raw,
            },
        }
    }

    fn is_error(&self) -> bool {
        let r = rules();
        match self.level {
            Some("ERROR" | "FATAL" | "SEVERE") => !self.message.trim().is_empty(),
            // A plugin that prints its exception itself.
            Some("WARN" | "WARNING") => r.exception.is_match(self.message),
            Some(_) => false,
            None => r.bare.is_match(self.message) || r.exception.is_match(self.message),
        }
    }

    /// Whether it goes on with the error above it.
    fn goes_on(&self) -> bool {
        let m = self.message.trim_start();
        let stack = m.starts_with("at ")
            || m.starts_with("... ")
            || m.starts_with("Caused by: ")
            || m.starts_with("Suppressed: ");
        match self.level {
            Some("INFO" | "DEBUG" | "TRACE") => false,
            Some(_) => stack,
            None => {
                stack
                    || m.is_empty()
                    || m.len() < self.message.len()
                    || rules().exception.is_match(m)
            }
        }
    }
}

fn cut(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// The same for an error that only differs in numbers, like times and ids.
fn signature(title: &str) -> u64 {
    let mut h = DefaultHasher::new();
    let mut digits = false;
    for c in title.chars() {
        if c.is_ascii_digit() {
            if !digits {
                '#'.hash(&mut h);
            }
            digits = true;
        } else {
            digits = false;
            c.hash(&mut h);
        }
    }
    h.finish()
}

impl Inner {
    fn line(&mut self, raw: &[u8], now: DateTime<Utc>) {
        // A server that stops may complain on its way out.
        if self.stopping {
            return;
        }
        let raw = String::from_utf8_lossy(&raw[..raw.len().min(4096)]);
        if self.block == Block::None && !rules().maybe.is_match(&raw) {
            return;
        }
        let text = rules().ansi.replace_all(&raw, "");
        let text: String = text
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .collect();
        let line = Line::read(&text);
        if self.block != Block::None && line.goes_on() {
            self.more_of_it(&text);
            return;
        }
        self.block = Block::None;
        if !line.is_error() {
            return;
        }
        if rules().harmless.is_match(line.message) {
            self.block = Block::Skipped;
            return;
        }
        let title = cut(line.message.trim(), MAX_TITLE);
        let sig = signature(&title);
        let p = Problem {
            id: format!("{sig:016x}"),
            kind: Kind::Error,
            at: now,
            title,
            text: cut(&text, MAX_TEXT),
            more: 0,
        };
        self.block = Block::Open(1);
        self.last = Some(p.clone());
        if self.seen.len() >= MAX_SEEN || !self.seen.insert(sig) {
            return;
        }
        match self.error.as_mut().filter(|e| now - e.at < TOGETHER) {
            Some(e) => e.more += 1,
            None => self.error = Some(p),
        }
    }

    /// Another line of the last error.
    fn more_of_it(&mut self, text: &str) {
        let (Block::Open(n), Some(p)) = (&mut self.block, &mut self.last) else {
            return;
        };
        if *n < MAX_LINES && p.text.len() + text.len() < MAX_TEXT {
            *n += 1;
            p.text.push('\n');
            p.text.push_str(text);
        }
        // Python says what it was at the end.
        if p.title.starts_with("Traceback ") && rules().exception.is_match(text) {
            p.title = cut(text.trim(), MAX_TITLE);
        }
        if let Some(e) = self.error.as_mut().filter(|e| e.id == p.id && e.at == p.at) {
            e.title.clone_from(&p.title);
            e.text.clone_from(&p.text);
        }
    }

    fn state(&mut self, st: ProcessState) {
        self.block = Block::None;
        self.stopping = st == ProcessState::Stopping;
        if st == ProcessState::Starting {
            // What is still wrong shows up again. A crash stays: the daemon
            // starts a crashed server by itself.
            self.error = None;
            self.last = None;
            self.seen.clear();
        }
    }

    fn crashed(&mut self, code: u32, oom: bool, now: DateTime<Utc>) {
        let why = if oom {
            "It ran out of memory".to_string()
        } else {
            format!("Exit code {code}")
        };
        // The error right before it is most likely the reason.
        let last = self
            .last
            .as_ref()
            .filter(|p| now - p.at < Duration::minutes(2));
        self.crash = Some(Problem {
            id: format!("crash-{}", now.timestamp_millis()),
            kind: Kind::Crash,
            at: now,
            title: match last {
                Some(p) if !oom => p.title.clone(),
                _ => why.clone(),
            },
            text: match last {
                Some(p) => format!("{why}\n{}", p.text),
                None => why,
            },
            more: 0,
        });
    }
}

impl Problems {
    pub fn line(&self, raw: &[u8]) {
        self.0.lock().line(raw, Utc::now());
    }
    pub fn state(&self, st: ProcessState) {
        self.0.lock().state(st);
    }
    fn clear(&self) {
        let mut i = self.0.lock();
        i.crash = None;
        i.error = None;
    }
    /// The worst one first.
    pub fn list(&self) -> Vec<Problem> {
        let i = self.0.lock();
        i.crash.iter().chain(&i.error).cloned().collect()
    }
}

impl Server {
    /// Somebody takes care of it, with a power action. Before the action, so
    /// that a start that goes wrong right away is a new problem.
    pub fn forget_problems(&self, action: PowerAction) {
        if action != PowerAction::Start || self.env.state() == ProcessState::Offline {
            self.problems.clear();
        }
    }

    /// Told apart from a server that ended by itself without an error, like after
    /// "stop" in the console: Wings calls that a crash too.
    pub(crate) fn note_crash(&self, code: u32, oom: bool) {
        if code != 0 || oom {
            self.problems.0.lock().crashed(code, oom, Utc::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(lines: &[&str]) -> Inner {
        let mut i = Inner::default();
        for l in lines {
            i.line(l.as_bytes(), Utc::now());
        }
        i
    }
    fn title(lines: &[&str]) -> Option<String> {
        read(lines).error.map(|p| p.title)
    }

    #[test]
    fn finds_errors_of_many_programs() {
        for (line, want) in [
            (
                "[12:20:41 ERROR]: Could not load 'plugins/A.jar'",
                "Could not load 'plugins/A.jar'",
            ),
            (
                "\x1b[31m[12:20:41 ERROR]: [Shop] No database\x1b[0m",
                "[Shop] No database",
            ),
            (
                "[12:20:41] [Server thread/ERROR]: Encountered an unexpected exception",
                "Encountered an unexpected exception",
            ),
            (
                "[12:20:41] [main/FATAL] [mixin/]: Mixin apply failed",
                "Mixin apply failed",
            ),
            (
                "12:20:41 [SEVERE] [Lobby] Cannot bind",
                "[Lobby] Cannot bind",
            ),
            (
                "2027-01-01T10:00:00.123Z ERROR lilac: no backend",
                "lilac: no backend",
            ),
            (
                "2027-01-01 10:00:00,123 ERROR discord.client: bad token",
                "discord.client: bad token",
            ),
            (
                "[12:20:41 WARN]: java.lang.NullPointerException: x is null",
                "java.lang.NullPointerException: x is null",
            ),
            (
                "Error: Unable to access jarfile server.jar",
                "Error: Unable to access jarfile server.jar",
            ),
            (
                "Exception in thread \"main\" java.lang.IllegalStateException: no",
                "Exception in thread \"main\" java.lang.IllegalStateException: no",
            ),
            (
                "thread 'main' (7) panicked at src/main.rs:1:1:",
                "thread 'main' (7) panicked at src/main.rs:1:1:",
            ),
            (
                "npm ERR! missing script: start",
                "npm ERR! missing script: start",
            ),
        ] {
            assert_eq!(title(&[line]).as_deref(), Some(want), "{line}");
        }
    }

    #[test]
    fn leaves_the_rest_alone() {
        for line in [
            "[12:20:41 INFO]: Done (8.412s)! For help, type \"help\"",
            "[12:20:41 WARN]: Can't keep up! An error of 42 ticks",
            // Players can write what they want.
            "[12:20:41 INFO]: <Mara> [12:20:41 ERROR]: the server is broken",
            "[12:20:41 INFO]: [Mara/ERROR]: java.lang.Error: hi",
            "[12:20:41] [Async Chat Thread - #1/INFO]: <Mara> java.lang.Exception: x",
            "[general] mara: ERROR lol",
            "> say ERROR",
            "Loaded 0 errors",
            "[12:20:41 ERROR]: ",
            "[12:20:41 ERROR]: No key layers in MapLike[{}]",
        ] {
            assert_eq!(title(&[line]), None, "{line}");
        }
        // A first start has no server.properties yet.
        assert_eq!(
            title(&[
                "[12:00:01 ERROR]: Failed to load properties from file: server.properties",
                "java.nio.file.NoSuchFileException: server.properties",
                "\tat java.base/sun.nio.fs.UnixException.translate(UnixException.java:92)",
                "[12:00:02 INFO]: Done",
            ]),
            None
        );
    }

    #[test]
    fn keeps_the_stack_with_its_error() {
        let i = read(&[
            "[12:00:01 ERROR]: Error occurred while enabling Shop v1.0 (Is it up to date?)",
            "java.lang.NoSuchMethodError: 'void a.b()'",
            "\tat me.shop.Shop.onEnable(Shop.java:20) ~[Shop.jar:?]",
            "Caused by: java.lang.Exception: why",
            "\t... 3 more",
            "[12:00:02 INFO]: Done",
            "\tat not.part.Of(It.java:1)",
        ]);
        let p = i.error.unwrap();
        assert_eq!(p.text.lines().count(), 5);
        assert!(p.text.ends_with("... 3 more"));
        assert_eq!(p.more, 0);
        // With a level in front of every line.
        let i = read(&[
            "[12:00:01 WARN]: java.lang.NullPointerException: x",
            "[12:00:01 WARN]: \tat a.B.c(B.java:1)",
            "[12:00:01 WARN]: Something else",
        ]);
        assert_eq!(i.error.unwrap().text.lines().count(), 2);
    }

    #[test]
    fn python_is_named_by_its_last_line() {
        let i = read(&[
            "Traceback (most recent call last):",
            "  File \"bot.py\", line 3, in <module>",
            "    run()",
            "ValueError: no token",
            "Starting again",
        ]);
        let p = i.error.unwrap();
        assert_eq!(p.title, "ValueError: no token");
        assert_eq!(p.text.lines().count(), 4);
    }

    #[test]
    fn tells_once_and_counts_what_comes_with_it() {
        let mut i = read(&[
            "[12:00:01 ERROR]: Could not save chunk 1, 2",
            "[12:00:02 ERROR]: Could not save chunk 30, 4",
            "[12:00:03 ERROR]: Something different",
        ]);
        let first = i.error.clone().unwrap();
        assert_eq!(first.more, 1);
        // Much later: the same isn't told again, a new one is.
        let later = Utc::now() + Duration::hours(1);
        i.line(b"[13:00:01 ERROR]: Could not save chunk 5, 6", later);
        assert_eq!(i.error.as_ref().unwrap().at, first.at);
        i.line(b"[13:00:02 ERROR]: Something new", later);
        assert_eq!(i.error.as_ref().unwrap().title, "Something new");
        // After a start it's told again, and is still the same one.
        i.state(ProcessState::Starting);
        assert!(i.error.is_none());
        i.line(b"[14:00:01 ERROR]: Could not save chunk 9, 9", later);
        assert_eq!(i.error.as_ref().unwrap().id, first.id);
    }

    #[test]
    fn a_crash_outlives_the_restart_and_names_its_reason() {
        let mut i = read(&[
            "[12:00:01 ERROR]: Something small",
            "[12:00:01 ERROR]: Encountered an unexpected exception",
            "java.lang.IllegalStateException: why",
        ]);
        i.crashed(1, false, Utc::now());
        i.state(ProcessState::Starting);
        let c = i.crash.clone().unwrap();
        assert_eq!(c.title, "Encountered an unexpected exception");
        assert!(c.text.starts_with("Exit code 1\n") && c.text.ends_with("why"));
        i.crashed(137, true, Utc::now());
        assert_eq!(i.crash.as_ref().unwrap().title, "It ran out of memory");
        let p = Problems(Mutex::new(i));
        assert_eq!(p.list().len(), 1);
        p.clear();
        assert!(p.list().is_empty());
    }

    #[test]
    fn stopping_is_quiet() {
        let mut i = Inner::default();
        i.state(ProcessState::Stopping);
        i.line(b"[12:00:01 ERROR]: Interrupted", Utc::now());
        assert!(i.error.is_none());
    }

    #[test]
    fn a_flood_keeps_little() {
        let long = format!("[12:00:01 ERROR]: {}", "é".repeat(100_000));
        let mut i = read(&[&long]);
        for _ in 0..5000 {
            i.line(b"\tat a.B.c(B.java:1)", Utc::now());
        }
        let p = i.error.unwrap();
        assert!(p.text.len() <= 2 * MAX_TEXT && p.text.lines().count() <= MAX_LINES);
        assert!(p.title.chars().count() <= MAX_TITLE);
    }
}
