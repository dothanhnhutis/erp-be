use chrono::NaiveDate;
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemType,
        lot_trace::{LotTrace, MarketLotDetail, MarketLotSummary, TraceDirection},
        quality::ReleaseCheckItem,
        recall::LotRecall,
        stock::{
            BalanceRecord, LotDetail, LotRecord, LotReevaluation, LotStatus, LotTest,
            MovementRecord, MovementType, PartialDate, QcAction, ReevaluationMethod,
            ReevaluationResult, StockCard, StockSummaryRow, VendorLotRecord,
        },
        warehouse::BinType,
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

pub const CHK_STOCK_BALANCES_QTY: &str = "chk_stock_balances_qty";
pub const CHK_INVENTORY_MOVEMENTS_STOCK_TRACKED: &str = "chk_inventory_movements_stock_tracked";
pub const UQ_VENDOR_LOTS_ITEM_VENDOR_CODE_DATES: &str = "uq_vendor_lots_item_vendor_code_dates";
pub const CHK_VENDOR_LOTS_EXPIRY_AFTER_MFG: &str = "chk_vendor_lots_expiry_after_mfg";
pub const COA_DELETE_DELAY_SECS: u32 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BalanceSort {
    ItemCode,
    LotCode,
    ExpiryDate,
    ReceivedAt,
    BinCode,
    QtyBase,
}

impl SortField for BalanceSort {
    fn default_order(self) -> SortOrder {
        match self {
            BalanceSort::QtyBase => SortOrder::Desc,
            _ => SortOrder::Asc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LotSort {
    LotCode,
    ItemCode,
    ReceivedAt,
    ExpiryDate,
    QtyBase,
}

impl SortField for LotSort {
    fn default_order(self) -> SortOrder {
        match self {
            LotSort::ItemCode | LotSort::ExpiryDate => SortOrder::Asc,
            LotSort::LotCode | LotSort::ReceivedAt | LotSort::QtyBase => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VendorLotSort {
    VendorLotCode,
    ItemCode,
    ExpiryDate,
    CreatedAt,
}

impl SortField for VendorLotSort {
    fn default_order(self) -> SortOrder {
        match self {
            VendorLotSort::CreatedAt => SortOrder::Desc,
            _ => SortOrder::Asc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BalanceFilter {
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub zone_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    pub lot_status: Option<LotStatus>,
    pub bin_type: Option<BinType>,
    pub expires_before: Option<NaiveDate>,
    pub include_zero: bool,
    pub sort: Vec<SortKey<BalanceSort>>,
}

#[derive(Debug, Clone, Default)]
pub struct MovementFilter {
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub movement_type: Option<MovementType>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StockScope {
    pub location_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy)]
pub struct StockCardQuery {
    pub item_id: Uuid,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub scope: StockScope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LotSpan {
    pub item_id: Uuid,
    pub first_date: NaiveDate,
}

#[derive(Debug, Clone)]
pub struct StockSummaryFilter {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    pub q: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LotPending {
    MissingCoa,
    Untested,
    ExpiredInUse,
    SaleBlocked,
    WarehouseAccepted,
}

#[derive(Debug, Clone)]
pub struct LotFilter {
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub status: Option<LotStatus>,
    pub vendor_lot_id: Option<Uuid>,
    pub has_stock: Option<bool>,
    pub bin_type: Option<BinType>,
    pub expired: Option<bool>,
    pub pending: Option<LotPending>,
    pub sort: Vec<SortKey<LotSort>>,
}

#[derive(Debug, Clone, Default)]
pub struct MarketLotFilter {
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

#[derive(Debug, Clone)]
pub struct VendorLotFilter {
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub vendor_id: Option<Uuid>,
    pub has_coa: Option<bool>,
    pub expired: Option<bool>,
    pub sort: Vec<SortKey<VendorLotSort>>,
}

#[derive(Debug, Clone)]
pub struct NewVendorLot {
    pub item_id: Uuid,
    pub vendor_id: Option<Uuid>,
    pub vendor_lot_code: String,
    pub coa_name: Option<String>,
    pub manufacturer: Option<String>,
    pub origin: Option<String>,
    pub mfg: Option<PartialDate>,
    pub expiry: Option<PartialDate>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct VendorLotPatch {
    pub vendor_lot_code: Option<String>,
    pub coa_name: Option<Option<String>>,
    pub manufacturer: Option<Option<String>>,
    pub origin: Option<Option<String>>,
    pub mfg: Option<Option<PartialDate>>,
    pub expiry: Option<Option<PartialDate>>,
    pub notes: Option<Option<String>>,
}

impl VendorLotPatch {
    pub fn is_empty(&self) -> bool {
        self.vendor_lot_code.is_none()
            && self.coa_name.is_none()
            && self.manufacturer.is_none()
            && self.origin.is_none()
            && self.mfg.is_none()
            && self.expiry.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone)]
pub struct NewCoaFile {
    pub file_id: Uuid,
    pub destination: String,
    pub file_name: String,
    pub original_name: String,
    pub mime_type: &'static str,
    pub size: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VendorLotWrite<T> {
    Done(T),
    NotFound,
    ItemNotFound,
    ItemInactive,
    ItemUntracked,
    VendorNotFound,
    VendorInactive,
    ItemNotSupplied,
    InUse,
    NoCoa,
    QcDone(Vec<String>),
    CoaNameLocked(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LotWrite<T> {
    Done(T),
    NotFound,
    VendorLotNotFound,
    VendorLotOtherItem,
    VendorLotOtherVendor,
    QcDone,
    ProducedLot,
    ExpiryExtended,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LotEditWrite<T> {
    Done(T),
    NotFound,
    NotProduced,
    ExpiryNotAfterMfg,
    MfgAfterReceived(NaiveDate),
    ExpiryAfterBulk(NaiveDate),
    AlreadySold,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LotQcWrite<T> {
    Done(T),
    NotFound,
    WrongStatus(LotStatus),
    VendorLotMissing,
    CoaMissing,
    GmpMissing(Vec<ReleaseCheckItem>),
    Expired(PartialDate),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewReevaluation {
    pub lot_ids: Vec<Uuid>,
    pub method: ReevaluationMethod,
    pub lab_name: Option<String>,
    pub report_no: Option<String>,
    pub tested_on: NaiveDate,
    pub result: ReevaluationResult,
    pub new_expiry_date: Option<NaiveDate>,
    pub new_retest_date: Option<NaiveDate>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLotTest {
    pub lot_id: Uuid,
    pub result: ReevaluationResult,
    pub lab_name: Option<String>,
    pub report_no: Option<String>,
    pub tested_on: NaiveDate,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LotTestWrite<T> {
    Done(T),
    NotFound,
    NotProduced,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReevaluationWrite<T> {
    Done(T),
    NotFound,
    OtherLotNotFound(Uuid),
    WrongStatus {
        lot_code: String,
        status: LotStatus,
    },
    NoVendorLot {
        lot_code: String,
    },
    NotSameVendorLot {
        lot_code: String,
    },
    ExpiryRequired {
        lot_code: String,
        expiry: PartialDate,
    },
    ExpiryNotExtended {
        lot_code: String,
        expiry: PartialDate,
    },
    RetestNotBeforeExpiry {
        lot_code: String,
        expiry: PartialDate,
    },
    VendorLotMissing {
        lot_code: String,
    },
    CoaMissing {
        lot_code: String,
    },
}

pub trait StockQueryRepo: Send + Sync {
    fn balances(
        &self,
        filter: &BalanceFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<BalanceRecord>, RepoError>> + Send;

    fn movements(
        &self,
        filter: &MovementFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<MovementRecord>, RepoError>> + Send;

    fn stock_card(
        &self,
        query: StockCardQuery,
        page: PageRequest,
    ) -> impl Future<Output = Result<Option<StockCard>, RepoError>> + Send;

    fn summary(
        &self,
        filter: &StockSummaryFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<StockSummaryRow>, RepoError>> + Send;

    fn lot_span(
        &self,
        lot_id: Uuid,
    ) -> impl Future<Output = Result<Option<LotSpan>, RepoError>> + Send;
}

pub trait LotRepo: Send + Sync {
    fn list(
        &self,
        filter: &LotFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<LotRecord>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<LotDetail>, RepoError>> + Send;

    fn set_vendor_lot(
        &self,
        lot_id: Uuid,
        vendor_lot_id: Option<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<LotWrite<LotDetail>, RepoError>> + Send;

    fn change_status(
        &self,
        lot_id: Uuid,
        action: QcAction,
        user_id: Uuid,
        notes: Option<String>,
        retest_date: Option<NaiveDate>,
        actor: &str,
    ) -> impl Future<Output = Result<LotQcWrite<LotDetail>, RepoError>> + Send;

    fn set_retest_date(
        &self,
        lot_id: Uuid,
        retest_date: Option<NaiveDate>,
        actor: &str,
    ) -> impl Future<Output = Result<LotQcWrite<LotDetail>, RepoError>> + Send;

    fn set_dates(
        &self,
        lot_id: Uuid,
        mfg_date: NaiveDate,
        expiry_date: Option<NaiveDate>,
        actor: &str,
    ) -> impl Future<Output = Result<LotEditWrite<LotDetail>, RepoError>> + Send;

    fn set_market_lot_code(
        &self,
        lot_id: Uuid,
        market_lot_code: Option<String>,
        actor: &str,
    ) -> impl Future<Output = Result<LotEditWrite<LotDetail>, RepoError>> + Send;

    fn trace(
        &self,
        lot_id: Uuid,
        direction: TraceDirection,
    ) -> impl Future<Output = Result<Option<LotTrace>, RepoError>> + Send;

    fn market_lots(
        &self,
        filter: &MarketLotFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<MarketLotSummary>, RepoError>> + Send;

    fn market_lot(
        &self,
        code: &str,
        item_id: Option<Uuid>,
    ) -> impl Future<Output = Result<Option<MarketLotDetail>, RepoError>> + Send;

    fn recall(
        &self,
        lot_id: Uuid,
    ) -> impl Future<Output = Result<Option<LotRecall>, RepoError>> + Send;

    fn market_lot_recall(
        &self,
        code: &str,
        item_id: Option<Uuid>,
    ) -> impl Future<Output = Result<Option<LotRecall>, RepoError>> + Send;
}

pub trait VendorLotRepo: Send + Sync {
    fn list(
        &self,
        filter: &VendorLotFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<VendorLotRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<VendorLotRecord>, RepoError>> + Send;

    fn suggest_coa_name(
        &self,
        item_id: Uuid,
        vendor_id: Option<Uuid>,
    ) -> impl Future<Output = Result<Option<String>, RepoError>> + Send;

    fn create(
        &self,
        lot: NewVendorLot,
        actor: &str,
    ) -> impl Future<Output = Result<VendorLotWrite<VendorLotRecord>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: VendorLotPatch,
        actor: &str,
    ) -> impl Future<Output = Result<VendorLotWrite<VendorLotRecord>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<VendorLotWrite<()>, RepoError>> + Send;

    fn attach_coa(
        &self,
        id: Uuid,
        coa: NewCoaFile,
        uploader: Uuid,
    ) -> impl Future<Output = Result<VendorLotWrite<VendorLotRecord>, RepoError>> + Send;

    fn remove_coa(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<VendorLotWrite<VendorLotRecord>, RepoError>> + Send;
}

pub trait LotReevaluationRepo: Send + Sync {
    fn reevaluate(
        &self,
        input: NewReevaluation,
        file: NewCoaFile,
        user_id: Uuid,
    ) -> impl Future<Output = Result<ReevaluationWrite<LotDetail>, RepoError>> + Send;

    fn find_reevaluation(
        &self,
        lot_id: Uuid,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<LotReevaluation>, RepoError>> + Send;
}

pub trait LotTestRepo: Send + Sync {
    fn record_test(
        &self,
        input: NewLotTest,
        file: NewCoaFile,
        user_id: Uuid,
    ) -> impl Future<Output = Result<LotTestWrite<LotDetail>, RepoError>> + Send;

    fn find_test(
        &self,
        lot_id: Uuid,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<LotTest>, RepoError>> + Send;
}
