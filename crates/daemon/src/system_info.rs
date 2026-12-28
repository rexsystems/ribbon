//! `GET /api/system` information.

use bollard::Docker;
use serde_json::{json, Value};

pub fn go_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        "arm" => "arm",
        "riscv64" => "riscv64",
        "s390x" => "s390x",
        "powerpc64" => "ppc64le",
        other => other,
    }
}

pub fn kernel_version() -> String {
    let u = rustix::system::uname();
    u.release().to_string_lossy().to_string()
}

pub fn os_release() -> std::collections::HashMap<String, String> {
    let raw = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .unwrap_or_default();
    raw.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| {
            (
                k.trim().to_string(),
                v.trim().trim_matches('"').trim_matches('\'').to_string(),
            )
        })
        .collect()
}

pub fn cpu_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

pub async fn gather(docker: &Docker) -> anyhow::Result<Value> {
    let version = docker.version().await?;
    let info = docker.info().await?;
    let rel = os_release();
    let os = rel
        .get("PRETTY_NAME")
        .filter(|s| !s.is_empty())
        .or_else(|| rel.get("NAME").filter(|s| !s.is_empty()))
        .cloned()
        .or(info.operating_system.clone())
        .unwrap_or_default();
    let filesystem = info
        .driver_status
        .clone()
        .unwrap_or_default()
        .into_iter()
        .find(|v| {
            v.first()
                .map(|s| s == "Backing Filesystem")
                .unwrap_or(false)
        })
        .and_then(|v| v.get(1).cloned())
        .unwrap_or_default();
    Ok(json!({
        "version": crate::VERSION,
        "docker": {
            "version": version.version.unwrap_or_default(),
            "cgroups": {
                "driver": info.cgroup_driver.map(|d| d.to_string()).unwrap_or_default(),
                "version": info.cgroup_version.map(|d| d.to_string()).unwrap_or_default(),
            },
            "containers": {
                "total": info.containers.unwrap_or(0),
                "running": info.containers_running.unwrap_or(0),
                "paused": info.containers_paused.unwrap_or(0),
                "stopped": info.containers_stopped.unwrap_or(0),
            },
            "storage": {
                "driver": info.driver.unwrap_or_default(),
                "filesystem": filesystem,
            },
            "runc": {
                "version": info.runc_commit.and_then(|c| c.id).unwrap_or_default(),
            },
        },
        "system": {
            "architecture": go_arch(),
            "cpu_threads": cpu_threads(),
            "memory_bytes": info.mem_total.unwrap_or(0),
            "kernel_version": kernel_version(),
            "os": os,
            "os_type": std::env::consts::OS,
        },
    }))
}
