//! Phiếu chuyển kho (`stock_transfers`) + dòng (`stock_transfer_lines`): đổi vị trí của lô, KHÔNG
//! đổi lượng và giá vốn.
//!
//! - Trạng thái: DRAFT → POSTED → CANCELLED. Nháp sửa / xoá được; đã ghi sổ chỉ huỷ được bằng
//!   bút toán đảo (hàng ở vị trí đến đã xuất / chuyển tiếp thì không huỷ được).
//! - Mỗi dòng đẻ hai bút toán cùng giá vốn: `TRANSFER_OUT` (âm, vị trí đi) + `TRANSFER_IN`
//!   (dương, vị trí đến). Chuyển giữa hai kho cũng dùng phiếu này.
//! - Vị trí đến phải hợp trạng thái QC của lô lúc ghi sổ
//!   ([`transfer_bin_allowed`](crate::entities::stock::transfer_bin_allowed)) — đóng luồng QC:
//!   lô đã duyệt ở tạm trữ → bảo quản; lô không đạt → hàng trả về / loại bỏ.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::entities::{
    item::ItemRef,
    purchase_order::UserRef,
    stock::{LotSummary, StockBinRef, StockDocStatus},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockTransferRecord {
    pub id: Uuid,
    /// Vd `ST2611-0001`.
    pub transfer_number: String,
    /// Thời điểm nghiệp vụ của các bút toán.
    pub transferred_at: DateTime<Utc>,
    pub reason: Option<String>,
    pub notes: Option<String>,
    pub status: StockDocStatus,
    pub line_count: u64,
    pub created_by: UserRef,
    pub posted_by: Option<UserRef>,
    pub posted_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockTransferLineRecord {
    pub id: Uuid,
    pub transfer_id: Uuid,
    /// STT trong phiếu, không đánh lại khi xoá dòng.
    pub line_no: i32,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub from_bin: StockBinRef,
    pub to_bin: StockBinRef,
    /// Đơn vị chuyển; mã / tên / hệ số là bản chụp lúc ghi dòng.
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockTransferDetail {
    pub transfer: StockTransferRecord,
    /// Theo `line_no`.
    pub lines: Vec<StockTransferLineRecord>,
}
