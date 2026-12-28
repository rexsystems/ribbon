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
            tracing::warn!(node = self.node.id, error = %e, "daemon request failed");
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

    pub async fn system(&self) -> ApiResult<Value> {
        let rb = self
            .request(Method::GET, "/api/system")?
            .timeout(Duration::from_secs(5));
        let resp = self.send(rb).await?;
        resp.json().await.map_err(|e| ApiError::Internal(e.into()))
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
