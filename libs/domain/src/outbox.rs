/// Sự kiện ghi vào `outbox_events` cùng transaction với dữ liệu nghiệp vụ.
/// erp-worker publish lên RabbitMQ với routing key = `topic`.
///
/// `payload` là JSON và KHÔNG được chứa secret (token, mật khẩu) — chỉ id để worker tự tra cứu.
#[derive(Debug, Clone)]
pub struct OutboxMessage {
    pub topic: &'static str,
    pub payload: String,
}

/// Topic job xoá object khỏi bucket public (ảnh avatar cũ, avatar của user bị xoá).
/// Job được repo tạo ngay trong transaction (chỉ ở đó mới biết chắc file nào vừa bị thay)
/// nên hợp đồng nằm ở domain; `application::jobs::topics` tham chiếu lại.
pub const STORAGE_DELETE_PUBLIC: &str = "storage.delete_public";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeletePublicObjectsJob {
    /// Key trong bucket public.
    pub keys: Vec<String>,
}
