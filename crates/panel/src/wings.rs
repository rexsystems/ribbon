//! Client for node daemons (ribbon-wings or Pterodactyl Wings).

use std::time::Duration;

use reqwest::Method;
use serde_json::Value;

use crate::error::{ApiError, ApiResult};
use crate::models::Node;
use crate::state::AppState;

pub fn node_url(node: &Node) -> String {
    format!("{}://{}:{}", node.scheme, node.fqdn, node.daemon_listen)
}

/// reqwest's own message hides the cause ("error sending request"): add the sources.
pub fn error_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut out = e.to_string();
    let mut src = e.source();
    while let Some(s) = src {
        let t = s.to_string();
        if !out.contains(&t) {
            out.push_str(": ");
            out.push_str(&t);
        }
        src = s.source();
    }
    out
}

fn describe_send_error(e: &reqwest::Error, chain: &str) -> String {
    let c = chain.to_ascii_lowercase();
    if e.is_timeout() || c.contains("timed out") {
        "The connection timed out. A firewall may be dropping it, or nothing answers on this port."
            .into()
    } else if c.contains("dns error")
        || c.contains("failed to lookup")
        || c.contains("name or service not known")
        || c.contains("no such host")
        || c.contains("nodename nor servname")
    {
        "The panel's machine can't find this hostname (DNS). If you just created the DNS record, the machine may still have the old \"not found\" answer cached: wait a few minutes or restart systemd-resolved.".into()
    } else if c.contains("connection refused") {
        "The connection was refused: nothing listens on this address and port. Check that ribbon-wings is running and the port is right.".into()
    } else if c.contains("connection reset") {
        "The connection was closed as soon as it opened. A firewall or proxy in between may be blocking it.".into()
    } else if c.contains("corrupt message")
        || c.contains("wrong version number")
        || c.contains("http request to an https server")
    {
        "This port answers in plain HTTP, not HTTPS. Behind Cloudflare Tunnel, turn on the tunnel option in the node's settings (port 443 for the panel, the local port for the daemon); otherwise turn SSL off.".into()
    } else if c.contains("certificate")
        || c.contains("tls")
        || c.contains("ssl")
        || c.contains("handshake")
    {
        format!("The TLS connection failed ({}). Check the certificate, or turn SSL off if the daemon serves plain HTTP.", short(chain))
    } else {
        format!("The request failed: {}", short(chain))
    }
}

fn describe_status(status: u16, challenged: bool, cloudflare: bool, body: &str) -> String {
    let head = &body[..body.len().min(16 * 1024)];
    if challenged || head.contains("challenge-platform") {
        return "Cloudflare answered with a bot check instead of the daemon. Turn off Bot Fight Mode, or allow the panel's IP with an IP Access rule.".into();
    }
    match status {
        401 | 403 if !cloudflare => "The daemon refused the panel's token. Copy the configuration from this page to the node again.".into(),
        502 | 503 | 504 | 520..=530 if cloudflare => format!("Cloudflare couldn't reach the daemon behind it (HTTP {status}). Check that the tunnel points to the daemon's local address and that ribbon-wings is running."),
        _ => format!("The daemon answered with HTTP {status}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_for_status() {
        assert!(describe_status(403, true, true, "").contains("bot check"));
        assert!(describe_status(
            200,
            false,
            true,
            "<script src=\"/cdn-cgi/challenge-platform/x\">"
        )
        .contains("bot check"));
        assert!(describe_status(401, false, false, "").contains("token"));
        assert!(describe_status(502, false, true, "").contains("Cloudflare couldn't reach"));
        assert_eq!(
            describe_status(500, false, false, ""),
            "The daemon answered with HTTP 500."
        );
    }

    #[test]
    fn chains_are_short() {
        assert!(short(&"x".repeat(1000)).len() <= 243);
        assert_eq!(short(" a "), "a");
    }
}

fn short(s: &str) -> String {
    let s = s.trim();
    if s.len() > 240 {
        let mut end = 240;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &s[..end])
    } else {
        s.to_string()
    }
}

pub fn node_token(state: &AppState, node: &Node) -> ApiResult<String> {
    state.enc.decrypt(&node.daemon_token).map_err(|e| {
        ApiError::Internal(anyhow::anyhow!(
            "cannot decrypt daemon token for node {}: {e}",
            node.id
        ))
    })
}

pub struct Wings<'a> {
    state: &'a AppState,
    node: &'a Node,
}

impl<'a> Wings<'a> {
    pub fn new(state: &'a AppState, node: &'a Node) -> Self {
        Wings { state, node }
    }

    pub fn request(&self, method: Method, path: &str) -> ApiResult<reqwest::RequestBuilder> {
        let token = node_token(self.state, self.node)?;
        Ok(self
            .state
            .http
            .request(method, format!("{}{}", node_url(self.node), path))
            .bearer_auth(token)
            .header("Accept", "application/json"))
    }

    /// Send a request and map daemon errors like Pterodactyl's DaemonConnectionException.
    pub async fn send(&self, rb: reqwest::RequestBuilder) -> ApiResult<reqwest::Response> {
        let resp = rb.send().await.map_err(|e| {
            tracing::warn!(node = self.node.id, url = %node_url(self.node), error = %error_chain(&e), "daemon request failed");
            ApiError::new(axum::http::StatusCode::GATEWAY_TIMEOUT, "DaemonConnectionException", "Could not establish a connection to the machine running this server. Please try again.")
        })?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        let msg = body
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("An error was encountered while processing this request.")
            .to_string();
        let code = axum::http::StatusCode::from_u16(status.as_u16())
            .unwrap_or(axum::http::StatusCode::BAD_GATEWAY);
        // Pass 4xx through (e.g. 404 file not found, 409 conflict), wrap the rest.
        if status.is_client_error() {
            return Err(ApiError::new(code, "DaemonConnectionException", msg));
        }
        Err(ApiError::new(
            axum::http::StatusCode::BAD_GATEWAY,
            "DaemonConnectionException",
            format!("There was an error while communicating with the daemon: {msg}"),
        ))
    }

    pub async fn json(&self, method: Method, path: &str, body: Option<&Value>) -> ApiResult<Value> {
        let mut rb = self.request(method, path)?;
        if let Some(b) = body {
            rb = rb.json(b);
        }
        let resp = self.send(rb).await?;
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| ApiError::Internal(e.into()))?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    /// `/api/system`, or why the daemon couldn't be reached, in words for the
    /// admin (the Node page shows it with the address tried).
    pub async fn probe(&self) -> Result<Value, String> {
        let rb = self
            .request(Method::GET, "/api/system")
            .map_err(|_| "The panel can't read this node's daemon token. Reset the token on the Configuration tab.".to_string())?
            .timeout(Duration::from_secs(5));
        let resp = match rb.send().await {
            Ok(r) => r,
            Err(e) => {
                let chain = error_chain(&e);
                tracing::warn!(node = self.node.id, url = %node_url(self.node), error = %chain, "daemon request failed");
                return Err(describe_send_error(&e, &chain));
            }
        };
        let status = resp.status();
        if status.is_success() {
            return Ok(resp.json().await.unwrap_or(Value::Null));
        }
        let challenged = resp
            .headers()
            .get("cf-mitigated")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("challenge"));
        let cloudflare = resp
            .headers()
            .get("server")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("cloudflare"));
        let text = resp.text().await.unwrap_or_default();
        Err(describe_status(
            status.as_u16(),
            challenged,
            cloudflare,
            &text,
        ))
    }

    pub async fn create_server(&self, uuid: &str, start_on_completion: bool) -> ApiResult<()> {
        self.json(
            Method::POST,
            "/api/servers",
            Some(&serde_json::json!({ "uuid": uuid, "start_on_completion": start_on_completion })),
        )
        .await?;
        Ok(())
    }

    pub async fn sync_server(&self, uuid: &str) -> ApiResult<()> {
        self.json(Method::POST, &format!("/api/servers/{uuid}/sync"), None)
            .await?;
        Ok(())
    }

    pub async fn delete_server(&self, uuid: &str) -> ApiResult<()> {
        self.json(Method::DELETE, &format!("/api/servers/{uuid}"), None)
            .await?;
        Ok(())
    }

    pub async fn reinstall_server(&self, uuid: &str) -> ApiResult<()> {
        self.json(
            Method::POST,
            &format!("/api/servers/{uuid}/reinstall"),
            None,
        )
        .await?;
        Ok(())
    }

    #[allow(dead_code)]
    pub async fn power(&self, uuid: &str, action: &str) -> ApiResult<()> {
        self.json(
            Method::POST,
            &format!("/api/servers/{uuid}/power"),
            Some(&serde_json::json!({ "action": action })),
        )
        .await?;
        Ok(())
    }

    #[allow(dead_code)]
    pub async fn command(&self, uuid: &str, commands: &[String]) -> ApiResult<()> {
        self.json(
            Method::POST,
            &format!("/api/servers/{uuid}/commands"),
            Some(&serde_json::json!({ "commands": commands })),
        )
        .await?;
        Ok(())
    }

    #[allow(dead_code)]
    pub async fn server_details(&self, uuid: &str) -> ApiResult<Value> {
        self.json(Method::GET, &format!("/api/servers/{uuid}"), None)
            .await
    }

    #[allow(dead_code)]
    pub async fn deny_ws(&self, uuid: &str, jtis: &[String]) -> ApiResult<()> {
        self.json(
            Method::POST,
            &format!("/api/servers/{uuid}/ws/deny"),
            Some(&serde_json::json!({ "jtis": jtis })),
        )
        .await?;
        Ok(())
    }
}

pub async fn node_by_id(state: &AppState, id: u32) -> ApiResult<Node> {
    sqlx::query_as::<_, Node>("SELECT * FROM nodes WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(ApiError::not_found)
}
