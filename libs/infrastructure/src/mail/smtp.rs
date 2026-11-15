use std::time::Duration;

use domain::mail::{EmailMessage, MailError, Mailer};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, MultiPart},
    transport::smtp::{AsyncSmtpTransportBuilder, authentication::Credentials},
};
use shared::config::{SmtpAuth, SmtpConfig, SmtpTls};

use super::MailSetupError;

const SMTP_TIMEOUT: Duration = Duration::from_secs(15);

/// Gửi mail qua SMTP: Mailpit (dev), Gmail App Password, SES, Mailgun, Office365...
pub struct SmtpMailer {
    from: Mailbox,
    transport: AsyncSmtpTransport<Tokio1Executor>,
}

impl SmtpMailer {
    pub fn new(from: &str, config: &SmtpConfig) -> Result<Self, MailSetupError> {
        let from: Mailbox = from
            .parse()
            .map_err(|e| MailSetupError::InvalidFrom(format!("{from}: {e}")))?;

        let builder = transport_builder(config)?
            .port(config.port)
            .timeout(Some(SMTP_TIMEOUT));
        let builder = with_credentials(builder, config);

        Ok(Self {
            from,
            transport: builder.build(),
        })
    }
}

fn transport_builder(config: &SmtpConfig) -> Result<AsyncSmtpTransportBuilder, MailSetupError> {
    let setup = |e: lettre::transport::smtp::Error| MailSetupError::Smtp(e.to_string());
    Ok(match config.tls {
        SmtpTls::None => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&config.host),
        SmtpTls::StartTls => {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&config.host).map_err(setup)?
        }
        SmtpTls::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&config.host).map_err(setup)?,
    })
}

/// Điểm cắm xác thực. Gmail OAuth2 sau này: thêm nhánh `SmtpAuth::XOAuth2` lấy access token
/// (làm mới bằng refresh token) + `Mechanism::Xoauth2`, và dựng lại transport khi token đổi.
fn with_credentials(
    builder: AsyncSmtpTransportBuilder,
    config: &SmtpConfig,
) -> AsyncSmtpTransportBuilder {
    match &config.auth {
        SmtpAuth::None => builder,
        SmtpAuth::Password { username, password } => {
            if config.tls == SmtpTls::None {
                tracing::warn!("SMTP_AUTH=password nhưng SMTP_TLS=none: mật khẩu SMTP gửi dạng rõ");
            }
            builder.credentials(Credentials::new(username.clone(), password.clone()))
        }
    }
}

impl Mailer for SmtpMailer {
    async fn send(&self, message: &EmailMessage) -> Result<(), MailError> {
        let to: Mailbox = message.to.parse().map_err(|e| {
            MailError::Permanent(format!("địa chỉ nhận không hợp lệ {}: {e}", message.to))
        })?;

        let email = Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(message.subject.as_str())
            .multipart(MultiPart::alternative_plain_html(
                message.text.clone(),
                message.html.clone(),
            ))
            .map_err(|e| MailError::Permanent(format!("dựng email lỗi: {e}")))?;

        self.transport
            .send(email)
            .await
            .map(|_| ())
            .map_err(classify)
    }
}

/// SMTP 5xx (sai địa chỉ, bị từ chối, sai mật khẩu) → vĩnh viễn; còn lại (4xx, mất kết nối,
/// timeout, TLS) → tạm thời, để worker thử lại.
fn classify(e: lettre::transport::smtp::Error) -> MailError {
    if e.is_permanent() {
        MailError::Permanent(e.to_string())
    } else {
        MailError::Transient(e.to_string())
    }
}
