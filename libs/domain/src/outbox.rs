/// Sự kiện ghi vào `outbox_events` cùng transaction với dữ liệu nghiệp vụ.
/// erp-worker publish lên RabbitMQ với routing key = `topic`.
///
/// `payload` là JSON và KHÔNG được chứa secret (token, mật khẩu) — chỉ id để worker tự tra cứu.
#[derive(Debug, Clone)]
pub struct OutboxMessage {
    pub topic: &'static str,
    pub payload: String,
}
