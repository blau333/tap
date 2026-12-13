use lettre::{
    message::{header::ContentType, Mailbox, Message},
    transport::smtp::authentication::Credentials,
    transport::smtp::client::{Tls, TlsParameters},
    AsyncSmtpTransport, AsyncTransport, Tokio1Executor,
};

/// SMTP settings read from environment variables. Returns None when
/// SMTP is not configured — the caller then falls back to logging.
#[derive(Debug, Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub from: String,
    pub tls_mode: String,
}

pub fn config_from_env() -> Option<SmtpConfig> {
    let host = std::env::var("SMTP_HOST").ok()?;
    if host.trim().is_empty() {
        return None;
    }
    Some(SmtpConfig {
        host,
        port: std::env::var("SMTP_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(587),
        username: std::env::var("SMTP_USERNAME").unwrap_or_default(),
        password: std::env::var("SMTP_PASSWORD").unwrap_or_default(),
        from: std::env::var("SMTP_FROM")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "tap@kolo.demo".to_string()),
        tls_mode: std::env::var("SMTP_TLS").unwrap_or_else(|_| "starttls".to_string()),
    })
}

fn verification_email_content(language: &str, url: &str) -> (&'static str, String) {
    match language {
        "de" => (
            "tap — Registrierungsbestätigung",
            format!(
                "Hallo!\n\nDu hast dich bei tap registriert. Um deine E-Mail-Adresse zu bestätigen, \
                 rufe folgenden Link auf:\n\n{url}\n\nFalls du dich nicht bei tap registriert hast, \
                 ignoriere diese E-Mail einfach.\n\n— tap"
            ),
        ),
        "en" => (
            "tap — registration confirmation",
            format!(
                "Hello!\n\nYou registered with tap. To confirm your email address, follow this link:\n\n\
                 {url}\n\nIf you did not register with tap, simply ignore this email.\n\n— tap"
            ),
        ),
        _ => (
            "tap — подтверждение регистрации",
            format!(
                "Здравствуйте!\n\nВы зарегистрировались в tap. Чтобы подтвердить адрес электронной почты, \
                 перейдите по ссылке:\n\n{url}\n\nЕсли вы не регистрировались, просто проигнорируйте это письмо.\n\n— tap"
            ),
        ),
    }
}

/// Sends the registration confirmation email with the verification link.
pub async fn send_verification(
    email: &str,
    url: &str,
    config: &SmtpConfig,
    language: &str,
) -> anyhow::Result<()> {
    let (subject, body) = verification_email_content(language, url);
    send_text_email(email, subject, &body, config).await
}

async fn send_text_email(
    email: &str,
    subject: &str,
    body: &str,
    config: &SmtpConfig,
) -> anyhow::Result<()> {
    let message = Message::builder()
        .from(config.from.parse::<Mailbox>()?)
        .to(email.parse::<Mailbox>()?)
        .subject(subject)
        .header(ContentType::TEXT_PLAIN)
        .body(body.to_string())?;

    let tls_params = TlsParameters::new(config.host.clone())?;
    let tls = match config.tls_mode.as_str() {
        "none" => Tls::None,
        "required" | "implicit" | "ssl" => Tls::Required(tls_params),
        _ => Tls::Opportunistic(tls_params),
    };

    let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&config.host)
        .port(config.port)
        .tls(tls);
    if !config.username.is_empty() {
        builder = builder.credentials(Credentials::new(config.username.clone(), config.password.clone()));
    }

    let mailer = builder.build();
    match tokio::time::timeout(std::time::Duration::from_secs(15), mailer.send(message)).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(err)) => Err(anyhow::anyhow!("SMTP: {err}")),
        Err(_) => Err(anyhow::anyhow!("SMTP send timed out")),
    }
}

#[cfg(test)]
mod tests {
    use super::verification_email_content;

    #[test]
    fn verification_email_is_german_when_german_is_selected() {
        let url = "https://example.test/verify?token=abc";
        let (subject, body) = verification_email_content("de", url);

        assert_eq!(subject, "tap — Registrierungsbestätigung");
        assert!(body.contains("Du hast dich bei tap registriert."));
        assert!(body.contains(url));
    }

    #[test]
    fn verification_email_defaults_to_russian_for_unknown_languages() {
        let (subject, body) = verification_email_content("unknown", "https://example.test");

        assert_eq!(subject, "tap — подтверждение регистрации");
        assert!(body.contains("Здравствуйте!"));
    }
}
