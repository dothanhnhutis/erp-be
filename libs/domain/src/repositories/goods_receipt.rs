use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        goods_receipt::{GoodsReceiptDetail, GoodsReceiptRecord, GrSourceType, ReceiptCheck},
        purchase_order::PoStatus,
        stock::{PartialDate, StockDocStatus, StockShortfall},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::{RepoError, stock::NewCoaFile},
};

pub const UQ_GOODS_RECEIPTS_GR_NUMBER: &str = "uq_goods_receipts_gr_number";
pub const CHK_GOODS_RECEIPTS_INVOICE: &str = "chk_goods_receipts_invoice";
pub const CHK_GOODS_RECEIPTS_VND_RATE: &str = "chk_goods_receipts_vnd_rate";
pub const CHK_GOODS_RECEIPTS_SELLER: &str = "chk_goods_receipts_seller";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoodsReceiptSort {
    GrNumber,
    ReceivedAt,
    Status,
    VendorCode,
    CreatedAt,
    UpdatedAt,
}

impl SortField for GoodsReceiptSort {
    fn default_order(self) -> SortOrder {
        match self {
            GoodsReceiptSort::Status | GoodsReceiptSort::VendorCode => SortOrder::Asc,
            GoodsReceiptSort::GrNumber
            | GoodsReceiptSort::ReceivedAt
            | GoodsReceiptSort::CreatedAt
            | GoodsReceiptSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GoodsReceiptFilter {
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub source_type: Option<GrSourceType>,
    pub vendor_id: Option<Uuid>,
    pub po_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<GoodsReceiptSort>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewReceiptVendorLot {
    pub vendor_lot_code: String,
    pub coa_name: Option<String>,
    pub manufacturer: Option<String>,
    pub origin: Option<String>,
    pub mfg: Option<PartialDate>,
    pub expiry: Option<PartialDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VendorLotInput {
    Existing(Uuid),
    New(NewReceiptVendorLot),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrLineTarget {
    PoLine(Uuid),
    Item { item_id: Uuid, uom_id: Uuid },
}

#[derive(Debug, Clone)]
pub struct NewGrLine {
    pub target: GrLineTarget,
    pub received_qty: Decimal,
    pub invoice_qty: Option<Decimal>,
    pub storage_bin_id: Uuid,
    pub vendor_lot: Option<VendorLotInput>,
    pub unit_cost: Option<Decimal>,
    pub package_count: Option<i32>,
    pub notes: Option<String>,
    pub delivery_note_no: Option<String>,
    pub check: ReceiptCheck,
}

#[derive(Debug, Clone)]
pub struct PoPrefill {
    pub po_ids: Vec<Uuid>,
    pub location_id: Uuid,
    pub receiving_bin_ids: Vec<Uuid>,
}

#[derive(Debug, Clone)]
pub struct NewGoodsReceipt {
    pub source_type: GrSourceType,
    pub vendor_id: Option<Uuid>,
    pub seller_name: Option<String>,
    pub invoice_no: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    pub delivery_note_no: Option<String>,
    pub received_at: Option<DateTime<Utc>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub extra_cost: Decimal,
    pub extra_cost_notes: Option<String>,
    pub notes: Option<String>,
    pub received_by: Uuid,
    pub prefill: Option<PoPrefill>,
    pub lines: Vec<NewGrLine>,
}

#[derive(Debug, Clone, Default)]
pub struct GoodsReceiptPatch {
    pub seller_name: Option<Option<String>>,
    pub invoice_no: Option<Option<String>>,
    pub invoice_date: Option<Option<NaiveDate>>,
    pub delivery_note_no: Option<Option<String>>,
    pub received_at: Option<DateTime<Utc>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub extra_cost: Option<Decimal>,
    pub extra_cost_notes: Option<Option<String>>,
    pub notes: Option<Option<String>>,
}

impl GoodsReceiptPatch {
    pub fn touches_draft_only_fields(&self) -> bool {
        self.seller_name.is_some()
            || self.received_at.is_some()
            || self.currency.is_some()
            || self.exchange_rate.is_some()
            || self.extra_cost.is_some()
            || self.extra_cost_notes.is_some()
    }

    pub fn is_empty(&self) -> bool {
        !self.touches_draft_only_fields()
            && self.invoice_no.is_none()
            && self.invoice_date.is_none()
            && self.delivery_note_no.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, Default)]
pub struct GrLinePatch {
    pub storage_bin_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub received_qty: Option<Decimal>,
    pub invoice_qty: Option<Decimal>,
    pub vendor_lot: Option<Option<VendorLotInput>>,
    pub unit_cost: Option<Decimal>,
    pub package_count: Option<Option<i32>>,
    pub notes: Option<Option<String>>,
    pub delivery_note_no: Option<Option<String>>,
    pub check: Option<ReceiptCheck>,
}

impl GrLinePatch {
    pub fn is_empty(&self) -> bool {
        self.storage_bin_id.is_none()
            && self.uom_id.is_none()
            && self.received_qty.is_none()
            && self.invoice_qty.is_none()
            && self.vendor_lot.is_none()
            && self.unit_cost.is_none()
            && self.package_count.is_none()
            && self.notes.is_none()
            && self.delivery_note_no.is_none()
            && self.check.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoRejection {
    NotOpen(PoStatus),
    OtherVendor,
    CurrencyMismatch(Currency),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrLineRejection {
    PackageCountTooHigh,
    ItemNotFound,
    ItemInactive,
    ItemUntracked,
    ItemNotSupplied,
    BinNotFound,
    BinInactive,
    BinZoneMismatch,
    BinTypeMismatch {
        requires_qc: bool,
    },
    CheckRequired,
    VendorLotRequired,
    BinCounting,
    UomNotUsable,
    FactorTooPrecise,
    UomFixedByPo,
    VendorLotNotFound,
    VendorLotOtherVendor,
    VendorLotConflict,
    VendorLotAmbiguous,
    PoLineNotFound,
    PoLineRequired,
    PoLineNotAllowed,
    Po {
        po_number: String,
        reason: PoRejection,
    },
    OverReceipt {
        po_number: String,
        po_line_no: i32,
        remaining: Decimal,
        uom_code: String,
    },
    NoReceivingBin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    LinesChanged,
    WrongStatus(StockDocStatus),
    VendorNotFound,
    VendorInactive,
    LinesRejected(Vec<(i32, GrLineRejection)>),
    PrefillRejected(Vec<(String, i32, GrLineRejection)>),
    PoNotFound,
    OrdersRejected(Vec<(String, PoRejection)>),
    NothingToReceive,
    ReceivingBinInvalid,
    ExchangeRateRequired,
    RateFromOrders,
    CurrencyLocked,
    NoLines,
    InvoiceRequired,
    Shortfall(Vec<StockShortfall>),
    BinsCounting(Vec<String>),
    NoInvoiceFile,
    Invoiced(Vec<String>),
}

pub trait GoodsReceiptRepo: Send + Sync {
    fn list(
        &self,
        filter: &GoodsReceiptFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<GoodsReceiptRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<GoodsReceiptDetail>, RepoError>> + Send;

    fn create(
        &self,
        receipt: NewGoodsReceipt,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: GoodsReceiptPatch,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<()>, RepoError>> + Send;

    fn add_line(
        &self,
        gr_id: Uuid,
        line: NewGrLine,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        gr_id: Uuid,
        line_id: Uuid,
        patch: GrLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        gr_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<()>, RepoError>> + Send;

    fn reorder_lines(
        &self,
        gr_id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    fn attach_invoice_file(
        &self,
        id: Uuid,
        file: NewCoaFile,
        uploader: Uuid,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    fn remove_invoice_file(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;
}
