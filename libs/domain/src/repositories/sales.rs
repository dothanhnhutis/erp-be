use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        customer::{CustomerAddressRecord, CustomerRecord},
        sales_order::{SalesOrderDetail, SalesOrderRecord, SoLineAvailability, SoStatus},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

pub const UQ_CUSTOMERS_CODE: &str = "uq_customers_code";
pub const UIDX_CUSTOMER_ADDRESSES_DEFAULT: &str = "uidx_customer_addresses_default";
pub const UQ_SALES_ORDERS_SO_NUMBER: &str = "uq_sales_orders_so_number";
pub const FK_SALES_ORDERS_CUSTOMER: &str = "fk_sales_orders_customer_id";
pub const FK_SALES_ORDER_LINES_ITEM: &str = "fk_sales_order_lines_item_id";
pub const FK_SALES_ORDER_LINES_UOM: &str = "fk_sales_order_lines_uom_id";
pub const CHK_SALES_ORDERS_VND_RATE: &str = "chk_sales_orders_vnd_rate";
pub const CHK_SALES_ORDERS_EXPECTED_DELIVERY_DATE: &str = "chk_sales_orders_expected_delivery_date";
pub const CHK_SALES_ORDER_LINES_DELIVERED: &str = "chk_sales_order_lines_delivered";
pub const CHK_SALES_ORDER_LINES_RETURNED: &str = "chk_sales_order_lines_returned";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomerSort {
    Code,
    Name,
    CreatedAt,
    UpdatedAt,
}

impl SortField for CustomerSort {
    fn default_order(self) -> SortOrder {
        match self {
            CustomerSort::Code | CustomerSort::Name => SortOrder::Asc,
            CustomerSort::CreatedAt | CustomerSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CustomerFilter {
    pub q: Option<String>,
    pub is_active: Option<bool>,
    pub sort: Vec<SortKey<CustomerSort>>,
}

#[derive(Debug, Clone, Default)]
pub struct NewCustomer {
    pub code: String,
    pub name: String,
    pub alias: Option<String>,
    pub tax_code: Option<String>,
    pub address: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub contact_name: Option<String>,
    pub payment_term_days: Option<i32>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomerPatch {
    pub code: Option<String>,
    pub name: Option<String>,
    pub alias: Option<Option<String>>,
    pub tax_code: Option<Option<String>>,
    pub address: Option<Option<String>>,
    pub phone: Option<Option<String>>,
    pub email: Option<Option<String>>,
    pub contact_name: Option<Option<String>>,
    pub payment_term_days: Option<Option<i32>>,
    pub notes: Option<Option<String>>,
    pub is_active: Option<bool>,
}

impl CustomerPatch {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomerDeletion {
    Deleted,
    NotFound,
    HasDocuments,
}

#[derive(Debug, Clone)]
pub struct NewCustomerAddress {
    pub label: String,
    pub address: String,
    pub contact_name: Option<String>,
    pub phone: Option<String>,
    pub is_default: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomerAddressPatch {
    pub label: Option<String>,
    pub address: Option<String>,
    pub contact_name: Option<Option<String>>,
    pub phone: Option<Option<String>>,
    pub is_default: Option<bool>,
}

impl CustomerAddressPatch {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressWrite<T> {
    Done(T),
    CustomerNotFound,
    AddressNotFound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SalesOrderSort {
    SoNumber,
    OrderDate,
    ExpectedDeliveryDate,
    Status,
    TotalAmountVnd,
    CreatedAt,
}

impl SortField for SalesOrderSort {
    fn default_order(self) -> SortOrder {
        match self {
            SalesOrderSort::Status => SortOrder::Asc,
            SalesOrderSort::SoNumber
            | SalesOrderSort::OrderDate
            | SalesOrderSort::ExpectedDeliveryDate
            | SalesOrderSort::TotalAmountVnd
            | SalesOrderSort::CreatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SalesOrderFilter {
    pub q: Option<String>,
    pub customer_id: Option<Uuid>,
    pub status: Option<SoStatus>,
    pub item_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<SalesOrderSort>>,
}

#[derive(Debug, Clone)]
pub struct NewSoLine {
    pub item_id: Uuid,
    pub uom_id: Uuid,
    pub ordered_qty: Decimal,
    pub unit_price: Decimal,
    pub vat_rate_pct: Decimal,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewSalesOrder {
    pub customer_id: Uuid,
    pub customer_po_no: Option<String>,
    pub order_date: Option<NaiveDate>,
    pub expected_delivery_date: Option<NaiveDate>,
    pub ship_address: Option<String>,
    pub ship_contact: Option<String>,
    pub ship_phone: Option<String>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub shipping_fee: Decimal,
    pub discount_amount: Decimal,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub lines: Vec<NewSoLine>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SalesOrderPatch {
    pub customer_id: Option<Uuid>,
    pub customer_po_no: Option<Option<String>>,
    pub order_date: Option<NaiveDate>,
    pub expected_delivery_date: Option<Option<NaiveDate>>,
    pub ship_address: Option<Option<String>>,
    pub ship_contact: Option<Option<String>>,
    pub ship_phone: Option<Option<String>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub shipping_fee: Option<Decimal>,
    pub discount_amount: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl SalesOrderPatch {
    pub fn touches_draft_only_fields(&self) -> bool {
        let open_order_part = Self {
            expected_delivery_date: self.expected_delivery_date,
            notes: self.notes.clone(),
            ..Self::default()
        };
        *self != open_order_part
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SoLinePatch {
    pub uom_id: Option<Uuid>,
    pub ordered_qty: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl SoLinePatch {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoLineRejection {
    ItemNotFound,
    ItemInactive,
    ItemNotStockTracked,
    UomNotUsable,
    FactorTooPrecise,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    LinesChanged,
    Stale,
    WrongStatus(SoStatus),
    CustomerNotFound,
    CustomerInactive,
    LinesRejected(Vec<(i32, SoLineRejection)>),
    NoLines,
    NegativeTotal,
    HasDeliveries,
    DraftIssues(Vec<String>),
}

pub trait CustomerRepo: Send + Sync {
    fn list(
        &self,
        filter: &CustomerFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<CustomerRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<CustomerRecord>, RepoError>> + Send;

    fn create(
        &self,
        customer: NewCustomer,
        actor: &str,
    ) -> impl Future<Output = Result<CustomerRecord, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: CustomerPatch,
        actor: &str,
    ) -> impl Future<Output = Result<Option<CustomerRecord>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CustomerDeletion, RepoError>> + Send;

    fn list_addresses(
        &self,
        customer_id: Uuid,
    ) -> impl Future<Output = Result<Option<Vec<CustomerAddressRecord>>, RepoError>> + Send;

    fn add_address(
        &self,
        customer_id: Uuid,
        address: NewCustomerAddress,
        actor: &str,
    ) -> impl Future<Output = Result<AddressWrite<CustomerAddressRecord>, RepoError>> + Send;

    fn update_address(
        &self,
        customer_id: Uuid,
        address_id: Uuid,
        patch: CustomerAddressPatch,
        actor: &str,
    ) -> impl Future<Output = Result<AddressWrite<CustomerAddressRecord>, RepoError>> + Send;

    fn delete_address(
        &self,
        customer_id: Uuid,
        address_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<AddressWrite<()>, RepoError>> + Send;
}

pub trait SalesOrderRepo: Send + Sync {
    fn list(
        &self,
        filter: &SalesOrderFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<SalesOrderRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<SalesOrderDetail>, RepoError>> + Send;

    fn availability(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<Vec<SoLineAvailability>>, RepoError>> + Send;

    fn create(
        &self,
        order: NewSalesOrder,
        actor: &str,
    ) -> impl Future<Output = Result<SoWrite<SalesOrderDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        revision: i32,
        patch: SalesOrderPatch,
        actor: &str,
    ) -> impl Future<Output = Result<SoWrite<SalesOrderDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<SoWrite<()>, RepoError>> + Send;

    fn add_line(
        &self,
        so_id: Uuid,
        line: NewSoLine,
        actor: &str,
    ) -> impl Future<Output = Result<SoWrite<SalesOrderDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        so_id: Uuid,
        line_id: Uuid,
        patch: SoLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<SoWrite<SalesOrderDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        so_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<SoWrite<()>, RepoError>> + Send;

    fn reorder_lines(
        &self,
        so_id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<SoWrite<SalesOrderDetail>, RepoError>> + Send;

    fn confirm(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<SoWrite<SalesOrderDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<SoWrite<SalesOrderDetail>, RepoError>> + Send;

    fn close(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<SoWrite<SalesOrderDetail>, RepoError>> + Send;

    fn reopen(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<SoWrite<SalesOrderDetail>, RepoError>> + Send;
}
