//! Phiếu xuất kho (`stock_issues`) + dòng (`stock_issue_lines`): trừ tồn của lô tại một vị trí.
//!
//! - Trạng thái: DRAFT → POSTED → CANCELLED. Nháp sửa / xoá được; đã ghi sổ chỉ huỷ được bằng
//!   bút toán đảo (hàng về lại đúng lô + vị trí).
//! - Loại phiếu quyết định loại bút toán và lô nào được xuất ([`IssueType`]).
//! - Mỗi dòng là một (lô, vị trí). Dòng gửi lên chỉ có hàng + số lượng (hàng không quản lý theo
//!   lô) được tách thành nhiều dòng theo FEFO ([`plan_pick`]): hạn dùng sớm nhất, rồi ngày nhận.

use chrono::{DateTime, Utc};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemRef,
        production::ProductionOrderRef,
        purchase_order::UserRef,
        stock::{LotStatus, LotSummary, MovementType, StockBinRef, StockDocStatus},
        vendor::VendorRef,
        warehouse::BinType,
    },
    errors::DomainError,
};

/// Số chữ số thập phân của số lượng trên dòng chứng từ (`qty NUMERIC(15, 3)`).
pub const LINE_QTY_SCALE: u32 = 3;

/// Loại phiếu xuất (khớp CHECK `chk_stock_issues_issue_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IssueType {
    /// Xuất nguyên vật liệu cho lệnh sản xuất.
    Production,
    /// Lấy mẫu kiểm nghiệm.
    QcSample,
    Sale,
    /// Trả hàng nhà cung cấp.
    ReturnVendor,
    /// Huỷ hàng.
    Scrap,
}

impl IssueType {
    pub const ALL: [IssueType; 5] = [
        IssueType::Production,
        IssueType::QcSample,
        IssueType::Sale,
        IssueType::ReturnVendor,
        IssueType::Scrap,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            IssueType::Production => "PRODUCTION",
            IssueType::QcSample => "QC_SAMPLE",
            IssueType::Sale => "SALE",
            IssueType::ReturnVendor => "RETURN_VENDOR",
            IssueType::Scrap => "SCRAP",
        }
    }

    /// Loại bút toán khi ghi sổ.
    pub fn movement_type(self) -> MovementType {
        match self {
            IssueType::Production | IssueType::QcSample | IssueType::Sale => MovementType::Issue,
            IssueType::ReturnVendor => MovementType::ReturnOut,
            IssueType::Scrap => MovementType::Scrap,
        }
    }

    /// Trạng thái QC của lô được xuất: sản xuất / bán chỉ lô đã duyệt; mẫu QC lấy được cả lô
    /// chờ QC; trả NCC / huỷ hàng mọi trạng thái.
    pub fn allows_status(self, status: LotStatus) -> bool {
        match self {
            IssueType::Production | IssueType::Sale => status == LotStatus::Released,
            IssueType::QcSample => status != LotStatus::Rejected,
            IssueType::ReturnVendor | IssueType::Scrap => true,
        }
    }

    /// Loại vị trí bắt buộc của dòng: sản xuất / bán chỉ lấy hàng ở vị trí bảo quản.
    pub fn required_bin_type(self) -> Option<BinType> {
        match self {
            IssueType::Production | IssueType::Sale => Some(BinType::Preservation),
            IssueType::QcSample | IssueType::ReturnVendor | IssueType::Scrap => None,
        }
    }

    /// Không xuất lô đã hết hạn tại ngày xuất (sản xuất / bán).
    pub fn rejects_expired(self) -> bool {
        matches!(self, IssueType::Production | IssueType::Sale)
    }

    /// Không xuất lô đã duyệt mà tới ngày kiểm lại tại ngày xuất (sản xuất / bán), kể cả khi
    /// worker chưa kịp chuyển lô sang chờ kiểm nghiệm lại.
    pub fn rejects_retest_due(self) -> bool {
        matches!(self, IssueType::Production | IssueType::Sale)
    }
}

impl std::str::FromStr for IssueType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        IssueType::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidIssueType(s.to_owned()))
    }
}

// ---------------------------------------------------------------- chọn lô (FEFO)

/// Số lượng ghi trên một dòng tách ra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieceQty {
    /// Theo đơn vị của yêu cầu.
    Requested(Decimal),
    /// Theo đơn vị chính (phần lấy từ lô không chia chẵn cho đơn vị của yêu cầu).
    Base(Decimal),
}

/// Phần lấy từ một ứng viên (lô, vị trí).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PickPiece {
    /// Vị trí của ứng viên trong danh sách truyền vào.
    pub index: usize,
    pub qty_base: Decimal,
    pub qty: PieceQty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickPlan {
    pub pieces: Vec<PickPiece>,
    /// Lượng còn thiếu (đơn vị chính); 0 = đủ.
    pub short_base: Decimal,
    /// Có phần không ghi được thành dòng (lẻ quá 3 chữ số thập phân ở cả hai đơn vị).
    pub unsplittable: bool,
}

/// Tách `qty` (đơn vị có hệ số `factor` về đơn vị chính) theo thứ tự ứng viên có tồn
/// `available` (đơn vị chính, đã xếp FEFO).
///
/// - Lấy hết lô trước rồi mới sang lô sau; phần lấy từ lô không phải lô cuối được làm tròn
///   xuống 3 chữ số thập phân (vừa cột số lượng của dòng).
/// - Một lô đủ cả → một dòng đúng số lượng + đơn vị của yêu cầu. Tách nhiều lô → mỗi dòng theo
///   đơn vị của yêu cầu nếu chia chẵn, không thì theo đơn vị chính.
pub fn plan_pick(qty: Decimal, factor: Decimal, available: &[Decimal]) -> PickPlan {
    let needed = qty * factor;
    let mut remaining = needed;
    let mut takes: Vec<(usize, Decimal)> = Vec::new();
    for (index, avail) in available.iter().enumerate() {
        if remaining <= Decimal::ZERO {
            break;
        }
        let take = if *avail >= remaining {
            remaining
        } else {
            avail.round_dp_with_strategy(LINE_QTY_SCALE, RoundingStrategy::ToZero)
        };
        if take > Decimal::ZERO {
            takes.push((index, take));
            remaining -= take;
        }
    }
    let short_base = remaining.max(Decimal::ZERO).normalize();
    if let [(index, take)] = takes.as_slice()
        && short_base.is_zero()
    {
        return PickPlan {
            pieces: vec![PickPiece {
                index: *index,
                qty_base: *take,
                qty: PieceQty::Requested(qty.normalize()),
            }],
            short_base,
            unsplittable: false,
        };
    }
    let mut unsplittable = false;
    let pieces = takes
        .into_iter()
        .map(|(index, take)| {
            let in_requested = (take / factor).round_dp(LINE_QTY_SCALE);
            let qty = if in_requested > Decimal::ZERO && in_requested * factor == take {
                PieceQty::Requested(in_requested.normalize())
            } else {
                let base = take.normalize();
                unsplittable |= base.scale() > LINE_QTY_SCALE;
                PieceQty::Base(base)
            };
            PickPiece {
                index,
                qty_base: take,
                qty,
            }
        })
        .collect();
    PickPlan {
        pieces,
        short_base,
        unsplittable,
    }
}

// ---------------------------------------------------------------- bản ghi

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockIssueRecord {
    pub id: Uuid,
    /// Vd `GI2612-0001`.
    pub issue_number: String,
    pub issue_type: IssueType,
    /// Lệnh sản xuất (bắt buộc với xuất sản xuất, chỉ có ở loại này).
    pub production_order: Option<ProductionOrderRef>,
    /// NCC nhận hàng trả.
    pub vendor: Option<VendorRef>,
    /// Bên nhận ngoài danh mục (người bán tiểu ngạch, khách hàng).
    pub counterparty: Option<String>,
    /// Thời điểm nghiệp vụ của các bút toán.
    pub issued_at: DateTime<Utc>,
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
pub struct StockIssueLineRecord {
    pub id: Uuid,
    pub issue_id: Uuid,
    /// STT trong phiếu, không đánh lại khi xoá dòng.
    pub line_no: i32,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub bin: StockBinRef,
    /// Đơn vị xuất; mã / tên / hệ số là bản chụp lúc ghi dòng.
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    /// Số ghi sổ: SL kho lập, hoặc số cân thực tế khi đã cân.
    pub qty: Decimal,
    pub qty_base: Decimal,
    /// SL kho lập (theo công thức), cùng đơn vị với `qty`.
    pub planned_qty: Decimal,
    /// Dòng định mức của lệnh sản xuất (xuất sản xuất).
    pub material_id: Option<Uuid>,
    /// Người nhập số cân thực tế; kho sửa dòng thì phải cân lại.
    pub weighed_by: Option<UserRef>,
    pub weighed_at: Option<DateTime<Utc>>,
    /// Người xác nhận cân (khác người cân); cân lại / sửa dòng thì phải xác nhận lại.
    pub verified_by: Option<UserRef>,
    pub verified_at: Option<DateTime<Utc>>,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockIssueDetail {
    pub issue: StockIssueRecord,
    /// Theo `line_no`.
    pub lines: Vec<StockIssueLineRecord>,
}

/// Một (lô, vị trí) được gợi ý cho dòng xuất.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickedLot {
    pub lot: LotSummary,
    pub bin: StockBinRef,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub qty: Decimal,
    pub qty_base: Decimal,
    /// Tồn hiện có tại (lô, vị trí).
    pub available_qty_base: Decimal,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    #[test]
    fn issue_type_rules() {
        assert_eq!(
            IssueType::ReturnVendor.movement_type(),
            MovementType::ReturnOut
        );
        assert_eq!(IssueType::Scrap.movement_type(), MovementType::Scrap);
        assert_eq!(IssueType::QcSample.movement_type(), MovementType::Issue);
        assert!(!IssueType::Production.allows_status(LotStatus::Quarantine));
        assert!(IssueType::QcSample.allows_status(LotStatus::Quarantine));
        assert!(!IssueType::QcSample.allows_status(LotStatus::Rejected));
        assert!(IssueType::Scrap.allows_status(LotStatus::Rejected));
        assert_eq!(
            IssueType::Sale.required_bin_type(),
            Some(BinType::Preservation)
        );
        assert_eq!(IssueType::ReturnVendor.required_bin_type(), None);
        assert!(IssueType::Production.rejects_expired());
        assert!(!IssueType::Scrap.rejects_expired());
        assert!(IssueType::Sale.rejects_retest_due());
        assert!(!IssueType::QcSample.rejects_retest_due());
        assert!(!IssueType::Production.allows_status(LotStatus::Retest));
        assert!(IssueType::QcSample.allows_status(LotStatus::Retest));
        assert!(IssueType::ReturnVendor.allows_status(LotStatus::Retest));
        for t in IssueType::ALL {
            assert_eq!(t.as_str().parse::<IssueType>().unwrap(), t);
        }
        assert!("BOX".parse::<IssueType>().is_err());
    }

    #[test]
    fn one_lot_enough_keeps_requested_unit() {
        let plan = plan_pick(d("2"), d("24"), &[d("100"), d("50")]);
        assert_eq!(plan.short_base, Decimal::ZERO);
        assert!(!plan.unsplittable);
        assert_eq!(
            plan.pieces,
            [PickPiece {
                index: 0,
                qty_base: d("48"),
                qty: PieceQty::Requested(d("2")),
            }]
        );
    }

    #[test]
    fn splits_in_fefo_order_and_falls_back_to_base_unit() {
        // 2 thùng × 24 = 48 cái: lô đầu 30 (1,25 thùng), lô sau 18 (0,75 thùng).
        let plan = plan_pick(d("2"), d("24"), &[d("30"), d("100")]);
        assert_eq!(plan.short_base, Decimal::ZERO);
        let qtys: Vec<_> = plan.pieces.iter().map(|p| (p.index, p.qty)).collect();
        assert_eq!(
            qtys,
            [
                (0, PieceQty::Requested(d("1.25"))),
                (1, PieceQty::Requested(d("0.75")))
            ]
        );
        // 7 cái không chia chẵn cho thùng 24 → ghi theo đơn vị chính.
        let plan = plan_pick(d("1"), d("24"), &[d("7"), d("100")]);
        let qtys: Vec<_> = plan.pieces.iter().map(|p| p.qty).collect();
        assert_eq!(qtys, [PieceQty::Base(d("7")), PieceQty::Base(d("17"))]);
    }

    #[test]
    fn rounds_down_partial_lots_and_reports_shortage() {
        // Lô đầu 3,0005 kg → lấy 3,000; lô sau đủ phần còn lại.
        let plan = plan_pick(d("10"), d("1"), &[d("3.0005"), d("0.0004"), d("20")]);
        let pieces: Vec<_> = plan.pieces.iter().map(|p| (p.index, p.qty_base)).collect();
        assert_eq!(pieces, [(0, d("3")), (2, d("7"))]);
        assert_eq!(plan.short_base, Decimal::ZERO);

        let plan = plan_pick(d("10"), d("1"), &[d("4"), d("2.5")]);
        assert_eq!(plan.short_base, d("3.5"));
        assert_eq!(plan.pieces.len(), 2);
        let plan = plan_pick(d("10"), d("1"), &[]);
        assert_eq!(plan.short_base, d("10"));
        assert!(plan.pieces.is_empty());
    }

    #[test]
    fn flags_pieces_that_fit_neither_unit() {
        // Hệ số 0,0001: 0,5 đơn vị = 0,00005 kg; lô đầu chỉ có 0,00002 → bỏ qua (làm tròn về 0).
        let plan = plan_pick(d("0.5"), d("0.0001"), &[d("0.00002"), d("1")]);
        assert_eq!(plan.pieces.len(), 1);
        assert!(!plan.unsplittable);
        // Tách được nhưng phần cuối 0,00004 kg không ghi được theo đơn vị nào.
        let plan = plan_pick(d("0.5"), d("0.0001"), &[d("0.001"), d("1")]);
        assert_eq!(plan.short_base, Decimal::ZERO);
        let plan = plan_pick(d("15"), d("0.0001"), &[d("0.001"), d("1")]);
        assert_eq!(plan.pieces[0].qty, PieceQty::Requested(d("10")));
        assert_eq!(plan.pieces[1].qty, PieceQty::Requested(d("5")));
        // 12,345 × 0,0003 = 0,0037035 kg: lô đầu 0,001 (không chia chẵn → đơn vị chính), phần
        // còn 0,0027035 không chia chẵn và quá 3 chữ số ở đơn vị chính.
        let plan = plan_pick(d("12.345"), d("0.0003"), &[d("0.001"), d("1")]);
        assert_eq!(plan.pieces[0].qty, PieceQty::Base(d("0.001")));
        assert!(plan.unsplittable);
    }
}
