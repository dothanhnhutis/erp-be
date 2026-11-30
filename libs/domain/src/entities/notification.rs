//! Thông báo trong app: loại (khớp CHECK `chk_notifications_type`), mức độ, chứng từ gắn kèm.
//!
//! Mỗi loại khai báo một chỗ trong [`NotificationType`]: quyền của người nhận, mức độ, email
//! mặc định. Thêm loại mới = thêm biến thể + nhánh ở các hàm dưới + CHECK trong migration.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{errors::DomainError, permissions::codes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NotificationType {
    /// Có lô vào QUARANTINE: một thông báo cho mỗi phiếu, liệt kê các lô.
    LotQcPending,
    /// PO vừa được xác nhận → kho chuẩn bị nhận hàng.
    PoConfirmed,
    /// QC duyệt lô → cất hàng sang vị trí bảo quản.
    LotReleased,
    /// QC loại lô → chuyển khu hàng trả về / loại bỏ, báo mua hàng.
    LotRejected,
    /// Phiếu kiểm kê đã đếm đủ mọi dòng → chờ ghi sổ.
    StockCountCounted,
}

impl NotificationType {
    pub const ALL: &'static [NotificationType] = &[
        NotificationType::LotQcPending,
        NotificationType::PoConfirmed,
        NotificationType::LotReleased,
        NotificationType::LotRejected,
        NotificationType::StockCountCounted,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            NotificationType::LotQcPending => "LOT_QC_PENDING",
            NotificationType::PoConfirmed => "PO_CONFIRMED",
            NotificationType::LotReleased => "LOT_RELEASED",
            NotificationType::LotRejected => "LOT_REJECTED",
            NotificationType::StockCountCounted => "STOCK_COUNT_COUNTED",
        }
    }

    /// Tên hiển thị ở trang tuỳ chọn thông báo.
    pub fn label(self) -> &'static str {
        match self {
            NotificationType::LotQcPending => "Lô chờ kiểm nghiệm (QC)",
            NotificationType::PoConfirmed => "Phiếu mua hàng đã xác nhận",
            NotificationType::LotReleased => "Lô đã được QC duyệt (cần cất hàng)",
            NotificationType::LotRejected => "Lô không đạt QC",
            NotificationType::StockCountCounted => "Phiếu kiểm kê đã đếm xong (chờ ghi sổ)",
        }
    }

    /// Người nhận = user ACTIVE có ÍT NHẤT MỘT quyền trong danh sách (trừ người thao tác).
    pub fn recipient_permissions(self) -> &'static [&'static str] {
        match self {
            NotificationType::LotQcPending => &[codes::LOT_QC],
            NotificationType::PoConfirmed => &[codes::GOODS_RECEIPT_CREATE],
            NotificationType::LotReleased => &[codes::STOCK_TRANSFER_CREATE],
            NotificationType::LotRejected => {
                &[codes::STOCK_TRANSFER_CREATE, codes::PURCHASE_ORDER_CREATE]
            }
            NotificationType::StockCountCounted => &[codes::STOCK_COUNT_POST],
        }
    }

    pub fn severity(self) -> Severity {
        match self {
            NotificationType::LotQcPending => Severity::Warning,
            NotificationType::PoConfirmed
            | NotificationType::LotReleased
            | NotificationType::StockCountCounted => Severity::Info,
            NotificationType::LotRejected => Severity::Warning,
        }
    }

    /// Gửi email khi người nhận chưa chọn bật / tắt cho loại này.
    pub fn email_by_default(self) -> bool {
        match self {
            NotificationType::LotQcPending | NotificationType::LotRejected => true,
            NotificationType::PoConfirmed
            | NotificationType::LotReleased
            | NotificationType::StockCountCounted => false,
        }
    }

    /// Người có quyền theo `has` có nhận loại này không.
    pub fn received_by(self, has: impl Fn(&str) -> bool) -> bool {
        self.recipient_permissions().iter().any(|code| has(code))
    }
}

impl std::str::FromStr for NotificationType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        NotificationType::ALL
            .iter()
            .copied()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidNotificationType(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "INFO",
            Severity::Warning => "WARNING",
            Severity::Critical => "CRITICAL",
        }
    }
}

impl std::str::FromStr for Severity {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "INFO" => Ok(Severity::Info),
            "WARNING" => Ok(Severity::Warning),
            "CRITICAL" => Ok(Severity::Critical),
            other => Err(DomainError::InvalidNotificationSeverity(other.to_owned())),
        }
    }
}

/// Loại chứng từ gắn với thông báo (khớp CHECK `chk_notifications_entity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NotificationEntity {
    Lot,
    GoodsReceipt,
    StockOpening,
    PurchaseOrder,
    StockCount,
}

impl NotificationEntity {
    pub fn as_str(self) -> &'static str {
        match self {
            NotificationEntity::Lot => "LOT",
            NotificationEntity::GoodsReceipt => "GOODS_RECEIPT",
            NotificationEntity::StockOpening => "STOCK_OPENING",
            NotificationEntity::PurchaseOrder => "PURCHASE_ORDER",
            NotificationEntity::StockCount => "STOCK_COUNT",
        }
    }

    /// Đường dẫn trang chứng từ trên erp-web (giống đường dẫn API), dùng cho link trong email.
    pub fn web_path(self, id: Uuid) -> String {
        let base = match self {
            NotificationEntity::Lot => "lots",
            NotificationEntity::GoodsReceipt => "goods-receipts",
            NotificationEntity::StockOpening => "stock-openings",
            NotificationEntity::PurchaseOrder => "purchase-orders",
            NotificationEntity::StockCount => "stock-counts",
        };
        format!("/{base}/{id}")
    }
}

impl std::str::FromStr for NotificationEntity {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "LOT" => Ok(NotificationEntity::Lot),
            "GOODS_RECEIPT" => Ok(NotificationEntity::GoodsReceipt),
            "STOCK_OPENING" => Ok(NotificationEntity::StockOpening),
            "PURCHASE_ORDER" => Ok(NotificationEntity::PurchaseOrder),
            "STOCK_COUNT" => Ok(NotificationEntity::StockCount),
            other => Err(DomainError::InvalidNotificationEntity(other.to_owned())),
        }
    }
}

/// Người thao tác gây ra thông báo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationActor {
    pub id: Uuid,
    pub username: Option<String>,
}

/// Một thông báo trong hộp thư của một người nhận.
#[derive(Debug, Clone, PartialEq)]
pub struct NotificationRecord {
    pub id: Uuid,
    pub kind: NotificationType,
    pub severity: Severity,
    pub title: String,
    pub body: String,
    pub entity: Option<(NotificationEntity, Uuid)>,
    /// JSON object: chỉ mã để hiển thị.
    pub data: serde_json::Value,
    /// `None` = hệ thống.
    pub created_by: Option<NotificationActor>,
    pub created_at: DateTime<Utc>,
    /// `None` = chưa đọc (với người đang xem).
    pub read_at: Option<DateTime<Utc>>,
}

/// Message trên kênh Redis `erp:notifications` (chỉ id, không có nội dung).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotificationEvent {
    /// Worker vừa tạo thông báo `id` (đã commit).
    Created { id: Uuid },
    /// User vừa đọc / đọc hết → các tab khác của người đó cập nhật số chưa đọc.
    Read { user_id: Uuid },
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn round_trips_through_db_strings_and_json() {
        for t in NotificationType::ALL {
            assert_eq!(NotificationType::from_str(t.as_str()).unwrap(), *t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
            assert!(!t.recipient_permissions().is_empty());
        }
        assert!(NotificationType::from_str("X").is_err());
        for s in [Severity::Info, Severity::Warning, Severity::Critical] {
            assert_eq!(Severity::from_str(s.as_str()).unwrap(), s);
        }
        for e in [
            NotificationEntity::Lot,
            NotificationEntity::GoodsReceipt,
            NotificationEntity::StockOpening,
            NotificationEntity::PurchaseOrder,
        ] {
            assert_eq!(NotificationEntity::from_str(e.as_str()).unwrap(), e);
        }
    }

    #[test]
    fn events_are_tagged_json() {
        let id = Uuid::now_v7();
        let created = serde_json::to_value(NotificationEvent::Created { id }).unwrap();
        assert_eq!(created, serde_json::json!({"kind": "created", "id": id}));
        let read: NotificationEvent =
            serde_json::from_value(serde_json::json!({"kind": "read", "user_id": id})).unwrap();
        assert_eq!(read, NotificationEvent::Read { user_id: id });
    }

    #[test]
    fn web_paths_follow_api_paths() {
        let id = Uuid::nil();
        assert_eq!(
            NotificationEntity::GoodsReceipt.web_path(id),
            format!("/goods-receipts/{id}")
        );
        assert!(NotificationType::LotQcPending.received_by(|c| c == codes::LOT_QC));
        assert!(!NotificationType::PoConfirmed.received_by(|c| c == codes::LOT_QC));
        // Loại lô: thủ kho (chuyển khu) hoặc mua hàng (báo NCC) đều nhận.
        assert!(NotificationType::LotRejected.received_by(|c| c == codes::PURCHASE_ORDER_CREATE));
        assert!(NotificationType::LotRejected.received_by(|c| c == codes::STOCK_TRANSFER_CREATE));
        assert!(!NotificationType::LotReleased.received_by(|c| c == codes::PURCHASE_ORDER_CREATE));
    }
}
