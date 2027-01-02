use chrono::{DateTime, Months, NaiveDate, Utc};
use rust_decimal::{Decimal, RoundingStrategy};
use uuid::Uuid;

use crate::{
    entities::{
        document_event::DocumentEventRecord,
        item::{ItemRef, ItemType},
        purchase_order::UserRef,
        stock::{LotSummary, StockBinRef},
        stock_issue::LINE_QTY_SCALE,
    },
    errors::DomainError,
};

pub const BASE_QTY_SCALE: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProductionType {
    Compounding,
    Packaging,
}

impl ProductionType {
    pub const ALL: [ProductionType; 2] = [ProductionType::Compounding, ProductionType::Packaging];

    pub fn as_str(self) -> &'static str {
        match self {
            ProductionType::Compounding => "COMPOUNDING",
            ProductionType::Packaging => "PACKAGING",
        }
    }

    pub fn allows_output(self, t: ItemType) -> bool {
        match self {
            ProductionType::Compounding => {
                matches!(t, ItemType::SemiFinished | ItemType::FinishedGood)
            }
            ProductionType::Packaging => t == ItemType::FinishedGood,
        }
    }

    pub fn allows_component(self, t: ItemType) -> bool {
        match self {
            ProductionType::Compounding => matches!(
                t,
                ItemType::RawMaterial | ItemType::Solvent | ItemType::SemiFinished
            ),
            ProductionType::Packaging => {
                matches!(t, ItemType::SemiFinished | ItemType::Packaging)
            }
        }
    }

    pub fn has_phases(self) -> bool {
        self == ProductionType::Compounding
    }
}

impl std::str::FromStr for ProductionType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ProductionType::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidProductionType(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BomStatus {
    Draft,
    Active,
    Obsolete,
}

impl BomStatus {
    pub const ALL: [BomStatus; 3] = [BomStatus::Draft, BomStatus::Active, BomStatus::Obsolete];

    pub fn as_str(self) -> &'static str {
        match self {
            BomStatus::Draft => "DRAFT",
            BomStatus::Active => "ACTIVE",
            BomStatus::Obsolete => "OBSOLETE",
        }
    }
}

impl std::str::FromStr for BomStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        BomStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidBomStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProductionOrderStatus {
    Draft,
    Released,
    InProgress,
    Completed,
    Cancelled,
}

impl ProductionOrderStatus {
    pub const ALL: [ProductionOrderStatus; 5] = [
        ProductionOrderStatus::Draft,
        ProductionOrderStatus::Released,
        ProductionOrderStatus::InProgress,
        ProductionOrderStatus::Completed,
        ProductionOrderStatus::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ProductionOrderStatus::Draft => "DRAFT",
            ProductionOrderStatus::Released => "RELEASED",
            ProductionOrderStatus::InProgress => "IN_PROGRESS",
            ProductionOrderStatus::Completed => "COMPLETED",
            ProductionOrderStatus::Cancelled => "CANCELLED",
        }
    }

    pub fn is_open(self) -> bool {
        matches!(
            self,
            ProductionOrderStatus::Released | ProductionOrderStatus::InProgress
        )
    }
}

impl std::str::FromStr for ProductionOrderStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ProductionOrderStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidProductionOrderStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReservationStatus {
    Active,
    Consumed,
    Released,
}

impl ReservationStatus {
    pub const ALL: [ReservationStatus; 3] = [
        ReservationStatus::Active,
        ReservationStatus::Consumed,
        ReservationStatus::Released,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ReservationStatus::Active => "ACTIVE",
            ReservationStatus::Consumed => "CONSUMED",
            ReservationStatus::Released => "RELEASED",
        }
    }
}

impl std::str::FromStr for ReservationStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ReservationStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidReservationStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BomRef {
    pub id: Uuid,
    pub version: i32,
    pub status: BomStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BomRecord {
    pub id: Uuid,
    pub item: ItemRef,
    pub production_type: ProductionType,
    pub version: i32,
    pub revision: i32,
    pub output_qty: Decimal,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub output_qty_base: Decimal,
    pub yield_rate: Decimal,
    pub status: BomStatus,
    pub effective_from: NaiveDate,
    pub effective_to: Option<NaiveDate>,
    pub notes: Option<String>,
    pub line_count: u64,
    pub created_by: UserRef,
    pub submitted_by: Option<UserRef>,
    pub submitted_at: Option<DateTime<Utc>>,
    pub approved_by: Option<UserRef>,
    pub approved_at: Option<DateTime<Utc>>,
    pub review_notes: Option<String>,
    pub obsoleted_by: Option<UserRef>,
    pub obsoleted_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BomPhaseRecord {
    pub id: Uuid,
    pub seq: i32,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BomLineRecord {
    pub id: Uuid,
    pub line_no: i32,
    pub phase_code: Option<String>,
    pub component: ItemRef,
    pub is_stock_tracked: bool,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub scrap_rate: Decimal,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BomDetail {
    pub bom: BomRecord,
    pub phases: Vec<BomPhaseRecord>,
    pub lines: Vec<BomLineRecord>,
    pub process_doc: Option<serde_json::Value>,
    pub supersedes: Vec<BomPeriod>,
    pub events: Vec<DocumentEventRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BomPeriod {
    pub id: Uuid,
    pub version: i32,
    pub effective_from: NaiveDate,
    pub effective_to: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BomProblem {
    ItemNotFound,
    ItemNotUsable,
    OutputTypeNotAllowed(ItemType),
    UomNotUsable,
    FactorTooPrecise,
    NoLines,
    PhasesNotAllowed,
    DuplicatePhaseCode(String),
    PhaseRequired { line: i32 },
    PhaseNotFound { line: i32, code: String },
    EmptyPhase(String),
    ComponentNotFound { line: i32 },
    ComponentInactive { line: i32 },
    ComponentTypeNotAllowed { line: i32, item_type: ItemType },
    ComponentIsOutput { line: i32 },
    LineUomNotUsable { line: i32 },
    LineFactorTooPrecise { line: i32 },
    NoSemiFinished,
}

#[derive(Debug, Clone, Copy)]
pub struct StructureLine<'a> {
    pub phase_code: Option<&'a str>,
    pub component_type: ItemType,
}

pub fn check_bom_structure(
    production_type: ProductionType,
    phase_codes: &[&str],
    lines: &[StructureLine<'_>],
) -> Vec<BomProblem> {
    let mut problems = Vec::new();
    if lines.is_empty() {
        problems.push(BomProblem::NoLines);
    }
    let mut seen: Vec<&str> = Vec::new();
    for code in phase_codes {
        if seen.contains(code) {
            problems.push(BomProblem::DuplicatePhaseCode((*code).to_owned()));
        } else {
            seen.push(code);
        }
    }
    if production_type.has_phases() {
        for (line, l) in (1..).zip(lines) {
            match l.phase_code {
                None => problems.push(BomProblem::PhaseRequired { line }),
                Some(code) if !phase_codes.contains(&code) => {
                    problems.push(BomProblem::PhaseNotFound {
                        line,
                        code: code.to_owned(),
                    })
                }
                Some(_) => {}
            }
        }
        for code in &seen {
            if !lines.iter().any(|l| l.phase_code == Some(*code)) {
                problems.push(BomProblem::EmptyPhase((*code).to_owned()));
            }
        }
    } else {
        if !phase_codes.is_empty() || lines.iter().any(|l| l.phase_code.is_some()) {
            problems.push(BomProblem::PhasesNotAllowed);
        }
        if !lines.is_empty()
            && !lines
                .iter()
                .any(|l| l.component_type == ItemType::SemiFinished)
        {
            problems.push(BomProblem::NoSemiFinished);
        }
    }
    for (line, l) in (1..).zip(lines) {
        if !production_type.allows_component(l.component_type) {
            problems.push(BomProblem::ComponentTypeNotAllowed {
                line,
                item_type: l.component_type,
            });
        }
    }
    problems
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Requirement {
    pub standard_qty_base: Decimal,
    pub required_qty_base: Decimal,
}

pub fn material_requirement(
    line_qty_base: Decimal,
    output_qty_base: Decimal,
    planned_qty_base: Decimal,
    yield_rate: Decimal,
    scrap_rate: Decimal,
    counted_in_units: bool,
) -> Requirement {
    let standard = line_qty_base * planned_qty_base / output_qty_base;
    let gross = standard / yield_rate / (Decimal::ONE - scrap_rate);
    let required = if counted_in_units {
        gross.round_dp_with_strategy(0, RoundingStrategy::AwayFromZero)
    } else {
        gross.round_dp_with_strategy(BASE_QTY_SCALE, RoundingStrategy::AwayFromZero)
    };
    Requirement {
        standard_qty_base: standard.round_dp(BASE_QTY_SCALE).normalize(),
        required_qty_base: required.normalize(),
    }
}

pub fn output_expiry(
    production_type: ProductionType,
    mfg_date: NaiveDate,
    shelf_life_months: Option<u32>,
    semi_finished_expiries: &[NaiveDate],
) -> Option<NaiveDate> {
    let own = shelf_life_months.and_then(|m| mfg_date.checked_add_months(Months::new(m)));
    match production_type {
        ProductionType::Compounding => own,
        ProductionType::Packaging => {
            let semi = semi_finished_expiries.iter().min().copied();
            match (own, semi) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            }
        }
    }
}

pub fn packaging_variance(net_issued: Decimal, used: Decimal, damaged: Decimal) -> Decimal {
    (net_issued - used - damaged).normalize()
}

pub fn fits_line_scale(qty: Decimal) -> bool {
    qty.normalize().scale() <= LINE_QTY_SCALE
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductionOrderRef {
    pub id: Uuid,
    pub order_number: String,
    pub batch_no: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductionOrderRecord {
    pub id: Uuid,
    pub order_number: String,
    pub production_type: ProductionType,
    pub item: ItemRef,
    pub bom: BomRef,
    pub batch_no: String,
    pub market_lot_code: Option<String>,
    pub planned_qty: Decimal,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub planned_qty_base: Decimal,
    pub planned_start: NaiveDate,
    pub planned_end: NaiveDate,
    pub status: ProductionOrderStatus,
    pub notes: Option<String>,
    pub produced_qty_base: Option<Decimal>,
    pub created_by: UserRef,
    pub released_by: Option<UserRef>,
    pub released_at: Option<DateTime<Utc>>,
    pub completed_by: Option<UserRef>,
    pub completed_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub used_expired_lots: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderPhaseRecord {
    pub id: Uuid,
    pub seq: i32,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderMaterialRecord {
    pub id: Uuid,
    pub line_no: i32,
    pub phase_code: Option<String>,
    pub item: ItemRef,
    pub is_stock_tracked: bool,
    pub is_lot_managed: bool,
    pub standard_qty_base: Decimal,
    pub scrap_rate: Decimal,
    pub required_qty_base: Decimal,
    pub issued_qty_base: Decimal,
    pub returned_qty_base: Decimal,
    pub used_qty_base: Option<Decimal>,
    pub damaged_qty_base: Option<Decimal>,
    pub variance_notes: Option<String>,
    pub substitutes: Vec<MaterialSubstitute>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialSubstitute {
    pub issue_line_id: Uuid,
    pub issue_id: Uuid,
    pub issue_number: String,
    pub item: ItemRef,
    pub is_lot_managed: bool,
    pub lot_id: Uuid,
    pub lot_code: String,
    pub qty_base: Decimal,
    pub for_qty_base: Decimal,
    pub reason: String,
    pub allowed_by: Option<UserRef>,
    pub allowed_at: Option<DateTime<Utc>>,
}

impl OrderMaterialRecord {
    pub fn net_issued_qty_base(&self) -> Decimal {
        (self.issued_qty_base - self.returned_qty_base).normalize()
    }

    pub fn remaining_qty_base(&self) -> Decimal {
        (self.required_qty_base - self.net_issued_qty_base())
            .max(Decimal::ZERO)
            .normalize()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservationRecord {
    pub id: Uuid,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub bin: StockBinRef,
    pub qty_base: Decimal,
    pub weighed_qty_base: Decimal,
    pub status: ReservationStatus,
    pub created_by: UserRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderIssueRef {
    pub id: Uuid,
    pub issue_number: String,
    pub status: crate::entities::stock::StockDocStatus,
    pub issued_at: DateTime<Utc>,
    pub line_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductionReturnLineRecord {
    pub id: Uuid,
    pub line_no: i32,
    pub material_id: Uuid,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub bin: StockBinRef,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductionReturnRecord {
    pub id: Uuid,
    pub return_number: String,
    pub returned_at: DateTime<Utc>,
    pub status: crate::entities::stock::StockDocStatus,
    pub notes: Option<String>,
    pub created_by: UserRef,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub lines: Vec<ProductionReturnLineRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductionReceiptRecord {
    pub id: Uuid,
    pub receipt_number: String,
    pub lot: LotSummary,
    pub mfg_date: Option<NaiveDate>,
    pub bin: StockBinRef,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub unit_cost_vnd: Decimal,
    pub received_at: DateTime<Utc>,
    pub notes: Option<String>,
    pub created_by: UserRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductionOrderDetail {
    pub order: ProductionOrderRecord,
    pub phases: Vec<OrderPhaseRecord>,
    pub process_doc: Option<serde_json::Value>,
    pub materials: Vec<OrderMaterialRecord>,
    pub reservations: Vec<ReservationRecord>,
    pub issues: Vec<OrderIssueRef>,
    pub returns: Vec<ProductionReturnRecord>,
    pub receipt: Option<ProductionReceiptRecord>,
    pub losses: Vec<OrderLossRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderLossRecord {
    pub id: Uuid,
    pub issue_line_id: Uuid,
    pub item: ItemRef,
    pub lot_id: Uuid,
    pub lot_code: String,
    pub qty_base: Decimal,
    pub created_by: UserRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialShortage {
    pub item: ItemRef,
    pub is_lot_managed: bool,
    pub required_qty_base: Decimal,
    pub issued_qty_base: Decimal,
    pub reserved_qty_base: Decimal,
    pub available_qty_base: Decimal,
    pub short_qty_base: Decimal,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    fn day(y: i32, m: u32, dd: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, dd).unwrap()
    }

    #[test]
    fn enums_round_trip() {
        for t in ProductionType::ALL {
            assert_eq!(ProductionType::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        for t in BomStatus::ALL {
            assert_eq!(BomStatus::from_str(t.as_str()).unwrap(), t);
        }
        for t in ProductionOrderStatus::ALL {
            assert_eq!(ProductionOrderStatus::from_str(t.as_str()).unwrap(), t);
        }
        for t in ReservationStatus::ALL {
            assert_eq!(ReservationStatus::from_str(t.as_str()).unwrap(), t);
        }
        assert!(ProductionType::from_str("MIXING").is_err());
        assert!(ProductionOrderStatus::InProgress.is_open());
        assert!(!ProductionOrderStatus::Draft.is_open());
    }

    #[test]
    fn types_allowed_per_production_type() {
        use ItemType::*;
        let c = ProductionType::Compounding;
        let p = ProductionType::Packaging;
        assert!(c.allows_output(SemiFinished) && c.allows_output(FinishedGood));
        assert!(!c.allows_output(RawMaterial));
        assert!(p.allows_output(FinishedGood) && !p.allows_output(SemiFinished));
        assert!(c.allows_component(RawMaterial) && c.allows_component(SemiFinished));
        assert!(!c.allows_component(Packaging));
        assert!(p.allows_component(Packaging) && p.allows_component(SemiFinished));
        assert!(!p.allows_component(RawMaterial));
    }

    #[test]
    fn compounding_needs_phases_and_one_component_may_repeat() {
        use ItemType::*;
        let l = |phase, t| StructureLine {
            phase_code: phase,
            component_type: t,
        };
        let ok = check_bom_structure(
            ProductionType::Compounding,
            &["A", "B", "C"],
            &[
                l(Some("A"), RawMaterial),
                l(Some("B"), Solvent),
                l(Some("C"), RawMaterial),
            ],
        );
        assert!(ok.is_empty(), "{ok:?}");

        let bad = check_bom_structure(
            ProductionType::Compounding,
            &["A", "A", "B"],
            &[l(None, RawMaterial), l(Some("X"), Packaging)],
        );
        assert_eq!(
            bad,
            [
                BomProblem::DuplicatePhaseCode("A".into()),
                BomProblem::PhaseRequired { line: 1 },
                BomProblem::PhaseNotFound {
                    line: 2,
                    code: "X".into()
                },
                BomProblem::EmptyPhase("A".into()),
                BomProblem::EmptyPhase("B".into()),
                BomProblem::ComponentTypeNotAllowed {
                    line: 2,
                    item_type: Packaging
                },
            ]
        );
        assert_eq!(
            check_bom_structure(ProductionType::Compounding, &[], &[]),
            [BomProblem::NoLines]
        );
    }

    #[test]
    fn packaging_has_no_phases_and_needs_semi_finished() {
        use ItemType::*;
        let l = |phase, t| StructureLine {
            phase_code: phase,
            component_type: t,
        };
        assert!(
            check_bom_structure(
                ProductionType::Packaging,
                &[],
                &[
                    l(None, SemiFinished),
                    l(None, Packaging),
                    l(None, Packaging)
                ],
            )
            .is_empty()
        );
        assert_eq!(
            check_bom_structure(ProductionType::Packaging, &["A"], &[l(None, Packaging)]),
            [BomProblem::PhasesNotAllowed, BomProblem::NoSemiFinished]
        );
    }

    #[test]
    fn requirement_scales_by_order_yield_and_scrap() {
        let semi = material_requirement(d("0.1"), d("1"), d("5000"), d("1"), d("0.02"), false);
        assert_eq!(semi.standard_qty_base, d("500"));
        assert_eq!(semi.required_qty_base, d("510.204082"));
        let bottle = material_requirement(d("1"), d("1"), d("5000"), d("1"), d("0.005"), true);
        assert_eq!(bottle.required_qty_base, d("5026"));
        let carton = material_requirement(d("1"), d("1"), d("5000"), d("1"), d("0"), true);
        assert_eq!(carton.required_qty_base, d("5000"));
        let case = material_requirement(d("1"), d("24"), d("5000"), d("1"), d("0"), true);
        assert_eq!(case.standard_qty_base, d("208.333333"));
        assert_eq!(case.required_qty_base, d("209"));
        let gly = material_requirement(d("30"), d("100"), d("200"), d("0.95"), d("0"), false);
        assert_eq!(gly.standard_qty_base, d("60"));
        assert_eq!(gly.required_qty_base, d("63.157895"));
    }

    #[test]
    fn expiry_follows_shelf_life_and_semi_finished_lots() {
        let mfg = day(2026, 12, 1);
        assert_eq!(
            output_expiry(ProductionType::Compounding, mfg, Some(24), &[]),
            Some(day(2028, 12, 1))
        );
        assert_eq!(
            output_expiry(ProductionType::Compounding, mfg, None, &[]),
            None
        );
        let semi = [day(2027, 6, 1), day(2027, 3, 15)];
        assert_eq!(
            output_expiry(ProductionType::Packaging, mfg, Some(36), &semi),
            Some(day(2027, 3, 15))
        );
        assert_eq!(
            output_expiry(ProductionType::Packaging, mfg, Some(2), &semi),
            Some(day(2027, 2, 1))
        );
        assert_eq!(
            output_expiry(ProductionType::Packaging, mfg, None, &semi),
            Some(day(2027, 3, 15))
        );
        assert_eq!(
            output_expiry(ProductionType::Compounding, day(2027, 1, 31), Some(1), &[]),
            Some(day(2027, 2, 28))
        );
    }

    #[test]
    fn variance_and_material_balance() {
        assert_eq!(packaging_variance(d("5026"), d("5000"), d("26")), d("0"));
        assert_eq!(packaging_variance(d("5026"), d("5000"), d("20")), d("6"));
        assert!(fits_line_scale(d("1.125")) && !fits_line_scale(d("1.1255")));
    }
}
