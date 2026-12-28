//! HS256 JWT validation for panel-issued tokens (websocket, file upload/download,
//! backup download and server transfers), plus the JTI / per-user deny lists.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use once_cell_like::Lazy;
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::Value;
use sha2::Sha256;

mod once_cell_like {
    pub struct Lazy<T> {
        cell: std::sync::OnceLock<T>,
        init: fn() -> T,
    }

    impl<T> Lazy<T> {
        pub const fn new(init: fn() -> T) -> Self {
            Self {
                cell: std::sync::OnceLock::new(),
                init,
            }
        }
    }

    impl<T> std::ops::Deref for Lazy<T> {
        type Target = T;
        fn deref(&self) -> &T {
            self.cell.get_or_init(self.init)
        }
    }
}

pub const SCOPE_WEBSOCKET: &str = "websocket";
pub const SCOPE_FILE_UPLOAD: &str = "file-upload";
pub const SCOPE_FILE_DOWNLOAD: &str = "file-download";
pub const SCOPE_BACKUP_DOWNLOAD: &str = "backup-download";
pub const SCOPE_TRANSFER: &str = "transfer";

#[derive(Debug, thiserror::Error, Clone, PartialEq)]
pub enum JwtError {
    #[error("jwt: malformed token")]
    Malformed,
    #[error("jwt: HMAC verification failed")]
    Signature,
    #[error("jwt: exp claim is invalid")]
    Expired,
    #[error("jwt: no jwt present")]
    NotPresent,
    #[error("jwt: missing connect permission")]
    NoConnectPermission,
    #[error("jwt: server uuid mismatch")]
    UuidMismatch,
    #[error("jwt: created too far in past (denylist)")]
    Denylisted,
}

/// Decoded token claims. Unknown claims are kept in `extra`.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Claims {
    #[serde(default)]
    pub iat: Option<f64>,
    #[serde(default)]
    pub exp: Option<f64>,
    #[serde(default)]
    pub jti: Option<String>,
    #[serde(default)]
    pub sub: Option<String>,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub server_uuid: String,
    #[serde(default)]
    pub user_uuid: String,
    #[serde(default)]
    pub unique_id: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub backup_uuid: String,
    #[serde(default)]
    pub permissions: Vec<String>,
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

impl Claims {
    pub fn has_scope(&self, scope: &str) -> bool {
        self.scope.split(' ').any(|s| s == scope)
    }

    pub fn is_expired(&self) -> bool {
        match self.exp {
            Some(exp) => now_secs() > exp,
            None => false,
        }
    }

    /// Seconds until expiry (negative when expired), None when no exp claim.
    pub fn expires_in(&self) -> Option<i64> {
        self.exp.map(|e| e as i64 - now_secs() as i64)
    }

    pub fn issued_at(&self) -> Option<SystemTime> {
        self.iat
            .map(|v| UNIX_EPOCH + Duration::from_secs_f64(v.max(0.0)))
    }

    /// Wings `isDenylisted`.
    pub fn denylisted(&self) -> bool {
        is_denylisted(self, &self.server_uuid, &self.user_uuid)
    }

    /// Wings `WebsocketPayload.HasPermission`: `*` grants everything except admin.* perms.
    pub fn has_permission(&self, permission: &str) -> bool {
        for p in &self.permissions {
            if p == permission || (!permission.starts_with("admin") && p == "*") {
                return !self.denylisted();
            }
        }
        false
    }

    /// One-shot request tokens must only be used once (Wings token store).
    pub fn is_unique_request(&self) -> bool {
        TOKEN_STORE.is_valid_until(&self.unique_id, self.exp)
    }

    /// Transfer tokens are rejected when issued before this daemon booted.
    pub fn transfer_denylisted(&self) -> bool {
        match self.issued_at() {
            Some(t) => t < *BOOT_TIME,
            None => false,
        }
    }
}

/// Parses and verifies an HS256 token signed with the node token.
pub fn parse(token: &str, secret: &[u8]) -> Result<Claims, JwtError> {
    let token = token.trim();
    let mut parts = token.split('.');
    let (Some(h), Some(p), Some(s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(JwtError::Malformed);
    };
    let header: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(h).map_err(|_| JwtError::Malformed)?)
            .map_err(|_| JwtError::Malformed)?;
    if header.get("alg").and_then(|a| a.as_str()) != Some("HS256") {
        return Err(JwtError::Signature);
    }
    let sig = URL_SAFE_NO_PAD.decode(s).map_err(|_| JwtError::Malformed)?;
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).map_err(|_| JwtError::Signature)?;
    mac.update(h.as_bytes());
    mac.update(b".");
    mac.update(p.as_bytes());
    mac.verify_slice(&sig).map_err(|_| JwtError::Signature)?;
    let payload = URL_SAFE_NO_PAD.decode(p).map_err(|_| JwtError::Malformed)?;
    let claims: Claims = serde_json::from_slice(&payload).map_err(|_| JwtError::Malformed)?;
    if claims.is_expired() {
        return Err(JwtError::Expired);
    }
    Ok(claims)
}

/// Creates a token (test helper).
#[cfg(test)]
pub fn sign(claims: &Value, secret: &[u8]) -> String {
    let h = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"HS256"}"#);
    let p = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap());
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).unwrap();
    mac.update(h.as_bytes());
    mac.update(b".");
    mac.update(p.as_bytes());
    let s = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{h}.{p}.{s}")
}

pub static BOOT_TIME: Lazy<SystemTime> = Lazy::new(SystemTime::now);
static JTI_DENYLIST: Lazy<Mutex<HashMap<String, SystemTime>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static USER_DENYLIST: Lazy<Mutex<HashMap<String, SystemTime>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static TOKEN_STORE: Lazy<TokenStore> = Lazy::new(TokenStore::default);

pub fn deny_jti(jti: &str) {
    tracing::debug!(jti, "adding JTI to denylist");
    JTI_DENYLIST
        .lock()
        .insert(jti.to_string(), SystemTime::now());
}

pub fn deny_for_server(server: &str, user: &str) {
    USER_DENYLIST
        .lock()
        .insert(format!("{server}:{user}"), SystemTime::now());
}

fn is_denylisted(c: &Claims, server: &str, user: &str) -> bool {
    let Some(iat) = c.issued_at() else {
        return true;
    };
    if server.is_empty() || user.is_empty() {
        return true;
    }
    // Tokens carry whole-second iat; compare at second granularity against boot.
    let boot_secs = BOOT_TIME
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if iat.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() < boot_secs {
        return true;
    }
    if let Some(jti) = &c.jti {
        if let Some(t) = JTI_DENYLIST.lock().get(jti) {
            if iat <= *t {
                return true;
            }
        }
    }
    if let Some(t) = USER_DENYLIST.lock().get(&format!("{server}:{user}")) {
        if iat <= *t {
            return true;
        }
    }
    false
}

#[derive(Default)]
struct TokenStore {
    seen: Mutex<HashMap<String, Instant>>,
}

impl TokenStore {
    fn is_valid_until(&self, token: &str, exp: Option<f64>) -> bool {
        let mut ttl = Duration::from_secs(3600);
        if let Some(exp) = exp {
            let until = exp - now_secs() + 60.0;
            if until > ttl.as_secs_f64() {
                ttl = Duration::from_secs_f64(until);
            }
        }
        let mut seen = self.seen.lock();
        let now = Instant::now();
        seen.retain(|_, until| *until > now);
        if seen.contains_key(token) {
            return false;
        }
        seen.insert(token.to_string(), now + ttl);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SECRET: &[u8] = b"node-token-secret";

    fn now() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    }

    #[test]
    fn valid_websocket_token() {
        let _ = *BOOT_TIME;
        std::thread::sleep(Duration::from_millis(5));
        let t = sign(
            &json!({
                "iss": "http://panel", "aud": ["http://node"], "jti": "abc", "iat": now(), "nbf": now() - 300,
                "exp": now() + 600, "scope": "websocket", "user_uuid": "u1", "server_uuid": "s1",
                "permissions": ["*"], "unique_id": "x"
            }),
            SECRET,
        );
        let c = parse(&t, SECRET).unwrap();
        assert!(c.has_scope(SCOPE_WEBSOCKET));
        assert_eq!(c.server_uuid, "s1");
        assert!(c.has_permission("control.console"));
        assert!(c.has_permission("websocket.connect"));
        assert!(!c.has_permission("admin.websocket.errors"));
        assert!(!c.denylisted());
        deny_for_server("s1", "u1");
        assert!(c.denylisted());
    }

    #[test]
    fn rejects_bad_signature_and_expired() {
        let t = sign(&json!({"exp": now() + 60}), SECRET);
        assert_eq!(parse(&t, b"other").unwrap_err(), JwtError::Signature);
        let t = sign(&json!({"exp": now() - 10}), SECRET);
        assert_eq!(parse(&t, SECRET).unwrap_err(), JwtError::Expired);
        assert_eq!(parse("a.b", SECRET).unwrap_err(), JwtError::Malformed);
        let none_alg = format!(
            "{}.{}.",
            URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#),
            URL_SAFE_NO_PAD.encode(br#"{"exp":99999999999}"#)
        );
        assert!(parse(&none_alg, SECRET).is_err());
    }

    #[test]
    fn tokens_issued_before_boot_are_denylisted() {
        let _ = *BOOT_TIME;
        let t = sign(
            &json!({"iat": now() - 3600, "exp": now() + 60, "server_uuid": "s", "user_uuid": "u"}),
            SECRET,
        );
        assert!(parse(&t, SECRET).unwrap().denylisted());
    }

    #[test]
    fn unique_ids_are_single_use() {
        let c = Claims {
            unique_id: "once-only".into(),
            exp: Some(now() as f64 + 60.0),
            ..Default::default()
        };
        assert!(c.is_unique_request());
        assert!(!c.is_unique_request());
    }

    #[test]
    fn jti_denylist() {
        let _ = *BOOT_TIME;
        std::thread::sleep(Duration::from_millis(5));
        let c = Claims {
            iat: Some(now() as f64 + 1.0),
            jti: Some("deny-me".into()),
            server_uuid: "s".into(),
            user_uuid: "other".into(),
            ..Default::default()
        };
        assert!(!c.denylisted());
        JTI_DENYLIST.lock().insert(
            "deny-me".into(),
            SystemTime::now() + Duration::from_secs(10),
        );
        assert!(c.denylisted());
    }
}
