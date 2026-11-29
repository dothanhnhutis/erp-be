//! Phiếu mua hàng (`purchase_orders`) và các dòng (`purchase_order_lines`).
//!
//! - Trạng thái: DRAFT → CONFIRMED → PARTIALLY_RECEIVED → RECEIVED; DRAFT / CONFIRMED (chưa nhận
//!   dòng nào) → CANCELLED. Chỉ DRAFT sửa được dòng; PO nháp xoá thật được, đã xác nhận thì huỷ.
//! - Số tiền theo `currency` của phiếu; `total_amount_vnd` = quy đổi theo `exchange_rate`.
//! - Dòng lưu bản chụp đơn vị đặt mua (mã, tên, hệ số về đơn vị chính) lúc ghi: sửa quy đổi của
//!   hàng hoá sau này không làm đổi số liệu phiếu cũ.

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use crate::entities::currency::Currency;
use crate::{
    entities::{item::ItemRef, stock::StockDocStatus, vendor::VendorRef},
    errors::DomainError,
};

/// Trạng thái phiếu (khớp CHECK `chk_purchase_orders_status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PoStatus {
    /// Nháp: sửa được mọi thứ, xoá được.
    Draft,
    /// Đã duyệt, chờ nhận hàng.
    Confirmed,
    /// Đã nhận một phần (module nhập kho cập nhật).
    PartiallyReceived,
    /// Đã nhận đủ.
    Received,
    Cancelled,
}

impl PoStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PoStatus::Draft => "DRAFT",
            PoStatus::Confirmed => "CONFIRMED",
            PoStatus::PartiallyReceived => "PARTIALLY_RECEIVED",
            PoStatus::Received => "RECEIVED",
            PoStatus::Cancelled => "CANCELLED",
        }
    }

    /// Còn chờ nhận hàng: sửa được ngày giao dự kiến và ghi chú (dòng thì không).
    pub fn is_open(self) -> bool {
        matches!(self, PoStatus::Confirmed | PoStatus::PartiallyReceived)
    }
}

impl std::str::FromStr for PoStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "DRAFT" => Ok(PoStatus::Draft),
            "CONFIRMED" => Ok(PoStatus::Confirmed),
            "PARTIALLY_RECEIVED" => Ok(PoStatus::PartiallyReceived),
            "RECEIVED" => Ok(PoStatus::Received),
            "CANCELLED" => Ok(PoStatus::Cancelled),
            other => Err(DomainError::InvalidPoStatus(other.to_owned())),
        }
    }
}

/// Người tạo / duyệt / huỷ phiếu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRef {
    pub id: Uuid,
    pub username: Option<String>,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseOrderRecord {
    pub id: Uuid,
    /// Vd `PO2611-0001`.
    pub po_number: String,
    pub vendor: VendorRef,
    pub status: PoStatus,
    pub order_date: NaiveDate,
    pub expected_delivery_date: Option<NaiveDate>,
    pub currency: Currency,
    /// 1 `currency` = `exchange_rate` VND.
    pub exchange_rate: Decimal,
    /// Tổng thành tiền các dòng (chưa VAT).
    pub subtotal: Decimal,
    pub shipping_fee: Decimal,
    /// Tổng VAT các dòng.
    pub tax_amount: Decimal,
    pub discount_amount: Decimal,
    /// `subtotal + shipping_fee + tax_amount − discount_amount`.
    pub total_amount: Decimal,
    pub total_amount_vnd: Decimal,
    pub notes: Option<String>,
    pub created_by: UserRef,
    pub confirmed_by: Option<UserRef>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseOrderLineRecord {
    pub id: Uuid,
    pub po_id: Uuid,
    /// STT trong phiếu, không đánh lại khi xoá dòng.
    pub line_no: i32,
    pub item: ItemRef,
    /// Đơn vị đặt mua; mã / tên là bản chụp lúc ghi.
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    /// 1 đơn vị đặt mua = `conversion_factor` đơn vị chính (bản chụp lúc ghi).
    pub conversion_factor: Decimal,
    pub ordered_qty: Decimal,
    /// Theo đơn vị chính.
    pub ordered_qty_base: Decimal,
    /// Theo đơn vị đặt mua, theo `currency` của phiếu.
    pub unit_price: Decimal,
    /// Giá / đơn vị chính.
    pub unit_price_base: Decimal,
    pub vat_rate_pct: Decimal,
    pub line_amount: Decimal,
    pub line_vat_amount: Decimal,
    pub line_amount_with_vat: Decimal,
    /// Theo đơn vị chính (module nhập kho cập nhật).
    pub received_qty: Decimal,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Phiếu nhập kho có dòng trỏ vào PO (mọi trạng thái, kể cả nháp / đã huỷ).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoReceiptRef {
    pub id: Uuid,
    pub gr_number: String,
    pub status: StockDocStatus,
    pub received_at: DateTime<Utc>,
    pub posted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseOrderDetail {
    pub order: PurchaseOrderRecord,
    /// Theo `line_no`.
    pub lines: Vec<PurchaseOrderLineRecord>,
    /// Phiếu nhập của PO, theo thời điểm nhận rồi số phiếu.
    pub receipts: Vec<PoReceiptRef>,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn enums_round_trip_through_db_strings_and_json() {
        for s in [
            PoStatus::Draft,
            PoStatus::Confirmed,
            PoStatus::PartiallyReceived,
            PoStatus::Received,
            PoStatus::Cancelled,
        ] {
            assert_eq!(PoStatus::from_str(s.as_str()).unwrap(), s);
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert!(PoStatus::from_str("draft").is_err());
    }

    #[test]
    fn only_confirmed_and_partially_received_are_open() {
        assert!(!PoStatus::Draft.is_open());
        assert!(PoStatus::Confirmed.is_open());
        assert!(PoStatus::PartiallyReceived.is_open());
        assert!(!PoStatus::Received.is_open());
        assert!(!PoStatus::Cancelled.is_open());
    }
}
