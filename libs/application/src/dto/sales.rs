use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        currency::Currency,
        customer::{CustomerAddressRecord, CustomerRecord, CustomerRef},
        sales_order::{
            SalesOrderDetail, SalesOrderLineRecord, SalesOrderRecord, SalesOrderRef, SoIssueRef,
            SoLineAvailability, SoStatus,
        },
        stock::StockDocStatus,
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::sales::{CustomerFilter, CustomerSort, SalesOrderFilter, SalesOrderSort},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    document_event::DocumentEventResponse,
    pagination::{
        SortParam, normalize_search, page_request, serialize_opt_dt_to_3millis, sort_keys,
    },
    purchasing::{ItemRefResponse, UserRefResponse, nullable},
};

#[derive(Debug, Deserialize, Validate)]
pub struct CustomerListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub is_active: Option<bool>,
    pub sort: Option<SortParam<CustomerSort>>,
}

impl CustomerListQuery {
    pub fn into_filter(self) -> (CustomerFilter, PageRequest) {
        (
            CustomerFilter {
                q: normalize_search(self.q),
                is_active: self.is_active,
                sort: sort_keys(self.sort, SortKey::new(CustomerSort::Code, SortOrder::Asc)),
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateCustomerRequest {
    pub code: String,
    #[validate(length(max = 255, message = "Tên tối đa 255 ký tự"))]
    pub name: String,
    #[validate(length(max = 255, message = "Tên gọi khác tối đa 255 ký tự"))]
    pub alias: Option<String>,
    #[validate(length(max = 50, message = "Mã số thuế tối đa 50 ký tự"))]
    pub tax_code: Option<String>,
    #[validate(length(max = 500, message = "Địa chỉ tối đa 500 ký tự"))]
    pub address: Option<String>,
    #[validate(length(max = 50, message = "Số điện thoại tối đa 50 ký tự"))]
    pub phone: Option<String>,
    #[validate(length(max = 255, message = "Email tối đa 255 ký tự"))]
    pub email: Option<String>,
    #[validate(length(max = 255, message = "Người liên hệ tối đa 255 ký tự"))]
    pub contact_name: Option<String>,
    #[validate(range(min = 0, max = 365, message = "Số ngày nợ phải từ 0 đến 365"))]
    pub payment_term_days: Option<i32>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Default, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateCustomerRequest {
    pub code: Option<String>,
    #[validate(length(max = 255, message = "Tên tối đa 255 ký tự"))]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 255, message = "Tên gọi khác tối đa 255 ký tự"))]
    pub alias: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 50, message = "Mã số thuế tối đa 50 ký tự"))]
    pub tax_code: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 500, message = "Địa chỉ tối đa 500 ký tự"))]
    pub address: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 50, message = "Số điện thoại tối đa 50 ký tự"))]
    pub phone: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 255, message = "Email tối đa 255 ký tự"))]
    pub email: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 255, message = "Người liên hệ tối đa 255 ký tự"))]
    pub contact_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(range(min = 0, max = 365, message = "Số ngày nợ phải từ 0 đến 365"))]
    pub payment_term_days: Option<Option<i32>>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<Option<String>>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateCustomerAddressRequest {
    #[validate(length(max = 100, message = "Tên địa chỉ tối đa 100 ký tự"))]
    pub label: String,
    #[validate(length(max = 500, message = "Địa chỉ tối đa 500 ký tự"))]
    pub address: String,
    #[validate(length(max = 255, message = "Người liên hệ tối đa 255 ký tự"))]
    pub contact_name: Option<String>,
    #[validate(length(max = 50, message = "Số điện thoại tối đa 50 ký tự"))]
    pub phone: Option<String>,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Default, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateCustomerAddressRequest {
    #[validate(length(max = 100, message = "Tên địa chỉ tối đa 100 ký tự"))]
    pub label: Option<String>,
    #[validate(length(max = 500, message = "Địa chỉ tối đa 500 ký tự"))]
    pub address: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 255, message = "Người liên hệ tối đa 255 ký tự"))]
    pub contact_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 50, message = "Số điện thoại tối đa 50 ký tự"))]
    pub phone: Option<Option<String>>,
    pub is_default: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct CustomerResponse {
    pub id: Uuid,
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
    pub is_active: bool,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<CustomerRecord> for CustomerResponse {
    fn from(r: CustomerRecord) -> Self {
        Self {
            id: r.id,
            code: r.code,
            name: r.name,
            alias: r.alias,
            tax_code: r.tax_code,
            address: r.address,
            phone: r.phone,
            email: r.email,
            contact_name: r.contact_name,
            payment_term_days: r.payment_term_days,
            notes: r.notes,
            is_active: r.is_active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CustomerRefResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub is_active: bool,
}

impl From<CustomerRef> for CustomerRefResponse {
    fn from(c: CustomerRef) -> Self {
        Self {
            id: c.id,
            code: c.code,
            name: c.name,
            is_active: c.is_active,
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct CustomerAddressResponse {
    pub id: Uuid,
    pub label: String,
    pub address: String,
    pub contact_name: Option<String>,
    pub phone: Option<String>,
    pub is_default: bool,
}

impl From<CustomerAddressRecord> for CustomerAddressResponse {
    fn from(a: CustomerAddressRecord) -> Self {
        Self {
            id: a.id,
            label: a.label,
            address: a.address,
            contact_name: a.contact_name,
            phone: a.phone,
            is_default: a.is_default,
        }
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct SalesOrderListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<SoStatus>,
    pub customer_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Option<SortParam<SalesOrderSort>>,
}

impl SalesOrderListQuery {
    pub fn into_filter(self) -> (SalesOrderFilter, PageRequest) {
        let newest = SortKey::new(SalesOrderSort::OrderDate, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(SalesOrderSort::SoNumber, SortOrder::Desc));
        }
        (
            SalesOrderFilter {
                q: normalize_search(self.q),
                customer_id: self.customer_id,
                status: self.status,
                item_id: self.item_id,
                date_from: self.date_from,
                date_to: self.date_to,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct SoLineRequest {
    pub item_id: Uuid,
    pub uom_id: Uuid,
    pub ordered_qty: Decimal,
    pub unit_price: Decimal,
    pub vat_rate_pct: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateSalesOrderRequest {
    pub customer_id: Uuid,
    #[validate(length(max = 100, message = "Số PO của khách tối đa 100 ký tự"))]
    pub customer_po_no: Option<String>,
    pub order_date: Option<NaiveDate>,
    pub expected_delivery_date: Option<NaiveDate>,
    #[validate(length(max = 500, message = "Địa chỉ giao tối đa 500 ký tự"))]
    pub ship_address: Option<String>,
    #[validate(length(max = 255, message = "Người nhận tối đa 255 ký tự"))]
    pub ship_contact: Option<String>,
    #[validate(length(max = 50, message = "Số điện thoại tối đa 50 ký tự"))]
    pub ship_phone: Option<String>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub shipping_fee: Option<Decimal>,
    pub discount_amount: Option<Decimal>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[serde(default)]
    #[validate(nested)]
    pub lines: Vec<SoLineRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateSalesOrderRequest {
    pub revision: i32,
    pub customer_id: Option<Uuid>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 100, message = "Số PO của khách tối đa 100 ký tự"))]
    pub customer_po_no: Option<Option<String>>,
    pub order_date: Option<NaiveDate>,
    #[serde(default, deserialize_with = "nullable")]
    pub expected_delivery_date: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 500, message = "Địa chỉ giao tối đa 500 ký tự"))]
    pub ship_address: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 255, message = "Người nhận tối đa 255 ký tự"))]
    pub ship_contact: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 50, message = "Số điện thoại tối đa 50 ký tự"))]
    pub ship_phone: Option<Option<String>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub shipping_fee: Option<Decimal>,
    pub discount_amount: Option<Decimal>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<Option<String>>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateSoLineRequest {
    pub uom_id: Option<Uuid>,
    pub ordered_qty: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<Option<String>>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct RevisionRequest {
    pub revision: i32,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ReasonRequest {
    #[validate(length(max = 500, message = "Lý do tối đa 500 ký tự"))]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SalesOrderRefResponse {
    pub id: Uuid,
    pub so_number: String,
}

impl From<SalesOrderRef> for SalesOrderRefResponse {
    fn from(o: SalesOrderRef) -> Self {
        Self {
            id: o.id,
            so_number: o.so_number,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SalesOrderResponse {
    pub id: Uuid,
    pub so_number: String,
    pub customer: CustomerRefResponse,
    pub customer_po_no: Option<String>,
    pub status: SoStatus,
    pub order_date: NaiveDate,
    pub expected_delivery_date: Option<NaiveDate>,
    pub ship_address: Option<String>,
    pub ship_contact: Option<String>,
    pub ship_phone: Option<String>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub subtotal: Decimal,
    pub shipping_fee: Decimal,
    pub tax_amount: Decimal,
    pub discount_amount: Decimal,
    pub total_amount: Decimal,
    pub total_amount_vnd: Decimal,
    pub notes: Option<String>,
    pub revision: i32,
    pub line_count: u64,
    pub created_by: UserRefResponse,
    pub confirmed_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub confirmed_at: Option<DateTime<Utc>>,
    pub closed_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub closed_at: Option<DateTime<Utc>>,
    pub close_reason: Option<String>,
    pub cancelled_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<SalesOrderRecord> for SalesOrderResponse {
    fn from(r: SalesOrderRecord) -> Self {
        Self {
            id: r.id,
            so_number: r.so_number,
            customer: r.customer.into(),
            customer_po_no: r.customer_po_no,
            status: r.status,
            order_date: r.order_date,
            expected_delivery_date: r.expected_delivery_date,
            ship_address: r.ship_address,
            ship_contact: r.ship_contact,
            ship_phone: r.ship_phone,
            currency: r.currency,
            exchange_rate: r.exchange_rate.normalize(),
            subtotal: r.subtotal.normalize(),
            shipping_fee: r.shipping_fee.normalize(),
            tax_amount: r.tax_amount.normalize(),
            discount_amount: r.discount_amount.normalize(),
            total_amount: r.total_amount.normalize(),
            total_amount_vnd: r.total_amount_vnd.normalize(),
            notes: r.notes,
            revision: r.revision,
            line_count: r.line_count,
            created_by: r.created_by.into(),
            confirmed_by: r.confirmed_by.map(Into::into),
            confirmed_at: r.confirmed_at,
            closed_by: r.closed_by.map(Into::into),
            closed_at: r.closed_at,
            close_reason: r.close_reason,
            cancelled_by: r.cancelled_by.map(Into::into),
            cancelled_at: r.cancelled_at,
            cancel_reason: r.cancel_reason,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SalesOrderLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub item: ItemRefResponse,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub ordered_qty: Decimal,
    pub ordered_qty_base: Decimal,
    pub unit_price: Decimal,
    pub vat_rate_pct: Decimal,
    pub line_amount: Decimal,
    pub line_vat_amount: Decimal,
    pub line_amount_with_vat: Decimal,
    pub delivered_qty_base: Decimal,
    pub returned_qty_base: Decimal,
    pub remaining_qty_base: Decimal,
    pub notes: Option<String>,
}

impl From<SalesOrderLineRecord> for SalesOrderLineResponse {
    fn from(r: SalesOrderLineRecord) -> Self {
        Self {
            remaining_qty_base: r.remaining_qty_base().normalize(),
            id: r.id,
            line_no: r.line_no,
            item: r.item.into(),
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor.normalize(),
            ordered_qty: r.ordered_qty.normalize(),
            ordered_qty_base: r.ordered_qty_base.normalize(),
            unit_price: r.unit_price.normalize(),
            vat_rate_pct: r.vat_rate_pct.normalize(),
            line_amount: r.line_amount.normalize(),
            line_vat_amount: r.line_vat_amount.normalize(),
            line_amount_with_vat: r.line_amount_with_vat.normalize(),
            delivered_qty_base: r.delivered_qty_base.normalize(),
            returned_qty_base: r.returned_qty_base.normalize(),
            notes: r.notes,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SoIssueResponse {
    pub id: Uuid,
    pub issue_number: String,
    pub status: StockDocStatus,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub issued_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub posted_at: Option<DateTime<Utc>>,
}

impl From<SoIssueRef> for SoIssueResponse {
    fn from(i: SoIssueRef) -> Self {
        Self {
            id: i.id,
            issue_number: i.issue_number,
            status: i.status,
            issued_at: i.issued_at,
            posted_at: i.posted_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SalesOrderDetailResponse {
    #[serde(flatten)]
    pub order: SalesOrderResponse,
    pub lines: Vec<SalesOrderLineResponse>,
    pub issues: Vec<SoIssueResponse>,
    pub events: Vec<DocumentEventResponse>,
}

impl From<SalesOrderDetail> for SalesOrderDetailResponse {
    fn from(d: SalesOrderDetail) -> Self {
        Self {
            order: d.order.into(),
            lines: d.lines.into_iter().map(Into::into).collect(),
            issues: d.issues.into_iter().map(Into::into).collect(),
            events: d.events.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct SoAvailabilityResponse {
    pub line_id: Uuid,
    pub remaining_qty_base: Decimal,
    pub available_qty_base: Decimal,
    pub short_qty_base: Decimal,
}

impl From<SoLineAvailability> for SoAvailabilityResponse {
    fn from(a: SoLineAvailability) -> Self {
        Self {
            line_id: a.line_id,
            remaining_qty_base: a.remaining_qty_base,
            available_qty_base: a.available_qty_base,
            short_qty_base: a.short_qty_base,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn list_queries_parse_filters_and_default_sort() {
        let q: CustomerListQuery = serde_json::from_value(json!({})).unwrap();
        let (f, page) = q.into_filter();
        assert_eq!(f.sort, [SortKey::new(CustomerSort::Code, SortOrder::Asc)]);
        assert_eq!((page.page, page.page_size), (1, 20));

        let q: SalesOrderListQuery = serde_json::from_value(json!({
            "status": "PARTIALLY_DELIVERED", "date_from": "2026-12-01", "q": " so26 "
        }))
        .unwrap();
        let (f, _) = q.into_filter();
        assert_eq!(f.status, Some(SoStatus::PartiallyDelivered));
        assert_eq!(f.date_from, NaiveDate::from_ymd_opt(2026, 12, 1));
        assert_eq!(f.q.as_deref(), Some("so26"));
        assert_eq!(
            f.sort,
            [
                SortKey::new(SalesOrderSort::OrderDate, SortOrder::Desc),
                SortKey::new(SalesOrderSort::SoNumber, SortOrder::Desc),
            ]
        );
    }

    #[test]
    fn patches_tell_null_from_absent_and_still_check_length() {
        let req: UpdateCustomerRequest = serde_json::from_value(json!({
            "payment_term_days": null, "alias": null, "phone": "0909"
        }))
        .unwrap();
        assert!(req.validate().is_ok());
        assert_eq!(req.payment_term_days, Some(None));
        assert_eq!(req.alias, Some(None));
        assert_eq!(req.phone, Some(Some("0909".into())));
        assert_eq!(req.email, None);

        for body in [
            json!({"payment_term_days": 366}),
            json!({"payment_term_days": -1}),
            json!({"phone": "0".repeat(51)}),
        ] {
            let req: UpdateCustomerRequest = serde_json::from_value(body.clone()).unwrap();
            assert!(req.validate().is_err(), "{body}");
        }
    }

    #[test]
    fn order_patch_needs_a_revision_and_rejects_computed_fields() {
        for body in [
            json!({"notes": "x"}),
            json!({"revision": 1, "status": "CONFIRMED"}),
            json!({"revision": 1, "total_amount": 1}),
        ] {
            assert!(
                serde_json::from_value::<UpdateSalesOrderRequest>(body.clone()).is_err(),
                "{body}"
            );
        }
        assert!(serde_json::from_value::<RevisionRequest>(json!({})).is_err());
    }
}
