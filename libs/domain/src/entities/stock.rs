use std::fmt;

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemRef,
        operation_mode::ReleaseBasis,
        purchase_order::UserRef,
        vendor::VendorRef,
        warehouse::{BinType, ParentRef},
    },
    errors::DomainError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DatePrecision {
    Day,
    Month,
}

impl DatePrecision {
    pub fn as_str(self) -> &'static str {
        match self {
            DatePrecision::Day => "DAY",
            DatePrecision::Month => "MONTH",
        }
    }
}

impl std::str::FromStr for DatePrecision {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "DAY" => Ok(DatePrecision::Day),
            "MONTH" => Ok(DatePrecision::Month),
            other => Err(DomainError::InvalidDatePrecision(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PartialDate {
    date: NaiveDate,
    precision: DatePrecision,
}

impl PartialDate {
    pub fn new(date: NaiveDate, precision: DatePrecision) -> Result<Self, DomainError> {
        if precision == DatePrecision::Month && date.day() != 1 {
            return Err(DomainError::InvalidPartialDate(date.to_string()));
        }
        Ok(Self { date, precision })
    }

    pub fn date(self) -> NaiveDate {
        self.date
    }

    pub fn precision(self) -> DatePrecision {
        self.precision
    }

    pub fn parse(s: &str) -> Result<Self, DomainError> {
        let invalid = || DomainError::InvalidPartialDate(s.to_owned());
        let s = s.trim();
        match s.len() {
            10 => NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .map(|date| Self {
                    date,
                    precision: DatePrecision::Day,
                })
                .map_err(|_| invalid()),
            7 => NaiveDate::parse_from_str(&format!("{s}-01"), "%Y-%m-%d")
                .map(|date| Self {
                    date,
                    precision: DatePrecision::Month,
                })
                .map_err(|_| invalid()),
            _ => Err(invalid()),
        }
    }
}

impl fmt::Display for PartialDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.precision {
            DatePrecision::Day => write!(f, "{}", self.date.format("%Y-%m-%d")),
            DatePrecision::Month => write!(f, "{}", self.date.format("%Y-%m")),
        }
    }
}

impl Serialize for PartialDate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PartialDate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        PartialDate::parse(&raw).map_err(|_| {
            serde::de::Error::custom("ngày phải có dạng YYYY-MM-DD hoặc YYYY-MM (vd 2027-06)")
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LotStatus {
    Quarantine,
    Released,
    Rejected,
    Retest,
}

impl LotStatus {
    pub const ALL: [LotStatus; 4] = [
        LotStatus::Quarantine,
        LotStatus::Released,
        LotStatus::Rejected,
        LotStatus::Retest,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            LotStatus::Quarantine => "QUARANTINE",
            LotStatus::Released => "RELEASED",
            LotStatus::Rejected => "REJECTED",
            LotStatus::Retest => "RETEST",
        }
    }
}

impl std::str::FromStr for LotStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        LotStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidLotStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QcAction {
    Release,
    Reject,
    Hold,
    Retest,
}

impl QcAction {
    pub fn target(self) -> LotStatus {
        match self {
            QcAction::Release => LotStatus::Released,
            QcAction::Reject => LotStatus::Rejected,
            QcAction::Hold => LotStatus::Quarantine,
            QcAction::Retest => LotStatus::Retest,
        }
    }

    pub fn allowed_from(self, from: LotStatus) -> bool {
        match self {
            QcAction::Release => matches!(from, LotStatus::Quarantine | LotStatus::Retest),
            QcAction::Reject => from != LotStatus::Rejected,
            QcAction::Hold => matches!(from, LotStatus::Released | LotStatus::Rejected),
            QcAction::Retest => from == LotStatus::Released,
        }
    }

    pub fn notes_required(self) -> bool {
        matches!(self, QcAction::Reject | QcAction::Hold)
    }
}

pub fn transfer_bin_allowed(status: LotStatus, bin_type: BinType) -> bool {
    match status {
        LotStatus::Quarantine => bin_type == BinType::Temporary,
        LotStatus::Released => bin_type == BinType::Preservation,
        LotStatus::Rejected => matches!(bin_type, BinType::Returns | BinType::Disposal),
        LotStatus::Retest => matches!(bin_type, BinType::Preservation | BinType::Temporary),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotStatusEvent {
    pub id: Uuid,
    pub from_status: Option<LotStatus>,
    pub to_status: LotStatus,
    pub notes: Option<String>,
    pub created_by: Option<UserRef>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReevaluationMethod {
    VendorCoa,
    InHouse,
    ExternalLab,
}

impl ReevaluationMethod {
    pub const ALL: [ReevaluationMethod; 3] = [
        ReevaluationMethod::VendorCoa,
        ReevaluationMethod::InHouse,
        ReevaluationMethod::ExternalLab,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ReevaluationMethod::VendorCoa => "VENDOR_COA",
            ReevaluationMethod::InHouse => "IN_HOUSE",
            ReevaluationMethod::ExternalLab => "EXTERNAL_LAB",
        }
    }
}

impl std::str::FromStr for ReevaluationMethod {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ReevaluationMethod::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidReevaluation(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReevaluationResult {
    Pass,
    Fail,
}

impl ReevaluationResult {
    pub fn as_str(self) -> &'static str {
        match self {
            ReevaluationResult::Pass => "PASS",
            ReevaluationResult::Fail => "FAIL",
        }
    }

    pub fn target(self) -> LotStatus {
        match self {
            ReevaluationResult::Pass => LotStatus::Released,
            ReevaluationResult::Fail => LotStatus::Rejected,
        }
    }
}

impl std::str::FromStr for ReevaluationResult {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "PASS" => Ok(ReevaluationResult::Pass),
            "FAIL" => Ok(ReevaluationResult::Fail),
            _ => Err(DomainError::InvalidReevaluation(s.to_owned())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LotTestStatus {
    Pending,
    Pass,
    Fail,
}

impl LotTestStatus {
    pub fn of(needs_test: bool, latest: Option<ReevaluationResult>) -> Option<Self> {
        match latest {
            Some(ReevaluationResult::Pass) => Some(LotTestStatus::Pass),
            Some(ReevaluationResult::Fail) => Some(LotTestStatus::Fail),
            None => needs_test.then_some(LotTestStatus::Pending),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotTest {
    pub id: Uuid,
    pub lot_id: Uuid,
    pub result: ReevaluationResult,
    pub lab_name: Option<String>,
    pub report_no: Option<String>,
    pub tested_on: NaiveDate,
    pub file: CoaFile,
    pub notes: Option<String>,
    pub created_by: UserRef,
    pub created_at: DateTime<Utc>,
}

pub fn reevaluation_allowed(status: LotStatus, expired: bool) -> bool {
    match status {
        LotStatus::Retest => true,
        LotStatus::Quarantine => expired,
        LotStatus::Released | LotStatus::Rejected => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotReevaluation {
    pub id: Uuid,
    pub lot_id: Uuid,
    pub method: ReevaluationMethod,
    pub lab_name: Option<String>,
    pub report_no: Option<String>,
    pub tested_on: NaiveDate,
    pub result: ReevaluationResult,
    pub old_expiry_date: Option<NaiveDate>,
    pub new_expiry_date: Option<NaiveDate>,
    pub new_retest_date: Option<NaiveDate>,
    pub file: CoaFile,
    pub notes: Option<String>,
    pub created_by: UserRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MovementType {
    Opening,
    Receipt,
    TransferOut,
    TransferIn,
    Issue,
    ReturnOut,
    Scrap,
    Adjustment,
    ProductionIn,
    ProductionReturn,
    CustomerReturn,
    CostAdjustment,
}

impl MovementType {
    pub const ALL: [MovementType; 12] = [
        MovementType::Opening,
        MovementType::Receipt,
        MovementType::TransferOut,
        MovementType::TransferIn,
        MovementType::Issue,
        MovementType::ReturnOut,
        MovementType::Scrap,
        MovementType::Adjustment,
        MovementType::ProductionIn,
        MovementType::ProductionReturn,
        MovementType::CustomerReturn,
        MovementType::CostAdjustment,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            MovementType::Opening => "OPENING",
            MovementType::Receipt => "RECEIPT",
            MovementType::TransferOut => "TRANSFER_OUT",
            MovementType::TransferIn => "TRANSFER_IN",
            MovementType::Issue => "ISSUE",
            MovementType::ReturnOut => "RETURN_OUT",
            MovementType::Scrap => "SCRAP",
            MovementType::Adjustment => "ADJUSTMENT",
            MovementType::ProductionIn => "PRODUCTION_IN",
            MovementType::ProductionReturn => "PRODUCTION_RETURN",
            MovementType::CustomerReturn => "CUSTOMER_RETURN",
            MovementType::CostAdjustment => "COST_ADJUSTMENT",
        }
    }
}

impl std::str::FromStr for MovementType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        MovementType::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidMovementType(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StockDocKind {
    Opening,
    GoodsReceipt,
    Transfer,
    Issue,
    Count,
    Adjustment,
    ProductionReceipt,
    ProductionReturn,
    CustomerReturn,
    VendorInvoice,
}

impl StockDocKind {
    pub const ALL: [StockDocKind; 10] = [
        StockDocKind::Opening,
        StockDocKind::GoodsReceipt,
        StockDocKind::Transfer,
        StockDocKind::Issue,
        StockDocKind::Count,
        StockDocKind::Adjustment,
        StockDocKind::ProductionReceipt,
        StockDocKind::ProductionReturn,
        StockDocKind::CustomerReturn,
        StockDocKind::VendorInvoice,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            StockDocKind::Opening => "OPENING",
            StockDocKind::GoodsReceipt => "GOODS_RECEIPT",
            StockDocKind::Transfer => "TRANSFER",
            StockDocKind::Issue => "ISSUE",
            StockDocKind::Count => "COUNT",
            StockDocKind::Adjustment => "ADJUSTMENT",
            StockDocKind::ProductionReceipt => "PRODUCTION_RECEIPT",
            StockDocKind::ProductionReturn => "PRODUCTION_RETURN",
            StockDocKind::CustomerReturn => "CUSTOMER_RETURN",
            StockDocKind::VendorInvoice => "VENDOR_INVOICE",
        }
    }
}

impl std::str::FromStr for StockDocKind {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        StockDocKind::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidStockDocKind(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockDocRef {
    pub kind: StockDocKind,
    pub id: Uuid,
    pub number: String,
    pub production_order_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StockDocStatus {
    Draft,
    Posted,
    Cancelled,
}

impl StockDocStatus {
    pub const ALL: [StockDocStatus; 3] = [
        StockDocStatus::Draft,
        StockDocStatus::Posted,
        StockDocStatus::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            StockDocStatus::Draft => "DRAFT",
            StockDocStatus::Posted => "POSTED",
            StockDocStatus::Cancelled => "CANCELLED",
        }
    }
}

impl std::str::FromStr for StockDocStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        StockDocStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidStockDocStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockShortfall {
    pub item_code: String,
    pub lot_code: String,
    pub bin_path: String,
    pub needed_qty_base: Decimal,
    pub available_qty_base: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoaFile {
    pub file_id: Uuid,
    pub key: String,
    pub original_name: String,
    pub mime_type: String,
    pub size: i64,
    pub uploaded_by: UserRef,
    pub uploaded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorLotRecord {
    pub id: Uuid,
    pub item: ItemRef,
    pub vendor: Option<VendorRef>,
    pub vendor_lot_code: String,
    pub coa_name: Option<String>,
    pub manufacturer: Option<String>,
    pub origin: Option<String>,
    pub mfg: Option<PartialDate>,
    pub expiry: Option<PartialDate>,
    pub is_expired: bool,
    pub coa: Option<CoaFile>,
    pub notes: Option<String>,
    pub lot_count: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorLotRef {
    pub id: Uuid,
    pub vendor_lot_code: String,
    pub vendor: Option<VendorRef>,
    pub manufacturer: Option<String>,
    pub origin: Option<String>,
    pub mfg: Option<PartialDate>,
    pub expiry: Option<PartialDate>,
    pub has_coa: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockBinRef {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub bin_type: BinType,
    pub zone: ParentRef,
    pub location: ParentRef,
    pub is_usable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotRecord {
    pub id: Uuid,
    pub lot_code: String,
    pub item: ItemRef,
    pub vendor_lot: Option<VendorLotRef>,
    pub status: LotStatus,
    pub unit_cost_vnd: Decimal,
    pub received_at: DateTime<Utc>,
    pub released_at: Option<DateTime<Utc>>,
    pub released_by: Option<UserRef>,
    pub rejected_at: Option<DateTime<Utc>>,
    pub rejected_by: Option<UserRef>,
    pub qc_notes: Option<String>,
    pub retest_date: Option<NaiveDate>,
    pub mfg_date: Option<NaiveDate>,
    pub expiry: Option<PartialDate>,
    pub is_expired: bool,
    pub expiry_extended: bool,
    pub production_order_id: Option<Uuid>,
    pub market_lot_code: Option<String>,
    pub qty_base: Decimal,
    pub source: Option<StockDocRef>,
    pub release_basis: Option<ReleaseBasis>,
    pub missing_coa: bool,
    pub test_status: Option<LotTestStatus>,
    pub open_expired_input: bool,
    pub sale_blocked: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotBalance {
    pub bin: StockBinRef,
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotDetail {
    pub lot: LotRecord,
    pub balances: Vec<LotBalance>,
    pub qc_events: Vec<LotStatusEvent>,
    pub reevaluations: Vec<LotReevaluation>,
    pub tests: Vec<LotTest>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotSummary {
    pub id: Uuid,
    pub lot_code: String,
    pub status: LotStatus,
    pub vendor_lot_code: Option<String>,
    pub expiry: Option<PartialDate>,
    pub is_expired: bool,
    pub received_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceRecord {
    pub item: ItemRef,
    pub lot: LotSummary,
    pub bin: StockBinRef,
    pub qty_base: Decimal,
    pub reserved_qty_base: Decimal,
    pub unit_cost_vnd: Decimal,
    pub value_vnd: Decimal,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovementRecord {
    pub id: Uuid,
    pub movement_type: MovementType,
    pub movement_at: DateTime<Utc>,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub bin: StockBinRef,
    pub qty_base: Decimal,
    pub unit_cost_vnd: Decimal,
    pub value_vnd: Decimal,
    pub document: StockDocRef,
    pub reverses_movement_id: Option<Uuid>,
    pub created_by: UserRef,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCardEntry {
    pub movement: MovementRecord,
    pub in_qty: Decimal,
    pub out_qty: Decimal,
    pub in_value: Decimal,
    pub out_value: Decimal,
    pub adjust_value: Decimal,
    pub balance_qty: Decimal,
    pub balance_value: Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StockTotals {
    pub opening_qty: Decimal,
    pub opening_value: Decimal,
    pub in_qty: Decimal,
    pub in_value: Decimal,
    pub out_qty: Decimal,
    pub out_value: Decimal,
    pub adjust_value: Decimal,
    pub closing_qty: Decimal,
    pub closing_value: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCard {
    pub item: ItemRef,
    pub totals: StockTotals,
    pub entries: Vec<StockCardEntry>,
    pub entry_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockSummaryRow {
    pub item: ItemRef,
    pub totals: StockTotals,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn partial_date_parses_both_forms_and_round_trips() {
        let day = PartialDate::parse("2027-06-15").unwrap();
        assert_eq!(day.precision(), DatePrecision::Day);
        assert_eq!(day.to_string(), "2027-06-15");

        let month = PartialDate::parse(" 2027-06 ").unwrap();
        assert_eq!(month.precision(), DatePrecision::Month);
        assert_eq!(month.date(), NaiveDate::from_ymd_opt(2027, 6, 1).unwrap());
        assert_eq!(month.to_string(), "2027-06");
        assert_eq!(serde_json::to_value(month).unwrap(), "2027-06");
        assert_eq!(
            serde_json::from_value::<PartialDate>("2027-06".into()).unwrap(),
            month
        );

        for bad in ["2027-13", "2027-6", "27-06-01", "2027-02-30", "", "2027/06"] {
            assert!(PartialDate::parse(bad).is_err(), "{bad}");
        }
        let jun15 = NaiveDate::from_ymd_opt(2027, 6, 15).unwrap();
        assert!(PartialDate::new(jun15, DatePrecision::Month).is_err());
        assert!(PartialDate::new(jun15, DatePrecision::Day).is_ok());
    }

    #[test]
    fn enums_round_trip_through_str_and_serde() {
        for t in LotStatus::ALL {
            assert_eq!(LotStatus::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        for t in MovementType::ALL {
            assert_eq!(MovementType::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        for t in StockDocKind::ALL {
            assert_eq!(StockDocKind::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        for t in StockDocStatus::ALL {
            assert_eq!(StockDocStatus::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        for p in [DatePrecision::Day, DatePrecision::Month] {
            assert_eq!(DatePrecision::from_str(p.as_str()).unwrap(), p);
        }
        assert!(StockDocStatus::from_str("COUNTING").is_err());
        assert!(LotStatus::from_str("released").is_err());
        assert!(MovementType::from_str("PRODUCTION").is_err());
    }

    #[test]
    fn qc_actions_follow_the_status_graph() {
        use LotStatus::*;
        let from = |a: QcAction| {
            LotStatus::ALL
                .into_iter()
                .filter(|s| a.allowed_from(*s))
                .collect::<Vec<_>>()
        };
        assert_eq!(from(QcAction::Release), [Quarantine, Retest]);
        assert_eq!(from(QcAction::Reject), [Quarantine, Released, Retest]);
        assert_eq!(from(QcAction::Hold), [Released, Rejected]);
        assert_eq!(from(QcAction::Retest), [Released]);
        for a in [
            QcAction::Release,
            QcAction::Reject,
            QcAction::Hold,
            QcAction::Retest,
        ] {
            assert!(!a.allowed_from(a.target()));
        }
        assert!(!QcAction::Release.notes_required() && !QcAction::Retest.notes_required());
        assert!(QcAction::Reject.notes_required() && QcAction::Hold.notes_required());
    }

    #[test]
    fn transfer_destination_must_match_lot_status() {
        use BinType::*;
        let allowed = |s| {
            [Temporary, Preservation, Disposal, Returns]
                .into_iter()
                .filter(|b| transfer_bin_allowed(s, *b))
                .collect::<Vec<_>>()
        };
        assert_eq!(allowed(LotStatus::Quarantine), [Temporary]);
        assert_eq!(allowed(LotStatus::Released), [Preservation]);
        assert_eq!(allowed(LotStatus::Rejected), [Disposal, Returns]);
        assert_eq!(allowed(LotStatus::Retest), [Temporary, Preservation]);
    }
}
