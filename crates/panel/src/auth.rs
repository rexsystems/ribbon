//! Authentication: API keys (Pterodactyl's `ptla_`/`ptlc_` and legacy keys)
//! and browser sessions with double-submit CSRF protection.

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::{header, request::Parts, HeaderMap, Method};
use axum::middleware::Next;
use axum::response::Response;
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::crypto;
use crate::error::ApiError;
use crate::models::{ApiKey, User};
use crate::state::AppState;

pub const SESSION_COOKIE: &str = "ribbon_session";
pub const XSRF_COOKIE: &str = "XSRF-TOKEN";
pub const SESSION_LIFETIME_SECS: i64 = 720 * 60;

pub const KEY_TYPE_ACCOUNT: u8 = 1;
pub const KEY_TYPE_APPLICATION: u8 = 2;

/// Application API ACL bits (Pterodactyl's AdminAcl).
#[allow(dead_code)]
pub const ACL_NONE: u8 = 0;
pub const ACL_READ: u8 = 1;
pub const ACL_WRITE: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppResource {
    Servers,
    Nodes,
    Allocations,
    Users,
    Locations,
    Nests,
    Eggs,
    DatabaseHosts,
    ServerDatabases,
}

#[derive(Debug, Clone)]
pub enum AuthKind {
    Session { id: String },
    Key(Box<ApiKey>),
}

/// The authenticated caller. Inserted into request extensions by [`resolve`].
#[derive(Debug, Clone)]
pub struct Auth {
    pub user: User,
    pub kind: AuthKind,
    pub ip: IpAddr,
}

impl Auth {
    pub fn api_key(&self) -> Option<&ApiKey> {
        match &self.kind {
            AuthKind::Key(k) => Some(k),
            _ => None,
        }
    }
    pub fn api_key_id(&self) -> Option<u32> {
        self.api_key().map(|k| k.id)
    }
    #[allow(dead_code)]
    pub fn is_session(&self) -> bool {
        matches!(self.kind, AuthKind::Session { .. })
    }
    pub fn is_admin(&self) -> bool {
        self.user.root_admin == 1
    }

    /// Check access to an Application API resource. Sessions and account keys of
    /// root admins have full access (same as Pterodactyl 1.12+); application
    /// keys use their per-resource ACL.
    pub fn require_app(&self, res: AppResource, write: bool) -> Result<(), ApiError> {
        if !self.is_admin() {
            return Err(ApiError::forbidden());
        }
        let Some(key) = self.api_key() else {
            return Ok(());
        };
        if key.key_type == KEY_TYPE_ACCOUNT {
            return Ok(());
        }
        let bits = match res {
            AppResource::Servers => key.r_servers,
            AppResource::Nodes => key.r_nodes,
            AppResource::Allocations => key.r_allocations,
            AppResource::Users => key.r_users,
            AppResource::Locations => key.r_locations,
            AppResource::Nests => key.r_nests,
            AppResource::Eggs => key.r_eggs,
            AppResource::DatabaseHosts => key.r_database_hosts,
            AppResource::ServerDatabases => key.r_server_databases,
        };
        let need = if write { ACL_WRITE } else { ACL_READ };
        if bits & need == need {
            Ok(())
        } else {
            Err(ApiError::forbidden())
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Auth {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<Auth>()
            .cloned()
            .ok_or_else(ApiError::unauthenticated)
    }
}

/// Optional authentication (for endpoints usable by guests).
#[allow(dead_code)]
pub struct MaybeAuth(pub Option<Auth>);

impl<S: Send + Sync> FromRequestParts<S> for MaybeAuth {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(MaybeAuth(parts.extensions.get::<Auth>().cloned()))
    }
}

/// Client IP, honouring X-Forwarded-For only from trusted proxies.
#[derive(Debug, Clone, Copy)]
pub struct ClientIp(pub IpAddr);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = ApiError;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(ClientIp(client_ip(parts, state)))
    }
}

pub fn client_ip(parts: &Parts, state: &AppState) -> IpAddr {
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
        .unwrap_or(IpAddr::from([127, 0, 0, 1]));
    resolve_client_ip(
        peer,
        &parts.headers,
        &state.config.trusted_proxies,
        state.config.trust_all_proxies(),
        state.config.real_ip_header.as_deref(),
    )
}

/// The visitor's address, the way Laravel's TrustProxies finds it: headers are
/// only read when the connection comes from a trusted proxy (loopback, a
/// TRUSTED_PROXIES entry, or anyone with `*`), and X-Forwarded-For is read from
/// the right, skipping trusted hops, so a visitor can't spoof it by sending
/// their own header through nginx or Cloudflare.
pub fn resolve_client_ip(
    peer: IpAddr,
    headers: &HeaderMap,
    trusted: &[ipnet::IpNet],
    trust_peer: bool,
    real_ip_header: Option<&str>,
) -> IpAddr {
    let is_trusted = |ip: &IpAddr| ip.is_loopback() || trusted.iter().any(|n| n.contains(ip));
    if !(trust_peer || is_trusted(&peer)) {
        return peer;
    }
    if let Some(name) = real_ip_header {
        if let Some(ip) = headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse().ok())
        {
            return ip;
        }
    }
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        let hops: Vec<IpAddr> = xff
            .split(',')
            .filter_map(|s| {
                let s = s.trim();
                s.parse()
                    .ok()
                    .or_else(|| s.parse::<SocketAddr>().ok().map(|a| a.ip()))
            })
            .collect();
        if let Some(ip) = hops.iter().rev().find(|ip| !is_trusted(ip)) {
            return *ip;
        }
        if let Some(ip) = hops.first() {
            return *ip;
        }
    }
    if let Some(ip) = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse().ok())
    {
        return ip;
    }
    peer
}

pub fn get_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for v in headers.get_all(header::COOKIE) {
        let Ok(s) = v.to_str() else { continue };
        for part in s.split(';') {
            if let Some((k, val)) = part.trim().split_once('=') {
                if k == name {
                    return Some(
                        url::form_urlencoded::parse(format!("v={val}").as_bytes())
                            .next()
                            .map(|(_, v)| v.into_owned())
                            .unwrap_or_default(),
                    );
                }
            }
        }
    }
    None
}

pub fn cookie(state: &AppState, name: &str, value: &str, http_only: bool, max_age: i64) -> String {
    let secure = state.config.app_url.starts_with("https://");
    let enc: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
    format!(
        "{name}={enc}; Path=/; Max-Age={max_age}; SameSite=Lax{}{}",
        if http_only { "; HttpOnly" } else { "" },
        if secure { "; Secure" } else { "" }
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionData {
    #[serde(default)]
    pub user_id: Option<u32>,
    /// Pending 2FA login: user id waiting for the checkpoint.
    #[serde(default)]
    pub pending_user: Option<u32>,
    #[serde(default)]
    pub pending_token: Option<String>,
    #[serde(default)]
    pub pending_expires: Option<i64>,
}

pub async fn load_session(state: &AppState, id: &str) -> anyhow::Result<Option<SessionData>> {
    let row: Option<(String, i32)> =
        sqlx::query_as("SELECT payload, last_activity FROM sessions WHERE id = ?")
            .bind(id)
            .fetch_optional(&state.db)
            .await?;
    let Some((payload, last)) = row else {
        return Ok(None);
    };
    if (Utc::now().timestamp() - last as i64) > SESSION_LIFETIME_SECS {
        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(id)
            .execute(&state.db)
            .await?;
        return Ok(None);
    }
    Ok(serde_json::from_str::<SessionData>(&payload).ok())
}

pub async fn save_session(
    state: &AppState,
    id: &str,
    data: &SessionData,
    ip: IpAddr,
    ua: &str,
) -> anyhow::Result<()> {
    let payload = serde_json::to_string(data)?;
    sqlx::query(
        "INSERT INTO sessions (id, user_id, ip_address, user_agent, payload, last_activity) VALUES (?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE user_id = VALUES(user_id), ip_address = VALUES(ip_address), user_agent = VALUES(user_agent), payload = VALUES(payload), last_activity = VALUES(last_activity)",
    )
    .bind(id)
    .bind(data.user_id)
    .bind(ip.to_string())
    .bind(&ua[..ua.len().min(500)])
    .bind(payload)
    .bind(Utc::now().timestamp() as i32)
    .execute(&state.db)
    .await?;
    Ok(())
}

pub async fn delete_session(state: &AppState, id: &str) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(())
}

pub async fn find_user(state: &AppState, id: u32) -> anyhow::Result<Option<User>> {
    Ok(
        sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = ?")
            .bind(id)
            .fetch_optional(&state.db)
            .await?,
    )
}

/// Look up an API key from a bearer token. Accepts `ptla_`/`ptlc_` keys and
/// legacy 48-character keys (16 identifier + 32 token).
pub async fn find_api_key(state: &AppState, token: &str) -> anyhow::Result<Option<ApiKey>> {
    if token.len() != 48 || !token.is_ascii() {
        return Ok(None);
    }
    let (identifier, secret) = token.split_at(16);
    let key: Option<ApiKey> = sqlx::query_as("SELECT * FROM api_keys WHERE identifier = ?")
        .bind(identifier)
        .fetch_optional(&state.db)
        .await?;
    let Some(key) = key else { return Ok(None) };
    match state.enc.decrypt(&key.token) {
        Ok(plain) if crypto::ct_eq(&plain, secret) => Ok(Some(key)),
        _ => Ok(None),
    }
}

fn ip_allowed(key: &ApiKey, ip: IpAddr) -> bool {
    let Some(list) = key.allowed_ips.as_deref() else {
        return true;
    };
    let Ok(ips) = serde_json::from_str::<Vec<String>>(list) else {
        return true;
    };
    if ips.is_empty() {
        return true;
    }
    ips.iter()
        .any(|entry| IpRange::parse(entry).is_some_and(|r| r.contains(ip)))
}

/// Who may use an API key, written like Pterodactyl takes it (IPTools' `Range::parse`):
/// an address, a CIDR, an `a-b` range or a `*` wildcard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IpRange(IpAddr, IpAddr);

impl IpRange {
    pub fn parse(s: &str) -> Option<IpRange> {
        let s = s.trim();
        if let Ok(ip) = s.parse::<IpAddr>() {
            return Some(IpRange(ip, ip));
        }
        if let Ok(n) = s.parse::<ipnet::IpNet>() {
            return Some(IpRange(n.network(), n.broadcast()));
        }
        let (first, last) = if let Some((a, b)) = s.split_once('-') {
            (a.trim().parse().ok()?, b.trim().parse().ok()?)
        } else if s.contains('*') {
            let most = if s.contains(':') { "ffff" } else { "255" };
            (
                s.replace('*', "0").parse().ok()?,
                s.replace('*', most).parse().ok()?,
            )
        } else {
            return None;
        };
        let (first, last): (IpAddr, IpAddr) = (first, last);
        (first.is_ipv4() == last.is_ipv4()).then_some(IpRange(first, last))
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        // Written with the higher one first it means the same.
        let (low, high) = (self.0.min(self.1), self.0.max(self.1));
        ip.is_ipv4() == low.is_ipv4() && low <= ip && ip <= high
    }
}

fn is_safe(m: &Method) -> bool {
    matches!(*m, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// Middleware: resolve the caller (API key or session) and enforce CSRF for
/// cookie-authenticated writes. Does not reject guests; handlers that need a
/// user take [`Auth`] which 401s when missing.
pub async fn resolve(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let (mut parts, body) = req.into_parts();
    let ip = client_ip(&parts, &state);
    let bearer = parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|s| s.trim().to_string());

    if let Some(token) = bearer {
        let key = find_api_key(&state, &token)
            .await?
            .ok_or_else(ApiError::unauthenticated)?;
        if let Some(exp) = key.expires_at {
            if exp < Utc::now() {
                return Err(ApiError::unauthenticated());
            }
        }
        if !ip_allowed(&key, ip) {
            return Err(ApiError::forbidden_msg("This IP address does not have permission to access the API using these credentials."));
        }
        let user = find_user(&state, key.user_id)
            .await?
            .ok_or_else(ApiError::unauthenticated)?;
        // Touch last_used_at at most once a minute to keep writes cheap.
        if key
            .last_used_at
            .map(|t| (Utc::now() - t).num_seconds() > 60)
            .unwrap_or(true)
        {
            let db = state.db.clone();
            let id = key.id;
            tokio::spawn(async move {
                let _ =
                    sqlx::query("UPDATE api_keys SET last_used_at = UTC_TIMESTAMP() WHERE id = ?")
                        .bind(id)
                        .execute(&db)
                        .await;
            });
        }
        parts.extensions.insert(Auth {
            user,
            kind: AuthKind::Key(Box::new(key)),
            ip,
        });
    } else if let Some(sid) = get_cookie(&parts.headers, SESSION_COOKIE) {
        if let Some(data) = load_session(&state, &sid).await? {
            if let Some(uid) = data.user_id {
                if let Some(user) = find_user(&state, uid).await? {
                    if !is_safe(&parts.method) {
                        check_csrf(&parts.headers)?;
                    }
                    let db = state.db.clone();
                    let sid2 = sid.clone();
                    tokio::spawn(async move {
                        let _ = sqlx::query("UPDATE sessions SET last_activity = ? WHERE id = ?")
                            .bind(Utc::now().timestamp() as i32)
                            .bind(sid2)
                            .execute(&db)
                            .await;
                    });
                    parts.extensions.insert(Auth {
                        user,
                        kind: AuthKind::Session { id: sid },
                        ip,
                    });
                }
            }
        }
    }
    Ok(next.run(Request::from_parts(parts, body)).await)
}

/// Double-submit CSRF check: X-XSRF-TOKEN header must equal the XSRF-TOKEN cookie.
pub fn check_csrf(headers: &HeaderMap) -> Result<(), ApiError> {
    let cookie = get_cookie(headers, XSRF_COOKIE).unwrap_or_default();
    let header = headers
        .get("x-xsrf-token")
        .or_else(|| headers.get("x-csrf-token"))
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if cookie.len() >= 20 && crypto::ct_eq(&cookie, header) {
        Ok(())
    } else {
        Err(ApiError::new(
            axum::http::StatusCode::from_u16(419).unwrap(),
            "TokenMismatchException",
            "CSRF token mismatch.",
        ))
    }
}

/// Client API guard: application keys may not use the Client API.
#[allow(dead_code)]
pub fn require_client(auth: &Auth) -> Result<(), ApiError> {
    if let Some(k) = auth.api_key() {
        if k.key_type == KEY_TYPE_APPLICATION {
            return Err(ApiError::new(axum::http::StatusCode::FORBIDDEN, "AccessDeniedHttpException", "You are attempting to use an application API key on an endpoint that requires a client API key."));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut m = HeaderMap::new();
        for (k, v) in pairs {
            m.insert(*k, v.parse().unwrap());
        }
        m
    }

    #[test]
    fn key_ips_in_every_form() {
        for bad in [
            "nope",
            "10.0.0.0/33",
            "1.2.3",
            "",
            "10.0.0.1-::1",
            "1.2.3.4-",
        ] {
            assert!(IpRange::parse(bad).is_none(), "{bad}");
        }
        for (range, inside, outside) in [
            ("127.0.0.1", "127.0.0.1", "127.0.0.2"),
            ("::1", "::1", "::2"),
            ("10.0.0.0/8", "10.255.0.1", "11.0.0.1"),
            ("10.1.2.3/24", "10.1.2.200", "10.1.3.1"),
            ("2001:db8::/32", "2001:db8:1::5", "2001:db9::1"),
            ("10.0.0.1-10.0.0.9", "10.0.0.9", "10.0.0.10"),
            ("10.0.0.1 - 10.0.0.9", "10.0.0.1", "10.0.0.0"),
            ("10.0.0.9-10.0.0.1", "10.0.0.5", "10.0.0.10"),
            ("192.168.1.*", "192.168.1.77", "192.168.2.1"),
            ("10.*.*.*", "10.200.3.4", "9.0.0.1"),
            ("2001:db8::*", "2001:db8::ab", "2001:db8::1:ab"),
            ("0.0.0.0/0", "8.8.8.8", "::1"),
        ] {
            let r = IpRange::parse(range).expect(range);
            assert!(r.contains(inside.parse().unwrap()), "{inside} in {range}");
            assert!(
                !r.contains(outside.parse().unwrap()),
                "{outside} not in {range}"
            );
        }
    }

    #[test]
    fn client_ip_from_proxies() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let lo = ip("127.0.0.1");
        // nginx on the same machine appends the real address to a spoofed header.
        assert_eq!(
            resolve_client_ip(
                lo,
                &h(&[("x-forwarded-for", "6.6.6.6, 203.0.113.9")]),
                &[],
                false,
                None
            ),
            ip("203.0.113.9")
        );
        // Cloudflare edge, then nginx: skip the trusted edge hop.
        let cf = crate::config::parse_trusted_proxies("cloudflare");
        assert_eq!(
            resolve_client_ip(
                lo,
                &h(&[("x-forwarded-for", "203.0.113.9, 172.70.1.2")]),
                &cf,
                false,
                None
            ),
            ip("203.0.113.9")
        );
        // Untrusted peers can't set headers.
        assert_eq!(
            resolve_client_ip(
                ip("198.51.100.7"),
                &h(&[("x-forwarded-for", "1.2.3.4")]),
                &[],
                false,
                None
            ),
            ip("198.51.100.7")
        );
        // cloudflared in Docker with TRUSTED_PROXIES=private and the CF header.
        let private = crate::config::parse_trusted_proxies("private");
        assert_eq!(
            resolve_client_ip(
                ip("172.17.0.3"),
                &h(&[
                    ("cf-connecting-ip", "203.0.113.5"),
                    ("x-forwarded-for", "203.0.113.5")
                ]),
                &private,
                false,
                Some("cf-connecting-ip")
            ),
            ip("203.0.113.5")
        );
        // `*` trusts the peer only.
        assert_eq!(
            resolve_client_ip(
                ip("198.51.100.7"),
                &h(&[("x-forwarded-for", "1.2.3.4, 5.6.7.8")]),
                &[],
                true,
                None
            ),
            ip("5.6.7.8")
        );
    }
}
