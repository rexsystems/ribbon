//! Outgoing mail (password resets, account notices) over SMTP, or to the log.

use lettre::message::{header::ContentType, Mailbox};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::state::AppState;

/// Mail settings: the .env values, overridden by what an admin saved in the
/// panel's settings (same keys and precedence as Pterodactyl).
async fn effective(state: &AppState) -> crate::config::MailConfig {
    let mut m = state.config.mail.clone();
    let get = |k: &'static str| async move {
        crate::db::setting(&state.db, k)
            .await
            .ok()
            .flatten()
            .filter(|v| !v.is_empty())
    };
    if let Some(v) = get("mail:from:address").await {
        m.from_address = v;
    }
    if let Some(v) = get("mail:from:name").await {
        m.from_name = v;
    }
    if let Some(v) = get("mail:mailers:smtp:host").await {
        m.host = v;
    }
    if let Some(v) = get("mail:mailers:smtp:port")
        .await
        .and_then(|v| v.parse().ok())
    {
        m.port = v;
    }
    if let Some(v) = get("mail:mailers:smtp:encryption").await {
        m.encryption = v;
    }
    if let Some(v) = get("mail:mailers:smtp:username").await {
        m.username = v;
    }
    if let Some(v) = get("mail:mailers:smtp:password").await {
        m.password = state.enc.decrypt(&v).unwrap_or(v);
    }
    m
}

#[derive(Debug, PartialEq)]
enum Security {
    /// Encrypted from the first byte.
    Tls,
    /// Starts in plain text and switches.
    StartTls,
    None,
}

/// Port 465 is always encrypted from the start, whatever `MAIL_ENCRYPTION` says: most
/// .env files have `tls` there, and Laravel reads it like this too.
fn security(encryption: &str, port: u16) -> Security {
    match encryption {
        _ if port == 465 => Security::Tls,
        "ssl" | "smtps" => Security::Tls,
        "tls" | "starttls" => Security::StartTls,
        _ => Security::None,
    }
}

pub async fn send(state: &AppState, to: &str, subject: &str, body: &str) -> anyhow::Result<()> {
    let m = &effective(state).await;
    if m.mailer != "smtp" {
        tracing::info!(
            to,
            subject,
            body,
            "mail (MAIL_MAILER={} so not sent)",
            m.mailer
        );
        return Ok(());
    }
    let from: Mailbox = format!("{} <{}>", m.from_name, m.from_address).parse()?;
    let email = Message::builder()
        .from(from)
        .to(to.parse()?)
        .subject(subject)
        .header(ContentType::TEXT_PLAIN)
        .body(body.to_string())?;
    let mut builder = match security(&m.encryption, m.port) {
        Security::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&m.host)?,
        Security::StartTls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&m.host)?,
        Security::None => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&m.host),
    }
    .port(m.port);
    if !m.username.is_empty() {
        builder = builder.credentials(Credentials::new(m.username.clone(), m.password.clone()));
    }
    builder.build().send(email).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_465_is_encrypted_from_the_start() {
        for e in ["tls", "ssl", "smtps", "starttls", "", "null"] {
            assert_eq!(security(e, 465), Security::Tls, "{e}");
        }
        assert_eq!(security("tls", 587), Security::StartTls);
        assert_eq!(security("ssl", 2465), Security::Tls);
        assert_eq!(security("null", 25), Security::None);
    }
}
