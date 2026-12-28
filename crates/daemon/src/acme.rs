//! Automatic TLS certificates from Let's Encrypt (`--auto-tls --tls-hostname`), like
//! Wings' autocert mode. Challenges are answered over HTTP-01 on port 80, the
//! account and certificate live in `{root_directory}/.tls-cache`, and the
//! certificate is renewed in the background 30 days before it expires.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, LetsEncrypt,
    NewAccount, NewOrder, OrderStatus, RetryPolicy,
};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

/// Let's Encrypt certificates last 90 days; renew when fewer than this remain.
const RENEW_BEFORE: chrono::Duration = chrono::Duration::days(30);
const LIFETIME: chrono::Duration = chrono::Duration::days(90);

#[derive(Clone)]
pub struct AutoTls {
    pub hostname: String,
    pub cache: PathBuf,
    pub directory: String,
    challenges: Arc<RwLock<HashMap<String, String>>>,
}

#[derive(Serialize, Deserialize)]
struct Meta {
    hostname: String,
    issued_at: chrono::DateTime<chrono::Utc>,
}

impl AutoTls {
    pub fn new(hostname: &str, root_directory: &str) -> Self {
        // RIBBON_ACME_DIRECTORY points at another ACME server (for example the
        // Let's Encrypt staging environment or a local Pebble for testing).
        let directory = std::env::var("RIBBON_ACME_DIRECTORY")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| LetsEncrypt::Production.url().to_string());
        Self {
            hostname: hostname.trim().to_ascii_lowercase(),
            cache: PathBuf::from(root_directory).join(".tls-cache"),
            directory,
            challenges: Default::default(),
        }
    }

    pub fn cert_path(&self) -> PathBuf {
        self.cache.join(format!("{}.crt.pem", self.hostname))
    }

    pub fn key_path(&self) -> PathBuf {
        self.cache.join(format!("{}.key.pem", self.hostname))
    }

    fn meta_path(&self) -> PathBuf {
        self.cache.join(format!("{}.json", self.hostname))
    }

    /// True when a cached certificate exists and isn't due for renewal.
    pub fn is_fresh(&self) -> bool {
        let Ok(text) = std::fs::read_to_string(self.meta_path()) else {
            return false;
        };
        let Ok(meta) = serde_json::from_str::<Meta>(&text) else {
            return false;
        };
        meta.hostname == self.hostname
            && self.cert_path().exists()
            && self.key_path().exists()
            && chrono::Utc::now() < meta.issued_at + LIFETIME - RENEW_BEFORE
    }

    /// Serves `/.well-known/acme-challenge/*` on port 80 and sends every other
    /// request to the HTTPS API.
    pub async fn spawn_challenge_server(&self, https_port: u16) -> Result<()> {
        let listener = tokio::net::TcpListener::bind("[::]:80")
            .await
            .or(tokio::net::TcpListener::bind("0.0.0.0:80").await)
            .context("auto-tls needs port 80 for Let's Encrypt's HTTP-01 challenge")?;
        let challenges = self.challenges.clone();
        let host = self.hostname.clone();
        let app = axum::Router::new()
            .route(
                "/.well-known/acme-challenge/{token}",
                axum::routing::get(
                    move |axum::extract::Path(token): axum::extract::Path<String>| {
                        let challenges = challenges.clone();
                        async move {
                            match challenges.read().get(&token) {
                                Some(v) => (axum::http::StatusCode::OK, v.clone()),
                                None => (axum::http::StatusCode::NOT_FOUND, String::new()),
                            }
                        }
                    },
                ),
            )
            .fallback(move |uri: axum::http::Uri| {
                let host = host.clone();
                async move {
                    let port = if https_port == 443 {
                        String::new()
                    } else {
                        format!(":{https_port}")
                    };
                    let path = uri.path_and_query().map(|p| p.as_str()).unwrap_or("/");
                    axum::response::Redirect::permanent(&format!("https://{host}{port}{path}"))
                }
            });
        tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                tracing::error!(error = %e, "auto-tls challenge server stopped");
            }
        });
        Ok(())
    }

    fn builder() -> Result<instant_acme::AccountBuilder> {
        // RIBBON_ACME_ROOT: PEM file of an extra CA for the ACME server (testing).
        Ok(
            match std::env::var("RIBBON_ACME_ROOT")
                .ok()
                .filter(|v| !v.is_empty())
            {
                Some(pem) => Account::builder_with_root(pem)?,
                None => Account::builder()?,
            },
        )
    }

    async fn account(&self) -> Result<Account> {
        let path = self.cache.join("account.json");
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(creds) = serde_json::from_str::<AccountCredentials>(&text) {
                if let Ok(a) = Self::builder()?.from_credentials(creds).await {
                    return Ok(a);
                }
            }
        }
        let (account, creds) = Self::builder()?
            .create(
                &NewAccount {
                    contact: &[],
                    terms_of_service_agreed: true,
                    only_return_existing: false,
                },
                self.directory.clone(),
                None,
            )
            .await
            .context("creating the ACME account")?;
        write_private(&path, serde_json::to_string(&creds)?.as_bytes())?;
        Ok(account)
    }

    /// Gets a new certificate and writes it to the cache.
    pub async fn obtain(&self) -> Result<()> {
        std::fs::create_dir_all(&self.cache)
            .with_context(|| format!("creating {}", self.cache.display()))?;
        tracing::info!(hostname = %self.hostname, directory = %self.directory, "requesting a certificate");
        let account = self.account().await?;
        let ids = [Identifier::Dns(self.hostname.clone())];
        let mut order = account
            .new_order(&NewOrder::new(&ids))
            .await
            .context("creating the certificate order")?;
        let mut tokens = Vec::new();
        {
            let mut authorizations = order.authorizations();
            while let Some(result) = authorizations.next().await {
                let mut authz = result?;
                match authz.status {
                    AuthorizationStatus::Pending => {}
                    AuthorizationStatus::Valid => continue,
                    s => bail!("authorization is {s:?}"),
                }
                let mut challenge = authz.challenge(ChallengeType::Http01).ok_or_else(|| {
                    anyhow::anyhow!("the ACME server offered no HTTP-01 challenge")
                })?;
                let token = challenge.token.clone();
                self.challenges.write().insert(
                    token.clone(),
                    challenge.key_authorization().as_str().to_string(),
                );
                tokens.push(token);
                challenge.set_ready().await?;
            }
        }
        let status = order.poll_ready(&RetryPolicy::default()).await;
        for t in &tokens {
            self.challenges.write().remove(t);
        }
        let status = status?;
        if status != OrderStatus::Ready {
            bail!(
                "Let's Encrypt couldn't verify {} (order {status:?}); check that its DNS points here and port 80 is open",
                self.hostname
            );
        }
        let key_pem = order.finalize().await?;
        let chain = order.poll_certificate(&RetryPolicy::default()).await?;
        write_private(&self.key_path(), key_pem.as_bytes())?;
        std::fs::write(self.cert_path(), chain.as_bytes())?;
        let meta = Meta {
            hostname: self.hostname.clone(),
            issued_at: chrono::Utc::now(),
        };
        std::fs::write(self.meta_path(), serde_json::to_vec(&meta)?)?;
        tracing::info!(hostname = %self.hostname, "certificate issued");
        Ok(())
    }

    /// Renews the certificate when it's due and reloads it into the running server.
    pub fn spawn_renewal(self, tls: axum_server::tls_rustls::RustlsConfig) {
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(12 * 3600)).await;
                if self.is_fresh() {
                    continue;
                }
                match self.obtain().await {
                    Ok(()) => {
                        if let Err(e) = tls
                            .reload_from_pem_file(self.cert_path(), self.key_path())
                            .await
                        {
                            tracing::error!(error = %e, "failed to load the renewed certificate");
                        }
                    }
                    Err(e) => {
                        tracing::error!(error = %format!("{e:#}"), "certificate renewal failed, retrying in 12 hours")
                    }
                }
            }
        });
    }
}

fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    std::fs::write(path, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_only_with_recent_cert() {
        let dir = tempfile::tempdir().unwrap();
        let a = AutoTls::new("Node.Example.com", dir.path().to_str().unwrap());
        assert_eq!(a.hostname, "node.example.com");
        assert!(!a.is_fresh());
        std::fs::create_dir_all(&a.cache).unwrap();
        std::fs::write(a.cert_path(), "c").unwrap();
        std::fs::write(a.key_path(), "k").unwrap();
        let meta = Meta {
            hostname: a.hostname.clone(),
            issued_at: chrono::Utc::now(),
        };
        std::fs::write(a.meta_path(), serde_json::to_vec(&meta).unwrap()).unwrap();
        assert!(a.is_fresh());
        let old = Meta {
            hostname: a.hostname.clone(),
            issued_at: chrono::Utc::now() - chrono::Duration::days(70),
        };
        std::fs::write(a.meta_path(), serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(!a.is_fresh());
    }
}
