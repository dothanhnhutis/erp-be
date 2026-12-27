use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{errors::DomainError, permissions::codes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NotificationType {
    LotQcPending,
    PoConfirmed,
    LotReleased,
    LotRejected,
    StockCountCounted,
    InventoryPeriodReopened,
    StockAlertDigest,
    BomPendingApproval,
    ProductionOrderReleased,
    ProductionShortage,
    VendorInvoiceVariance,
    LotRetestDue,
    VendorPaymentPendingApproval,
    VendorInvoiceDueDigest,
    CustomerReceiptPendingApproval,
    DeliveryProblem,
    QualityPendingReview,
}

impl NotificationType {
    pub const ALL: &'static [NotificationType] = &[
        NotificationType::LotQcPending,
        NotificationType::PoConfirmed,
        NotificationType::LotReleased,
        NotificationType::LotRejected,
        NotificationType::StockCountCounted,
        NotificationType::InventoryPeriodReopened,
        NotificationType::StockAlertDigest,
        NotificationType::BomPendingApproval,
        NotificationType::ProductionOrderReleased,
        NotificationType::ProductionShortage,
        NotificationType::VendorInvoiceVariance,
        NotificationType::LotRetestDue,
        NotificationType::VendorPaymentPendingApproval,
        NotificationType::VendorInvoiceDueDigest,
        NotificationType::CustomerReceiptPendingApproval,
        NotificationType::DeliveryProblem,
        NotificationType::QualityPendingReview,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            NotificationType::LotQcPending => "LOT_QC_PENDING",
            NotificationType::PoConfirmed => "PO_CONFIRMED",
            NotificationType::LotReleased => "LOT_RELEASED",
            NotificationType::LotRejected => "LOT_REJECTED",
            NotificationType::StockCountCounted => "STOCK_COUNT_COUNTED",
            NotificationType::InventoryPeriodReopened => "INVENTORY_PERIOD_REOPENED",
            NotificationType::StockAlertDigest => "STOCK_ALERT_DIGEST",
            NotificationType::BomPendingApproval => "BOM_PENDING_APPROVAL",
            NotificationType::ProductionOrderReleased => "PRODUCTION_ORDER_RELEASED",
            NotificationType::ProductionShortage => "PRODUCTION_SHORTAGE",
            NotificationType::VendorInvoiceVariance => "VENDOR_INVOICE_VARIANCE",
            NotificationType::LotRetestDue => "LOT_RETEST_DUE",
            NotificationType::VendorPaymentPendingApproval => "VENDOR_PAYMENT_PENDING_APPROVAL",
            NotificationType::VendorInvoiceDueDigest => "VENDOR_INVOICE_DUE_DIGEST",
            NotificationType::CustomerReceiptPendingApproval => "CUSTOMER_RECEIPT_PENDING_APPROVAL",
            NotificationType::DeliveryProblem => "DELIVERY_PROBLEM",
            NotificationType::QualityPendingReview => "QUALITY_PENDING_REVIEW",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            NotificationType::LotQcPending => "Lô chờ kiểm nghiệm (QC)",
            NotificationType::PoConfirmed => "Phiếu mua hàng đã xác nhận",
            NotificationType::LotReleased => "Lô đã được QC duyệt (cần cất hàng)",
            NotificationType::LotRejected => "Lô không đạt QC",
            NotificationType::StockCountCounted => "Phiếu kiểm kê đã đếm xong (chờ ghi sổ)",
            NotificationType::InventoryPeriodReopened => "Kỳ kho đã khoá được mở lại",
            NotificationType::StockAlertDigest => {
                "Cảnh báo kho hằng ngày (hết hạn, kiểm lại, tồn tối thiểu)"
            }
            NotificationType::BomPendingApproval => "Công thức (BOM) chờ duyệt",
            NotificationType::ProductionOrderReleased => {
                "Lệnh sản xuất đã phát (chuẩn bị nguyên vật liệu)"
            }
            NotificationType::ProductionShortage => "Lệnh sản xuất thiếu nguyên vật liệu",
            NotificationType::VendorInvoiceVariance => {
                "Hoá đơn NCC lệch so với phiếu nhập (chờ duyệt)"
            }
            NotificationType::LotRetestDue => "Lô chờ kiểm nghiệm lại (tới ngày kiểm lại)",
            NotificationType::VendorPaymentPendingApproval => "Phiếu chi NCC chờ duyệt",
            NotificationType::VendorInvoiceDueDigest => {
                "Hoá đơn NCC quá hạn / sắp đến hạn hằng ngày"
            }
            NotificationType::CustomerReceiptPendingApproval => "Phiếu thu khách hàng chờ duyệt",
            NotificationType::DeliveryProblem => "Khách báo có vấn đề khi nhận hàng",
            NotificationType::QualityPendingReview => "Hồ sơ chất lượng chờ duyệt",
        }
    }

    pub fn recipient_permissions(self) -> &'static [&'static str] {
        match self {
            NotificationType::LotQcPending => &[codes::LOT_QC],
            NotificationType::PoConfirmed => &[codes::GOODS_RECEIPT_CREATE],
            NotificationType::LotReleased => &[codes::STOCK_TRANSFER_CREATE],
            NotificationType::LotRejected => {
                &[codes::STOCK_TRANSFER_CREATE, codes::PURCHASE_ORDER_CREATE]
            }
            NotificationType::StockCountCounted => &[codes::STOCK_COUNT_POST],
            NotificationType::InventoryPeriodReopened => &[codes::INVENTORY_PERIOD_CLOSE],
            NotificationType::StockAlertDigest => &[codes::STOCK_ALERT_RECEIVE],
            NotificationType::BomPendingApproval => &[codes::BOM_APPROVE],
            NotificationType::ProductionOrderReleased => &[codes::STOCK_ISSUE_CREATE],
            NotificationType::ProductionShortage => &[codes::PURCHASE_ORDER_CREATE],
            NotificationType::VendorInvoiceVariance => &[codes::VENDOR_INVOICE_APPROVE],
            NotificationType::LotRetestDue => &[codes::LOT_QC, codes::STOCK_ISSUE_CREATE],
            NotificationType::VendorPaymentPendingApproval => &[codes::VENDOR_PAYMENT_APPROVE],
            NotificationType::VendorInvoiceDueDigest => &[codes::VENDOR_PAYMENT_VIEW],
            NotificationType::CustomerReceiptPendingApproval => &[codes::CUSTOMER_RECEIPT_APPROVE],
            NotificationType::DeliveryProblem => &[codes::SALES_ORDER_VIEW],
            NotificationType::QualityPendingReview => &[codes::LOT_QC],
        }
    }

    pub fn severity(self) -> Severity {
        match self {
            NotificationType::LotQcPending | NotificationType::LotRetestDue => Severity::Warning,
            NotificationType::PoConfirmed
            | NotificationType::LotReleased
            | NotificationType::StockCountCounted
            | NotificationType::BomPendingApproval
            | NotificationType::QualityPendingReview
            | NotificationType::VendorPaymentPendingApproval
            | NotificationType::CustomerReceiptPendingApproval
            | NotificationType::ProductionOrderReleased => Severity::Info,
            NotificationType::LotRejected
            | NotificationType::InventoryPeriodReopened
            | NotificationType::StockAlertDigest
            | NotificationType::ProductionShortage
            | NotificationType::VendorInvoiceVariance
            | NotificationType::DeliveryProblem
            | NotificationType::VendorInvoiceDueDigest => Severity::Warning,
        }
    }

    pub fn email_by_default(self) -> bool {
        match self {
            NotificationType::LotQcPending
            | NotificationType::LotRetestDue
            | NotificationType::LotRejected
            | NotificationType::InventoryPeriodReopened
            | NotificationType::StockAlertDigest
            | NotificationType::BomPendingApproval
            | NotificationType::ProductionShortage
            | NotificationType::VendorInvoiceVariance
            | NotificationType::VendorPaymentPendingApproval
            | NotificationType::CustomerReceiptPendingApproval
            | NotificationType::DeliveryProblem
            | NotificationType::QualityPendingReview
            | NotificationType::VendorInvoiceDueDigest => true,
            NotificationType::PoConfirmed
            | NotificationType::LotReleased
            | NotificationType::StockCountCounted
            | NotificationType::ProductionOrderReleased => false,
        }
    }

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NotificationEntity {
    Lot,
    GoodsReceipt,
    StockOpening,
    PurchaseOrder,
    StockCount,
    InventoryPeriod,
    StockAlert,
    Bom,
    ProductionOrder,
    VendorInvoice,
    VendorPayment,
    Payable,
    CustomerReceipt,
    StockIssue,
    ItemSpec,
    LotTestReport,
    BatchRecord,
    Deviation,
    Complaint,
    ControlledDocument,
    InternalAudit,
    Training,
}

impl NotificationEntity {
    pub fn as_str(self) -> &'static str {
        match self {
            NotificationEntity::Lot => "LOT",
            NotificationEntity::GoodsReceipt => "GOODS_RECEIPT",
            NotificationEntity::StockOpening => "STOCK_OPENING",
            NotificationEntity::PurchaseOrder => "PURCHASE_ORDER",
            NotificationEntity::StockCount => "STOCK_COUNT",
            NotificationEntity::InventoryPeriod => "INVENTORY_PERIOD",
            NotificationEntity::StockAlert => "STOCK_ALERT",
            NotificationEntity::Bom => "BOM",
            NotificationEntity::ProductionOrder => "PRODUCTION_ORDER",
            NotificationEntity::VendorInvoice => "VENDOR_INVOICE",
            NotificationEntity::VendorPayment => "VENDOR_PAYMENT",
            NotificationEntity::Payable => "PAYABLE",
            NotificationEntity::CustomerReceipt => "CUSTOMER_RECEIPT",
            NotificationEntity::StockIssue => "STOCK_ISSUE",
            NotificationEntity::ItemSpec => "ITEM_SPEC",
            NotificationEntity::LotTestReport => "LOT_TEST_REPORT",
            NotificationEntity::BatchRecord => "BATCH_RECORD",
            NotificationEntity::Deviation => "DEVIATION",
            NotificationEntity::Complaint => "COMPLAINT",
            NotificationEntity::ControlledDocument => "CONTROLLED_DOCUMENT",
            NotificationEntity::InternalAudit => "INTERNAL_AUDIT",
            NotificationEntity::Training => "TRAINING",
        }
    }

    pub fn web_path(self, id: Uuid) -> String {
        let base = match self {
            NotificationEntity::InventoryPeriod => return "/inventory-periods".to_owned(),
            NotificationEntity::StockAlert => return "/stock/alerts".to_owned(),
            NotificationEntity::Payable => return "/payables".to_owned(),
            NotificationEntity::Lot => "lots",
            NotificationEntity::GoodsReceipt => "goods-receipts",
            NotificationEntity::StockOpening => "stock-openings",
            NotificationEntity::PurchaseOrder => "purchase-orders",
            NotificationEntity::StockCount => "stock-counts",
            NotificationEntity::Bom => "boms",
            NotificationEntity::ProductionOrder => "production-orders",
            NotificationEntity::VendorInvoice => "vendor-invoices",
            NotificationEntity::VendorPayment => "vendor-payments",
            NotificationEntity::CustomerReceipt => "customer-receipts",
            NotificationEntity::StockIssue => "stock-issues",
            NotificationEntity::ItemSpec => "item-specs",
            NotificationEntity::LotTestReport => "test-reports",
            NotificationEntity::BatchRecord => "batch-records",
            NotificationEntity::Deviation => "deviations",
            NotificationEntity::Complaint => "complaints",
            NotificationEntity::ControlledDocument => "documents",
            NotificationEntity::InternalAudit => "internal-audits",
            NotificationEntity::Training => "trainings",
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
            "INVENTORY_PERIOD" => Ok(NotificationEntity::InventoryPeriod),
            "STOCK_ALERT" => Ok(NotificationEntity::StockAlert),
            "BOM" => Ok(NotificationEntity::Bom),
            "PRODUCTION_ORDER" => Ok(NotificationEntity::ProductionOrder),
            "VENDOR_INVOICE" => Ok(NotificationEntity::VendorInvoice),
            "VENDOR_PAYMENT" => Ok(NotificationEntity::VendorPayment),
            "PAYABLE" => Ok(NotificationEntity::Payable),
            "CUSTOMER_RECEIPT" => Ok(NotificationEntity::CustomerReceipt),
            "STOCK_ISSUE" => Ok(NotificationEntity::StockIssue),
            "ITEM_SPEC" => Ok(NotificationEntity::ItemSpec),
            "LOT_TEST_REPORT" => Ok(NotificationEntity::LotTestReport),
            "BATCH_RECORD" => Ok(NotificationEntity::BatchRecord),
            "DEVIATION" => Ok(NotificationEntity::Deviation),
            "COMPLAINT" => Ok(NotificationEntity::Complaint),
            "CONTROLLED_DOCUMENT" => Ok(NotificationEntity::ControlledDocument),
            "INTERNAL_AUDIT" => Ok(NotificationEntity::InternalAudit),
            "TRAINING" => Ok(NotificationEntity::Training),
            other => Err(DomainError::InvalidNotificationEntity(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationActor {
    pub id: Uuid,
    pub username: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NotificationRecord {
    pub id: Uuid,
    pub kind: NotificationType,
    pub severity: Severity,
    pub title: String,
    pub body: String,
    pub entity: Option<(NotificationEntity, Uuid)>,
    pub data: serde_json::Value,
    pub created_by: Option<NotificationActor>,
    pub created_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotificationEvent {
    Created { id: Uuid },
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
            NotificationEntity::StockCount,
            NotificationEntity::InventoryPeriod,
            NotificationEntity::StockAlert,
            NotificationEntity::Bom,
            NotificationEntity::ProductionOrder,
            NotificationEntity::VendorInvoice,
            NotificationEntity::VendorPayment,
            NotificationEntity::Payable,
            NotificationEntity::CustomerReceipt,
            NotificationEntity::StockIssue,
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
        assert_eq!(
            NotificationEntity::InventoryPeriod.web_path(id),
            "/inventory-periods"
        );
        assert_eq!(NotificationEntity::StockAlert.web_path(id), "/stock/alerts");
        assert_eq!(NotificationEntity::Payable.web_path(id), "/payables");
        assert_eq!(
            NotificationEntity::VendorPayment.web_path(id),
            format!("/vendor-payments/{id}")
        );
        assert!(
            NotificationType::VendorPaymentPendingApproval
                .received_by(|c| c == codes::VENDOR_PAYMENT_APPROVE)
        );
        assert!(
            NotificationType::VendorInvoiceDueDigest
                .received_by(|c| c == codes::VENDOR_PAYMENT_VIEW)
        );
        assert_eq!(
            NotificationEntity::CustomerReceipt.web_path(id),
            format!("/customer-receipts/{id}")
        );
        assert!(
            NotificationType::CustomerReceiptPendingApproval
                .received_by(|c| c == codes::CUSTOMER_RECEIPT_APPROVE)
        );
        assert_eq!(
            NotificationEntity::StockIssue.web_path(id),
            format!("/stock-issues/{id}")
        );
        assert!(NotificationType::DeliveryProblem.received_by(|c| c == codes::SALES_ORDER_VIEW));
        assert_eq!(
            NotificationEntity::ProductionOrder.web_path(id),
            format!("/production-orders/{id}")
        );
        assert!(NotificationType::BomPendingApproval.received_by(|c| c == codes::BOM_APPROVE));
        assert!(
            NotificationType::ProductionShortage.received_by(|c| c == codes::PURCHASE_ORDER_CREATE)
        );
        assert!(
            NotificationType::StockAlertDigest.received_by(|c| c == codes::STOCK_ALERT_RECEIVE)
        );
        assert!(NotificationType::LotQcPending.received_by(|c| c == codes::LOT_QC));
        assert!(!NotificationType::PoConfirmed.received_by(|c| c == codes::LOT_QC));
        assert!(NotificationType::LotRejected.received_by(|c| c == codes::PURCHASE_ORDER_CREATE));
        assert!(NotificationType::LotRejected.received_by(|c| c == codes::STOCK_TRANSFER_CREATE));
        assert!(!NotificationType::LotReleased.received_by(|c| c == codes::PURCHASE_ORDER_CREATE));
    }
}
