//! Outgoing mail (password resets, account notices) over SMTP, or to the log.

use lettre::message::{header::ContentType, Mailbox};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::state::AppState;

pub async fn send(state: &AppState, to: &str, subject: &str, body: &str) -> anyhow::Result<()> {
    let m = &state.config.mail;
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
    let mut builder = match m.encryption.as_str() {
        "ssl" | "smtps" => AsyncSmtpTransport::<Tokio1Executor>::relay(&m.host)?,
        "tls" | "starttls" => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&m.host)?,
        _ => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&m.host),
    }
    .port(m.port);
    if !m.username.is_empty() {
        builder = builder.credentials(Credentials::new(m.username.clone(), m.password.clone()));
    }
    builder.build().send(email).await?;
    Ok(())
}
