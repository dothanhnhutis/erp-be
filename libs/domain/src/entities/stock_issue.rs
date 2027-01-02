use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        customer::CustomerRef,
        item::ItemRef,
        production::ProductionOrderRef,
        purchase_order::UserRef,
        sales_order::SalesOrderRef,
        stock::{LotStatus, LotSummary, MovementType, StockBinRef, StockDocStatus},
        vendor::VendorRef,
        warehouse::BinType,
    },
    errors::DomainError,
};

pub const LINE_QTY_SCALE: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IssueType {
    Production,
    QcSample,
    Sale,
    ReturnVendor,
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

    pub fn movement_type(self) -> MovementType {
        match self {
            IssueType::Production | IssueType::QcSample | IssueType::Sale => MovementType::Issue,
            IssueType::ReturnVendor => MovementType::ReturnOut,
            IssueType::Scrap => MovementType::Scrap,
        }
    }

    pub fn allows_status(self, status: LotStatus) -> bool {
        match self {
            IssueType::Production | IssueType::Sale => status == LotStatus::Released,
            IssueType::QcSample => status != LotStatus::Rejected,
            IssueType::ReturnVendor | IssueType::Scrap => true,
        }
    }

    pub fn required_bin_type(self) -> Option<BinType> {
        match self {
            IssueType::Production | IssueType::Sale => Some(BinType::Preservation),
            IssueType::QcSample | IssueType::ReturnVendor | IssueType::Scrap => None,
        }
    }

    pub fn rejects_expired(self) -> bool {
        matches!(self, IssueType::Production | IssueType::Sale)
    }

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieceQty {
    Requested(Decimal),
    Base(Decimal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PickPiece {
    pub index: usize,
    pub qty_base: Decimal,
    pub qty: PieceQty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickPlan {
    pub pieces: Vec<PickPiece>,
    pub short_base: Decimal,
    pub unsplittable: bool,
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockIssueRecord {
    pub id: Uuid,
    pub issue_number: String,
    pub issue_type: IssueType,
    pub production_order: Option<ProductionOrderRef>,
    pub vendor: Option<VendorRef>,
    pub customer: Option<CustomerRef>,
    pub sales_order: Option<SalesOrderRef>,
    pub ship_address: Option<String>,
    pub counterparty: Option<String>,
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
    pub delivery: Option<crate::entities::delivery::DeliveryBrief>,
    pub weighing_closed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpiredUse {
    pub reason: String,
    pub expiry_date: Option<NaiveDate>,
    pub allowed_by: UserRef,
    pub allowed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineSubstitute {
    pub for_item_code: String,
    pub for_item_name: String,
    pub for_uom_code: String,
    pub for_qty_base: Decimal,
    pub reason: String,
    pub allowed_by: Option<UserRef>,
    pub allowed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockIssueLineRecord {
    pub id: Uuid,
    pub issue_id: Uuid,
    pub line_no: i32,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub bin: StockBinRef,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub planned_qty: Decimal,
    pub material_id: Option<Uuid>,
    pub sales_order_line_id: Option<Uuid>,
    pub weighed_by: Option<UserRef>,
    pub weighed_at: Option<DateTime<Utc>>,
    pub verified_by: Option<UserRef>,
    pub verified_at: Option<DateTime<Utc>>,
    pub expired_use: Option<ExpiredUse>,
    pub needs_expired_use: bool,
    pub substitute: Option<LineSubstitute>,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockIssueDetail {
    pub issue: StockIssueRecord,
    pub lines: Vec<StockIssueLineRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickedLot {
    pub lot: LotSummary,
    pub bin: StockBinRef,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub qty: Decimal,
    pub qty_base: Decimal,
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
        let plan = plan_pick(d("1"), d("24"), &[d("7"), d("100")]);
        let qtys: Vec<_> = plan.pieces.iter().map(|p| p.qty).collect();
        assert_eq!(qtys, [PieceQty::Base(d("7")), PieceQty::Base(d("17"))]);
    }

    #[test]
    fn rounds_down_partial_lots_and_reports_shortage() {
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
        let plan = plan_pick(d("0.5"), d("0.0001"), &[d("0.00002"), d("1")]);
        assert_eq!(plan.pieces.len(), 1);
        assert!(!plan.unsplittable);
        let plan = plan_pick(d("0.5"), d("0.0001"), &[d("0.001"), d("1")]);
        assert_eq!(plan.short_base, Decimal::ZERO);
        let plan = plan_pick(d("15"), d("0.0001"), &[d("0.001"), d("1")]);
        assert_eq!(plan.pieces[0].qty, PieceQty::Requested(d("10")));
        assert_eq!(plan.pieces[1].qty, PieceQty::Requested(d("5")));
        let plan = plan_pick(d("12.345"), d("0.0003"), &[d("0.001"), d("1")]);
        assert_eq!(plan.pieces[0].qty, PieceQty::Base(d("0.001")));
        assert!(plan.unsplittable);
    }
}
