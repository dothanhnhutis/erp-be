use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        currency::Currency,
        customer_invoice::{
            CreditableLine, CustomerInvoiceDetail, CustomerInvoiceKind, CustomerInvoiceLineRecord,
            CustomerInvoiceLineType, CustomerInvoiceRecord, CustomerInvoiceRef,
            CustomerInvoiceStatus, CustomerSettlement, InvoiceIssueLineRef, InvoiceReturnLineRef,
            InvoiceableLine, SettlementSourceKind, SettlementTarget,
        },
        payable::InvoicePaymentStatus,
        vendor_payment::PaymentStatus,
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::customer_invoice::{
        CustomerInvoiceFilter, CustomerInvoiceSort, InvoiceableFilter,
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    pagination::{
        SortParam, normalize_search, page_request, serialize_opt_dt_to_3millis, sort_keys,
    },
    purchasing::{ItemRefResponse, UserRefResponse, nullable},
    sales::{CustomerRefResponse, SalesOrderRefResponse},
};

pub const MAX_PREFILL_DOCUMENTS: usize = 50;
pub const MAX_SETTLEMENTS: usize = 200;

#[derive(Debug, Deserialize, Validate)]
pub struct CustomerInvoiceListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub kind: Option<CustomerInvoiceKind>,
    pub status: Option<CustomerInvoiceStatus>,
    pub customer_id: Option<Uuid>,
    pub payment_status: Option<InvoicePaymentStatus>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Option<SortParam<CustomerInvoiceSort>>,
}

impl CustomerInvoiceListQuery {
    pub fn into_filter(self) -> (CustomerInvoiceFilter, PageRequest) {
        let newest = SortKey::new(CustomerInvoiceSort::InvoiceDate, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(
                CustomerInvoiceSort::InvoiceNumber,
                SortOrder::Desc,
            ));
        }
        (
            CustomerInvoiceFilter {
                q: normalize_search(self.q),
                kind: self.kind,
                status: self.status,
                customer_id: self.customer_id,
                payment_status: self.payment_status,
                date_from: self.date_from,
                date_to: self.date_to,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct InvoiceableQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    pub customer_id: Option<Uuid>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
}

impl InvoiceableQuery {
    pub fn into_filter(self) -> (InvoiceableFilter, PageRequest) {
        (
            InvoiceableFilter {
                customer_id: self.customer_id,
                q: normalize_search(self.q),
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct CreditableQuery {
    pub invoice_id: Uuid,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CustomerInvoiceLineRequest {
    pub issue_line_id: Option<Uuid>,
    pub return_line_id: Option<Uuid>,
    pub line_type: Option<CustomerInvoiceLineType>,
    #[validate(length(max = 255, message = "Nội dung dòng tối đa 255 ký tự"))]
    pub description: Option<String>,
    pub qty: Decimal,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateCustomerInvoiceRequest {
    pub kind: CustomerInvoiceKind,
    pub customer_id: Uuid,
    pub original_invoice_id: Option<Uuid>,
    #[validate(length(max = 20, message = "Ký hiệu hoá đơn tối đa 20 ký tự"))]
    pub series: Option<String>,
    #[validate(length(max = 50, message = "Số hoá đơn tối đa 50 ký tự"))]
    pub number: Option<String>,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub amount: Option<Decimal>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[serde(default)]
    pub issue_ids: Vec<Uuid>,
    #[serde(default)]
    pub return_ids: Vec<Uuid>,
    #[serde(default)]
    #[validate(nested)]
    pub lines: Vec<CustomerInvoiceLineRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateCustomerInvoiceRequest {
    pub revision: i32,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 20, message = "Ký hiệu hoá đơn tối đa 20 ký tự"))]
    pub series: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 50, message = "Số hoá đơn tối đa 50 ký tự"))]
    pub number: Option<Option<String>>,
    pub invoice_date: Option<NaiveDate>,
    #[serde(default, deserialize_with = "nullable")]
    pub due_date: Option<Option<NaiveDate>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub amount: Option<Decimal>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<Option<String>>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateCustomerInvoiceLineRequest {
    pub qty: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    #[validate(length(max = 255, message = "Nội dung dòng tối đa 255 ký tự"))]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<Option<String>>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct SettlementRequest {
    pub invoice_id: Uuid,
    pub amount: Decimal,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct SettleCreditNoteRequest {
    pub revision: i32,
    pub allocations: Vec<SettlementRequest>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct CustomerInvoiceRefResponse {
    pub id: Uuid,
    pub invoice_number: String,
    pub series: Option<String>,
    pub number: Option<String>,
    pub invoice_date: NaiveDate,
}

impl From<CustomerInvoiceRef> for CustomerInvoiceRefResponse {
    fn from(r: CustomerInvoiceRef) -> Self {
        Self {
            id: r.id,
            invoice_number: r.invoice_number,
            series: r.series,
            number: r.number,
            invoice_date: r.invoice_date,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CustomerInvoiceResponse {
    pub id: Uuid,
    pub invoice_number: String,
    pub kind: CustomerInvoiceKind,
    pub customer: CustomerRefResponse,
    pub original_invoice: Option<CustomerInvoiceRefResponse>,
    pub series: Option<String>,
    pub number: Option<String>,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub subtotal: Decimal,
    pub tax_amount: Decimal,
    pub total_amount: Decimal,
    pub total_amount_vnd: Decimal,
    pub paid_amount: Option<Decimal>,
    pub outstanding_amount: Option<Decimal>,
    pub payment_status: Option<InvoicePaymentStatus>,
    pub applied_amount: Option<Decimal>,
    pub unapplied_amount: Option<Decimal>,
    pub status: CustomerInvoiceStatus,
    pub notes: Option<String>,
    pub revision: i32,
    pub line_count: u64,
    pub issue_numbers: Vec<String>,
    pub so_numbers: Vec<String>,
    pub return_numbers: Vec<String>,
    pub created_by: UserRefResponse,
    pub posted_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub posted_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<CustomerInvoiceRecord> for CustomerInvoiceResponse {
    fn from(r: CustomerInvoiceRecord) -> Self {
        let unapplied_amount = r.unapplied_amount().map(|a| a.normalize());
        Self {
            id: r.id,
            invoice_number: r.invoice_number,
            kind: r.kind,
            customer: r.customer.into(),
            original_invoice: r.original_invoice.map(Into::into),
            series: r.series,
            number: r.number,
            invoice_date: r.invoice_date,
            due_date: r.due_date,
            currency: r.currency,
            exchange_rate: r.exchange_rate.normalize(),
            subtotal: r.subtotal.normalize(),
            tax_amount: r.tax_amount.normalize(),
            total_amount: r.total_amount.normalize(),
            total_amount_vnd: r.total_amount_vnd.normalize(),
            paid_amount: r.settlement.map(|s| s.paid_amount.normalize()),
            outstanding_amount: r.settlement.map(|s| s.outstanding_amount.normalize()),
            payment_status: r.settlement.map(|s| s.payment_status),
            applied_amount: r.applied_amount.map(|a| a.normalize()),
            unapplied_amount,
            status: r.status,
            notes: r.notes,
            revision: r.revision,
            line_count: r.line_count,
            issue_numbers: r.issue_numbers,
            so_numbers: r.so_numbers,
            return_numbers: r.return_numbers,
            created_by: r.created_by.into(),
            posted_by: r.posted_by.map(Into::into),
            posted_at: r.posted_at,
            cancelled_by: r.cancelled_by.map(Into::into),
            cancelled_at: r.cancelled_at,
            cancel_reason: r.cancel_reason,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct InvoiceIssueLineResponse {
    pub id: Uuid,
    pub issue_id: Uuid,
    pub issue_number: String,
    pub line_no: i32,
    pub lot_code: Option<String>,
}

impl From<InvoiceIssueLineRef> for InvoiceIssueLineResponse {
    fn from(r: InvoiceIssueLineRef) -> Self {
        Self {
            id: r.id,
            issue_id: r.issue_id,
            issue_number: r.issue_number,
            line_no: r.line_no,
            lot_code: r.lot_code,
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct InvoiceReturnLineResponse {
    pub id: Uuid,
    pub return_id: Uuid,
    pub return_number: String,
    pub line_no: i32,
    pub lot_code: Option<String>,
}

impl From<InvoiceReturnLineRef> for InvoiceReturnLineResponse {
    fn from(r: InvoiceReturnLineRef) -> Self {
        Self {
            id: r.id,
            return_id: r.return_id,
            return_number: r.return_number,
            line_no: r.line_no,
            lot_code: r.lot_code,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CustomerInvoiceLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub line_type: CustomerInvoiceLineType,
    pub issue_line: Option<InvoiceIssueLineResponse>,
    pub return_line: Option<InvoiceReturnLineResponse>,
    pub sales_order: Option<SalesOrderRefResponse>,
    pub item: Option<ItemRefResponse>,
    pub uom_code: Option<String>,
    pub uom_name: Option<String>,
    pub conversion_factor: Option<Decimal>,
    pub description: Option<String>,
    pub qty: Decimal,
    pub qty_base: Option<Decimal>,
    pub unit_price: Decimal,
    pub vat_rate_pct: Decimal,
    pub line_amount: Decimal,
    pub line_vat_amount: Decimal,
    pub notes: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<CustomerInvoiceLineRecord> for CustomerInvoiceLineResponse {
    fn from(r: CustomerInvoiceLineRecord) -> Self {
        Self {
            id: r.id,
            line_no: r.line_no,
            line_type: r.line_type,
            issue_line: r.issue_line.map(Into::into),
            return_line: r.return_line.map(Into::into),
            sales_order: r.sales_order.map(Into::into),
            item: r.item.map(Into::into),
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor.map(|f| f.normalize()),
            description: r.description,
            qty: r.qty.normalize(),
            qty_base: r.qty_base.map(|q| q.normalize()),
            unit_price: r.unit_price.normalize(),
            vat_rate_pct: r.vat_rate_pct.normalize(),
            line_amount: r.line_amount.normalize(),
            line_vat_amount: r.line_vat_amount.normalize(),
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct SettlementTargetResponse {
    pub id: Uuid,
    pub invoice_number: String,
    pub kind: CustomerInvoiceKind,
    pub series: Option<String>,
    pub number: Option<String>,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
}

impl From<SettlementTarget> for SettlementTargetResponse {
    fn from(t: SettlementTarget) -> Self {
        Self {
            id: t.id,
            invoice_number: t.invoice_number,
            kind: t.kind,
            series: t.series,
            number: t.number,
            invoice_date: t.invoice_date,
            due_date: t.due_date,
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct CustomerSettlementResponse {
    pub id: Uuid,
    pub amount: Decimal,
    pub source_kind: SettlementSourceKind,
    pub source_id: Uuid,
    pub source_number: String,
    pub source_date: NaiveDate,
    pub source_status: PaymentStatus,
    pub target: SettlementTargetResponse,
}

impl From<CustomerSettlement> for CustomerSettlementResponse {
    fn from(s: CustomerSettlement) -> Self {
        Self {
            id: s.id,
            amount: s.amount.normalize(),
            source_kind: s.source_kind,
            source_id: s.source_id,
            source_number: s.source_number,
            source_date: s.source_date,
            source_status: s.source_status,
            target: s.target.into(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CustomerInvoiceDetailResponse {
    #[serde(flatten)]
    pub invoice: CustomerInvoiceResponse,
    pub lines: Vec<CustomerInvoiceLineResponse>,
    pub settlements: Vec<CustomerSettlementResponse>,
}

impl From<CustomerInvoiceDetail> for CustomerInvoiceDetailResponse {
    fn from(d: CustomerInvoiceDetail) -> Self {
        Self {
            invoice: d.invoice.into(),
            lines: d.lines.into_iter().map(Into::into).collect(),
            settlements: d.settlements.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct InvoiceableLineResponse {
    pub issue_line_id: Uuid,
    pub issue_id: Uuid,
    pub issue_number: String,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub issued_at: DateTime<Utc>,
    pub customer: CustomerRefResponse,
    pub so_id: Option<Uuid>,
    pub so_number: Option<String>,
    pub line_no: i32,
    pub item: ItemRefResponse,
    pub lot_code: Option<String>,
    pub uom_code: String,
    pub issued_qty: Decimal,
    pub invoiced_qty: Decimal,
    pub remaining_qty: Decimal,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Decimal,
    pub currency: Currency,
}

impl From<InvoiceableLine> for InvoiceableLineResponse {
    fn from(l: InvoiceableLine) -> Self {
        let (so_id, so_number) = match l.sales_order {
            Some(so) => (Some(so.id), Some(so.so_number)),
            None => (None, None),
        };
        Self {
            issue_line_id: l.issue_line_id,
            issue_id: l.issue_id,
            issue_number: l.issue_number,
            issued_at: l.issued_at,
            customer: l.customer.into(),
            so_id,
            so_number,
            line_no: l.line_no,
            item: l.item.into(),
            lot_code: l.lot_code,
            uom_code: l.uom_code,
            issued_qty: l.issued_qty.normalize(),
            invoiced_qty: l.invoiced_qty.normalize(),
            remaining_qty: l.remaining_qty.normalize(),
            unit_price: l.unit_price.map(|p| p.normalize()),
            vat_rate_pct: l.vat_rate_pct.normalize(),
            currency: l.currency,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CreditableLineResponse {
    pub return_line_id: Uuid,
    pub return_id: Uuid,
    pub return_number: String,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub returned_at: DateTime<Utc>,
    pub line_no: i32,
    pub item: ItemRefResponse,
    pub lot_code: Option<String>,
    pub uom_code: String,
    pub returned_qty: Decimal,
    pub credited_qty: Decimal,
    pub remaining_qty: Decimal,
    pub unit_price: Decimal,
    pub vat_rate_pct: Decimal,
}

impl From<CreditableLine> for CreditableLineResponse {
    fn from(l: CreditableLine) -> Self {
        Self {
            return_line_id: l.return_line_id,
            return_id: l.return_id,
            return_number: l.return_number,
            returned_at: l.returned_at,
            line_no: l.line_no,
            item: l.item.into(),
            lot_code: l.lot_code,
            uom_code: l.uom_code,
            returned_qty: l.returned_qty.normalize(),
            credited_qty: l.credited_qty.normalize(),
            remaining_qty: l.remaining_qty.normalize(),
            unit_price: l.unit_price.normalize(),
            vat_rate_pct: l.vat_rate_pct.normalize(),
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use domain::entities::{customer::CustomerRef, purchase_order::UserRef};
    use serde_json::json;

    use super::*;

    fn record(kind: CustomerInvoiceKind) -> CustomerInvoiceRecord {
        CustomerInvoiceRecord {
            id: Uuid::nil(),
            invoice_number: "CN2612-0001".into(),
            kind,
            customer: CustomerRef {
                id: Uuid::nil(),
                code: "KH01".into(),
                name: "Khách 01".into(),
                is_active: true,
            },
            original_invoice: None,
            series: None,
            number: Some("0000123".into()),
            invoice_date: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            due_date: None,
            currency: Currency::Vnd,
            exchange_rate: Decimal::ONE,
            subtotal: "100.00".parse().unwrap(),
            tax_amount: "10.00".parse().unwrap(),
            total_amount: "110.00".parse().unwrap(),
            total_amount_vnd: "110.00".parse().unwrap(),
            settlement: None,
            applied_amount: Some("40.00".parse().unwrap()),
            status: CustomerInvoiceStatus::Posted,
            notes: None,
            revision: 3,
            line_count: 1,
            issue_numbers: vec![],
            so_numbers: vec![],
            return_numbers: vec!["CR2612-0001".into()],
            created_by: UserRef {
                id: Uuid::nil(),
                username: None,
                email: "a@b.vn".into(),
            },
            posted_by: None,
            posted_at: None,
            cancelled_by: None,
            cancelled_at: None,
            cancel_reason: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn credit_note_reports_applied_and_unapplied_amounts() {
        let value = serde_json::to_value(CustomerInvoiceResponse::from(record(
            CustomerInvoiceKind::CreditNote,
        )))
        .unwrap();
        assert_eq!(value["kind"], "CREDIT_NOTE");
        assert_eq!(value["applied_amount"], "40");
        assert_eq!(value["unapplied_amount"], "70");
        assert_eq!(value["paid_amount"], json!(null));
        assert_eq!(value["payment_status"], json!(null));
        assert_eq!(value["customer"]["code"], "KH01");
    }

    #[test]
    fn update_request_tells_null_from_missing() {
        let req: UpdateCustomerInvoiceRequest =
            serde_json::from_value(json!({"revision": 2, "number": null, "notes": "x"})).unwrap();
        assert_eq!(req.number, Some(None));
        assert_eq!(req.series, None);
        assert_eq!(req.notes, Some(Some("x".into())));
        assert!(
            serde_json::from_value::<UpdateCustomerInvoiceRequest>(json!({"number": "1"})).is_err()
        );
    }
}
