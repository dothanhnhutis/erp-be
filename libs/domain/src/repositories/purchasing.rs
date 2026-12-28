use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        purchase_order::{Currency, PoStatus, PurchaseOrderDetail, PurchaseOrderRecord},
        vendor::{VendorItemRecord, VendorRecord},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

pub const UQ_VENDORS_CODE: &str = "uq_vendors_code";
pub const UQ_VENDOR_ITEMS_VENDOR_ITEM_CODE: &str = "uq_vendor_items_vendor_item_code";
pub const FK_VENDOR_ITEMS_VENDOR: &str = "fk_vendor_items_vendor_id";
pub const FK_VENDOR_ITEMS_ITEM: &str = "fk_vendor_items_item_id";
pub const UQ_PURCHASE_ORDERS_PO_NUMBER: &str = "uq_purchase_orders_po_number";
pub const FK_PURCHASE_ORDERS_VENDOR: &str = "fk_purchase_orders_vendor_id";
pub const FK_PURCHASE_ORDER_LINES_ITEM: &str = "fk_purchase_order_lines_item_id";
pub const FK_PURCHASE_ORDER_LINES_UOM: &str = "fk_purchase_order_lines_uom_id";
pub const CHK_PURCHASE_ORDERS_VND_RATE: &str = "chk_purchase_orders_vnd_rate";
pub const CHK_PURCHASE_ORDERS_EXPECTED_DELIVERY_DATE: &str =
    "chk_purchase_orders_expected_delivery_date";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VendorSort {
    Code,
    Name,
    CreatedAt,
    UpdatedAt,
}

impl SortField for VendorSort {
    fn default_order(self) -> SortOrder {
        match self {
            VendorSort::Code | VendorSort::Name => SortOrder::Asc,
            VendorSort::CreatedAt | VendorSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PurchaseOrderSort {
    PoNumber,
    OrderDate,
    ExpectedDeliveryDate,
    Status,
    VendorCode,
    TotalAmountVnd,
    CreatedAt,
    UpdatedAt,
}

impl SortField for PurchaseOrderSort {
    fn default_order(self) -> SortOrder {
        match self {
            PurchaseOrderSort::Status | PurchaseOrderSort::VendorCode => SortOrder::Asc,
            PurchaseOrderSort::PoNumber
            | PurchaseOrderSort::OrderDate
            | PurchaseOrderSort::ExpectedDeliveryDate
            | PurchaseOrderSort::TotalAmountVnd
            | PurchaseOrderSort::CreatedAt
            | PurchaseOrderSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct VendorFilter {
    pub q: Option<String>,
    pub is_active: Option<bool>,
    pub item_id: Option<Uuid>,
    pub sort: Vec<SortKey<VendorSort>>,
}

#[derive(Debug, Clone, Default)]
pub struct VendorItemFilter {
    pub q: Option<String>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct PurchaseOrderFilter {
    pub q: Option<String>,
    pub vendor_id: Option<Uuid>,
    pub status: Option<PoStatus>,
    pub item_id: Option<Uuid>,
    pub order_date_from: Option<NaiveDate>,
    pub order_date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<PurchaseOrderSort>>,
}

#[derive(Debug, Clone, Default)]
pub struct NewVendor {
    pub code: String,
    pub name: String,
    pub alias: Option<String>,
    pub tax_code: Option<String>,
    pub address: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct VendorPatch {
    pub code: Option<String>,
    pub name: Option<String>,
    pub alias: Option<Option<String>>,
    pub tax_code: Option<Option<String>>,
    pub address: Option<Option<String>>,
    pub phone: Option<Option<String>>,
    pub email: Option<Option<String>>,
    pub notes: Option<Option<String>>,
    pub is_active: Option<bool>,
}

impl VendorPatch {
    pub fn is_empty(&self) -> bool {
        self.code.is_none()
            && self.name.is_none()
            && self.alias.is_none()
            && self.tax_code.is_none()
            && self.address.is_none()
            && self.phone.is_none()
            && self.email.is_none()
            && self.notes.is_none()
            && self.is_active.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VendorDeletion {
    Deleted,
    NotFound,
    InUse(u64),
    HasDocuments(u64),
    Referenced,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VendorItemNames {
    pub vendor_item_code: Option<String>,
    pub vendor_item_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VendorItemWrite {
    Done {
        record: VendorItemRecord,
        created: bool,
    },
    VendorNotFound,
    ItemNotFound,
    ItemInactive,
    ItemNotStockTracked,
}

#[derive(Debug, Clone)]
pub struct NewPoLine {
    pub item_id: Uuid,
    pub uom_id: Uuid,
    pub ordered_qty: Decimal,
    pub unit_price: Decimal,
    pub vat_rate_pct: Decimal,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewPurchaseOrder {
    pub vendor_id: Uuid,
    pub order_date: Option<NaiveDate>,
    pub expected_delivery_date: Option<NaiveDate>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub shipping_fee: Decimal,
    pub discount_amount: Decimal,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub lines: Vec<NewPoLine>,
}

#[derive(Debug, Clone, Default)]
pub struct PurchaseOrderPatch {
    pub vendor_id: Option<Uuid>,
    pub order_date: Option<NaiveDate>,
    pub expected_delivery_date: Option<Option<NaiveDate>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub shipping_fee: Option<Decimal>,
    pub discount_amount: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl PurchaseOrderPatch {
    pub fn touches_draft_only_fields(&self) -> bool {
        self.vendor_id.is_some()
            || self.order_date.is_some()
            || self.currency.is_some()
            || self.exchange_rate.is_some()
            || self.shipping_fee.is_some()
            || self.discount_amount.is_some()
    }

    pub fn is_empty(&self) -> bool {
        !self.touches_draft_only_fields()
            && self.expected_delivery_date.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, Default)]
pub struct PoLinePatch {
    pub uom_id: Option<Uuid>,
    pub ordered_qty: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl PoLinePatch {
    pub fn is_empty(&self) -> bool {
        self.uom_id.is_none()
            && self.ordered_qty.is_none()
            && self.unit_price.is_none()
            && self.vat_rate_pct.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineRejection {
    ItemNotFound,
    ItemInactive,
    ItemNotSupplied,
    UomNotUsable,
    FactorTooPrecise,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    LinesChanged,
    WrongStatus(PoStatus),
    VendorNotFound,
    VendorInactive,
    LinesRejected(Vec<(i32, LineRejection)>),
    NoLines,
    NegativeTotal,
    HasReceipts,
    DraftReceipts(Vec<String>),
}

pub trait VendorRepo: Send + Sync {
    fn list(
        &self,
        filter: &VendorFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<VendorRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<VendorRecord>, RepoError>> + Send;

    fn create(
        &self,
        vendor: NewVendor,
        actor: &str,
    ) -> impl Future<Output = Result<VendorRecord, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: VendorPatch,
        actor: &str,
    ) -> impl Future<Output = Result<Option<VendorRecord>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<VendorDeletion, RepoError>> + Send;

    fn list_items(
        &self,
        vendor_id: Uuid,
        filter: &VendorItemFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Option<Paged<VendorItemRecord>>, RepoError>> + Send;

    fn put_item(
        &self,
        vendor_id: Uuid,
        item_id: Uuid,
        names: &VendorItemNames,
        actor: &str,
    ) -> impl Future<Output = Result<VendorItemWrite, RepoError>> + Send;

    fn delete_item(
        &self,
        vendor_id: Uuid,
        item_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;
}

pub trait PurchaseOrderRepo: Send + Sync {
    fn list(
        &self,
        filter: &PurchaseOrderFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<PurchaseOrderRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<PurchaseOrderDetail>, RepoError>> + Send;

    fn create(
        &self,
        order: NewPurchaseOrder,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: PurchaseOrderPatch,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<()>, RepoError>> + Send;

    fn add_line(
        &self,
        po_id: Uuid,
        line: NewPoLine,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        po_id: Uuid,
        line_id: Uuid,
        patch: PoLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        po_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<()>, RepoError>> + Send;

    fn reorder_lines(
        &self,
        po_id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    fn confirm(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    fn close(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    fn reopen(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;
}
