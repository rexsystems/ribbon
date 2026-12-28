//! HS256 JWTs signed with a node's daemon token, the same claims Pterodactyl
//! issues for Wings (websocket, file upload/download, backup download, transfers).

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use base64::Engine;
use chrono::{Duration, Utc};
use hmac::{Hmac, Mac};
use serde_json::{json, Map, Value};
use sha2::Sha256;

use crate::crypto;

pub struct NodeJwt {
    pub issuer: String,
    pub audience: String,
    pub identified_by: String,
    pub subject: Option<String>,
    pub expires_in: Duration,
    pub claims: Map<String, Value>,
    pub user_uuid: Option<String>,
    pub scopes: Vec<String>,
}

impl NodeJwt {
    pub fn new(issuer: &str, audience: &str, identified_by: &str, expires_in: Duration) -> Self {
        NodeJwt {
            issuer: issuer.into(),
            audience: audience.into(),
            identified_by: identified_by.into(),
            subject: None,
            expires_in,
            claims: Map::new(),
            user_uuid: None,
            scopes: vec![],
        }
    }

    pub fn claim(mut self, k: &str, v: Value) -> Self {
        self.claims.insert(k.into(), v);
        self
    }

    /// JWT scope: websocket, file-upload, file-download, backup-download, transfer.
    pub fn scope(mut self, s: &str) -> Self {
        self.scopes.push(s.into());
        self
    }

    pub fn user(mut self, uuid: &str) -> Self {
        self.user_uuid = Some(uuid.into());
        self
    }

    pub fn subject(mut self, sub: &str) -> Self {
        self.subject = Some(sub.into());
        self
    }

    pub fn sign(self, secret: &str) -> String {
        let jti = crypto::sha256_hex(&self.identified_by);
        let now = Utc::now();
        let mut header = json!({ "typ": "JWT", "alg": "HS256", "jti": jti });
        let mut payload = Map::new();
        payload.insert("iss".into(), json!(self.issuer));
        payload.insert("aud".into(), json!([self.audience]));
        payload.insert("jti".into(), json!(jti));
        payload.insert("iat".into(), json!(now.timestamp()));
        payload.insert(
            "nbf".into(),
            json!((now - Duration::minutes(5)).timestamp()),
        );
        payload.insert("exp".into(), json!((now + self.expires_in).timestamp()));
        if let Some(sub) = &self.subject {
            payload.insert("sub".into(), json!(sub));
            header["sub"] = json!(sub);
        }
        for (k, v) in self.claims {
            payload.insert(k, v);
        }
        payload.insert("scope".into(), json!(self.scopes.join(" ")));
        if let Some(u) = self.user_uuid {
            payload.insert("user_uuid".into(), json!(u));
        }
        payload.insert("unique_id".into(), json!(crypto::random_string(16)));
        let h = B64URL.encode(serde_json::to_vec(&header).unwrap());
        let p = B64URL.encode(serde_json::to_vec(&Value::Object(payload)).unwrap());
        let signing_input = format!("{h}.{p}");
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac");
        mac.update(signing_input.as_bytes());
        let sig = B64URL.encode(mac.finalize().into_bytes());
        format!("{signing_input}.{sig}")
    }
}
