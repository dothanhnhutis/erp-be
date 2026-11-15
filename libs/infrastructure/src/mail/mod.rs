//! Adapter gửi mail. Worker/application chỉ biết port `domain::mail::Mailer`;
//! [`build_mailer`] là chỗ DUY NHẤT chọn adapter theo `MailConfig`.
//!
//! Thêm nhà cung cấp (vd Gmail API, SendGrid qua HTTP): thêm variant `MailTransport` ở
//! `shared::config`, một module adapter ở đây và một nhánh `AnyMailer`.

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

/// Enum dispatch: `Mailer` dùng `impl Future` nên không dùng được `dyn Mailer`.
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
