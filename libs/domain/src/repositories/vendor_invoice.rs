use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        einvoice::{EInvoice, XmlIssue},
        payable::InvoicePaymentStatus,
        stock::StockDocStatus,
        vendor_invoice::{
            InvoiceLineType, InvoiceMatch, InvoiceStatus, MatchStatus, UninvoicedLine,
            VendorInvoiceDetail, VendorInvoiceRecord,
        },
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::{RepoError, stock::NewCoaFile},
};

pub const UQ_VENDOR_INVOICES_VENDOR_NUMBER: &str = "uq_vendor_invoices_vendor_number";
pub const UQ_VENDOR_INVOICES_INVOICE_NUMBER: &str = "uq_vendor_invoices_invoice_number";
pub const CHK_VENDOR_INVOICES_VND_RATE: &str = "chk_vendor_invoices_vnd_rate";
pub const CHK_VENDOR_INVOICES_DUE_DATE: &str = "chk_vendor_invoices_due_date";
pub const CHK_LOT_COST_ADJUSTMENTS_PERIOD_CLOSED: &str = "chk_lot_cost_adjustments_period_closed";
pub const CHK_LOT_COST_ADJUSTMENTS_COST: &str = "chk_lot_cost_adjustments_cost";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VendorInvoiceSort {
    InvoiceNumber,
    InvoiceDate,
    DueDate,
    Status,
    VendorCode,
    CreatedAt,
    UpdatedAt,
}

impl SortField for VendorInvoiceSort {
    fn default_order(self) -> SortOrder {
        match self {
            VendorInvoiceSort::Status | VendorInvoiceSort::VendorCode => SortOrder::Asc,
            VendorInvoiceSort::DueDate => SortOrder::Asc,
            VendorInvoiceSort::InvoiceNumber
            | VendorInvoiceSort::InvoiceDate
            | VendorInvoiceSort::CreatedAt
            | VendorInvoiceSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct VendorInvoiceFilter {
    pub q: Option<String>,
    pub status: Option<InvoiceStatus>,
    pub match_status: Option<MatchStatus>,
    pub vendor_id: Option<Uuid>,
    pub gr_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub payment_status: Option<InvoicePaymentStatus>,
    pub overdue: Option<bool>,
    pub sort: Vec<SortKey<VendorInvoiceSort>>,
}

#[derive(Debug, Clone, Default)]
pub struct UninvoicedFilter {
    pub vendor_id: Option<Uuid>,
    pub gr_id: Option<Uuid>,
    pub q: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvoiceLineTarget {
    GrLine(Uuid),
    Charge {
        line_type: InvoiceLineType,
        description: String,
    },
}

#[derive(Debug, Clone)]
pub struct NewInvoiceLine {
    pub target: InvoiceLineTarget,
    pub qty: Decimal,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewVendorInvoice {
    pub vendor_id: Uuid,
    pub series: Option<String>,
    pub number: String,
    pub invoice_date: NaiveDate,
    pub received_date: Option<NaiveDate>,
    pub due_date: Option<NaiveDate>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub prefill_gr_ids: Vec<Uuid>,
    pub lines: Vec<NewInvoiceLine>,
}

#[derive(Debug, Clone, Default)]
pub struct VendorInvoicePatch {
    pub series: Option<Option<String>>,
    pub number: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    pub received_date: Option<Option<NaiveDate>>,
    pub due_date: Option<Option<NaiveDate>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl VendorInvoicePatch {
    pub fn touches_draft_only_fields(&self) -> bool {
        self.series.is_some()
            || self.number.is_some()
            || self.invoice_date.is_some()
            || self.currency.is_some()
            || self.exchange_rate.is_some()
    }

    pub fn is_empty(&self) -> bool {
        !self.touches_draft_only_fields()
            && self.received_date.is_none()
            && self.due_date.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, Default)]
pub struct InvoiceLinePatch {
    pub qty: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    pub description: Option<String>,
    pub notes: Option<Option<String>>,
}

impl InvoiceLinePatch {
    pub fn is_empty(&self) -> bool {
        self.qty.is_none()
            && self.unit_price.is_none()
            && self.vat_rate_pct.is_none()
            && self.description.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvoiceLineRejection {
    GrLineNotFound,
    GrNotPosted {
        gr_number: String,
        status: StockDocStatus,
    },
    OtherVendor {
        gr_number: String,
    },
    NotFromPo {
        gr_number: String,
    },
    CurrencyMismatch {
        gr_number: String,
        currency: Currency,
    },
    DuplicateGrLine {
        gr_number: String,
        line_no: i32,
    },
    OverInvoiced {
        gr_number: String,
        line_no: i32,
        remaining: Decimal,
        uom_code: String,
    },
    DescriptionNotAllowed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvoiceFileKind {
    Document,
    Xml,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvoiceWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    LinesChanged,
    WrongStatus(InvoiceStatus),
    VendorNotFound,
    VendorInactive,
    LinesRejected(Vec<(i32, InvoiceLineRejection)>),
    GrNotFound,
    NothingToInvoice,
    MixedCurrencies,
    ExchangeRateRequired,
    CurrencyLocked,
    NoGoodsLines,
    MatchBlocked(Box<InvoiceMatch>),
    SelfApproval,
    NoFile,
    XmlMismatch(XmlIssue),
    XmlNotRead,
    XmlLinesUnusable(Vec<i32>),
    HasPayments(Vec<String>),
}

pub trait VendorInvoiceRepo: Send + Sync {
    fn list(
        &self,
        filter: &VendorInvoiceFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<VendorInvoiceRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<VendorInvoiceDetail>, RepoError>> + Send;

    fn create(
        &self,
        invoice: NewVendorInvoice,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: VendorInvoicePatch,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<()>, RepoError>> + Send;

    fn add_line(
        &self,
        id: Uuid,
        line: NewInvoiceLine,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        patch: InvoiceLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<()>, RepoError>> + Send;

    fn reorder_lines(
        &self,
        id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn apply_xml(
        &self,
        id: Uuid,
        mapping: Vec<(Uuid, i32)>,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn match_lines(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<InvoiceMatch>, RepoError>> + Send;

    fn submit(
        &self,
        id: Uuid,
        user_id: Uuid,
        can_approve: bool,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn approve(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn reject(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn attach_file(
        &self,
        id: Uuid,
        kind: InvoiceFileKind,
        file: NewCoaFile,
        xml: Option<EInvoice>,
        uploader: Uuid,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn remove_file(
        &self,
        id: Uuid,
        kind: InvoiceFileKind,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn uninvoiced(
        &self,
        filter: &UninvoicedFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<UninvoicedLine>, RepoError>> + Send;
}
