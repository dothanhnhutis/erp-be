//! Phiếu nhập kho (`goods_receipts`) + dòng (`goods_receipt_lines`): hàng về theo phiếu mua hàng
//! hoặc mua trực tiếp (tiểu ngạch, có thể không có NCC trong danh mục).
//!
//! - Trạng thái: DRAFT → POSTED → CANCELLED ([`StockDocStatus`]). Nháp sửa / xoá được; đã ghi
//!   sổ chỉ huỷ được bằng bút toán đảo, khi mọi lô của phiếu còn nguyên ở vị trí nhận.
//! - Ghi sổ: chi phí mua của phiếu phân bổ vào các dòng ([`allocate_extra_cost`]); mỗi dòng sinh
//!   MỘT lô (mã `LOT{YYMM}-0001`) mang giá vốn đích danh
//!   `(line_amount + allocated_cost) × exchange_rate / received_qty_base`; hàng cần QC → lô chờ
//!   QC, không cần → dùng được ngay ([`receipt_lot_status`]). Bút toán `RECEIPT` tại `received_at`.
//! - Phiếu theo PO: cộng số đã nhận vào dòng PO; PO sang PARTIALLY_RECEIVED / RECEIVED. Huỷ phiếu
//!   thì trừ lại và tính lại trạng thái PO.

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        item::ItemRef,
        purchase_order::UserRef,
        stock::{CoaFile, LotStatus, StockBinRef, StockDocStatus, VendorLotRef},
        stock_opening::opening_bin_allowed,
        vendor::VendorRef,
        warehouse::BinType,
    },
    errors::DomainError,
};

/// Nguồn phiếu nhập (khớp CHECK `chk_goods_receipts_source_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GrSourceType {
    /// Theo phiếu mua hàng: mọi dòng trỏ một dòng PO của cùng NCC, cùng loại tiền.
    PurchaseOrder,
    /// Mua trực tiếp / tiểu ngạch: ghi sổ cần số + ngày hoá đơn; không có NCC thì ghi tên người bán.
    Direct,
}

impl GrSourceType {
    pub const ALL: [GrSourceType; 2] = [GrSourceType::PurchaseOrder, GrSourceType::Direct];

    pub fn as_str(self) -> &'static str {
        match self {
            GrSourceType::PurchaseOrder => "PURCHASE_ORDER",
            GrSourceType::Direct => "DIRECT",
        }
    }
}

impl std::str::FromStr for GrSourceType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        GrSourceType::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidGrSourceType(s.to_owned()))
    }
}

/// Trạng thái lô mới sinh khi nhập: hàng cần QC chờ kiểm, không cần thì dùng được ngay.
pub fn receipt_lot_status(requires_qc: bool) -> LotStatus {
    if requires_qc {
        LotStatus::Quarantine
    } else {
        LotStatus::Released
    }
}

/// Vị trí nhận được hàng: cần QC → chỉ tạm trữ; không cần QC → bảo quản, hoặc tạm trữ (hàng
/// mới về nằm ở khu nhận, chờ cất). Cùng luật với tồn đầu kỳ theo trạng thái lô.
pub fn receipt_bin_allowed(requires_qc: bool, bin_type: BinType) -> bool {
    opening_bin_allowed(receipt_lot_status(requires_qc), bin_type)
}

/// Phân bổ chi phí mua `extra` của phiếu cho các dòng `(giá trị dòng, số lượng đơn vị chính)`:
/// theo giá trị; tổng giá trị bằng 0 (hàng tặng / mẫu) thì theo số lượng. Mỗi dòng làm tròn
/// XUỐNG 2 chữ số, phần lẻ dồn vào dòng cuối → tổng đúng bằng `extra`, không dòng nào âm.
pub fn allocate_extra_cost(extra: Decimal, lines: &[(Decimal, Decimal)]) -> Vec<Decimal> {
    let Some(last) = lines.len().checked_sub(1) else {
        return Vec::new();
    };
    let value_total: Decimal = lines.iter().map(|(value, _)| *value).sum();
    let by_value = value_total > Decimal::ZERO;
    let total = if by_value {
        value_total
    } else {
        lines.iter().map(|(_, qty)| *qty).sum()
    };
    if extra.is_zero() || total <= Decimal::ZERO {
        let mut out = vec![Decimal::ZERO; lines.len()];
        out[last] = extra;
        return out;
    }
    let mut out = Vec::with_capacity(lines.len());
    let mut given = Decimal::ZERO;
    for (value, qty) in &lines[..last] {
        let weight = if by_value { *value } else { *qty };
        // extra < 10^13, weight < 10^13 → tích vừa Decimal; phòng xa vẫn có nhánh chia trước.
        let share = extra
            .checked_mul(weight)
            .map(|p| p / total)
            .unwrap_or_else(|| extra * (weight / total))
            .round_dp_with_strategy(2, RoundingStrategy::ToZero);
        given += share;
        out.push(share);
    }
    out.push(extra - given);
    out
}

/// Phiếu nhập: phần đầu (danh sách, và phần trên của chi tiết).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoodsReceiptRecord {
    pub id: Uuid,
    /// Vd `GR2611-0001`.
    pub gr_number: String,
    pub source_type: GrSourceType,
    /// `None` = mua trực tiếp không có NCC trong danh mục (xem `seller_name`).
    pub vendor: Option<VendorRef>,
    pub seller_name: Option<String>,
    pub invoice_no: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    /// File hoá đơn (bucket private) — cùng dạng với file COA.
    pub invoice_file: Option<CoaFile>,
    /// Số phiếu giao hàng của bên bán.
    pub delivery_note_no: Option<String>,
    /// Lúc hàng về — thời điểm của bút toán nhập.
    pub received_at: DateTime<Utc>,
    /// Người lập phiếu / nhận hàng.
    pub received_by: UserRef,
    pub status: StockDocStatus,
    pub currency: Currency,
    /// 1 `currency` = `exchange_rate` VND.
    pub exchange_rate: Decimal,
    /// Chi phí mua (vận chuyển, bốc xếp...) theo `currency`, phân bổ vào giá vốn lúc ghi sổ.
    pub extra_cost: Decimal,
    pub extra_cost_notes: Option<String>,
    pub notes: Option<String>,
    pub line_count: u64,
    /// Tổng thành tiền các dòng, theo `currency`.
    pub goods_amount: Decimal,
    /// `round((goods_amount + extra_cost) × exchange_rate, 2)`.
    pub total_amount_vnd: Decimal,
    /// Số các PO có dòng trong phiếu, theo số phiếu.
    pub po_numbers: Vec<String>,
    pub posted_by: Option<UserRef>,
    pub posted_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Dòng PO mà dòng nhập trỏ vào (số liệu hiện tại của dòng PO).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoLineRef {
    pub id: Uuid,
    pub po_id: Uuid,
    pub po_number: String,
    pub line_no: i32,
    /// Theo đơn vị đặt mua (cũng là đơn vị nhận của dòng).
    pub ordered_qty: Decimal,
    pub ordered_qty_base: Decimal,
    /// Đã nhận (đơn vị chính), chỉ tính phiếu đã ghi sổ.
    pub received_qty_base: Decimal,
}

/// Lô sinh ra từ dòng lúc ghi sổ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedLot {
    pub id: Uuid,
    pub lot_code: String,
    pub status: LotStatus,
    /// Giá vốn / 1 đơn vị chính (VND), gồm chi phí mua phân bổ.
    pub unit_cost_vnd: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoodsReceiptLineRecord {
    pub id: Uuid,
    pub gr_id: Uuid,
    /// STT trong phiếu, không đánh lại khi xoá dòng.
    pub line_no: i32,
    pub po_line: Option<PoLineRef>,
    pub item: ItemRef,
    /// Hàng cần QC → lô chờ QC, phải nhận vào vị trí tạm trữ.
    pub requires_qc: bool,
    /// Đơn vị nhận; mã / tên / hệ số là bản chụp lúc ghi dòng (dòng theo PO: của dòng PO).
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    /// SL thực nhận khi kiểm lại (vào tồn / lô).
    pub received_qty: Decimal,
    pub received_qty_base: Decimal,
    /// SL theo hoá đơn (thành tiền, PO, hoá đơn NCC).
    pub invoice_qty: Decimal,
    pub invoice_qty_base: Decimal,
    pub bin: StockBinRef,
    pub vendor_lot: Option<VendorLotRef>,
    /// Giá theo đơn vị nhận, theo tiền của phiếu.
    pub unit_cost: Decimal,
    /// `round(invoice_qty × unit_cost, 2)`.
    pub line_amount: Decimal,
    /// Phần chi phí mua của phiếu (gán lúc ghi sổ).
    pub allocated_cost: Decimal,
    pub package_count: Option<i32>,
    pub lot: Option<ReceivedLot>,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoodsReceiptDetail {
    pub receipt: GoodsReceiptRecord,
    /// Theo `line_no`.
    pub lines: Vec<GoodsReceiptLineRecord>,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    #[test]
    fn source_type_round_trips() {
        for t in GrSourceType::ALL {
            assert_eq!(GrSourceType::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        assert!(GrSourceType::from_str("PO").is_err());
    }

    #[test]
    fn qc_items_go_to_temporary_bins_only() {
        use BinType::*;
        let allowed = |qc| {
            [Temporary, Preservation, Disposal, Returns]
                .into_iter()
                .filter(|b| receipt_bin_allowed(qc, *b))
                .collect::<Vec<_>>()
        };
        assert_eq!(allowed(true), [Temporary]);
        assert_eq!(allowed(false), [Temporary, Preservation]);
        assert_eq!(receipt_lot_status(true), LotStatus::Quarantine);
        assert_eq!(receipt_lot_status(false), LotStatus::Released);
    }

    #[test]
    fn extra_cost_follows_value_and_rounds_down_with_remainder_on_last_line() {
        // 100 chia 1 : 1 : 1 → 33.33, 33.33, 33.34.
        let lines = [(d("10"), d("1")), (d("10"), d("5")), (d("10"), d("9"))];
        assert_eq!(
            allocate_extra_cost(d("100"), &lines),
            [d("33.33"), d("33.33"), d("33.34")]
        );
        // Theo giá trị, không theo số lượng.
        let lines = [(d("300"), d("1")), (d("100"), d("100"))];
        assert_eq!(
            allocate_extra_cost(d("50"), &lines),
            [d("37.50"), d("12.50")]
        );
        // Dòng cuối nhỏ vẫn không âm.
        let lines = [(d("1"), d("1")), (d("1"), d("1")), (d("0.01"), d("1"))];
        let out = allocate_extra_cost(d("0.05"), &lines);
        assert_eq!(out.iter().copied().sum::<Decimal>(), d("0.05"));
        assert!(out.iter().all(|x| *x >= Decimal::ZERO), "{out:?}");
    }

    #[test]
    fn extra_cost_falls_back_to_quantity_and_handles_trivial_cases() {
        // Hàng tặng (giá trị 0) → theo số lượng.
        let lines = [(d("0"), d("3")), (d("0"), d("1"))];
        assert_eq!(allocate_extra_cost(d("8"), &lines), [d("6"), d("2")]);
        assert_eq!(allocate_extra_cost(d("0"), &lines), [d("0"), d("0")]);
        assert_eq!(
            allocate_extra_cost(d("7.5"), &[(d("9"), d("1"))]),
            [d("7.5")]
        );
        assert!(allocate_extra_cost(d("5"), &[]).is_empty());
        // Số lớn: 10^13 − 0.01 chia 500 dòng.
        let extra = d("9999999999999.99");
        let lines = vec![(d("9999999999999.99"), d("1")); 500];
        let out = allocate_extra_cost(extra, &lines);
        assert_eq!(out.iter().copied().sum::<Decimal>(), extra);
    }
}
