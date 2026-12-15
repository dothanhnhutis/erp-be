#[derive(Debug, Clone)]
pub struct EmailMessage {
    pub to: String,
    pub subject: String,
    pub html: String,
    pub text: String,
}

#[derive(Debug, thiserror::Error)]
pub enum MailError {
    #[error("gửi mail lỗi tạm thời: {0}")]
    Transient(String),

    #[error("gửi mail lỗi vĩnh viễn: {0}")]
    Permanent(String),
}

pub trait Mailer: Send + Sync {
    fn send(&self, message: &EmailMessage) -> impl Future<Output = Result<(), MailError>> + Send;
}
