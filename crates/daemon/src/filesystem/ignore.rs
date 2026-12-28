//! gitignore-style matching used for egg file denylists, `.pteroignore` and the
//! panel provided backup ignore list.

use ::ignore::gitignore::{Gitignore, GitignoreBuilder};

pub const MAX_IGNORE_LENGTH: usize = 32 * 1024;
pub const MAX_IGNORE_PATTERNS: usize = 256;
pub const MAX_IGNORE_WILDCARDS: usize = 16;

pub struct Matcher {
    inner: Option<Gitignore>,
}

impl Matcher {
    pub fn new<S: AsRef<str>>(lines: &[S]) -> Self {
        let mut b = GitignoreBuilder::new("/");
        let mut any = false;
        for l in lines {
            let l = l.as_ref().trim_end_matches('\r');
            if l.trim().is_empty() || l.starts_with('#') {
                continue;
            }
            if b.add_line(None, l).is_ok() {
                any = true;
            }
        }
        let inner = if any { b.build().ok() } else { None };
        Self { inner }
    }

    pub fn from_str(s: &str) -> Self {
        let lines: Vec<&str> = s.split('\n').collect();
        Self::new(&lines)
    }

    /// Matches an absolute ("/a/b", "/dir/") or relative path, also matching when any
    /// parent directory is ignored.
    pub fn matches(&self, path: &str) -> bool {
        let Some(gi) = &self.inner else {
            return false;
        };
        let is_dir = path.ends_with('/');
        let trimmed = path.trim_end_matches('/');
        let abs = if trimmed.starts_with('/') {
            trimmed.to_string()
        } else {
            format!("/{trimmed}")
        };
        if abs == "/" {
            return false;
        }
        gi.matched_path_or_any_parents(&abs, is_dir).is_ignore()
    }
}

/// Validates an ignore list the same way Wings does (size, pattern count, wildcards).
pub fn validate(s: &str) -> Result<(), String> {
    if s.len() > MAX_IGNORE_LENGTH {
        return Err(format!(
            "The ignored files list may not be larger than {} KiB.",
            MAX_IGNORE_LENGTH / 1024
        ));
    }
    let mut patterns = 0;
    for (n, line) in s.split('\n').enumerate() {
        let l = line.trim_end_matches('\r');
        if l.starts_with('#') || l.trim_matches(' ').is_empty() {
            continue;
        }
        patterns += 1;
        if patterns > MAX_IGNORE_PATTERNS {
            return Err(format!(
                "The ignored files list may not contain more than {MAX_IGNORE_PATTERNS} patterns."
            ));
        }
        if l.matches('*').count() > MAX_IGNORE_WILDCARDS {
            return Err(format!(
                "The ignored files pattern on line {} may not contain more than {MAX_IGNORE_WILDCARDS} wildcards.",
                n + 1
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pteroignore_semantics() {
        let m = Matcher::from_str("# comment\nlogs/\n*.log\n!keep.log\ncache\n");
        assert!(m.matches("logs/latest.txt"));
        assert!(m.matches("/a/b.log"));
        assert!(!m.matches("keep.log"));
        assert!(m.matches("cache/x/y"));
        assert!(!m.matches("world/level.dat"));
    }

    #[test]
    fn validation_limits() {
        assert!(validate("a\nb").is_ok());
        assert!(validate(&"*".repeat(17)).is_err());
        assert!(validate(&"x\n".repeat(300)).is_err());
    }
}
