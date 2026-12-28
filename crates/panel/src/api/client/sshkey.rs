//! SSH public keys for the account SSH key endpoints: OpenSSH and PKCS#8
//! (SubjectPublicKeyInfo) input, stored as PKCS#8 PEM with the SHA256
//! fingerprint, the same way phpseclib does it for Pterodactyl.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use sha2::{Digest, Sha256};

pub const MAX_LENGTH: usize = 16384;
const PREFIXES: &[&str] = &[
    "ssh-rsa ",
    "ssh-ed25519 ",
    "ecdsa-sha2-",
    "sk-ssh-ed25519@openssh.com ",
    "sk-ecdsa-sha2-nistp256@openssh.com ",
    "-----BEGIN PUBLIC KEY-----",
    "-----BEGIN RSA PUBLIC KEY-----",
    "-----BEGIN EC PUBLIC KEY-----",
    "-----BEGIN DSA PUBLIC KEY-----",
    "---- BEGIN SSH2 PUBLIC KEY ----",
];

const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const OID_ED25519: &[u8] = &[0x2b, 0x65, 0x70];
const OID_EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_DSA: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x38, 0x04, 0x01];
const CURVES: &[(&str, &[u8])] = &[
    (
        "nistp256",
        &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07],
    ),
    ("nistp384", &[0x2b, 0x81, 0x04, 0x00, 0x22]),
    ("nistp521", &[0x2b, 0x81, 0x04, 0x00, 0x23]),
];

#[derive(Debug, PartialEq)]
pub enum Kind {
    Rsa { bits: usize },
    Ed25519,
    Ec,
    Dsa { ssh_compatible: bool },
}

#[derive(Debug)]
pub struct PublicKey {
    pub kind: Kind,
    pub pkcs8: String,
    pub fingerprint: String,
}

pub fn is_supported_material(v: &str) -> bool {
    let v = v.trim();
    !v.is_empty()
        && v.len() <= MAX_LENGTH
        && !v.contains('\0')
        && PREFIXES.iter().any(|p| v.starts_with(p))
}

// ----- DER

fn der_len(n: usize) -> Vec<u8> {
    if n < 0x80 {
        vec![n as u8]
    } else {
        let bytes: Vec<u8> = n
            .to_be_bytes()
            .iter()
            .copied()
            .skip_while(|b| *b == 0)
            .collect();
        let mut v = vec![0x80 | bytes.len() as u8];
        v.extend(bytes);
        v
    }
}

fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut v = vec![tag];
    v.extend(der_len(body.len()));
    v.extend_from_slice(body);
    v
}

fn der_int(bytes: &[u8]) -> Vec<u8> {
    let mut b: Vec<u8> = bytes.iter().copied().skip_while(|x| *x == 0).collect();
    if b.is_empty() {
        b.push(0);
    }
    if b[0] & 0x80 != 0 {
        b.insert(0, 0);
    }
    tlv(0x02, &b)
}

fn spki(alg: Vec<u8>, key: &[u8]) -> Vec<u8> {
    let mut bits = vec![0u8];
    bits.extend_from_slice(key);
    let mut body = tlv(0x30, &alg);
    body.extend(tlv(0x03, &bits));
    tlv(0x30, &body)
}

fn pem(der: &[u8]) -> String {
    let b = B64.encode(der);
    let mut out = String::from("-----BEGIN PUBLIC KEY-----\r\n");
    for chunk in b.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push_str("\r\n");
    }
    out.push_str("-----END PUBLIC KEY-----");
    out
}

/// Minimal DER reader: (tag, contents, rest).
fn read_tlv(d: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let tag = *d.first()?;
    let first = *d.get(1)? as usize;
    let (len, hdr) = if first < 0x80 {
        (first, 2)
    } else {
        let n = first & 0x7f;
        if n == 0 || n > 4 {
            return None;
        }
        let mut l = 0usize;
        for i in 0..n {
            l = (l << 8) | *d.get(2 + i)? as usize;
        }
        (l, 2 + n)
    };
    let end = hdr.checked_add(len)?;
    if d.len() < end {
        return None;
    }
    Some((tag, &d[hdr..end], &d[end..]))
}

// ----- SSH wire format

fn ssh_string(v: &[u8]) -> Vec<u8> {
    let mut out = (v.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(v);
    out
}

fn ssh_mpint(v: &[u8]) -> Vec<u8> {
    let mut b: Vec<u8> = v.iter().copied().skip_while(|x| *x == 0).collect();
    if b.first().map(|x| x & 0x80 != 0).unwrap_or(false) {
        b.insert(0, 0);
    }
    ssh_string(&b)
}

fn read_ssh_string(d: &[u8]) -> Option<(&[u8], &[u8])> {
    if d.len() < 4 {
        return None;
    }
    let n = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) as usize;
    if d.len() < 4 + n {
        return None;
    }
    Some((&d[4..4 + n], &d[4 + n..]))
}

fn bit_len(n: &[u8]) -> usize {
    let b: Vec<u8> = n.iter().copied().skip_while(|x| *x == 0).collect();
    match b.first() {
        None => 0,
        Some(f) => (b.len() - 1) * 8 + (8 - f.leading_zeros() as usize),
    }
}

fn fingerprint(blob: &[u8]) -> String {
    let b = B64.encode(Sha256::digest(blob));
    b[..b.len() - 1].to_string()
}

fn rsa(e: &[u8], n: &[u8]) -> PublicKey {
    let mut alg = tlv(0x06, OID_RSA);
    alg.extend(tlv(0x05, &[]));
    let mut seq = der_int(n);
    seq.extend(der_int(e));
    let der = spki(alg, &tlv(0x30, &seq));
    let mut blob = ssh_string(b"ssh-rsa");
    blob.extend(ssh_mpint(e));
    blob.extend(ssh_mpint(n));
    PublicKey {
        kind: Kind::Rsa { bits: bit_len(n) },
        pkcs8: pem(&der),
        fingerprint: fingerprint(&blob),
    }
}

fn ed25519(key: &[u8]) -> Option<PublicKey> {
    if key.len() != 32 {
        return None;
    }
    let der = spki(tlv(0x06, OID_ED25519), key);
    let mut blob = ssh_string(b"ssh-ed25519");
    blob.extend(ssh_string(key));
    Some(PublicKey {
        kind: Kind::Ed25519,
        pkcs8: pem(&der),
        fingerprint: fingerprint(&blob),
    })
}

fn ec(curve: &str, point: &[u8]) -> Option<PublicKey> {
    let oid = CURVES.iter().find(|(n, _)| *n == curve)?.1;
    if point.first() != Some(&4) {
        return None;
    }
    let mut alg = tlv(0x06, OID_EC);
    alg.extend(tlv(0x06, oid));
    let der = spki(alg, point);
    let mut blob = ssh_string(format!("ecdsa-sha2-{curve}").as_bytes());
    blob.extend(ssh_string(curve.as_bytes()));
    blob.extend(ssh_string(point));
    Some(PublicKey {
        kind: Kind::Ec,
        pkcs8: pem(&der),
        fingerprint: fingerprint(&blob),
    })
}

fn from_openssh(line: &str) -> Option<PublicKey> {
    let mut parts = line.split_whitespace();
    let ty = parts.next()?;
    let blob = B64.decode(parts.next()?).ok()?;
    let (inner_ty, rest) = read_ssh_string(&blob)?;
    if inner_ty != ty.as_bytes() {
        return None;
    }
    match ty {
        "ssh-rsa" => {
            let (e, rest) = read_ssh_string(rest)?;
            let (n, _) = read_ssh_string(rest)?;
            Some(rsa(e, n))
        }
        "ssh-ed25519" => {
            let (k, _) = read_ssh_string(rest)?;
            ed25519(k)
        }
        t if t.starts_with("ecdsa-sha2-") => {
            let (curve, rest) = read_ssh_string(rest)?;
            let (point, _) = read_ssh_string(rest)?;
            let curve = std::str::from_utf8(curve).ok()?;
            if t != format!("ecdsa-sha2-{curve}") {
                return None;
            }
            ec(curve, point)
        }
        _ => None,
    }
}

fn from_spki_pem(text: &str) -> Option<PublicKey> {
    let body: String = text
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .map(|l| l.trim())
        .collect();
    let der = B64.decode(body).ok()?;
    let (tag, outer, _) = read_tlv(&der)?;
    if tag != 0x30 {
        return None;
    }
    let (tag, alg, rest) = read_tlv(outer)?;
    if tag != 0x30 {
        return None;
    }
    let (tag, bits, _) = read_tlv(rest)?;
    if tag != 0x03 || bits.first() != Some(&0) {
        return None;
    }
    let key = &bits[1..];
    let (tag, oid, params) = read_tlv(alg)?;
    if tag != 0x06 {
        return None;
    }
    if oid == OID_RSA {
        let (tag, seq, _) = read_tlv(key)?;
        if tag != 0x30 {
            return None;
        }
        let (_, n, rest) = read_tlv(seq)?;
        let (_, e, _) = read_tlv(rest)?;
        Some(rsa(e, n))
    } else if oid == OID_ED25519 {
        ed25519(key)
    } else if oid == OID_EC {
        let (_, curve_oid, _) = read_tlv(params)?;
        let name = CURVES.iter().find(|(_, o)| *o == curve_oid)?.0;
        ec(name, key)
    } else if oid == OID_DSA {
        // Parameters: SEQUENCE { p, q, g }; OpenSSH only knows 160-bit q.
        let q_bits = read_tlv(params)
            .and_then(|(_, seq, _)| read_tlv(seq))
            .and_then(|(_, _, rest)| read_tlv(rest))
            .map(|(_, q, _)| bit_len(q))
            .unwrap_or(0);
        Some(PublicKey {
            kind: Kind::Dsa {
                ssh_compatible: q_bits == 160,
            },
            pkcs8: String::new(),
            fingerprint: String::new(),
        })
    } else {
        None
    }
}

/// Load a public key; None when it can't be read.
pub fn parse(input: &str) -> Option<PublicKey> {
    let t = input.trim();
    if t.starts_with("-----BEGIN PUBLIC KEY-----") {
        from_spki_pem(t)
    } else if t.starts_with("-----BEGIN DSA PUBLIC KEY-----") {
        Some(PublicKey {
            kind: Kind::Dsa {
                ssh_compatible: true,
            },
            pkcs8: String::new(),
            fingerprint: String::new(),
        })
    } else {
        from_openssh(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ed25519_roundtrip() {
        // ssh-keygen -t ed25519 public key; fingerprint from `ssh-keygen -lf` without the SHA256: prefix.
        let k = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl test@host";
        let p = parse(k).unwrap();
        assert_eq!(p.kind, Kind::Ed25519);
        assert!(p
            .pkcs8
            .starts_with("-----BEGIN PUBLIC KEY-----\r\nMCowBQYDK2VwAyEA"));
        let again = parse(&p.pkcs8).unwrap();
        assert_eq!(again.fingerprint, p.fingerprint);
        assert!(is_supported_material(k));
        assert!(!is_supported_material("ssh-dss AAAA"));
        assert!(parse("ssh-rsa notbase64!").is_none());
    }
}
