//! Phiếu tồn đầu kỳ (`stock_openings`) + dòng (`stock_opening_lines`): khai số lượng và giá vốn
//! đang có trước khi chạy hệ thống (hoặc hàng thừa không thuộc lô nào).
//!
//! - Trạng thái: DRAFT → POSTED → CANCELLED. Nháp sửa / xoá được; đã ghi sổ chỉ huỷ được bằng
//!   bút toán đảo (hàng đã xuất / chuyển bớt thì không huỷ được).
//! - Ghi sổ: các dòng cùng mã lô gộp thành MỘT lô nằm ở nhiều vị trí; dòng không có mã lô →
//!   mỗi dòng một lô, mã do hệ thống cấp (`LOT{YYMM}-0001`). Bút toán `OPENING` đặt ở đầu ngày
//!   `opening_date` (giờ Việt Nam).
//! - Mã lô của phiếu đã huỷ được dùng lại: lô cũ (tồn 0, chỉ có bút toán của phiếu đã huỷ) nhận
//!   giá vốn / trạng thái / lô NCC mới — mã lô in trên hàng không bao giờ bị "chiếm" vì nhập sai.

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::entities::{
    item::ItemRef,
    purchase_order::UserRef,
    stock::{LotStatus, StockBinRef, StockDocStatus, VendorLotRef},
    warehouse::BinType,
};

/// Vị trí nhận được lô ở trạng thái QC này khi khai tồn đầu kỳ:
/// - chờ QC → chỉ vị trí tạm trữ (không lẫn với hàng đã duyệt);
/// - đã duyệt → bảo quản, hoặc tạm trữ (đã duyệt nhưng chưa cất hàng);
/// - không đạt → khu hàng trả về / loại bỏ;
/// - chờ kiểm nghiệm lại → không khai được (chỉ phát sinh từ lô đã duyệt trong hệ thống).
pub fn opening_bin_allowed(status: LotStatus, bin_type: BinType) -> bool {
    match status {
        LotStatus::Quarantine => bin_type == BinType::Temporary,
        LotStatus::Released => matches!(bin_type, BinType::Preservation | BinType::Temporary),
        LotStatus::Rejected => matches!(bin_type, BinType::Returns | BinType::Disposal),
        LotStatus::Retest => false,
    }
}

/// Lô đã tạo / gắn cho dòng lúc ghi sổ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotCodeRef {
    pub id: Uuid,
    pub lot_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockOpeningRecord {
    pub id: Uuid,
    /// Vd `OB2611-0001`.
    pub opening_number: String,
    /// Ngày chốt số liệu tồn.
    pub opening_date: NaiveDate,
    pub status: StockDocStatus,
    pub notes: Option<String>,
    pub line_count: u64,
    /// Tổng giá trị các dòng (VND).
    pub total_value_vnd: Decimal,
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
pub struct StockOpeningLineRecord {
    pub id: Uuid,
    pub opening_id: Uuid,
    /// STT trong phiếu, không đánh lại khi xoá dòng.
    pub line_no: i32,
    pub item: ItemRef,
    pub bin: StockBinRef,
    /// Đơn vị nhập; mã / tên / hệ số là bản chụp lúc ghi dòng.
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    /// Mã lô ghi trên dòng (mã đang dán trên hàng); `None` = hệ thống cấp khi ghi sổ.
    pub lot_code: Option<String>,
    pub vendor_lot: Option<VendorLotRef>,
    pub lot_status: LotStatus,
    /// Giá vốn / 1 đơn vị chính (VND).
    pub unit_cost_vnd: Decimal,
    /// `round(qty_base × unit_cost_vnd, 2)`.
    pub value_vnd: Decimal,
    /// Lô đã tạo / gắn lúc ghi sổ.
    pub lot: Option<LotCodeRef>,
    /// Số thùng (tạo thùng lúc ghi sổ).
    pub package_count: Option<i32>,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockOpeningDetail {
    pub opening: StockOpeningRecord,
    /// Theo `line_no`.
    pub lines: Vec<StockOpeningLineRecord>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bin_type_must_match_lot_status() {
        use BinType::*;
        use LotStatus::*;
        let allowed = |s| {
            [Temporary, Preservation, Disposal, Returns]
                .into_iter()
                .filter(|b| opening_bin_allowed(s, *b))
                .collect::<Vec<_>>()
        };
        assert_eq!(allowed(Quarantine), [Temporary]);
        assert_eq!(allowed(Released), [Temporary, Preservation]);
        assert_eq!(allowed(Rejected), [Disposal, Returns]);
        assert!(allowed(Retest).is_empty());
    }
}
