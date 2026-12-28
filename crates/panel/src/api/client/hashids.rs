//! Hashids (the algorithm behind `hashids/hashids` used by Pterodactyl to show
//! database ids), for single numbers with an ASCII alphabet.

use once_cell::sync::OnceCell;

use crate::state::AppState;

const DEFAULT_ALPHABET: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890";
const SEPS: &str = "cfhistuCFHISTU";

pub struct Hashids {
    salt: Vec<u8>,
    min_len: usize,
    alphabet: Vec<u8>,
    seps: Vec<u8>,
    guards: Vec<u8>,
}

fn shuffle(alphabet: &mut [u8], salt: &[u8]) {
    if salt.is_empty() {
        return;
    }
    let (mut v, mut p) = (0usize, 0usize);
    let mut i = alphabet.len().saturating_sub(1);
    while i > 0 {
        v %= salt.len();
        let int = salt[v] as usize;
        p += int;
        let j = (int + v + p) % i;
        alphabet.swap(i, j);
        i -= 1;
        v += 1;
    }
}

impl Hashids {
    pub fn new(salt: &str, min_len: usize, alphabet: &str) -> Self {
        let mut alpha: Vec<u8> = vec![];
        for b in alphabet.bytes() {
            if !alpha.contains(&b) {
                alpha.push(b);
            }
        }
        let mut seps: Vec<u8> = SEPS.bytes().filter(|b| alpha.contains(b)).collect();
        alpha.retain(|b| !SEPS.as_bytes().contains(b));
        let salt_b = salt.as_bytes().to_vec();
        shuffle(&mut seps, &salt_b);
        if seps.is_empty() || (alpha.len() as f64 / seps.len() as f64) > 3.5 {
            let seps_len = (alpha.len() as f64 / 3.5).ceil() as usize;
            if seps_len > seps.len() {
                let diff = seps_len - seps.len();
                seps.extend_from_slice(&alpha[..diff]);
                alpha.drain(..diff);
            }
        }
        shuffle(&mut alpha, &salt_b);
        let guard_count = (alpha.len() as f64 / 12.0).ceil() as usize;
        let guards;
        if alpha.len() < 3 {
            guards = seps[..guard_count].to_vec();
            seps.drain(..guard_count);
        } else {
            guards = alpha[..guard_count].to_vec();
            alpha.drain(..guard_count);
        }
        Hashids {
            salt: salt_b,
            min_len,
            alphabet: alpha,
            seps,
            guards,
        }
    }

    fn hash(mut input: u64, alphabet: &[u8]) -> Vec<u8> {
        let len = alphabet.len() as u64;
        let mut out = vec![];
        loop {
            out.insert(0, alphabet[(input % len) as usize]);
            input /= len;
            if input == 0 {
                break;
            }
        }
        out
    }

    pub fn encode(&self, number: u64) -> String {
        let mut alphabet = self.alphabet.clone();
        let hash_int = (number % 100) as usize;
        let lottery = alphabet[hash_int % alphabet.len()];
        let mut ret = vec![lottery];
        let mut salt = vec![lottery];
        salt.extend_from_slice(&self.salt);
        salt.extend_from_slice(&alphabet);
        salt.truncate(alphabet.len());
        shuffle(&mut alphabet, &salt);
        ret.extend(Self::hash(number, &alphabet));
        if ret.len() < self.min_len {
            let gi = (hash_int + ret[0] as usize) % self.guards.len();
            ret.insert(0, self.guards[gi]);
            if ret.len() < self.min_len {
                let gi = (hash_int + ret[2] as usize) % self.guards.len();
                ret.push(self.guards[gi]);
            }
        }
        let half = alphabet.len() / 2;
        while ret.len() < self.min_len {
            let copy = alphabet.clone();
            shuffle(&mut alphabet, &copy);
            let mut next = alphabet[half..].to_vec();
            next.extend_from_slice(&ret);
            next.extend_from_slice(&alphabet[..half]);
            ret = next;
            let excess = ret.len() as isize - self.min_len as isize;
            if excess > 0 {
                let start = (excess / 2) as usize;
                ret = ret[start..start + self.min_len].to_vec();
            }
        }
        String::from_utf8(ret).unwrap_or_default()
    }

    /// First number of a hash, verified by re-encoding.
    pub fn decode_first(&self, hash: &str) -> Option<u64> {
        let hash = hash.trim();
        if hash.is_empty() || !hash.is_ascii() {
            return None;
        }
        let parts: Vec<&str> = hash
            .split(|c: char| self.guards.contains(&(c as u8)))
            .collect();
        let idx = if parts.len() == 2 || parts.len() == 3 {
            1
        } else {
            0
        };
        let breakdown = parts[idx].as_bytes();
        if breakdown.is_empty() {
            return None;
        }
        let lottery = breakdown[0];
        let rest = &breakdown[1..];
        let sub = rest.split(|b| self.seps.contains(b)).next().unwrap_or(&[]);
        let mut alphabet = self.alphabet.clone();
        let mut salt = vec![lottery];
        salt.extend_from_slice(&self.salt);
        salt.extend_from_slice(&alphabet);
        salt.truncate(alphabet.len());
        shuffle(&mut alphabet, &salt);
        let mut n: u64 = 0;
        for c in sub {
            let pos = alphabet.iter().position(|a| a == c)? as u64;
            n = n.checked_mul(alphabet.len() as u64)?.checked_add(pos)?;
        }
        (self.encode(n) == hash).then_some(n)
    }
}

static INSTANCE: OnceCell<Hashids> = OnceCell::new();

fn instance(state: &AppState) -> &'static Hashids {
    INSTANCE.get_or_init(|| {
        let salt = super::common::env_value(state, "HASHIDS_SALT").unwrap_or_default();
        let len = super::common::env_int(state, "HASHIDS_LENGTH", 8).max(0) as usize;
        let alphabet = super::common::env_value(state, "HASHIDS_ALPHABET")
            .unwrap_or_else(|| DEFAULT_ALPHABET.to_string());
        Hashids::new(&salt, len, &alphabet)
    })
}

pub fn encode(state: &AppState, n: u64) -> String {
    instance(state).encode(n)
}

pub fn decode(state: &AppState, s: &str) -> Option<u64> {
    instance(state).decode_first(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_php() {
        let h = Hashids::new("", 8, DEFAULT_ALPHABET);
        for (n, s) in [
            (1, "olejRejN"),
            (2, "pmbk5ezJ"),
            (5, "openRe7A"),
            (50, "Jxbo2jag"),
            (123, "N1aMj3bW"),
            (99999, "DdwprD1e"),
            (4294967295, "epDYN4JQ"),
        ] {
            assert_eq!(h.encode(n), s, "encode {n}");
            assert_eq!(h.decode_first(s), Some(n), "decode {s}");
        }
        let h = Hashids::new("salty", 8, DEFAULT_ALPHABET);
        assert_eq!(h.encode(1), "Pr4J0ayW");
        assert_eq!(h.encode(50), "BGLn1d4X");
        assert_eq!(Hashids::new("", 0, DEFAULT_ALPHABET).encode(50), "o2j");
        assert_eq!(h.decode_first("nope"), None);
    }
}
