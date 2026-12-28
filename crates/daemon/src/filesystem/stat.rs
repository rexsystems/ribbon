//! File metadata in the exact JSON shape Wings returns from list-directory / stat.

use std::io::Read;

use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

const S_IFMT: u32 = 0o170000;
const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;
const S_IFLNK: u32 = 0o120000;
const S_IFIFO: u32 = 0o010000;
const S_IFSOCK: u32 = 0o140000;
const S_IFCHR: u32 = 0o020000;
const S_IFBLK: u32 = 0o060000;

#[derive(Debug, Clone)]
pub struct FileInfo {
    pub name: String,
    pub size: i64,
    /// Raw st_mode.
    pub mode: u32,
    pub mtime: (i64, u32),
    pub ctime: (i64, u32),
    pub nlink: u64,
    pub ino: u64,
}

impl FileInfo {
    // st_nlink is u64 on x86_64 but u32 on aarch64.
    #[allow(clippy::unnecessary_cast)]
    pub fn from_stat(name: &str, st: &rustix::fs::Stat) -> Self {
        Self {
            name: name.to_string(),
            size: st.st_size,
            mode: st.st_mode,
            mtime: (st.st_mtime, st.st_mtime_nsec as u32),
            ctime: (st.st_ctime, st.st_ctime_nsec as u32),
            nlink: st.st_nlink as u64,
            ino: st.st_ino,
        }
    }

    pub fn file_type(&self) -> u32 {
        self.mode & S_IFMT
    }

    pub fn is_dir(&self) -> bool {
        self.file_type() == S_IFDIR
    }

    pub fn is_regular(&self) -> bool {
        self.file_type() == S_IFREG
    }

    pub fn is_symlink(&self) -> bool {
        self.file_type() == S_IFLNK
    }

    pub fn is_fifo(&self) -> bool {
        self.file_type() == S_IFIFO
    }

    pub fn is_socket(&self) -> bool {
        self.file_type() == S_IFSOCK
    }

    pub fn perm(&self) -> u32 {
        self.mode & 0o777
    }

    /// Go's `fs.FileMode.String()` rendering, e.g. `-rw-r--r--`, `drwxr-xr-x`, `Lrwxrwxrwx`.
    pub fn mode_string(&self) -> String {
        let ft = self.file_type();
        let mut out = String::with_capacity(12);
        // Order follows Go's "dalTLDpSugct?".
        if ft == S_IFDIR {
            out.push('d');
        }
        if ft == S_IFLNK {
            out.push('L');
        }
        if ft == S_IFBLK || ft == S_IFCHR {
            out.push('D');
        }
        if ft == S_IFIFO {
            out.push('p');
        }
        if ft == S_IFSOCK {
            out.push('S');
        }
        if self.mode & 0o4000 != 0 {
            out.push('u');
        }
        if self.mode & 0o2000 != 0 {
            out.push('g');
        }
        if ft == S_IFCHR {
            out.push('c');
        }
        if self.mode & 0o1000 != 0 {
            out.push('t');
        }
        if out.is_empty() {
            out.push('-');
        }
        const RWX: &[u8] = b"rwxrwxrwx";
        for (i, c) in RWX.iter().enumerate() {
            if self.mode & (1 << (8 - i)) != 0 {
                out.push(*c as char);
            } else {
                out.push('-');
            }
        }
        out
    }
}

pub fn rfc3339_local((secs, nanos): (i64, u32)) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(secs, nanos) {
        chrono::LocalResult::Single(t) | chrono::LocalResult::Ambiguous(t, _) => {
            t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        }
        chrono::LocalResult::None => "1970-01-01T00:00:00Z".into(),
    }
}

#[derive(Debug, Clone)]
pub struct Stat {
    pub info: FileInfo,
    pub mime: String,
}

impl Serialize for Stat {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut st = s.serialize_struct("Stat", 10)?;
        st.serialize_field("name", &self.info.name)?;
        st.serialize_field("created", &rfc3339_local(self.info.ctime))?;
        st.serialize_field("modified", &rfc3339_local(self.info.mtime))?;
        st.serialize_field("mode", &self.info.mode_string())?;
        st.serialize_field("mode_bits", &format!("{:o}", self.info.perm()))?;
        st.serialize_field("size", &self.info.size)?;
        st.serialize_field("directory", &self.info.is_dir())?;
        st.serialize_field("file", &!self.info.is_dir())?;
        st.serialize_field("symlink", &self.info.is_symlink())?;
        st.serialize_field("mime", &self.mime)?;
        st.end()
    }
}

/// Reads up to 3 KiB from the reader and detects a mime type the way Go's
/// gabriel-vasile/mimetype does for the formats the panel cares about.
pub fn detect_mime_reader<R: Read>(r: &mut R) -> String {
    let mut buf = vec![0u8; 3072];
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => break,
        }
    }
    buf.truncate(n);
    detect_mime(&buf)
}

pub fn detect_mime(data: &[u8]) -> String {
    if data.is_empty() {
        return "text/plain".into();
    }
    // Specific archive & binary formats first.
    if data.starts_with(b"\x1f\x8b") {
        return "application/gzip".into();
    }
    if data.starts_with(b"PK\x03\x04")
        || data.starts_with(b"PK\x05\x06")
        || data.starts_with(b"PK\x07\x08")
    {
        return zip_flavour(data);
    }
    if data.starts_with(b"BZh") {
        return "application/x-bzip2".into();
    }
    if data.starts_with(b"\xfd7zXZ\x00") {
        return "application/x-xz".into();
    }
    if data.starts_with(b"7z\xbc\xaf\x27\x1c") {
        return "application/x-7z-compressed".into();
    }
    if data.starts_with(b"Rar!\x1a\x07") {
        return "application/x-rar-compressed".into();
    }
    if data.starts_with(b"\x28\xb5\x2f\xfd") {
        return "application/zstd".into();
    }
    if data.starts_with(b"LZIP") {
        return "application/lzip".into();
    }
    if data.len() > 262 && &data[257..262] == b"ustar" {
        return "application/x-tar".into();
    }
    if data.starts_with(b"\x7fELF") {
        return "application/x-elf".into();
    }
    if let Some(kind) = infer::get(data) {
        let m = kind.mime_type();
        return match m {
            "application/vnd.rar" => "application/x-rar-compressed".into(),
            "application/java-archive" => "application/jar".into(),
            other => other.into(),
        };
    }
    if is_text(data) {
        let trimmed = trim_ws(data);
        if (trimmed.starts_with(b"{") || trimmed.starts_with(b"["))
            && serde_json::from_slice::<serde_json::Value>(data).is_ok()
        {
            return "application/json".into();
        }
        if trimmed.starts_with(b"<?xml") {
            return "text/xml; charset=utf-8".into();
        }
        let lower: Vec<u8> = trimmed
            .iter()
            .take(64)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if lower.starts_with(b"<!doctype html") || lower.starts_with(b"<html") {
            return "text/html; charset=utf-8".into();
        }
        if data.starts_with(b"#!") {
            let first = data.split(|c| *c == b'\n').next().unwrap_or(b"");
            let first = String::from_utf8_lossy(first);
            if first.contains("python") {
                return "text/x-python".into();
            }
            if first.contains("sh") {
                return "text/x-shellscript".into();
            }
        }
        return "text/plain; charset=utf-8".into();
    }
    "application/octet-stream".into()
}

fn zip_flavour(data: &[u8]) -> String {
    // Jar files carry a META-INF/MANIFEST.MF entry (often first) or the 0xCAFE extra field.
    let s = String::from_utf8_lossy(&data[..data.len().min(3072)]);
    if s.contains("META-INF/") || data.windows(4).any(|w| w == [0xfe, 0xca, 0x00, 0x00]) {
        return "application/jar".into();
    }
    "application/zip".into()
}

fn trim_ws(data: &[u8]) -> &[u8] {
    let start = data
        .iter()
        .position(|c| !c.is_ascii_whitespace())
        .unwrap_or(data.len());
    // Skip a UTF-8 BOM.
    let d = &data[start..];
    d.strip_prefix(b"\xef\xbb\xbf").unwrap_or(d)
}

fn is_text(data: &[u8]) -> bool {
    if data.contains(&0) {
        return false;
    }
    match std::str::from_utf8(data) {
        Ok(_) => true,
        // Allow a multi-byte sequence cut at the end of the sample.
        Err(e) => e.error_len().is_none() && data.len() - e.valid_up_to() < 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(mode: u32) -> FileInfo {
        FileInfo {
            name: "x".into(),
            size: 0,
            mode,
            mtime: (0, 0),
            ctime: (0, 0),
            nlink: 1,
            ino: 1,
        }
    }

    #[test]
    fn go_mode_strings() {
        assert_eq!(info(0o100644).mode_string(), "-rw-r--r--");
        assert_eq!(info(0o040755).mode_string(), "drwxr-xr-x");
        assert_eq!(info(0o120777).mode_string(), "Lrwxrwxrwx");
        assert_eq!(info(0o104755).mode_string(), "urwxr-xr-x");
        assert_eq!(info(0o010600).mode_string(), "prw-------");
        assert_eq!(info(0o020620).mode_string(), "Dcrw--w----");
    }

    #[test]
    fn mime_detection() {
        assert_eq!(detect_mime(b""), "text/plain");
        assert_eq!(detect_mime(b"hello world\n"), "text/plain; charset=utf-8");
        assert_eq!(detect_mime(b"{\"a\": 1}"), "application/json");
        assert_eq!(detect_mime(b"\x1f\x8b\x08\x00"), "application/gzip");
        assert_eq!(detect_mime(b"PK\x03\x04rest"), "application/zip");
        assert_eq!(
            detect_mime(b"PK\x03\x04....META-INF/MANIFEST.MF"),
            "application/jar"
        );
        assert_eq!(detect_mime(b"#!/bin/bash\necho"), "text/x-shellscript");
        assert_eq!(
            detect_mime(&[0u8, 1, 2, 3, 200]),
            "application/octet-stream"
        );
        assert_eq!(
            detect_mime("motd=§aHi".as_bytes()),
            "text/plain; charset=utf-8"
        );
    }
}
