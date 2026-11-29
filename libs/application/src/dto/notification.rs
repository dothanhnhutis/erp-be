//! Thông báo trong app: hộp thư của chính user + tuỳ chọn email.

use chrono::{DateTime, Utc};
use domain::{
    entities::notification::{
        NotificationActor, NotificationEntity, NotificationRecord, NotificationType, Severity,
    },
    pagination::PageRequest,
    repositories::notification::NotificationFilter,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use super::pagination::page_request;

/// `GET /notifications?page=&page_size=&unread_only=&type=` — mới nhất trước.
#[derive(Debug, Deserialize, Validate)]
pub struct NotificationListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    pub unread_only: Option<bool>,
    #[serde(rename = "type")]
    pub kind: Option<NotificationType>,
}

impl NotificationListQuery {
    pub fn into_filter(self) -> (NotificationFilter, PageRequest) {
        (
            NotificationFilter {
                unread_only: self.unread_only.unwrap_or(false),
                kind: self.kind,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct NotificationActorResponse {
    pub id: Uuid,
    pub username: Option<String>,
}

impl From<NotificationActor> for NotificationActorResponse {
    fn from(a: NotificationActor) -> Self {
        Self {
            id: a.id,
            username: a.username,
        }
    }
}

/// Cũng là `data` của sự kiện SSE `notification`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct NotificationResponse {
    pub id: Uuid,
    #[serde(rename = "type")]
    pub kind: NotificationType,
    pub severity: Severity,
    pub title: String,
    pub body: String,
    /// Chứng từ để mở: `GOODS_RECEIPT` → `/goods-receipts/{entity_id}`...
    pub entity_type: Option<NotificationEntity>,
    pub entity_id: Option<Uuid>,
    /// Mã để hiển thị (số phiếu, mã lô), theo loại.
    pub data: serde_json::Value,
    /// `null` = hệ thống.
    pub created_by: Option<NotificationActorResponse>,
    pub created_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
}

impl From<NotificationRecord> for NotificationResponse {
    fn from(n: NotificationRecord) -> Self {
        Self {
            id: n.id,
            kind: n.kind,
            severity: n.severity,
            title: n.title,
            body: n.body,
            entity_type: n.entity.map(|(t, _)| t),
            entity_id: n.entity.map(|(_, id)| id),
            data: n.data,
            created_by: n.created_by.map(Into::into),
            created_at: n.created_at,
            read_at: n.read_at,
        }
    }
}

/// `GET /notifications/unread-count`; cũng là `data` của sự kiện SSE `unread_count`.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct UnreadCountResponse {
    pub count: u64,
}

/// `POST /notifications/read-all`.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct MarkAllReadResponse {
    /// Số thông báo vừa đánh dấu đọc.
    pub updated: u64,
}

/// Một loại thông báo mà user nhận được.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct NotificationPreferenceResponse {
    #[serde(rename = "type")]
    pub kind: NotificationType,
    pub label: &'static str,
    /// Trong app luôn bật; đây chỉ là email.
    pub email_enabled: bool,
    /// Giá trị khi user chưa tự chọn.
    pub email_default: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotificationPreferenceItem {
    #[serde(rename = "type")]
    pub kind: NotificationType,
    pub email_enabled: bool,
}

/// `PUT /notifications/preferences` `{"items": [{"type": "PO_CONFIRMED", "email_enabled": true}]}`
/// — chỉ các loại gửi lên bị đổi.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateNotificationPreferencesRequest {
    #[validate(length(min = 1, max = 50, message = "Cần từ 1 đến 50 loại thông báo"))]
    pub items: Vec<NotificationPreferenceItem>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn list_query_reads_type_and_unread_flag() {
        let q: NotificationListQuery = serde_json::from_value(
            json!({"unread_only": true, "type": "LOT_QC_PENDING", "page": 2}),
        )
        .unwrap();
        let (filter, page) = q.into_filter();
        assert!(filter.unread_only);
        assert_eq!(filter.kind, Some(NotificationType::LotQcPending));
        assert_eq!(page.page, 2);
        let q: NotificationListQuery = serde_json::from_value(json!({})).unwrap();
        assert!(!q.into_filter().0.unread_only);
    }

    #[test]
    fn response_uses_type_key_and_flat_entity() {
        let id = Uuid::now_v7();
        let at = Utc::now();
        let res = NotificationResponse::from(NotificationRecord {
            id,
            kind: NotificationType::PoConfirmed,
            severity: Severity::Info,
            title: "T".into(),
            body: "B".into(),
            entity: Some((NotificationEntity::PurchaseOrder, id)),
            data: json!({"po_number": "PO2611-0001"}),
            created_by: None,
            created_at: at,
            read_at: None,
        });
        let v = serde_json::to_value(&res).unwrap();
        assert_eq!(v["type"], "PO_CONFIRMED");
        assert_eq!(v["severity"], "INFO");
        assert_eq!(v["entity_type"], "PURCHASE_ORDER");
        assert_eq!(v["entity_id"], json!(id));
        assert_eq!(v["created_by"], serde_json::Value::Null);
    }

    #[test]
    fn preference_request_rejects_unknown_fields_and_types() {
        let ok: UpdateNotificationPreferencesRequest = serde_json::from_value(
            json!({"items": [{"type": "PO_CONFIRMED", "email_enabled": true}]}),
        )
        .unwrap();
        assert!(ok.validate().is_ok());
        assert!(
            serde_json::from_value::<UpdateNotificationPreferencesRequest>(
                json!({"items": [{"type": "PO_CONFIRMED", "email_enabled": true, "x": 1}]})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<UpdateNotificationPreferencesRequest>(
                json!({"items": [{"type": "NOPE", "email_enabled": true}]})
            )
            .is_err()
        );
        let empty: UpdateNotificationPreferencesRequest =
            serde_json::from_value(json!({"items": []})).unwrap();
        assert!(empty.validate().is_err());
    }
}
