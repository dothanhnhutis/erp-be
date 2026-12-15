pub mod oauth2;
pub mod smtp;

use domain::mail::{EmailMessage, MailError, Mailer};
use shared::config::{MailConfig, MailTransport};

#[derive(Debug, thiserror::Error)]
pub enum MailSetupError {
    #[error("MAIL_FROM không hợp lệ: {0}")]
    InvalidFrom(String),
    #[error("cấu hình SMTP không hợp lệ: {0}")]
    Smtp(String),
}

pub enum AnyMailer {
    Smtp(smtp::SmtpMailer),
}

impl Mailer for AnyMailer {
    async fn send(&self, message: &EmailMessage) -> Result<(), MailError> {
        match self {
            AnyMailer::Smtp(mailer) => mailer.send(message).await,
        }
    }
}

pub fn build_mailer(config: &MailConfig) -> Result<AnyMailer, MailSetupError> {
    match &config.transport {
        MailTransport::Smtp(smtp) => {
            Ok(AnyMailer::Smtp(smtp::SmtpMailer::new(&config.from, smtp)?))
        }
    }
}
