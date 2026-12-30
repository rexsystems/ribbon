//! Self-update for `ribbon` and `ribbon-wings`.
//!
//! Releases are GitHub releases of the Ribbon repository with the assets
//! `ribbon-linux-<arch>`, `ribbon-wings-linux-<arch>` and `SHA256SUMS` (what
//! `.github/workflows/release.yml` publishes). An update downloads the binary for
//! this machine, checks it against `SHA256SUMS`, writes it next to the running
//! binary and renames it into place, keeping the old one as `<name>.old`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Version of this build. Release builds get it from the workflow
/// (`RIBBON_VERSION`, e.g. `0.1.7`); local builds use the crate version.
pub const VERSION: &str = match option_env!("RIBBON_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// Commit the binary was built from, when the workflow provides it.
pub const COMMIT: Option<&str> = option_env!("RIBBON_COMMIT");

/// Repository releases are fetched from.
pub const DEFAULT_REPO: &str = "rexsystems/ribbon";

/// Architecture name used in release asset names.
pub fn arch() -> &'static str {
    if let Some(a) = option_env!("RIBBON_TARGET_ARCH") {
        return a;
    }
    match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        "x86" => "i686",
        "riscv64" => "riscv64",
        "powerpc64" => "ppc64le",
        "arm" => {
            if cfg!(target_feature = "v7") {
                "armv7"
            } else {
                "armv6"
            }
        }
        other => other,
    }
}

pub fn current_version() -> semver::Version {
    parse_version(VERSION).unwrap_or_else(|| semver::Version::new(0, 0, 0))
}

/// Parses `v1.2.3`, `1.2.3` or `1.2.3-dev.4`.
pub fn parse_version(s: &str) -> Option<semver::Version> {
    semver::Version::parse(s.trim().trim_start_matches('v')).ok()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    /// API URL; with `Accept: application/octet-stream` it serves the file,
    /// which also works for private repositories with a token.
    pub url: String,
    pub browser_download_url: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    pub html_url: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn version(&self) -> Option<semver::Version> {
        parse_version(&self.tag_name)
    }

    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }
}

#[derive(Clone)]
pub struct Updater {
    pub repo: String,
    token: Option<String>,
    api: String,
    http: reqwest::Client,
}

impl Updater {
    /// `repo` is `owner/name`; `token` is a GitHub token, only needed while the
    /// repository is private. RIBBON_UPDATE_API overrides the API base (tests).
    pub fn new(repo: Option<&str>, token: Option<&str>) -> Result<Self> {
        let repo = repo
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .unwrap_or(DEFAULT_REPO)
            .to_string();
        if repo.split('/').count() != 2 {
            bail!("the update repository must look like owner/name, not {repo:?}");
        }
        let token = token
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from);
        let api = std::env::var("RIBBON_UPDATE_API")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "https://api.github.com".into())
            .trim_end_matches('/')
            .to_string();
        let http = reqwest::Client::builder()
            .user_agent(format!(
                "Ribbon/{VERSION} (+https://github.com/{DEFAULT_REPO})"
            ))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(300))
            .build()?;
        Ok(Self {
            repo,
            token,
            api,
            http,
        })
    }

    fn get(&self, url: &str) -> reqwest::RequestBuilder {
        let mut r = self
            .http
            .get(url)
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(t) = &self.token {
            r = r.bearer_auth(t);
        }
        r
    }

    /// The newest published release (GitHub's "latest": not a draft or prerelease).
    pub async fn latest(&self) -> Result<Release> {
        self.fetch_release(&format!("{}/repos/{}/releases/latest", self.api, self.repo))
            .await
    }

    /// A specific release by tag (`v0.1.4` or `0.1.4`).
    pub async fn by_tag(&self, tag: &str) -> Result<Release> {
        let tag = if tag.starts_with('v') {
            tag.to_string()
        } else {
            format!("v{tag}")
        };
        self.fetch_release(&format!(
            "{}/repos/{}/releases/tags/{tag}",
            self.api, self.repo
        ))
        .await
    }

    async fn fetch_release(&self, url: &str) -> Result<Release> {
        let res = self
            .get(url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .context("couldn't reach GitHub")?;
        match res.status().as_u16() {
            200 => Ok(res.json().await.context("unexpected answer from GitHub")?),
            404 => bail!(
                "no release found in {} (a private repository needs RIBBON_UPDATE_TOKEN)",
                self.repo
            ),
            401 | 403 => bail!(
                "GitHub refused the request ({}); check RIBBON_UPDATE_TOKEN or try again later",
                res.status()
            ),
            _ => bail!("GitHub answered {}", res.status()),
        }
    }

    async fn download(&self, asset: &Asset) -> Result<Vec<u8>> {
        let res = self
            .get(&asset.url)
            .header("Accept", "application/octet-stream")
            .send()
            .await
            .with_context(|| format!("downloading {}", asset.name))?;
        if !res.status().is_success() {
            bail!("downloading {} failed: {}", asset.name, res.status());
        }
        Ok(res.bytes().await?.to_vec())
    }

    /// Downloads `name` from the release and checks it against SHA256SUMS.
    pub async fn download_verified(&self, release: &Release, name: &str) -> Result<Vec<u8>> {
        let asset = release
            .asset(name)
            .ok_or_else(|| anyhow!("release {} has no {name}", release.tag_name))?;
        let sums_asset = release
            .asset("SHA256SUMS")
            .ok_or_else(|| anyhow!("release {} has no SHA256SUMS", release.tag_name))?;
        let sums =
            String::from_utf8(self.download(sums_asset).await?).context("SHA256SUMS isn't text")?;
        let expected = checksum_for(&sums, name)
            .ok_or_else(|| anyhow!("SHA256SUMS has no line for {name}"))?;
        let bytes = self.download(asset).await?;
        let actual = hex::encode(Sha256::digest(&bytes));
        if !actual.eq_ignore_ascii_case(&expected) {
            bail!("checksum mismatch for {name}: expected {expected}, got {actual}");
        }
        Ok(bytes)
    }
}

/// Finds the hash for `name` in `sha256sum` output (`<hex>  <name>`).
pub fn checksum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let mut parts = l.split_whitespace();
        let hash = parts.next()?;
        let file = parts.next()?.trim_start_matches('*');
        (file == name && hash.len() == 64).then(|| hash.to_ascii_lowercase())
    })
}

/// The binary that's running, with symlinks resolved.
pub fn current_exe() -> Result<PathBuf> {
    let p = std::env::current_exe().context("can't find the running binary")?;
    Ok(std::fs::canonicalize(&p).unwrap_or(p))
}

/// Replaces `target` with `bytes`, keeping the previous file as `<target>.old`.
/// The new file is written in the same directory and renamed, so a running
/// process keeps its old binary until it restarts.
pub fn install_binary(bytes: &[u8], target: &Path) -> Result<()> {
    install_binary_checked(bytes, target, None)
}

/// Like [`install_binary`], but first runs the new file with `--version` and
/// refuses it unless it reports `expected`.
pub fn install_binary_checked(
    bytes: &[u8],
    target: &Path,
    expected: Option<&semver::Version>,
) -> Result<()> {
    let dir = target
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", target.display()))?;
    let name = target
        .file_name()
        .ok_or_else(|| anyhow!("bad path {}", target.display()))?
        .to_string_lossy()
        .to_string();
    let tmp = dir.join(format!(".{name}.new"));
    std::fs::write(&tmp, bytes)
        .with_context(|| format!("can't write to {} (run the update as root)", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    if let Some(v) = expected {
        if let Err(e) = smoke_test(&tmp, v) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.context("the downloaded binary didn't start, nothing was changed"));
        }
    }
    if target.exists() {
        let old = dir.join(format!("{name}.old"));
        let _ = std::fs::remove_file(&old);
        if let Err(e) = std::fs::hard_link(target, &old) {
            // Not fatal: some filesystems don't do hard links.
            let _ = std::fs::copy(target, &old).map_err(|_| e);
        }
    }
    std::fs::rename(&tmp, target).with_context(|| format!("replacing {}", target.display()))?;
    Ok(())
}

/// Checks that the downloaded file runs and reports the expected version.
pub fn smoke_test(path: &Path, expected: &semver::Version) -> Result<()> {
    let out = std::process::Command::new(path)
        .arg("--version")
        .output()
        .with_context(|| format!("running {}", path.display()))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let found = text
        .split_whitespace()
        .filter_map(parse_version)
        .next()
        .ok_or_else(|| anyhow!("{} printed no version: {text:?}", path.display()))?;
    if &found != expected {
        bail!("{} reports {found}, expected {expected}", path.display());
    }
    Ok(())
}

/// Whether a systemd unit exists and is running, so the update can restart it.
pub fn systemd_active(unit: &str) -> bool {
    std::process::Command::new("systemctl")
        .args(["is-active", "--quiet", unit])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn systemd_restart(unit: &str) -> Result<()> {
    let s = std::process::Command::new("systemctl")
        .args(["restart", unit])
        .status()
        .context("running systemctl")?;
    if !s.success() {
        bail!("systemctl restart {unit} failed");
    }
    Ok(())
}

/// Result of comparing this build with the newest release.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    pub current: String,
    pub latest: Option<String>,
    pub update_available: bool,
    pub release_url: Option<String>,
    pub notes: Option<String>,
    pub published_at: Option<String>,
    pub checked_at: chrono::DateTime<chrono::Utc>,
    pub error: Option<String>,
}

impl Check {
    pub fn from_release(r: &Release) -> Self {
        let current = current_version();
        let latest = r.version();
        Self {
            current: current.to_string(),
            latest: latest.as_ref().map(|v| v.to_string()),
            update_available: latest.map(|l| l > current).unwrap_or(false),
            release_url: Some(r.html_url.clone()),
            notes: r.body.clone(),
            published_at: r.published_at.clone(),
            checked_at: chrono::Utc::now(),
            error: None,
        }
    }

    pub fn failed(e: &anyhow::Error) -> Self {
        Self {
            current: current_version().to_string(),
            latest: None,
            update_available: false,
            release_url: None,
            notes: None,
            published_at: None,
            checked_at: chrono::Utc::now(),
            error: Some(format!("{e:#}")),
        }
    }
}

/// Progress of an update, written to `status.json` when the update was
/// requested from the admin area so the panel can show it.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Status {
    /// `queued`, `running`, `done` or `failed`.
    pub state: String,
    pub message: String,
    pub version: Option<String>,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl Status {
    pub fn write(dir: &Path, state: &str, message: &str, version: Option<&str>) {
        let s = Status {
            state: state.into(),
            message: message.into(),
            version: version.map(String::from),
            updated_at: Some(chrono::Utc::now()),
        };
        let path = dir.join("status.json");
        let tmp = dir.join(".status.json.tmp");
        if let Ok(text) = serde_json::to_vec_pretty(&s) {
            if write_no_symlink(&tmp, &text).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644));
                }
            }
        }
    }

    pub fn read(dir: &Path) -> Option<Status> {
        serde_json::from_slice(&std::fs::read(dir.join("status.json")).ok()?).ok()
    }
}

/// Writes `bytes` to `path`, refusing to follow a symlink there. The update
/// directory is owned by the unprivileged panel user, but this writer runs as
/// root for admin-area updates, so a symlink planted in place of the status
/// file must not redirect a root write onto an arbitrary file.
fn write_no_symlink(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    // Drop any stale temp file (removing a symlink removes the link, not its
    // target), then create the file fresh with O_EXCL. If anything is in the
    // way when we create - including a symlink an attacker just planted - the
    // create fails rather than writing through it.
    let _ = std::fs::remove_file(path);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    f.write_all(bytes)
}

/// Options for the `update` command of both binaries.
pub struct CliOptions {
    /// `ribbon` or `ribbon-wings`: the asset prefix and the systemd unit.
    pub program: &'static str,
    pub check_only: bool,
    pub version: Option<String>,
    pub yes: bool,
    pub force: bool,
    pub restart: bool,
    pub repo: Option<String>,
    pub token: Option<String>,
    /// Where to report progress (the panel's update directory), if any.
    pub status_dir: Option<PathBuf>,
}

/// The `update` command: check, download, verify, swap, restart.
pub async fn run_cli(o: CliOptions) -> Result<()> {
    let status = |state: &str, msg: &str, v: Option<&str>| {
        if let Some(d) = &o.status_dir {
            Status::write(d, state, msg, v);
        }
    };
    let res = run_cli_inner(&o, &status).await;
    if let Err(e) = &res {
        status("failed", &format!("{e:#}"), None);
    }
    res
}

async fn run_cli_inner(o: &CliOptions, status: &dyn Fn(&str, &str, Option<&str>)) -> Result<()> {
    let u = Updater::new(o.repo.as_deref(), o.token.as_deref())?;
    status("running", "Looking for the release", None);
    let release = match &o.version {
        Some(v) => u.by_tag(v).await?,
        None => u.latest().await?,
    };
    let current = current_version();
    let target = release
        .version()
        .ok_or_else(|| anyhow!("release tag {} isn't a version", release.tag_name))?;
    println!(
        "{}: installed {current}, latest {target} ({})",
        o.program, release.html_url
    );
    if o.check_only {
        if target > current {
            println!(
                "An update is available. Run `{} update` as root to install it.",
                o.program
            );
        } else {
            println!("You're up to date.");
        }
        return Ok(());
    }
    if target == current && !o.force {
        println!("You're up to date.");
        status(
            "done",
            &format!("Already on {current}"),
            Some(&current.to_string()),
        );
        return Ok(());
    }
    if target < current && !o.force {
        bail!("{target} is older than the installed {current}; add --force to downgrade");
    }
    if !cfg!(target_os = "linux") {
        bail!(
            "self-update is only available for the Linux builds; download the new release by hand"
        );
    }
    if std::env::var_os("RIBBON_IN_CONTAINER").is_some() {
        bail!(
            "this runs in a container: pull the new image (ghcr.io/rexsystems/{}:{target}) instead",
            o.program
        );
    }
    if !o.yes {
        use std::io::{BufRead, IsTerminal, Write};
        if !std::io::stdin().is_terminal() {
            bail!("add --yes to update without a prompt");
        }
        print!("Update {} from {current} to {target}? [y/N]: ", o.program);
        std::io::stdout().flush()?;
        let mut a = String::new();
        std::io::stdin().lock().read_line(&mut a)?;
        if !matches!(a.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            bail!("cancelled");
        }
    }
    let asset = format!("{}-linux-{}", o.program, arch());
    status(
        "running",
        &format!("Downloading {asset} {target}"),
        Some(&target.to_string()),
    );
    println!("Downloading {asset} and checking it against SHA256SUMS...");
    let bytes = u.download_verified(&release, &asset).await?;
    let exe = current_exe()?;
    status("running", "Installing", Some(&target.to_string()));
    install_binary_checked(&bytes, &exe, Some(&target))?;
    println!(
        "Installed {} {target} at {} (previous binary kept as {}.old).",
        o.program,
        exe.display(),
        exe.display()
    );
    if o.restart && systemd_active(o.program) {
        status("running", "Restarting", Some(&target.to_string()));
        println!("Restarting {}...", o.program);
        systemd_restart(o.program)?;
        println!("Done.");
    } else {
        println!("Restart {} to start using the new version.", o.program);
    }
    status(
        "done",
        &format!("Updated to {target}"),
        Some(&target.to_string()),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.1.7").unwrap().to_string(), "0.1.7");
        assert!(parse_version("v0.1.10").unwrap() > parse_version("0.1.9").unwrap());
        assert!(parse_version("nope").is_none());
    }

    #[test]
    fn checksums() {
        let sums = "aa  other\n0123456789abcdef0123456789abcdef0123456789abcdef0123456789ABCDEF  ribbon-linux-x86_64\n";
        assert_eq!(
            checksum_for(sums, "ribbon-linux-x86_64").unwrap(),
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        );
        assert!(checksum_for(sums, "ribbon-linux-aarch64").is_none());
        assert!(checksum_for(sums, "other").is_none());
    }

    #[test]
    fn status_write_does_not_follow_a_symlink() {
        // The update directory is writable by the unprivileged panel user while
        // this can run as root, so a symlink planted where the status file goes
        // must never redirect the write onto its target.
        let d = tempfile::tempdir().unwrap();
        let victim = d.path().join("victim");
        std::fs::write(&victim, b"original").unwrap();
        let tmp = d.path().join(".status.json.tmp");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&victim, &tmp).unwrap();
        let _ = write_no_symlink(&tmp, b"attacker-controlled");
        assert_eq!(
            std::fs::read(&victim).unwrap(),
            b"original",
            "write followed the symlink"
        );
        assert!(!std::fs::symlink_metadata(&tmp)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[test]
    fn install_keeps_old_binary() {
        let d = tempfile::tempdir().unwrap();
        let t = d.path().join("ribbon");
        std::fs::write(&t, b"old").unwrap();
        install_binary(b"new", &t).unwrap();
        assert_eq!(std::fs::read(&t).unwrap(), b"new");
        assert_eq!(std::fs::read(d.path().join("ribbon.old")).unwrap(), b"old");
    }
}
