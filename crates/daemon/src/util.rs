//! Small shared helpers.

use serde::{Deserialize, Deserializer};

/// Deserializes `null` (or a missing value) as the type's default, like Go's JSON decoder.
pub fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// Strips an optional port from "ip:port" / "[v6]:port".
pub fn strip_port(addr: &str) -> String {
    let addr = addr.trim();
    if let Ok(sa) = addr.parse::<std::net::SocketAddr>() {
        return sa.ip().to_string();
    }
    addr.to_string()
}

pub fn is_valid_uuid(s: &str) -> bool {
    uuid::Uuid::parse_str(s).is_ok() && s.len() == 36
}

pub fn is_uuid_v4(s: &str) -> bool {
    uuid::Uuid::parse_str(s)
        .map(|u| u.get_version_num() == 4 && s.len() == 36)
        .unwrap_or(false)
}

/// Lower-case canonical UUID or None (Wings `parseBackupUuid`).
pub fn canonical_uuid(s: &str) -> Option<String> {
    let u = uuid::Uuid::parse_str(s).ok()?;
    let c = u.hyphenated().to_string();
    if s.len() == c.len() && c == s.to_lowercase() {
        Some(c)
    } else {
        None
    }
}

/// Wings `network.IsInternal`: anything not globally routable.
pub fn is_internal_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    let ip = match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        other => other,
    };
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_unspecified()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 192 && o[1] == 0 && o[2] == 2)
                || (o[0] == 192 && o[1] == 88 && o[2] == 99)
                || (o[0] == 198 && (o[1] & 0xfe) == 18)
                || (o[0] == 198 && o[1] == 51 && o[2] == 100)
                || (o[0] == 203 && o[1] == 0 && o[2] == 113)
                || o[0] >= 240
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
                let b = v6.octets();
                return is_internal_ip(IpAddr::V4(std::net::Ipv4Addr::new(
                    b[12], b[13], b[14], b[15],
                )));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] & 0xffc0) == 0xfec0
                || s[..6] == [0, 0, 0, 0, 0, 0]
                || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
                || (s[0] == 0x100 && s[1..4] == [0, 0, 0])
                || (s[0] == 0x2001 && s[1] < 0x200)
                || (s[0] == 0x2001 && s[1] == 0xdb8)
                || s[0] == 0x2002
                || (s[0] & 0xfff0) == 0x3ff0
                || s[0] == 0x5f00
        }
    }
}

/// Wings `network.IsAllowed` for remote download / restore allow lists.
pub fn is_allowed(list: &[String], host: &str, ip: std::net::IpAddr) -> bool {
    let host = host.trim_end_matches('.').to_lowercase();
    for e in list {
        let e = e.trim().trim_end_matches('.').to_lowercase();
        if e.is_empty() {
            continue;
        }
        if e == host {
            return true;
        }
        if let Ok(a) = e.parse::<std::net::IpAddr>() {
            if a == ip {
                return true;
            }
        }
        if let Some((net, bits)) = e.split_once('/') {
            if let (Ok(n), Ok(b)) = (net.parse::<std::net::IpAddr>(), bits.parse::<u32>()) {
                if prefix_contains(n, b, ip) {
                    return true;
                }
            }
        }
    }
    false
}

fn prefix_contains(net: std::net::IpAddr, bits: u32, ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match (net, ip) {
        (IpAddr::V4(n), IpAddr::V4(i)) if bits <= 32 => {
            let mask = if bits == 0 {
                0
            } else {
                u32::MAX << (32 - bits)
            };
            (u32::from(n) & mask) == (u32::from(i) & mask)
        }
        (IpAddr::V6(n), IpAddr::V6(i)) if bits <= 128 => {
            let mask = if bits == 0 {
                0
            } else {
                u128::MAX << (128 - bits)
            };
            (u128::from(n) & mask) == (u128::from(i) & mask)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_addresses() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.1.1",
            "::1",
            "fd00::1",
            "100.64.0.1",
        ] {
            assert!(is_internal_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "8.8.8.8", "2606:4700::1111"] {
            assert!(!is_internal_ip(ip.parse().unwrap()), "{ip}");
        }
        assert!(is_allowed(
            &["10.0.0.0/8".into()],
            "x",
            "10.2.3.4".parse().unwrap()
        ));
        assert!(is_allowed(
            &["files.local".into()],
            "FILES.local.",
            "10.2.3.4".parse().unwrap()
        ));
    }

    #[test]
    fn uuid_helpers() {
        assert!(canonical_uuid("9f2ad5b4-5a1b-4c3b-9f6e-0b7f0a1b2c3d").is_some());
        assert!(canonical_uuid("9F2AD5B4-5A1B-4C3B-9F6E-0B7F0A1B2C3D").is_some());
        assert!(canonical_uuid("9f2ad5b45a1b4c3b9f6e0b7f0a1b2c3d").is_none());
        assert_eq!(strip_port("1.2.3.4:5555"), "1.2.3.4");
        assert_eq!(strip_port("[::1]:22"), "::1");
    }
}
