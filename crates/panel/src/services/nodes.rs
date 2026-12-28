//! Nodes: the daemon configuration (`Node::getConfiguration()`), daemon tokens
//! and allocation parsing (IPs, CIDR blocks and port ranges, with
//! Pterodactyl's limits and error messages).

use std::net::IpAddr;

use axum::http::StatusCode;
use serde_json::{json, Value};

use crate::error::{ApiError, ApiResult};
use crate::models::Node;
use crate::state::AppState;

pub const DAEMON_TOKEN_ID_LENGTH: usize = 16;
pub const DAEMON_TOKEN_LENGTH: usize = 64;

pub const CIDR_MAX_BITS: u32 = 25;
pub const CIDR_MIN_BITS: u32 = 32;
pub const PORT_FLOOR: u32 = 1024;
pub const PORT_CEIL: u32 = 65535;
pub const PORT_RANGE_LIMIT: u32 = 1000;

/// The daemon configuration, key for key what Pterodactyl's `Node::getConfiguration()` returns.
pub fn configuration(node: &Node, token: &str, allowed_mounts: Vec<String>, remote: &str) -> Value {
    let fqdn = node.fqdn.to_lowercase();
    json!({
        "debug": false,
        "uuid": node.uuid,
        "token_id": node.daemon_token_id,
        "token": token,
        "api": {
            "host": "0.0.0.0",
            "port": node.daemon_listen,
            "ssl": {
                "enabled": !node.behind_proxy && node.scheme == "https",
                "cert": format!("/etc/letsencrypt/live/{fqdn}/fullchain.pem"),
                "key": format!("/etc/letsencrypt/live/{fqdn}/privkey.pem"),
            },
            "upload_limit": node.upload_size,
        },
        "system": {
            "data": node.daemon_base,
            "sftp": { "bind_port": node.daemon_sftp },
        },
        "allowed_mounts": allowed_mounts,
        "remote": remote,
    })
}

/// Load mounts and decrypt the token, then build the configuration.
pub async fn configuration_for(state: &AppState, node: &Node) -> ApiResult<Value> {
    let mounts: Vec<String> = sqlx::query_scalar("SELECT mounts.source FROM mounts JOIN mount_node ON mount_node.mount_id = mounts.id WHERE mount_node.node_id = ? ORDER BY mounts.id")
        .bind(node.id)
        .fetch_all(&state.db)
        .await?;
    let token = crate::wings::node_token(state, node)?;
    let remote = state.config.app_url.trim_end_matches('/').to_string();
    Ok(configuration(node, &token, mounts, &remote))
}

/// A fresh daemon token pair: (token id, encrypted token).
pub fn new_daemon_token(state: &AppState) -> (String, String) {
    let id = crate::crypto::random_string(DAEMON_TOKEN_ID_LENGTH);
    let token = crate::crypto::random_string(DAEMON_TOKEN_LENGTH);
    (id, state.enc.encrypt(&token))
}

fn display(code: &'static str, msg: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, code, msg)
}

/// Expand an allocation IP (single address, CIDR block or hostname) into
/// addresses, like Pterodactyl's `AssignmentService`.
pub async fn parse_ips(input: &str) -> ApiResult<Vec<String>> {
    let parts: Vec<&str> = input.split('/').collect();
    if parts.len() != 1 {
        let bits = parts[1];
        let ok = !bits.is_empty()
            && bits.bytes().all(|b| b.is_ascii_digit())
            && bits
                .parse::<u32>()
                .map(|b| (CIDR_MAX_BITS..=CIDR_MIN_BITS).contains(&b))
                .unwrap_or(false);
        if !ok {
            return Err(display(
                "CidrOutOfRangeException",
                "CIDR notation only allows masks between /25 and /32.",
            ));
        }
    }
    // gethostbyname(): resolve names, leave anything else untouched.
    let mut underlying = input.to_string();
    if parts.len() == 1 && input.parse::<IpAddr>().is_err() && !input.is_empty() {
        if let Ok(Ok(mut addrs)) = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            tokio::net::lookup_host((input, 0)),
        )
        .await
        {
            if let Some(a) = addrs.find(|a| a.is_ipv4()) {
                underlying = a.ip().to_string();
            }
        }
    }
    expand_network(&underlying).map_err(|msg| {
        display(
            "DisplayException",
            format!("Could not parse provided allocation IP address ({underlying}): {msg}"),
        )
    })
}

/// IPTools `Network::parse()` and iteration from network to broadcast address.
pub fn expand_network(data: &str) -> Result<Vec<String>, String> {
    let (ip_s, prefix) = match data.rsplit_once('/') {
        Some((ip, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => (
            ip,
            Some(
                p.parse::<u32>()
                    .map_err(|_| "Invalid prefix length".to_string())?,
            ),
        ),
        _ => (data, None),
    };
    let ip: IpAddr = ip_s
        .trim()
        .parse()
        .map_err(|_| "Invalid IP address format".to_string())?;
    match ip {
        IpAddr::V4(v4) => {
            let p = prefix.unwrap_or(32);
            if p > 32 {
                return Err("Invalid prefix length".into());
            }
            let mask: u32 = if p == 0 { 0 } else { u32::MAX << (32 - p) };
            let net = u32::from(v4) & mask;
            let last = net | !mask;
            Ok((net..=last)
                .map(|n| std::net::Ipv4Addr::from(n).to_string())
                .collect())
        }
        IpAddr::V6(v6) => {
            let p = prefix.unwrap_or(128);
            if p > 128 {
                return Err("Invalid prefix length".into());
            }
            let mask: u128 = if p == 0 { 0 } else { u128::MAX << (128 - p) };
            let net = u128::from(v6) & mask;
            let last = net | !mask;
            if last - net > 4096 {
                return Err("Network too large".into());
            }
            Ok((net..=last)
                .map(|n| std::net::Ipv6Addr::from(n).to_string())
                .collect())
        }
    }
}

fn is_digit(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `^(\d{4,5})-(\d{4,5})$`
pub fn port_range(s: &str) -> Option<(u32, u32)> {
    let (a, b) = s.split_once('-')?;
    let ok = |x: &str| (4..=5).contains(&x.len()) && is_digit(x);
    if ok(a) && ok(b) {
        Some((a.parse().ok()?, b.parse().ok()?))
    } else {
        None
    }
}

/// Expand port strings ("25565", "25565-25570") into ports, refusing what
/// Pterodactyl refuses, in the same order it checks.
pub fn parse_ports(ports: &[String]) -> ApiResult<Vec<u32>> {
    let mut out = vec![];
    for port in ports {
        if !is_digit(port) && port_range(port).is_none() {
            return Err(display(
                "InvalidPortMappingException",
                format!("The mapping provided for {port} was invalid and could not be processed."),
            ));
        }
        if let Some((a, b)) = port_range(port) {
            let count = a.abs_diff(b) + 1;
            if count > PORT_RANGE_LIMIT {
                return Err(display(
                    "TooManyPortsInRangeException",
                    "Adding more than 1000 ports in a single range at once is not supported.",
                ));
            }
            if a <= PORT_FLOOR || b > PORT_CEIL {
                return Err(display("PortOutOfRangeException", "Ports in an allocation must be greater than 1024 and less than or equal to 65535."));
            }
            if a <= b {
                out.extend(a..=b);
            } else {
                out.extend((b..=a).rev());
            }
        } else {
            let p: u64 = port.parse().unwrap_or(u64::MAX);
            if p <= PORT_FLOOR as u64 || p > PORT_CEIL as u64 {
                return Err(display("PortOutOfRangeException", "Ports in an allocation must be greater than 1024 and less than or equal to 65535."));
            }
            out.push(p as u32);
        }
    }
    Ok(out)
}

/// Create allocations on a node (INSERT IGNORE, all-or-nothing).
pub async fn assign_allocations(
    state: &AppState,
    node_id: u32,
    ip: &str,
    ports: &[String],
    alias: Option<&str>,
) -> ApiResult<()> {
    let ips = parse_ips(ip).await?;
    let ports = parse_ports(ports)?;
    let mut tx = state.db.begin().await?;
    for ip in &ips {
        for chunk in ports.chunks(500) {
            let mut sql = String::from("INSERT IGNORE INTO allocations (node_id, ip, port, ip_alias, server_id, created_at, updated_at) VALUES ");
            sql.push_str(
                &vec!["(?, ?, ?, ?, NULL, UTC_TIMESTAMP(), UTC_TIMESTAMP())"; chunk.len()]
                    .join(", "),
            );
            let mut q = sqlx::query(&sql);
            for p in chunk {
                q = q.bind(node_id).bind(ip).bind(p).bind(alias);
            }
            q.execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err_code(r: ApiResult<Vec<u32>>) -> &'static str {
        match r {
            Err(ApiError::Http { code, .. }) => code,
            _ => "ok",
        }
    }

    #[test]
    fn ports_and_ranges() {
        assert_eq!(parse_ports(&["25565".into()]).unwrap(), vec![25565]);
        assert_eq!(
            parse_ports(&["25565-25570".into()]).unwrap(),
            (25565..=25570).collect::<Vec<_>>()
        );
        assert_eq!(
            parse_ports(&["25570-25568".into()]).unwrap(),
            vec![25570, 25569, 25568]
        );
        assert_eq!(
            err_code(parse_ports(&["1024".into()])),
            "PortOutOfRangeException"
        );
        assert_eq!(
            err_code(parse_ports(&["65536".into()])),
            "PortOutOfRangeException"
        );
        assert_eq!(
            err_code(parse_ports(&["2000-4000".into()])),
            "TooManyPortsInRangeException"
        );
        assert_eq!(
            err_code(parse_ports(&["abc".into()])),
            "InvalidPortMappingException"
        );
        assert_eq!(
            err_code(parse_ports(&["100-200".into()])),
            "InvalidPortMappingException"
        );
        assert_eq!(
            err_code(parse_ports(&["1000-1999".into()])),
            "PortOutOfRangeException"
        );
        assert_eq!(parse_ports(&["25565-26564".into()]).unwrap().len(), 1000);
    }

    #[test]
    fn networks() {
        assert_eq!(expand_network("10.0.0.1").unwrap(), vec!["10.0.0.1"]);
        assert_eq!(
            expand_network("10.0.0.5/30").unwrap(),
            vec!["10.0.0.4", "10.0.0.5", "10.0.0.6", "10.0.0.7"]
        );
        assert!(expand_network("nope").is_err());
        assert_eq!(expand_network("::1").unwrap(), vec!["::1"]);
    }

    #[tokio::test]
    async fn cidr_limits() {
        assert!(matches!(
            parse_ips("10.0.0.0/24").await,
            Err(ApiError::Http {
                code: "CidrOutOfRangeException",
                ..
            })
        ));
        assert!(matches!(
            parse_ips("10.0.0.0/x").await,
            Err(ApiError::Http {
                code: "CidrOutOfRangeException",
                ..
            })
        ));
        assert_eq!(parse_ips("10.0.0.0/31").await.unwrap().len(), 2);
    }

    #[test]
    fn configuration_shape() {
        let node = Node {
            id: 1,
            uuid: "u".into(),
            public: 1,
            name: "n".into(),
            description: None,
            location_id: 1,
            fqdn: "Node.Example.COM".into(),
            scheme: "https".into(),
            behind_proxy: false,
            maintenance_mode: false,
            memory: 1,
            memory_overallocate: 0,
            disk: 1,
            disk_overallocate: 0,
            upload_size: 100,
            daemon_token_id: "tid".into(),
            daemon_token: "x".into(),
            daemon_listen: 8080,
            daemon_sftp: 2022,
            daemon_base: "/var/lib/pterodactyl/volumes".into(),
            created_at: None,
            updated_at: None,
        };
        let c = configuration(
            &node,
            "secret",
            vec!["/mnt".into()],
            "https://panel.example.com",
        );
        assert_eq!(c["api"]["ssl"]["enabled"], true);
        assert_eq!(
            c["api"]["ssl"]["cert"],
            "/etc/letsencrypt/live/node.example.com/fullchain.pem"
        );
        assert_eq!(c["token"], "secret");
        assert_eq!(c["system"]["sftp"]["bind_port"], 2022);
        assert_eq!(c["allowed_mounts"][0], "/mnt");
        let keys: Vec<&String> = c.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            vec![
                "debug",
                "uuid",
                "token_id",
                "token",
                "api",
                "system",
                "allowed_mounts",
                "remote"
            ]
        );
    }
}
