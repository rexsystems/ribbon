//! Panel configuration.
//!
//! Ribbon reads the same `.env` file format Pterodactyl uses, so an existing
//! `/var/www/pterodactyl/.env` (APP_KEY, APP_URL, DB_*, MAIL_*) can be used as is.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

#[derive(Debug, Clone)]
pub struct Config {
    pub path: PathBuf,
    pub app_key: Vec<u8>,
    pub app_url: String,
    pub app_name: String,
    pub app_timezone: String,
    pub listen: String,
    pub db: DbConfig,
    pub mail: MailConfig,
    pub trusted_proxies: Vec<ipnet::IpNet>,
    /// RIBBON_REAL_IP_HEADER: a header (for example `CF-Connecting-IP`) that holds
    /// the visitor's address, read only on requests from a trusted proxy.
    pub real_ip_header: Option<String>,
    pub raw: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct DbConfig {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    pub password: String,
    pub socket: Option<String>,
}

impl DbConfig {
    pub fn url(&self) -> String {
        let user = urlencode(&self.username);
        let pass = urlencode(&self.password);
        match &self.socket {
            Some(sock) => format!(
                "mysql://{user}:{pass}@localhost/{}?socket={}",
                self.database,
                urlencode(sock)
            ),
            None => format!(
                "mysql://{user}:{pass}@{}:{}/{}",
                self.host, self.port, self.database
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MailConfig {
    pub mailer: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub encryption: String,
    pub from_address: String,
    pub from_name: String,
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Parse a dotenv file. Supports `KEY=value`, `KEY="value"`, `KEY='value'`,
/// `export KEY=value` and `#` comments, which covers Laravel's `.env`.
pub fn parse_env(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim().to_string();
        let v = v.trim();
        let v = if (v.starts_with('"') && v.ends_with('"') && v.len() >= 2)
            || (v.starts_with('\'') && v.ends_with('\'') && v.len() >= 2)
        {
            let inner = &v[1..v.len() - 1];
            if v.starts_with('"') {
                inner.replace("\\n", "\n").replace("\\\"", "\"")
            } else {
                inner.to_string()
            }
        } else {
            // Strip trailing inline comment.
            match v.find(" #") {
                Some(i) => v[..i].trim().to_string(),
                None => v.to_string(),
            }
        };
        out.insert(k, v);
    }
    out
}

/// Write or update keys in a dotenv file, keeping comments and other keys.
pub fn update_env_file(path: &Path, values: &[(&str, String)]) -> Result<()> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
    for (key, value) in values {
        let quoted = if value.is_empty()
            || value.contains(|c: char| {
                c.is_whitespace() || c == '#' || c == '"' || c == '\'' || c == '$'
            }) {
            format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
        } else {
            value.clone()
        };
        let new_line = format!("{key}={quoted}");
        if let Some(l) = lines
            .iter_mut()
            .find(|l| l.trim_start().starts_with(&format!("{key}=")))
        {
            *l = new_line;
        } else {
            lines.push(new_line);
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    let existed = path.exists();
    // Writing in place keeps the owner and mode of an existing file (the
    // installer makes it root:ribbon 0640); a new file is private.
    std::fs::write(path, out)?;
    #[cfg(unix)]
    if !existed {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).ok();
    }
    Ok(())
}

/// Decode a Laravel APP_KEY (`base64:...` or a raw 32 character string).
pub fn decode_app_key(key: &str) -> Result<Vec<u8>> {
    use base64::Engine;
    let bytes = if let Some(b) = key.strip_prefix("base64:") {
        base64::engine::general_purpose::STANDARD
            .decode(b)
            .context("APP_KEY is not valid base64")?
    } else {
        key.as_bytes().to_vec()
    };
    if bytes.len() != 32 {
        bail!("APP_KEY must be 32 bytes (AES-256-CBC); run `ribbon key:generate`");
    }
    Ok(bytes)
}

/// Default locations searched for the env file, in order.
pub fn default_env_paths() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/etc/ribbon/.env"),
        PathBuf::from(".env"),
        PathBuf::from("/var/www/pterodactyl/.env"),
    ]
}

pub fn find_env_path(explicit: Option<&Path>) -> PathBuf {
    if let Some(p) = explicit {
        return p.to_path_buf();
    }
    for p in default_env_paths() {
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("/etc/ribbon/.env")
}

impl Config {
    pub fn load(path: &Path) -> Result<Config> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut raw = parse_env(&text);
        // Real environment variables win over the file, like Laravel.
        for (k, v) in std::env::vars() {
            if k.starts_with("APP_")
                || k.starts_with("DB_")
                || k.starts_with("MAIL_")
                || k.starts_with("RIBBON_")
                || k == "TRUSTED_PROXIES"
            {
                raw.insert(k, v);
            }
        }
        let get = |k: &str, d: &str| {
            raw.get(k)
                .cloned()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| d.to_string())
        };
        let app_key = decode_app_key(&get("APP_KEY", ""))?;
        let trusted_proxies = parse_trusted_proxies(&get("TRUSTED_PROXIES", ""));
        let real_ip_header = raw
            .get("RIBBON_REAL_IP_HEADER")
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty());
        Ok(Config {
            path: path.to_path_buf(),
            app_key,
            app_url: get("APP_URL", "http://localhost")
                .trim_end_matches('/')
                .to_string(),
            app_name: get("APP_NAME", "Ribbon"),
            app_timezone: get("APP_TIMEZONE", "UTC"),
            listen: get("RIBBON_LISTEN", "127.0.0.1:8100"),
            db: DbConfig {
                host: get("DB_HOST", "127.0.0.1"),
                port: get("DB_PORT", "3306").parse().unwrap_or(3306),
                database: get("DB_DATABASE", "panel"),
                username: get("DB_USERNAME", "pterodactyl"),
                password: get("DB_PASSWORD", ""),
                socket: raw.get("DB_SOCKET").cloned().filter(|s| !s.is_empty()),
            },
            mail: MailConfig {
                mailer: get("MAIL_MAILER", &get("MAIL_DRIVER", "log")),
                host: get("MAIL_HOST", "localhost"),
                port: get("MAIL_PORT", "25").parse().unwrap_or(25),
                username: get("MAIL_USERNAME", ""),
                password: get("MAIL_PASSWORD", ""),
                encryption: get("MAIL_ENCRYPTION", "tls"),
                from_address: get("MAIL_FROM_ADDRESS", "no-reply@example.com"),
                from_name: get("MAIL_FROM_NAME", "Ribbon"),
            },
            trusted_proxies,
            real_ip_header,
            raw,
        })
    }

    /// `TRUSTED_PROXIES=*` (Laravel): trust whoever connects to the panel, but
    /// not the addresses they list in X-Forwarded-For.
    pub fn trust_all_proxies(&self) -> bool {
        self.raw
            .get("TRUSTED_PROXIES")
            .map(|v| v.trim() == "*" || v.trim() == "**")
            .unwrap_or(false)
    }
}

/// Cloudflare's published edge ranges, used for `TRUSTED_PROXIES=cloudflare`.
pub const CLOUDFLARE_RANGES: &[&str] = &[
    "173.245.48.0/20",
    "103.21.244.0/22",
    "103.22.200.0/22",
    "103.31.4.0/22",
    "141.101.64.0/18",
    "108.162.192.0/18",
    "190.93.240.0/20",
    "188.114.96.0/20",
    "197.234.240.0/22",
    "198.41.128.0/17",
    "162.158.0.0/15",
    "104.16.0.0/13",
    "104.24.0.0/14",
    "172.64.0.0/13",
    "131.0.72.0/22",
    "2400:cb00::/32",
    "2606:4700::/32",
    "2803:f800::/32",
    "2405:b500::/32",
    "2405:8100::/32",
    "2a06:98c0::/29",
    "2c0f:f248::/32",
];

/// Comma separated IPs and CIDRs; `cloudflare` adds Cloudflare's ranges and
/// `private` adds loopback and the private networks (Docker, LAN).
pub fn parse_trusted_proxies(value: &str) -> Vec<ipnet::IpNet> {
    let mut out = Vec::new();
    for s in value.split(',').map(str::trim) {
        match s.to_ascii_lowercase().as_str() {
            "" | "*" | "**" => {}
            "cloudflare" => out.extend(
                CLOUDFLARE_RANGES
                    .iter()
                    .filter_map(|r| r.parse::<ipnet::IpNet>().ok()),
            ),
            "private" => out.extend(
                [
                    "10.0.0.0/8",
                    "172.16.0.0/12",
                    "192.168.0.0/16",
                    "127.0.0.0/8",
                    "::1/128",
                    "fc00::/7",
                ]
                .iter()
                .filter_map(|r| r.parse::<ipnet::IpNet>().ok()),
            ),
            _ => {
                if let Some(n) = s
                    .parse::<ipnet::IpNet>()
                    .ok()
                    .or_else(|| s.parse::<std::net::IpAddr>().ok().map(ipnet::IpNet::from))
                {
                    out.push(n);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_proxy_keywords() {
        let t = parse_trusted_proxies("10.1.2.3, cloudflare,private, junk");
        let has = |ip: &str| {
            t.iter()
                .any(|n| n.contains(&ip.parse::<std::net::IpAddr>().unwrap()))
        };
        assert!(has("10.1.2.3"));
        assert!(has("172.70.1.1"));
        assert!(has("2606:4700::1"));
        assert!(has("172.17.0.2"));
        assert!(!has("8.8.8.8"));
    }

    #[test]
    fn parses_laravel_env() {
        let env = parse_env("APP_KEY=base64:abc\n# c\nMAIL_FROM_NAME=\"Pterodactyl Panel\"\nexport DB_PORT=3307\nX='a b'\nY=1 # note\n");
        assert_eq!(env["APP_KEY"], "base64:abc");
        assert_eq!(env["MAIL_FROM_NAME"], "Pterodactyl Panel");
        assert_eq!(env["DB_PORT"], "3307");
        assert_eq!(env["X"], "a b");
        assert_eq!(env["Y"], "1");
    }
}
