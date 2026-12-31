use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        currency::Currency,
        einvoice::{EInvoiceLine, EInvoiceLineKind, InvoiceXmlCheck, XmlIssue},
        lot_cost::{
            CostConsumption, CostInvoiceRef, LotCostAdjustmentDetail, LotCostAdjustmentRecord,
        },
        payable::InvoicePaymentStatus,
        stock::{MovementType, StockDocStatus},
        stock_issue::IssueType,
        vendor_invoice::{
            InvoiceGrLineRef, InvoiceLineType, InvoiceMatch, InvoiceStatus, MatchIssue, MatchLine,
            MatchPoLine, MatchStatus, UninvoicedLine, VendorInvoiceDetail, VendorInvoiceLineRecord,
            VendorInvoiceRecord,
        },
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::{
        lot_cost::LotCostFilter,
        vendor_invoice::{UninvoicedFilter, VendorInvoiceFilter, VendorInvoiceSort},
    },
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
    production::ProductionOrderRefResponse,
    purchasing::{ItemRefResponse, UserRefResponse, VendorRefResponse, nullable},
    stock::{CoaResponse, LotSummaryResponse, StockDocResponse},
};

pub const MAX_PREFILL_RECEIPTS: usize = 50;

#[derive(Debug, Deserialize, Validate)]
pub struct VendorInvoiceListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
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
    pub sort: Option<SortParam<VendorInvoiceSort>>,
}

impl VendorInvoiceListQuery {
    pub fn into_filter(self) -> (VendorInvoiceFilter, PageRequest) {
        let newest = SortKey::new(VendorInvoiceSort::InvoiceDate, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(
                VendorInvoiceSort::InvoiceNumber,
                SortOrder::Desc,
            ));
        }
        (
            VendorInvoiceFilter {
                q: normalize_search(self.q),
                status: self.status,
                match_status: self.match_status,
                vendor_id: self.vendor_id,
                gr_id: self.gr_id,
                item_id: self.item_id,
                date_from: self.date_from,
                date_to: self.date_to,
                payment_status: self.payment_status,
                overdue: self.overdue,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct UninvoicedQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    pub vendor_id: Option<Uuid>,
    pub gr_id: Option<Uuid>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
}

impl UninvoicedQuery {
    pub fn into_filter(self) -> (UninvoicedFilter, PageRequest) {
        (
            UninvoicedFilter {
                vendor_id: self.vendor_id,
                gr_id: self.gr_id,
                q: normalize_search(self.q),
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct CostAdjustmentListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    pub lot_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub invoice_id: Option<Uuid>,
    pub vendor_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
}

impl CostAdjustmentListQuery {
    pub fn into_filter(self) -> (LotCostFilter, PageRequest) {
        (
            LotCostFilter {
                lot_id: self.lot_id,
                item_id: self.item_id,
                invoice_id: self.invoice_id,
                vendor_id: self.vendor_id,
                date_from: self.date_from,
                date_to: self.date_to,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct InvoiceLineRequest {
    pub gr_line_id: Option<Uuid>,
    pub line_type: Option<InvoiceLineType>,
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
pub struct CreateVendorInvoiceRequest {
    pub vendor_id: Uuid,
    #[validate(length(max = 20, message = "Ký hiệu hoá đơn tối đa 20 ký tự"))]
    pub series: Option<String>,
    #[validate(length(max = 50, message = "Số hoá đơn tối đa 50 ký tự"))]
    pub number: String,
    pub invoice_date: NaiveDate,
    pub received_date: Option<NaiveDate>,
    pub due_date: Option<NaiveDate>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[serde(default)]
    pub gr_ids: Vec<Uuid>,
    #[serde(default)]
    #[validate(nested)]
    pub lines: Vec<InvoiceLineRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateVendorInvoiceRequest {
    #[validate(length(max = 20, message = "Ký hiệu hoá đơn tối đa 20 ký tự"))]
    pub series: Option<String>,
    #[validate(length(max = 50, message = "Số hoá đơn tối đa 50 ký tự"))]
    pub number: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    #[serde(default, deserialize_with = "nullable")]
    pub received_date: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "nullable")]
    pub due_date: Option<Option<NaiveDate>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateInvoiceLineRequest {
    pub qty: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    #[validate(length(max = 255, message = "Nội dung dòng tối đa 255 ký tự"))]
    pub description: Option<String>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct InvoiceReasonRequest {
    #[validate(length(max = 500, message = "Lý do tối đa 500 ký tự"))]
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct VendorInvoiceResponse {
    pub id: Uuid,
    pub invoice_number: String,
    pub vendor: VendorRefResponse,
    pub series: Option<String>,
    pub number: String,
    pub invoice_date: NaiveDate,
    pub received_date: Option<NaiveDate>,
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
    pub invoice_file: Option<CoaResponse>,
    pub xml_file: Option<CoaResponse>,
    pub status: InvoiceStatus,
    pub match_status: Option<MatchStatus>,
    pub notes: Option<String>,
    pub line_count: u64,
    pub gr_numbers: Vec<String>,
    pub created_by: UserRefResponse,
    pub submitted_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub submitted_at: Option<DateTime<Utc>>,
    pub approved_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub approved_at: Option<DateTime<Utc>>,
    pub rejected_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub rejected_at: Option<DateTime<Utc>>,
    pub reject_reason: Option<String>,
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

impl From<VendorInvoiceRecord> for VendorInvoiceResponse {
    fn from(r: VendorInvoiceRecord) -> Self {
        Self {
            id: r.id,
            invoice_number: r.invoice_number,
            vendor: r.vendor.into(),
            series: r.series,
            number: r.number,
            invoice_date: r.invoice_date,
            received_date: r.received_date,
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
            invoice_file: r.file.map(Into::into),
            xml_file: r.xml_file.map(Into::into),
            status: r.status,
            match_status: r.match_status,
            notes: r.notes,
            line_count: r.line_count,
            gr_numbers: r.gr_numbers,
            created_by: r.created_by.into(),
            submitted_by: r.submitted_by.map(Into::into),
            submitted_at: r.submitted_at,
            approved_by: r.approved_by.map(Into::into),
            approved_at: r.approved_at,
            rejected_by: r.rejected_by.map(Into::into),
            rejected_at: r.rejected_at,
            reject_reason: r.reject_reason,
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
pub struct InvoiceGrLineResponse {
    pub id: Uuid,
    pub gr_id: Uuid,
    pub gr_number: String,
    pub gr_status: StockDocStatus,
    pub line_no: i32,
    pub received_qty: Decimal,
    pub unit_cost: Decimal,
    pub lot_id: Option<Uuid>,
    pub lot_code: Option<String>,
    pub po_number: Option<String>,
    pub po_unit_price: Option<Decimal>,
}

impl From<InvoiceGrLineRef> for InvoiceGrLineResponse {
    fn from(g: InvoiceGrLineRef) -> Self {
        Self {
            id: g.id,
            gr_id: g.gr_id,
            gr_number: g.gr_number,
            gr_status: g.gr_status,
            line_no: g.line_no,
            received_qty: g.received_qty.normalize(),
            unit_cost: g.unit_cost.normalize(),
            lot_id: g.lot_id,
            lot_code: g.lot_code,
            po_number: g.po_number,
            po_unit_price: g.po_unit_price.map(|p| p.normalize()),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct VendorInvoiceLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub line_type: InvoiceLineType,
    pub gr_line: Option<InvoiceGrLineResponse>,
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

impl From<VendorInvoiceLineRecord> for VendorInvoiceLineResponse {
    fn from(r: VendorInvoiceLineRecord) -> Self {
        Self {
            id: r.id,
            line_no: r.line_no,
            line_type: r.line_type,
            gr_line: r.gr_line.map(Into::into),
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

#[derive(Debug, Serialize)]
pub struct VendorInvoiceDetailResponse {
    #[serde(flatten)]
    pub invoice: VendorInvoiceResponse,
    pub lines: Vec<VendorInvoiceLineResponse>,
    pub events: Vec<DocumentEventResponse>,
    pub xml_check: Option<InvoiceXmlCheckResponse>,
}

impl From<VendorInvoiceDetail> for VendorInvoiceDetailResponse {
    fn from(d: VendorInvoiceDetail) -> Self {
        Self {
            invoice: d.invoice.into(),
            lines: d.lines.into_iter().map(Into::into).collect(),
            events: d.events.into_iter().map(Into::into).collect(),
            xml_check: d.xml_check.map(Into::into),
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct XmlLineResponse {
    pub line_no: i32,
    pub kind: EInvoiceLineKind,
    pub code: Option<String>,
    pub name: Option<String>,
    pub uom: Option<String>,
    pub qty: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub amount: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
}

impl From<EInvoiceLine> for XmlLineResponse {
    fn from(l: EInvoiceLine) -> Self {
        Self {
            line_no: l.line_no,
            unit_price: l.net_unit_price().map(|p| p.normalize()),
            kind: l.kind,
            code: l.code,
            name: l.name,
            uom: l.uom,
            qty: l.qty,
            amount: l.amount,
            vat_rate_pct: l.vat_rate_pct,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum XmlIssueCode {
    SellerTaxCode,
    Series,
    Number,
    InvoiceDate,
    Currency,
    LinePrice,
    LineVat,
    LineQty,
    LineUnmatched,
    XmlLineUnmatched,
    Total,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct XmlIssueResponse {
    pub code: XmlIssueCode,
    pub blocking: bool,
    pub line_no: Option<i32>,
    pub invoice: Option<String>,
    pub xml: Option<String>,
}

impl From<XmlIssue> for XmlIssueResponse {
    fn from(i: XmlIssue) -> Self {
        let blocking = i.is_blocking();
        let number = |d: Decimal| Some(d.normalize().to_string());
        let (code, line_no, invoice, xml) = match i {
            XmlIssue::SellerTaxCode { vendor, xml } => {
                (XmlIssueCode::SellerTaxCode, None, Some(vendor), Some(xml))
            }
            XmlIssue::Series { invoice, xml } => (XmlIssueCode::Series, None, invoice, Some(xml)),
            XmlIssue::Number { invoice, xml } => {
                (XmlIssueCode::Number, None, Some(invoice), Some(xml))
            }
            XmlIssue::InvoiceDate { invoice, xml } => (
                XmlIssueCode::InvoiceDate,
                None,
                Some(invoice.to_string()),
                Some(xml.to_string()),
            ),
            XmlIssue::Currency { invoice, xml } => (
                XmlIssueCode::Currency,
                None,
                Some(invoice.as_str().to_owned()),
                Some(xml),
            ),
            XmlIssue::LinePrice {
                line_no,
                invoice,
                xml,
            } => (
                XmlIssueCode::LinePrice,
                Some(line_no),
                number(invoice),
                number(xml),
            ),
            XmlIssue::LineVat {
                line_no,
                invoice,
                xml,
            } => (
                XmlIssueCode::LineVat,
                Some(line_no),
                number(invoice),
                number(xml),
            ),
            XmlIssue::LineQty {
                line_no,
                invoice,
                xml,
            } => (
                XmlIssueCode::LineQty,
                Some(line_no),
                number(invoice),
                number(xml),
            ),
            XmlIssue::LineUnmatched { line_no } => {
                (XmlIssueCode::LineUnmatched, Some(line_no), None, None)
            }
            XmlIssue::XmlLineUnmatched { xml_line_no } => (
                XmlIssueCode::XmlLineUnmatched,
                Some(xml_line_no),
                None,
                None,
            ),
            XmlIssue::Total { invoice, xml } => {
                (XmlIssueCode::Total, None, number(invoice), number(xml))
            }
        };
        Self {
            code,
            blocking,
            line_no,
            invoice,
            xml,
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct XmlSuggestionResponse {
    pub line_id: Uuid,
    pub xml_line_no: i32,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct InvoiceXmlCheckResponse {
    pub blocked: bool,
    pub seller_name: Option<String>,
    pub seller_tax_code: Option<String>,
    pub series: Option<String>,
    pub number: String,
    pub invoice_date: Option<NaiveDate>,
    pub currency: Option<String>,
    pub subtotal: Option<Decimal>,
    pub tax_amount: Option<Decimal>,
    pub total_amount: Decimal,
    pub lines: Vec<XmlLineResponse>,
    pub suggestions: Vec<XmlSuggestionResponse>,
    pub issues: Vec<XmlIssueResponse>,
}

impl From<InvoiceXmlCheck> for InvoiceXmlCheckResponse {
    fn from(c: InvoiceXmlCheck) -> Self {
        Self {
            blocked: c.is_blocked(),
            seller_name: c.xml.seller_name,
            seller_tax_code: c.xml.seller_tax_code,
            series: c.xml.series,
            number: c.xml.number,
            invoice_date: c.xml.invoice_date,
            currency: c.xml.currency,
            subtotal: c.xml.subtotal,
            tax_amount: c.xml.tax_amount,
            total_amount: c.xml.total_amount,
            lines: c.xml.lines.into_iter().map(Into::into).collect(),
            suggestions: c
                .suggestions
                .into_iter()
                .map(|(line_id, xml_line_no)| XmlSuggestionResponse {
                    line_id,
                    xml_line_no,
                })
                .collect(),
            issues: c.issues.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyXmlLineRequest {
    pub line_id: Uuid,
    pub xml_line_no: i32,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ApplyXmlRequest {
    #[validate(length(
        min = 1,
        max = 500,
        message = "Vui lòng chọn từ 1 đến 500 dòng để lấy giá theo XML"
    ))]
    pub lines: Vec<ApplyXmlLineRequest>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "code", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MatchIssueResponse {
    GrNotPosted {
        blocking: bool,
        gr_status: StockDocStatus,
    },
    OtherVendor {
        blocking: bool,
    },
    NotFromPo {
        blocking: bool,
    },
    CurrencyMismatch {
        blocking: bool,
        gr_currency: Currency,
    },
    OverInvoiced {
        blocking: bool,
        remaining: Decimal,
    },
    PriceVariance {
        blocking: bool,
        gr_price: Decimal,
        invoice_price: Decimal,
        diff_pct: Option<Decimal>,
    },
    PoPriceVariance {
        blocking: bool,
        po_price: Decimal,
        invoice_price: Decimal,
        diff_pct: Option<Decimal>,
    },
    QtyOverOrdered {
        blocking: bool,
        ordered_qty_base: Decimal,
        invoiced_qty_base: Decimal,
    },
}

impl From<MatchIssue> for MatchIssueResponse {
    fn from(i: MatchIssue) -> Self {
        let blocking = i.is_blocking();
        match i {
            MatchIssue::GrNotPosted(gr_status) => Self::GrNotPosted {
                blocking,
                gr_status,
            },
            MatchIssue::OtherVendor => Self::OtherVendor { blocking },
            MatchIssue::NotFromPo => Self::NotFromPo { blocking },
            MatchIssue::CurrencyMismatch(gr_currency) => Self::CurrencyMismatch {
                blocking,
                gr_currency,
            },
            MatchIssue::OverInvoiced { remaining } => Self::OverInvoiced {
                blocking,
                remaining: remaining.normalize(),
            },
            MatchIssue::PriceVariance {
                gr_price,
                invoice_price,
                diff_pct,
            } => Self::PriceVariance {
                blocking,
                gr_price: gr_price.normalize(),
                invoice_price: invoice_price.normalize(),
                diff_pct: diff_pct.map(|d| d.normalize()),
            },
            MatchIssue::PoPriceVariance {
                po_price,
                invoice_price,
                diff_pct,
            } => Self::PoPriceVariance {
                blocking,
                po_price: po_price.normalize(),
                invoice_price: invoice_price.normalize(),
                diff_pct: diff_pct.map(|d| d.normalize()),
            },
            MatchIssue::QtyOverOrdered {
                ordered_qty_base,
                invoiced_qty_base,
            } => Self::QtyOverOrdered {
                blocking,
                ordered_qty_base: ordered_qty_base.normalize(),
                invoiced_qty_base: invoiced_qty_base.normalize(),
            },
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct MatchPoLineResponse {
    pub po_id: Uuid,
    pub po_number: String,
    pub line_no: i32,
    pub ordered_qty: Decimal,
    pub ordered_qty_base: Decimal,
    pub unit_price: Decimal,
    pub uom_code: String,
}

impl From<MatchPoLine> for MatchPoLineResponse {
    fn from(p: MatchPoLine) -> Self {
        Self {
            po_id: p.po_id,
            po_number: p.po_number,
            line_no: p.line_no,
            ordered_qty: p.ordered_qty.normalize(),
            ordered_qty_base: p.ordered_qty_base.normalize(),
            unit_price: p.unit_price.normalize(),
            uom_code: p.uom_code,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct MatchLineResponse {
    pub line_id: Uuid,
    pub line_no: i32,
    pub item: ItemRefResponse,
    pub uom_code: String,
    pub po_line: Option<MatchPoLineResponse>,
    pub gr_line: InvoiceGrLineResponse,
    pub gr_currency: Currency,
    pub invoiced_elsewhere_qty: Decimal,
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub price_diff_pct: Option<Decimal>,
    pub po_price_diff_pct: Option<Decimal>,
    pub blocked: bool,
    pub has_variance: bool,
    pub issues: Vec<MatchIssueResponse>,
}

impl From<MatchLine> for MatchLineResponse {
    fn from(l: MatchLine) -> Self {
        let blocked = l.is_blocked();
        let has_variance = l.has_variance();
        Self {
            line_id: l.line_id,
            line_no: l.line_no,
            item: l.item.into(),
            uom_code: l.uom_code,
            po_line: l.po_line.map(Into::into),
            gr_line: l.gr_line.into(),
            gr_currency: l.gr_currency,
            invoiced_elsewhere_qty: l.invoiced_elsewhere_qty.normalize(),
            qty: l.qty.normalize(),
            unit_price: l.unit_price.normalize(),
            price_diff_pct: l.price_diff_pct.map(|d| d.normalize()),
            po_price_diff_pct: l.po_price_diff_pct.map(|d| d.normalize()),
            blocked,
            has_variance,
            issues: l.issues.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct InvoiceMatchResponse {
    pub match_status: MatchStatus,
    pub blocked: bool,
    pub lines: Vec<MatchLineResponse>,
}

impl From<InvoiceMatch> for InvoiceMatchResponse {
    fn from(m: InvoiceMatch) -> Self {
        Self {
            match_status: m.status(),
            blocked: m.is_blocked(),
            lines: m.lines.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct UninvoicedLineResponse {
    pub gr_line_id: Uuid,
    pub gr_id: Uuid,
    pub gr_number: String,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub received_at: DateTime<Utc>,
    pub vendor: VendorRefResponse,
    pub po_number: String,
    pub po_unit_price: Decimal,
    pub line_no: i32,
    pub item: ItemRefResponse,
    pub uom_code: String,
    pub received_qty: Decimal,
    pub invoiced_qty: Decimal,
    pub remaining_qty: Decimal,
    pub unit_cost: Decimal,
    pub currency: Currency,
    pub lot_code: Option<String>,
}

impl From<UninvoicedLine> for UninvoicedLineResponse {
    fn from(l: UninvoicedLine) -> Self {
        Self {
            gr_line_id: l.gr_line_id,
            gr_id: l.gr_id,
            gr_number: l.gr_number,
            received_at: l.received_at,
            vendor: l.vendor.into(),
            po_number: l.po_number,
            po_unit_price: l.po_unit_price.normalize(),
            line_no: l.line_no,
            item: l.item.into(),
            uom_code: l.uom_code,
            received_qty: l.received_qty.normalize(),
            invoiced_qty: l.invoiced_qty.normalize(),
            remaining_qty: l.remaining_qty.normalize(),
            unit_cost: l.unit_cost.normalize(),
            currency: l.currency,
            lot_code: l.lot_code,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CostInvoiceRefResponse {
    pub id: Uuid,
    pub invoice_number: String,
    pub vendor: VendorRefResponse,
    pub series: Option<String>,
    pub number: String,
}

impl From<CostInvoiceRef> for CostInvoiceRefResponse {
    fn from(r: CostInvoiceRef) -> Self {
        Self {
            id: r.id,
            invoice_number: r.invoice_number,
            vendor: r.vendor.into(),
            series: r.series,
            number: r.number,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CostAdjustmentResponse {
    pub id: Uuid,
    pub lot: LotSummaryResponse,
    pub item: ItemRefResponse,
    pub invoice: CostInvoiceRefResponse,
    pub reverses_adjustment_id: Option<Uuid>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub adjusted_at: DateTime<Utc>,
    pub lot_qty_base: Decimal,
    pub amount_vnd: Decimal,
    pub unit_cost_delta_vnd: Decimal,
    pub old_unit_cost_vnd: Decimal,
    pub new_unit_cost_vnd: Decimal,
    pub remaining_qty_base: Decimal,
    pub remaining_value_vnd: Decimal,
    pub consumed_qty_base: Decimal,
    pub consumed_value_vnd: Decimal,
    pub created_by: UserRefResponse,
}

impl From<LotCostAdjustmentRecord> for CostAdjustmentResponse {
    fn from(r: LotCostAdjustmentRecord) -> Self {
        Self {
            id: r.id,
            lot: r.lot.into(),
            item: r.item.into(),
            invoice: r.invoice.into(),
            reverses_adjustment_id: r.reverses_adjustment_id,
            adjusted_at: r.adjusted_at,
            lot_qty_base: r.lot_qty_base.normalize(),
            amount_vnd: r.amount_vnd.normalize(),
            unit_cost_delta_vnd: r.unit_cost_delta_vnd.normalize(),
            old_unit_cost_vnd: r.old_unit_cost_vnd.normalize(),
            new_unit_cost_vnd: r.new_unit_cost_vnd.normalize(),
            remaining_qty_base: r.remaining_qty_base.normalize(),
            remaining_value_vnd: r.remaining_value_vnd.normalize(),
            consumed_qty_base: r.consumed_qty_base.normalize(),
            consumed_value_vnd: r.consumed_value_vnd.normalize(),
            created_by: r.created_by.into(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CostConsumptionResponse {
    pub document: StockDocResponse,
    pub movement_type: MovementType,
    pub issue_type: Option<IssueType>,
    pub production_order: Option<ProductionOrderRefResponse>,
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
}

impl From<CostConsumption> for CostConsumptionResponse {
    fn from(c: CostConsumption) -> Self {
        Self {
            document: c.document.into(),
            movement_type: c.movement_type,
            issue_type: c.issue_type,
            production_order: c.production_order.map(Into::into),
            qty_base: c.qty_base.normalize(),
            value_vnd: c.value_vnd.normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CostAdjustmentDetailResponse {
    #[serde(flatten)]
    pub adjustment: CostAdjustmentResponse,
    pub consumption: Vec<CostConsumptionResponse>,
}

impl From<LotCostAdjustmentDetail> for CostAdjustmentDetailResponse {
    fn from(d: LotCostAdjustmentDetail) -> Self {
        Self {
            adjustment: d.adjustment.into(),
            consumption: d.consumption.into_iter().map(Into::into).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn list_defaults_to_newest_invoice_then_number() {
        let q: VendorInvoiceListQuery = serde_json::from_value(json!({})).unwrap();
        let (filter, _) = q.into_filter();
        assert_eq!(
            filter.sort,
            [
                SortKey::new(VendorInvoiceSort::InvoiceDate, SortOrder::Desc),
                SortKey::new(VendorInvoiceSort::InvoiceNumber, SortOrder::Desc),
            ]
        );
        let q: VendorInvoiceListQuery = serde_json::from_value(json!({
            "status": "PENDING_APPROVAL", "match_status": "VARIANCE", "sort": "due_date",
            "q": " vi "
        }))
        .unwrap();
        let (filter, _) = q.into_filter();
        assert_eq!(filter.status, Some(InvoiceStatus::PendingApproval));
        assert_eq!(filter.match_status, Some(MatchStatus::Variance));
        assert_eq!(
            filter.sort,
            [SortKey::new(VendorInvoiceSort::DueDate, SortOrder::Asc)]
        );
        assert_eq!(filter.q.as_deref(), Some("vi"));
    }

    #[test]
    fn requests_reject_unknown_fields_and_parse_nullables() {
        let req: CreateVendorInvoiceRequest = serde_json::from_value(json!({
            "vendor_id": Uuid::now_v7(), "number": "0000123", "invoice_date": "2026-12-01",
            "gr_ids": [Uuid::now_v7()]
        }))
        .unwrap();
        assert!(req.lines.is_empty());
        for body in [
            json!({"status": "POSTED"}),
            json!({"vendor_id": Uuid::now_v7()}),
        ] {
            assert!(serde_json::from_value::<UpdateVendorInvoiceRequest>(body).is_err());
        }
        let patch: UpdateVendorInvoiceRequest =
            serde_json::from_value(json!({"due_date": null})).unwrap();
        assert_eq!(patch.due_date, Some(None));
        assert_eq!(patch.received_date, None);
        assert!(
            serde_json::from_value::<UpdateInvoiceLineRequest>(
                json!({"gr_line_id": Uuid::now_v7()})
            )
            .is_err()
        );
        let line: InvoiceLineRequest = serde_json::from_value(json!({
            "line_type": "FREIGHT", "description": "Vận chuyển", "qty": 1, "unit_price": "500000"
        }))
        .unwrap();
        assert_eq!(line.line_type, Some(InvoiceLineType::Freight));
    }

    #[test]
    fn match_issue_is_tagged_with_blocking_flag() {
        let v = serde_json::to_value(MatchIssueResponse::from(MatchIssue::PriceVariance {
            gr_price: Decimal::new(10000, 0),
            invoice_price: Decimal::new(10500, 0),
            diff_pct: Some(Decimal::new(5, 0)),
        }))
        .unwrap();
        assert_eq!(
            v,
            json!({"code": "PRICE_VARIANCE", "blocking": false, "gr_price": "10000",
                   "invoice_price": "10500", "diff_pct": "5"})
        );
        let v = serde_json::to_value(MatchIssueResponse::from(MatchIssue::OverInvoiced {
            remaining: Decimal::new(25, 1),
        }))
        .unwrap();
        assert_eq!(
            v,
            json!({"code": "OVER_INVOICED", "blocking": true, "remaining": "2.5"})
        );
    }
}
