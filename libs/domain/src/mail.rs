/// Email đã dựng xong nội dung, sẵn sàng gửi.
#[derive(Debug, Clone)]
pub struct EmailMessage {
    pub to: String,
    pub subject: String,
    pub html: String,
    pub text: String,
}

#[derive(Debug, thiserror::Error)]
pub enum MailError {
    /// Gửi lại có thể thành công: mất kết nối, timeout, SMTP 4xx.
    #[error("gửi mail lỗi tạm thời: {0}")]
    Transient(String),

    /// Gửi lại cũng vô ích: địa chỉ sai, bị từ chối (SMTP 5xx), nội dung không hợp lệ.
    #[error("gửi mail lỗi vĩnh viễn: {0}")]
    Permanent(String),
}

/// Port gửi email (outbound). Adapter (SMTP, sau này Gmail API/HTTP...) ở tầng infrastructure.
pub trait Mailer: Send + Sync {
    fn send(&self, message: &EmailMessage) -> impl Future<Output = Result<(), MailError>> + Send;
}
