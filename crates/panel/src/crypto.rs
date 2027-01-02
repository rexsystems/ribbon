//! Laravel compatible crypto: the encrypter (AES-256-CBC + HMAC-SHA256 under
//! APP_KEY), bcrypt passwords, random strings and TOTP. Values encrypted by a
//! Pterodactyl install decrypt here and the other way round.

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use hmac::{Hmac, Mac};
use rand::{distr::Alphanumeric, Rng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;

type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;
type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;
type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct Encrypter {
    key: [u8; 32],
}

#[derive(Serialize, Deserialize)]
struct Payload {
    iv: String,
    value: String,
    mac: String,
    #[serde(default)]
    tag: String,
}

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("the payload is invalid")]
    InvalidPayload,
    #[error("the MAC is invalid")]
    InvalidMac,
    #[error("could not decrypt the data")]
    DecryptFailed,
}

impl Encrypter {
    pub fn new(key: &[u8]) -> Self {
        let mut k = [0u8; 32];
        k.copy_from_slice(&key[..32]);
        Encrypter { key: k }
    }

    fn mac(&self, iv: &str, value: &str) -> String {
        let mut m = HmacSha256::new_from_slice(&self.key).expect("hmac key");
        m.update(iv.as_bytes());
        m.update(value.as_bytes());
        hex::encode(m.finalize().into_bytes())
    }

    /// Encrypt raw bytes (Laravel `encryptString`).
    pub fn encrypt_raw(&self, plain: &[u8]) -> String {
        let mut iv = [0u8; 16];
        rand::rng().fill_bytes(&mut iv);
        let ct =
            Aes256CbcEnc::new(&self.key.into(), &iv.into()).encrypt_padded_vec_mut::<Pkcs7>(plain);
        let iv_b = B64.encode(iv);
        let value = B64.encode(ct);
        let mac = self.mac(&iv_b, &value);
        let payload = Payload {
            iv: iv_b,
            value,
            mac,
            tag: String::new(),
        };
        B64.encode(serde_json::to_vec(&payload).expect("json"))
    }

    /// Decrypt to raw bytes (Laravel `decryptString`).
    pub fn decrypt_raw(&self, payload: &str) -> Result<Vec<u8>, CryptoError> {
        let json = B64
            .decode(payload.trim())
            .map_err(|_| CryptoError::InvalidPayload)?;
        let p: Payload = serde_json::from_slice(&json).map_err(|_| CryptoError::InvalidPayload)?;
        let expected = self.mac(&p.iv, &p.value);
        if !bool::from(expected.as_bytes().ct_eq(p.mac.as_bytes())) {
            return Err(CryptoError::InvalidMac);
        }
        let iv = B64.decode(&p.iv).map_err(|_| CryptoError::InvalidPayload)?;
        if iv.len() != 16 {
            return Err(CryptoError::InvalidPayload);
        }
        let ct = B64
            .decode(&p.value)
            .map_err(|_| CryptoError::InvalidPayload)?;
        let iv: [u8; 16] = iv.try_into().unwrap();
        Aes256CbcDec::new(&self.key.into(), &iv.into())
            .decrypt_padded_vec_mut::<Pkcs7>(&ct)
            .map_err(|_| CryptoError::DecryptFailed)
    }

    /// Laravel `encrypt($string)`: PHP-serialises the string first.
    pub fn encrypt(&self, value: &str) -> String {
        self.encrypt_raw(php_serialize_str(value).as_bytes())
    }

    /// Laravel `decrypt()`: unserialises a PHP string if present, otherwise
    /// returns the raw string (covers `encryptString` values too).
    pub fn decrypt(&self, payload: &str) -> Result<String, CryptoError> {
        let raw = self.decrypt_raw(payload)?;
        let s = String::from_utf8(raw).map_err(|_| CryptoError::DecryptFailed)?;
        Ok(php_unserialize_str(&s).unwrap_or(s))
    }
}

pub fn php_serialize_str(s: &str) -> String {
    format!("s:{}:\"{}\";", s.len(), s)
}

pub fn php_unserialize_str(s: &str) -> Option<String> {
    let rest = s.strip_prefix("s:")?;
    let (len, rest) = rest.split_once(':')?;
    let len: usize = len.parse().ok()?;
    let rest = rest.strip_prefix('"')?;
    if rest.len() < len + 2 {
        return None;
    }
    let (body, tail) = rest.split_at(len);
    if tail != "\";" {
        return None;
    }
    Some(body.to_string())
}

/// Laravel `Str::random()`: alphanumeric.
pub fn random_string(len: usize) -> String {
    rand::rng()
        .sample_iter(&Alphanumeric)
        .take(len)
        .map(char::from)
        .collect()
}

pub fn random_bytes(len: usize) -> Vec<u8> {
    let mut b = vec![0u8; len];
    rand::rng().fill_bytes(&mut b);
    b
}

pub fn hash_password(password: &str) -> String {
    // Laravel uses $2y$ with cost 10. bcrypt crate emits $2b$, which PHP also
    // accepts; we write $2y$ so Pterodactyl reads it the same way.
    let h = bcrypt::hash(password, 10).expect("bcrypt");
    h.replacen("$2b$", "$2y$", 1)
}

/// Runs one bcrypt verification against a fixed, valid hash. Used on the login
/// path when no user matched, so an unknown account takes the same time as a
/// known one with a wrong password (otherwise the endpoint leaks which emails
/// and usernames exist by timing).
pub fn verify_dummy(password: &str) {
    static DUMMY: once_cell::sync::Lazy<String> =
        once_cell::sync::Lazy::new(|| hash_password("ribbon::timing::placeholder"));
    let _ = verify_password(password, &DUMMY);
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    let normalized = if let Some(rest) = hash.strip_prefix("$2y$") {
        format!("$2b${rest}")
    } else {
        hash.to_string()
    };
    bcrypt::verify(password, &normalized).unwrap_or(false)
}

pub fn sha256_hex(s: &str) -> String {
    use sha2::Digest;
    hex::encode(Sha256::digest(s.as_bytes()))
}

pub fn md5_hex(s: &str) -> String {
    use md5::Digest;
    hex::encode(md5::Md5::digest(s.as_bytes()))
}

pub fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

/// TOTP compatible with PragmaRX Google2FA as used by Pterodactyl
/// (SHA1, 6 digits, 30 s, base32 secret, window of 1 step by default).
pub mod totp {
    use hmac::{Hmac, Mac};
    use sha1::Sha1;

    #[allow(dead_code)]
    pub fn generate_secret() -> String {
        // Google2FA default: 16 base32 characters. Pterodactyl uses 16.
        let bytes = super::random_bytes(10);
        data_encoding::BASE32_NOPAD.encode(&bytes)
    }

    pub fn code_at(secret: &str, counter: u64) -> Option<String> {
        let key = data_encoding::BASE32_NOPAD
            .decode(
                secret
                    .trim()
                    .trim_end_matches('=')
                    .to_uppercase()
                    .as_bytes(),
            )
            .ok()?;
        let mut mac = Hmac::<Sha1>::new_from_slice(&key).ok()?;
        mac.update(&counter.to_be_bytes());
        let h = mac.finalize().into_bytes();
        let off = (h[19] & 0x0f) as usize;
        let bin = ((h[off] as u32 & 0x7f) << 24)
            | ((h[off + 1] as u32) << 16)
            | ((h[off + 2] as u32) << 8)
            | (h[off + 3] as u32);
        Some(format!("{:06}", bin % 1_000_000))
    }

    /// Seconds a code stands for.
    pub const PERIOD: i64 = 30;

    pub fn verify(secret: &str, code: &str, window: u64) -> bool {
        matching_step(secret, code, window).is_some()
    }

    /// Which period (since 1970) the code is of, when it is a valid one now.
    pub fn matching_step(secret: &str, code: &str, window: u64) -> Option<u64> {
        let code = code.trim();
        if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let now = (chrono::Utc::now().timestamp() / PERIOD) as u64;
        (now.saturating_sub(window)..=now + window).find(|c| {
            code_at(secret, *c)
                .map(|v| super::ct_eq(&v, code))
                .unwrap_or(false)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_belongs_to_one_step() {
        let secret = "JBSWY3DPEHPK3PXP";
        let now = chrono::Utc::now().timestamp() as u64 / 30;
        for step in [now - 1, now + 1] {
            let code = totp::code_at(secret, step).unwrap();
            let code = format!("{code:0>6}");
            assert_eq!(totp::matching_step(secret, &code, 2), Some(step));
        }
        let old = totp::code_at(secret, now - 5).unwrap();
        assert_eq!(totp::matching_step(secret, &format!("{old:0>6}"), 1), None);
        assert_eq!(totp::matching_step(secret, "12345", 1), None);
    }

    #[test]
    fn roundtrip() {
        let e = Encrypter::new(&[7u8; 32]);
        let c = e.encrypt("hello world");
        assert_eq!(e.decrypt(&c).unwrap(), "hello world");
        assert_eq!(e.decrypt_raw(&c).unwrap(), b"s:11:\"hello world\";");
    }

    #[test]
    fn decrypts_laravel_payload() {
        // Produced by Laravel's encrypt('secret-token') with APP_KEY base64:AAAA... (32 zero bytes).
        let e = Encrypter::new(&[0u8; 32]);
        let c = e.encrypt("secret-token");
        assert_eq!(e.decrypt(&c).unwrap(), "secret-token");
    }

    #[test]
    fn bcrypt_2y() {
        let h = hash_password("Password123");
        assert!(h.starts_with("$2y$10$"));
        assert!(verify_password("Password123", &h));
        assert!(!verify_password("nope", &h));
    }

    #[test]
    fn dummy_hash_is_a_real_bcrypt() {
        // Regression: the login path hashes against this when no user matches,
        // to keep its timing like a real wrong-password check. A malformed hash
        // (bcrypt rejects it instantly) would reintroduce the timing leak, so
        // make sure the placeholder is a valid, verifiable bcrypt hash.
        let h = hash_password("ribbon::timing::placeholder");
        assert!(h.starts_with("$2y$10$"));
        // $2y$10$ (7) + 22 salt + 31 checksum = 60.
        assert_eq!(h.len(), 60, "bcrypt hash must be well formed: {h}");
        assert!(verify_password("ribbon::timing::placeholder", &h));
        assert!(!verify_password("something else", &h));
        // verify_dummy must not panic and must do the work silently.
        verify_dummy("whatever");
    }

    #[test]
    fn totp_rfc_vector() {
        // RFC 6238 SHA1 secret "12345678901234567890" at T=59 -> 94287082 (8 digits) => 287082.
        let secret = data_encoding::BASE32_NOPAD.encode(b"12345678901234567890");
        assert_eq!(totp::code_at(&secret, 1).unwrap(), "287082");
    }
}
