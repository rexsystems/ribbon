//! Sign in with ChatGPT, so people can use the plan they already pay for.
//! Follows OpenAI's guide for open-source apps
//! (developers.openai.com/siwc/token-sharing-open-source): the panel registers
//! itself when the person signs in, without a client secret.
//!
//! The browser is sent back to 127.0.0.1, which is the person's own computer and
//! not the panel, so that page doesn't load. Its address has the code in it, and
//! they paste it into the panel.

use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use chrono::Utc;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::providers::http;
use crate::error::ApiResult;
use crate::state::AppState;

const ISSUER: &str = "https://auth.openai.com";
const AUTHORIZE: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const RESOURCE: &str = "https://api.openai.com/v1";
const REDIRECT: &str = "http://127.0.0.1:1455/auth/callback";
const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Tokens {
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: String,
    pub id_token: String,
    /// Unix time.
    pub expires_at: i64,
    pub subject: String,
    pub email: String,
}

impl Tokens {
    pub fn expires_within(&self, d: Duration) -> bool {
        self.expires_at - Utc::now().timestamp() < d.as_secs() as i64
    }
}

struct Pending {
    user: u32,
    nonce: String,
    verifier: String,
    at: Instant,
}

static PENDING: Lazy<DashMap<String, Pending>> = Lazy::new(DashMap::new);
const PATIENCE: Duration = Duration::from_secs(900);

/// Stays the same for this panel, as OpenAI asks.
async fn host_id(state: &AppState) -> ApiResult<String> {
    const KEY: &str = "ribbon:assistant:host_id";
    if let Some(id) = crate::db::setting(&state.db, KEY).await? {
        return Ok(id);
    }
    let id = format!("urn:uuid:{}", uuid::Uuid::new_v4());
    crate::db::set_setting(&state.db, KEY, Some(&id)).await?;
    Ok(id)
}

/// The address to open.
pub async fn begin(state: &AppState, user: u32) -> ApiResult<String> {
    PENDING.retain(|_, p| p.at.elapsed() < PATIENCE && p.user != user);
    let key = crate::crypto::random_string(48);
    let p = Pending {
        user,
        nonce: crate::crypto::random_string(48),
        verifier: crate::crypto::random_string(64),
        at: Instant::now(),
    };
    let url = url::Url::parse_with_params(
        AUTHORIZE,
        [
            ("client_id", "dynamic_agent_client"),
            ("agent_name_hint", "Ribbon"),
            ("ext_agent_host_id", &host_id(state).await?),
            ("response_type", "code"),
            ("redirect_uri", REDIRECT),
            ("scope", SCOPES),
            ("resource", RESOURCE),
            ("state", &key),
            ("nonce", &p.nonce),
            ("code_challenge_method", "S256"),
            (
                "code_challenge",
                &B64.encode(Sha256::digest(p.verifier.as_bytes())),
            ),
        ],
    )
    .expect("a valid address");
    PENDING.insert(key, p);
    Ok(url.into())
}

fn code_of(body: &Value) -> &str {
    body["error"]
        .as_str()
        .or_else(|| body.pointer("/error/code").and_then(|c| c.as_str()))
        .unwrap_or("")
}

async fn token(form: &[(&str, &str)]) -> Result<Value, (String, String)> {
    let gone = |_| {
        (
            String::new(),
            "The panel couldn't reach OpenAI. Try again.".to_string(),
        )
    };
    let resp = http()
        .post(TOKEN)
        .timeout(Duration::from_secs(30))
        .form(form)
        .send()
        .await
        .map_err(gone)?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if status.is_success() {
        return Ok(body);
    }
    let code = code_of(&body).to_string();
    tracing::warn!(%status, code, "OpenAI refused a sign-in request");
    Err((
        code,
        format!("OpenAI refused the sign-in ({status}). Start again."),
    ))
}

/// What's in an ID token. It came straight from OpenAI's token endpoint over
/// TLS, which OpenID Connect accepts in place of checking the signature
/// (Core 3.1.3.7, point 6); everything it says is still checked.
fn claims(id_token: &str, client_id: &str, nonce: Option<&str>, now: i64) -> Option<Value> {
    let part = id_token.split('.').nth(1)?;
    let v: Value = serde_json::from_slice(&B64.decode(part.trim_end_matches('=')).ok()?).ok()?;
    let audience = match &v["aud"] {
        Value::String(s) => s == client_id,
        Value::Array(a) => a.iter().any(|x| x == client_id),
        _ => false,
    };
    let ok = v["iss"].as_str().map(|i| i.trim_end_matches('/')) == Some(ISSUER)
        && audience
        && v["exp"].as_i64().is_some_and(|e| e > now - 60)
        && nonce.is_none_or(|n| v["nonce"] == n)
        && v["sub"].as_str().is_some_and(|s| !s.is_empty());
    ok.then_some(v)
}

/// Finish with the address the browser ended up at.
pub async fn finish(user: u32, pasted: &str) -> Result<Tokens, String> {
    let wrong =
        "That isn't the address from the last step. It starts with http://127.0.0.1:1455 and has code= in it.";
    let url = url::Url::parse(pasted.trim()).map_err(|_| wrong)?;
    let q = |k: &str| {
        url.query_pairs()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.into_owned())
            .filter(|v| !v.is_empty())
    };
    let key = q("state").ok_or(wrong)?;
    if PENDING.get(&key).is_none_or(|p| p.user != user) {
        return Err("This sign-in was started somewhere else or too long ago. Start again.".into());
    }
    let (_, p) = PENDING.remove(&key).ok_or("Start again.")?;
    if p.at.elapsed() > PATIENCE {
        return Err("That took too long. Start again.".into());
    }
    if q("error").is_some() {
        return Err("The sign-in was cancelled at ChatGPT.".into());
    }
    let code = q("code").ok_or(wrong)?;
    let client_id = q("client_id")
        .filter(|c| c != "dynamic_agent_client")
        .ok_or("ChatGPT didn't finish registering the panel. Start again.")?;
    let body = token(&[
        ("grant_type", "authorization_code"),
        ("client_id", &client_id),
        ("code", &code),
        ("code_verifier", &p.verifier),
        ("redirect_uri", REDIRECT),
        ("resource", RESOURCE),
    ])
    .await
    .map_err(|e| e.1)?;
    let mut t = Tokens {
        client_id,
        ..Default::default()
    };
    let who = claims(
        body["id_token"].as_str().unwrap_or(""),
        &t.client_id,
        Some(&p.nonce),
        Utc::now().timestamp(),
    )
    .ok_or("OpenAI's answer couldn't be verified. Start again.")?;
    // A valid sign-in alone doesn't mean the plan may be used.
    if !body["scope"]
        .as_str()
        .unwrap_or("")
        .split_whitespace()
        .any(|s| s == PLAN_SCOPE)
    {
        return Err(
            "You signed in, but didn't allow using your ChatGPT plan here. Start again and allow it, or use an API key.".into(),
        );
    }
    t.subject = who["sub"].as_str().unwrap_or("").into();
    t.email = who["email"].as_str().unwrap_or("").into();
    take(&mut t, &body)?;
    Ok(t)
}

fn take(t: &mut Tokens, body: &Value) -> Result<(), String> {
    let get = |k: &str| body[k].as_str().filter(|s| !s.is_empty());
    t.access_token = get("access_token")
        .ok_or("OpenAI's answer has no token in it. Start again.")?
        .into();
    if let Some(r) = get("refresh_token") {
        t.refresh_token = r.into();
    }
    if let Some(i) = get("id_token") {
        t.id_token = i.into();
    }
    t.expires_at = Utc::now().timestamp() + body["expires_in"].as_i64().unwrap_or(3600);
    Ok(())
}

pub async fn refresh(t: &mut Tokens) -> Result<(), String> {
    let body = token(&[
        ("grant_type", "refresh_token"),
        ("client_id", &t.client_id),
        ("refresh_token", &t.refresh_token),
        ("resource", RESOURCE),
    ])
    .await
    .map_err(|(code, message)| match code.as_str() {
        "invalid_grant"
        | "invalid_refresh_token"
        | "token_expired"
        | "refresh_token_expired"
        | "refresh_token_invalidated"
        | "refresh_token_reused" => {
            "ChatGPT signed this account out. Connect it again.".to_string()
        }
        _ => message,
    })?;
    if let Some(id) = body["id_token"].as_str() {
        // The same person, or nothing.
        let same = claims(id, &t.client_id, None, Utc::now().timestamp())
            .is_some_and(|c| c["sub"] == t.subject.as_str());
        if !same {
            return Err("OpenAI's answer couldn't be verified. Connect the account again.".into());
        }
    }
    take(t, &body)
}

/// Best effort: the person can also disconnect it in ChatGPT's settings.
pub async fn revoke(t: &Tokens) {
    let Ok(resp) = http()
        .get(format!("{ISSUER}/.well-known/openid-configuration"))
        .timeout(Duration::from_secs(20))
        .send()
        .await
    else {
        return;
    };
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    let Some(url) = v["revocation_endpoint"]
        .as_str()
        .filter(|u| u.starts_with(&format!("{ISSUER}/")))
    else {
        return;
    };
    let _ = http()
        .post(url)
        .timeout(Duration::from_secs(20))
        .form(&[
            ("token", t.refresh_token.as_str()),
            ("token_type_hint", "refresh_token"),
            ("client_id", &t.client_id),
        ])
        .send()
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn id_tokens() {
        let make = |v: Value| format!("h.{}.s", B64.encode(v.to_string()));
        let good =
            json!({ "iss": ISSUER, "aud": "oaiapp_1", "exp": 2000, "nonce": "n", "sub": "u" });
        let ok = |v: &Value| claims(&make(v.clone()), "oaiapp_1", Some("n"), 1000).is_some();
        assert!(ok(&good));
        for (k, bad) in [
            ("iss", json!("https://evil.example")),
            ("aud", json!("other")),
            ("aud", json!(["other"])),
            ("exp", json!(900)),
            ("nonce", json!("x")),
            ("sub", json!("")),
        ] {
            let mut v = good.clone();
            v[k] = bad;
            assert!(!ok(&v), "{k}");
        }
        assert!(claims("nonsense", "a", None, 0).is_none());
    }

    #[tokio::test]
    async fn pasted_addresses() {
        assert!(finish(1, "hello").await.is_err());
        assert!(finish(1, "http://127.0.0.1:1455/auth/callback?code=a")
            .await
            .is_err());
        PENDING.insert(
            "st".into(),
            Pending {
                user: 2,
                nonce: "n".into(),
                verifier: "v".into(),
                at: Instant::now(),
            },
        );
        // Someone else's sign-in can't be finished, nor used up.
        assert!(finish(
            1,
            "http://127.0.0.1:1455/auth/callback?code=a&state=st&client_id=c"
        )
        .await
        .is_err());
        assert!(PENDING.contains_key("st"));
        let e = finish(
            2,
            "http://127.0.0.1:1455/auth/callback?error=access_denied&state=st",
        )
        .await;
        assert!(e.unwrap_err().contains("cancelled"));
        assert!(!PENDING.contains_key("st"));
    }
}
