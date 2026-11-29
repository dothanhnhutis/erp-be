use crate::entities::notification::{NotificationEntity, NotificationType};

/// Sự kiện ghi vào `outbox_events` cùng transaction với dữ liệu nghiệp vụ.
/// erp-worker publish lên RabbitMQ với routing key = `topic`.
///
/// `payload` là JSON và KHÔNG được chứa secret (token, mật khẩu) — chỉ id để worker tự tra cứu.
#[derive(Debug, Clone)]
pub struct OutboxMessage {
    pub topic: &'static str,
    pub payload: String,
}

/// Topic job xoá object khỏi bucket public (avatar cũ, avatar của user bị xoá, ảnh hàng hoá đã xoá).
/// Job được repo tạo ngay trong transaction (chỉ ở đó mới biết chắc file nào vừa bị thay)
/// nên hợp đồng nằm ở domain; `application::jobs::topics` tham chiếu lại.
pub const STORAGE_DELETE_PUBLIC: &str = "storage.delete_public";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeletePublicObjectsJob {
    /// Key trong bucket public.
    pub keys: Vec<String>,
}

/// Topic job xoá object khỏi bucket private (tài liệu hàng hoá). Tách khỏi
/// `STORAGE_DELETE_PUBLIC`: worker bản cũ không biết bucket private sẽ xoá nhầm chỗ rồi báo xong.
pub const STORAGE_DELETE_PRIVATE: &str = "storage.delete_private";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeletePrivateObjectsJob {
    /// Key trong bucket private.
    pub keys: Vec<String>,
}

/// Topic job tạo thông báo trong app. Repo chèn job ngay trong transaction nghiệp vụ (ghi sổ
/// phiếu nhập, xác nhận PO...) → nghiệp vụ rollback thì không có thông báo.
pub const NOTIFICATION_CREATE: &str = "notification.create";

/// Chỉ mang id: worker tự đọc chứng từ để dựng nội dung. `id` sinh sẵn ở đây làm khoá chống trùng
/// khi job chạy lại (`INSERT ... ON CONFLICT (id) DO NOTHING`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CreateNotificationJob {
    pub id: uuid::Uuid,
    #[serde(rename = "type")]
    pub kind: NotificationType,
    pub entity_type: NotificationEntity,
    pub entity_id: uuid::Uuid,
    /// Người thao tác: không nhận thông báo của chính mình. `None` = hệ thống.
    pub actor_id: Option<uuid::Uuid>,
}

impl CreateNotificationJob {
    pub fn new(
        kind: NotificationType,
        entity_type: NotificationEntity,
        entity_id: uuid::Uuid,
        actor_id: Option<uuid::Uuid>,
    ) -> Self {
        Self {
            id: uuid::Uuid::now_v7(),
            kind,
            entity_type,
            entity_id,
            actor_id,
        }
    }

    pub fn to_outbox(&self) -> Result<OutboxMessage, serde_json::Error> {
        Ok(OutboxMessage {
            topic: NOTIFICATION_CREATE,
            payload: serde_json::to_string(self)?,
        })
    }
}

/// Topic job gửi email cho người nhận của một thông báo (người nào bật email cho loại đó).
/// Worker chèn job này cùng transaction tạo thông báo.
pub const EMAIL_NOTIFICATION: &str = "email.notification";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotificationEmailJob {
    pub notification_id: uuid::Uuid,
}

impl NotificationEmailJob {
    pub fn to_outbox(&self) -> Result<OutboxMessage, serde_json::Error> {
        Ok(OutboxMessage {
            topic: EMAIL_NOTIFICATION,
            payload: serde_json::to_string(self)?,
        })
    }
}
