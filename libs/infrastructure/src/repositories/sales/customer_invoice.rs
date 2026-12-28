use std::{collections::HashMap, str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        currency::Currency,
        customer_invoice::{
            CreditableLine, CustomerInvoiceDetail, CustomerInvoiceKind, CustomerInvoiceLineRecord,
            CustomerInvoiceLineType, CustomerInvoiceRecord, CustomerInvoiceRef,
            CustomerInvoiceStatus, CustomerSettlement, InvoiceIssueLineRef, InvoiceReturnLineRef,
            InvoiceableLine, SettlementSourceKind, SettlementTarget, invoice_qty,
        },
        payable::{InvoicePaymentStatus, InvoiceSettlement},
        purchase_order::UserRef,
        stock::StockDocStatus,
        vendor_payment::PaymentStatus,
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        customer_invoice::{
            CustomerInvoiceFilter, CustomerInvoiceLinePatch, CustomerInvoiceLineRejection,
            CustomerInvoiceLineTarget, CustomerInvoicePatch, CustomerInvoiceRepo,
            CustomerInvoiceSort, CustomerInvoiceWrite, InvoiceableFilter, NewCustomerInvoice,
            NewCustomerInvoiceLine, NewSettlement, SettlementRejection,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder, Transaction,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{CUSTOMER_COLUMNS, CustomerCols, sales_order_ref};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::line_order::{LineTable, apply_order},
    repositories::{
        catalog::count,
        purchasing::item_ref,
        stock::{ITEM_COLUMNS, ItemCols, user_ref},
    },
};

type Write<T> = CustomerInvoiceWrite<T>;
type Rejection = CustomerInvoiceLineRejection;

pub(crate) const DEBT_PAID: &str = "COALESCE((SELECT sum(xs.amount) \
     FROM customer_settlements xs \
     LEFT JOIN customer_receipts xr ON xr.id = xs.receipt_id \
     LEFT JOIN customer_invoices xn ON xn.id = xs.credit_note_id \
     WHERE xs.invoice_id = inv.id AND COALESCE(xr.status, xn.status) = 'POSTED'), 0)";

#[derive(Clone)]
pub struct PgCustomerInvoiceRepo {
    pool: PgPool,
}

impl PgCustomerInvoiceRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

static SELECT_INVOICE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT inv.id, inv.invoice_number, inv.kind, inv.series, inv.number, inv.invoice_date, \
         inv.due_date, inv.currency, inv.exchange_rate, inv.subtotal, inv.tax_amount, \
         inv.total_amount, inv.total_amount_vnd, inv.applied_amount, inv.status, \
         {DEBT_PAID} AS paid_amount, inv.notes, inv.revision, inv.posted_at, inv.cancelled_at, \
         inv.cancel_reason, inv.created_at, inv.updated_at, t.line_count, \
         COALESCE(t.issue_numbers, '{{}}') AS issue_numbers, \
         COALESCE(t.so_numbers, '{{}}') AS so_numbers, \
         COALESCE(t.return_numbers, '{{}}') AS return_numbers, {CUSTOMER_COLUMNS}, \
         o.id AS original_id, o.invoice_number AS original_invoice_number, \
         o.series AS original_series, o.number AS original_number, \
         o.invoice_date AS original_invoice_date, \
         cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
         pu.id AS posted_by_id, pu.username AS posted_by_username, pu.email AS posted_by_email, \
         xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
         xu.email AS cancelled_by_email \
         FROM customer_invoices inv \
         JOIN customers c ON c.id = inv.customer_id \
         LEFT JOIN customer_invoices o ON o.id = inv.original_invoice_id \
         JOIN users cu ON cu.id = inv.created_by \
         LEFT JOIN users pu ON pu.id = inv.posted_by \
         LEFT JOIN users xu ON xu.id = inv.cancelled_by \
         CROSS JOIN LATERAL (SELECT count(*) AS line_count, \
             (SELECT array_agg(DISTINCT si.issue_number ORDER BY si.issue_number) \
              FROM customer_invoice_lines x \
              JOIN stock_issue_lines sil ON sil.id = x.issue_line_id \
              JOIN stock_issues si ON si.id = sil.issue_id \
              WHERE x.invoice_id = inv.id) AS issue_numbers, \
             (SELECT array_agg(DISTINCT so.so_number ORDER BY so.so_number) \
              FROM customer_invoice_lines x \
              JOIN sales_order_lines sol ON sol.id = x.sales_order_line_id \
              JOIN sales_orders so ON so.id = sol.so_id \
              WHERE x.invoice_id = inv.id) AS so_numbers, \
             (SELECT array_agg(DISTINCT cr.return_number ORDER BY cr.return_number) \
              FROM customer_invoice_lines x \
              JOIN customer_return_lines crl ON crl.id = x.return_line_id \
              JOIN customer_returns cr ON cr.id = crl.return_id \
              WHERE x.invoice_id = inv.id) AS return_numbers \
             FROM customer_invoice_lines il WHERE il.invoice_id = inv.id) t"
    )
});

const SELECT_LINES: &str = "SELECT il.id, il.line_no, il.line_type, il.uom_code, il.uom_name, \
     il.conversion_factor, il.description, il.qty, il.qty_base, il.unit_price, il.vat_rate_pct, \
     il.line_amount, il.line_vat_amount, il.notes, il.created_at, il.updated_at, \
     sil.id AS issue_line_id, sil.issue_id, si.issue_number, sil.line_no AS issue_line_no, \
     sl.lot_code AS issue_lot_code, \
     crl.id AS return_line_id, crl.return_id, cr.return_number, crl.line_no AS return_line_no, \
     rlot.lot_code AS return_lot_code, so.id AS so_id, so.so_number, \
     i.id AS item_id, i.code AS item_code, i.display_name AS item_name, i.item_type, \
     i.is_active AS item_is_active, bu.code AS base_uom_code \
     FROM customer_invoice_lines il \
     LEFT JOIN stock_issue_lines sil ON sil.id = il.issue_line_id \
     LEFT JOIN stock_issues si ON si.id = sil.issue_id \
     LEFT JOIN lots sl ON sl.id = sil.lot_id \
     LEFT JOIN customer_return_lines crl ON crl.id = il.return_line_id \
     LEFT JOIN customer_returns cr ON cr.id = crl.return_id \
     LEFT JOIN lots rlot ON rlot.id = crl.lot_id \
     LEFT JOIN sales_order_lines sol ON sol.id = il.sales_order_line_id \
     LEFT JOIN sales_orders so ON so.id = sol.so_id \
     LEFT JOIN items i ON i.id = il.item_id \
     LEFT JOIN uoms bu ON bu.id = i.base_uom_id \
     WHERE il.invoice_id = $1 \
     ORDER BY il.line_no";

const SELECT_SETTLEMENTS: &str = "SELECT s.id, s.amount, \
     CASE WHEN s.receipt_id IS NOT NULL THEN 'RECEIPT' ELSE 'CREDIT_NOTE' END AS source_kind, \
     COALESCE(s.receipt_id, s.credit_note_id) AS source_id, \
     COALESCE(r.receipt_number, n.invoice_number) AS source_number, \
     COALESCE(r.receipt_date, n.invoice_date) AS source_date, \
     COALESCE(r.status, n.status) AS source_status, \
     t.id AS target_id, t.invoice_number AS target_invoice_number, t.kind AS target_kind, \
     t.series AS target_series, t.number AS target_number, \
     t.invoice_date AS target_invoice_date, t.due_date AS target_due_date \
     FROM customer_settlements s \
     LEFT JOIN customer_receipts r ON r.id = s.receipt_id \
     LEFT JOIN customer_invoices n ON n.id = s.credit_note_id \
     JOIN customer_invoices t ON t.id = s.invoice_id \
     WHERE s.invoice_id = $1 OR s.credit_note_id = $1 \
     ORDER BY source_date, source_number, t.invoice_number";

const ISSUE_FACTS: &str = "SELECT sil.id, sil.line_no, sil.qty_base, sil.item_id, \
     si.issue_number, si.status, si.issue_type, si.customer_id, \
     sol.id AS so_line_id, so.so_number, so.currency AS so_currency, \
     sol.unit_price AS so_unit_price, \
     sol.vat_rate_pct AS so_vat_rate_pct, \
     COALESCE(sol.uom_id, sil.uom_id) AS uom_id, COALESCE(sol.uom_code, sil.uom_code) AS uom_code, \
     COALESCE(sol.uom_name, sil.uom_name) AS uom_name, \
     COALESCE(sol.conversion_factor, sil.conversion_factor) AS conversion_factor, \
     COALESCE((SELECT sum(x.qty_base) FROM customer_invoice_lines x \
         JOIN customer_invoices xi ON xi.id = x.invoice_id \
         WHERE x.issue_line_id = sil.id AND xi.status <> 'CANCELLED' \
           AND x.id IS DISTINCT FROM $2), 0) AS invoiced_base \
     FROM stock_issue_lines sil \
     JOIN stock_issues si ON si.id = sil.issue_id \
     LEFT JOIN sales_order_lines sol ON sol.id = sil.sales_order_line_id \
     LEFT JOIN sales_orders so ON so.id = sol.so_id \
     WHERE sil.id = ANY($1) \
     ORDER BY si.issue_number, sil.line_no";

const RETURN_FACTS: &str = "SELECT crl.id, crl.line_no, crl.qty_base, crl.item_id, \
     crl.issue_line_id, cr.return_number, cr.status, cr.customer_id, \
     ol.qty_base AS original_base, ol.unit_price, ol.vat_rate_pct, ol.uom_id, ol.uom_code, \
     ol.uom_name, ol.conversion_factor, ol.sales_order_line_id, \
     COALESCE((SELECT sum(x.qty_base) FROM customer_invoice_lines x \
         JOIN customer_invoices xi ON xi.id = x.invoice_id \
         WHERE x.return_line_id = crl.id AND xi.status <> 'CANCELLED' \
           AND x.id IS DISTINCT FROM $3), 0) AS credited_base, \
     COALESCE((SELECT sum(x.qty_base) FROM customer_invoice_lines x \
         JOIN customer_invoices xi ON xi.id = x.invoice_id \
         JOIN customer_return_lines xr ON xr.id = x.return_line_id \
         WHERE xr.issue_line_id = crl.issue_line_id AND xi.original_invoice_id = $2 \
           AND xi.status <> 'CANCELLED' AND x.id IS DISTINCT FROM $3), 0) \
         AS credited_issue_base \
     FROM customer_return_lines crl \
     JOIN customer_returns cr ON cr.id = crl.return_id \
     LEFT JOIN customer_invoice_lines ol ON ol.invoice_id = $2 \
         AND ol.issue_line_id = crl.issue_line_id \
     WHERE crl.id = ANY($1) \
     ORDER BY cr.return_number, crl.line_no";

const INVOICEABLE_FROM: &str = " FROM stock_issue_lines sil \
     JOIN stock_issues si ON si.id = sil.issue_id AND si.status = 'POSTED' \
         AND si.issue_type = 'SALE' \
     JOIN customers c ON c.id = si.customer_id \
     LEFT JOIN sales_order_lines sol ON sol.id = sil.sales_order_line_id \
     LEFT JOIN sales_orders so ON so.id = sol.so_id \
     JOIN items i ON i.id = sil.item_id \
     JOIN uoms bu ON bu.id = i.base_uom_id \
     LEFT JOIN lots l ON l.id = sil.lot_id \
     LEFT JOIN LATERAL (SELECT sum(x.qty_base) AS qty_base FROM customer_invoice_lines x \
         JOIN customer_invoices xi ON xi.id = x.invoice_id \
         WHERE x.issue_line_id = sil.id AND xi.status <> 'CANCELLED') x ON TRUE \
     WHERE trunc((sil.qty_base - COALESCE(x.qty_base, 0)) \
         / COALESCE(sol.conversion_factor, sil.conversion_factor), 3) > 0";

static SELECT_INVOICEABLE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT sil.id AS issue_line_id, si.id AS issue_id, si.issue_number, si.issued_at, \
         {CUSTOMER_COLUMNS}, so.id AS so_id, so.so_number, sil.line_no, l.lot_code, \
         COALESCE(sol.uom_code, sil.uom_code) AS uom_code, \
         COALESCE(sol.conversion_factor, sil.conversion_factor) AS conversion_factor, \
         sil.qty_base AS issued_base, COALESCE(x.qty_base, 0) AS invoiced_base, \
         sol.unit_price, COALESCE(sol.vat_rate_pct, 0) AS vat_rate_pct, \
         COALESCE(so.currency, 'VND') AS currency, {ITEM_COLUMNS}{INVOICEABLE_FROM}"
    )
});

static SELECT_CREDITABLE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT crl.id AS return_line_id, cr.id AS return_id, cr.return_number, cr.returned_at, \
         crl.line_no, l.lot_code, ol.uom_code, ol.conversion_factor, \
         crl.qty_base AS returned_base, ol.qty_base AS original_base, ol.unit_price, \
         ol.vat_rate_pct, \
         COALESCE((SELECT sum(x.qty_base) FROM customer_invoice_lines x \
             JOIN customer_invoices xi ON xi.id = x.invoice_id \
             WHERE x.return_line_id = crl.id AND xi.status <> 'CANCELLED'), 0) AS credited_base, \
         COALESCE((SELECT sum(x.qty_base) FROM customer_invoice_lines x \
             JOIN customer_invoices xi ON xi.id = x.invoice_id \
             JOIN customer_return_lines xr ON xr.id = x.return_line_id \
             WHERE xr.issue_line_id = crl.issue_line_id AND xi.original_invoice_id = $1 \
               AND xi.status <> 'CANCELLED'), 0) AS credited_issue_base, {ITEM_COLUMNS} \
         FROM customer_invoice_lines ol \
         JOIN customer_return_lines crl ON crl.issue_line_id = ol.issue_line_id \
         JOIN customer_returns cr ON cr.id = crl.return_id AND cr.status = 'POSTED' \
         JOIN items i ON i.id = crl.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         LEFT JOIN lots l ON l.id = crl.lot_id \
         WHERE ol.invoice_id = $1 \
         ORDER BY cr.returned_at, cr.return_number, crl.line_no"
    )
});

#[derive(sqlx::FromRow)]
struct InvoiceRow {
    id: Uuid,
    invoice_number: String,
    kind: String,
    series: Option<String>,
    number: Option<String>,
    invoice_date: NaiveDate,
    due_date: Option<NaiveDate>,
    currency: String,
    exchange_rate: Decimal,
    subtotal: Decimal,
    tax_amount: Decimal,
    total_amount: Decimal,
    total_amount_vnd: Decimal,
    applied_amount: Decimal,
    status: String,
    paid_amount: Decimal,
    notes: Option<String>,
    revision: i32,
    posted_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    line_count: i64,
    issue_numbers: Vec<String>,
    so_numbers: Vec<String>,
    return_numbers: Vec<String>,
    #[sqlx(flatten)]
    customer: CustomerCols,
    original_id: Option<Uuid>,
    original_invoice_number: Option<String>,
    original_series: Option<String>,
    original_number: Option<String>,
    original_invoice_date: Option<NaiveDate>,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    posted_by_id: Option<Uuid>,
    posted_by_username: Option<String>,
    posted_by_email: Option<String>,
    cancelled_by_id: Option<Uuid>,
    cancelled_by_username: Option<String>,
    cancelled_by_email: Option<String>,
}

fn missing(what: &str) -> RepoError {
    RepoError::Unexpected(format!("thiếu {what}").into())
}

impl TryFrom<InvoiceRow> for CustomerInvoiceRecord {
    type Error = RepoError;
    fn try_from(r: InvoiceRow) -> Result<Self, Self::Error> {
        let kind = CustomerInvoiceKind::from_str(&r.kind)?;
        let status = CustomerInvoiceStatus::from_str(&r.status)?;
        let original_invoice = match (
            r.original_id,
            r.original_invoice_number,
            r.original_invoice_date,
        ) {
            (Some(id), Some(invoice_number), Some(invoice_date)) => Some(CustomerInvoiceRef {
                id,
                invoice_number,
                series: r.original_series,
                number: r.original_number,
                invoice_date,
            }),
            _ => None,
        };
        Ok(CustomerInvoiceRecord {
            id: r.id,
            invoice_number: r.invoice_number,
            kind,
            customer: r.customer.into_ref().ok_or_else(|| missing("khách hàng"))?,
            original_invoice,
            series: r.series,
            number: r.number,
            invoice_date: r.invoice_date,
            due_date: r.due_date,
            currency: Currency::from_str(&r.currency)?,
            exchange_rate: r.exchange_rate,
            subtotal: r.subtotal,
            tax_amount: r.tax_amount,
            total_amount: r.total_amount,
            total_amount_vnd: r.total_amount_vnd,
            settlement: (kind.is_debt() && status == CustomerInvoiceStatus::Posted)
                .then(|| InvoiceSettlement::of(r.total_amount, r.paid_amount)),
            applied_amount: (kind == CustomerInvoiceKind::CreditNote).then_some(r.applied_amount),
            status,
            notes: r.notes,
            revision: r.revision,
            line_count: count(r.line_count),
            issue_numbers: r.issue_numbers,
            so_numbers: r.so_numbers,
            return_numbers: r.return_numbers,
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
            posted_by: user_ref(r.posted_by_id, r.posted_by_username, r.posted_by_email),
            posted_at: r.posted_at,
            cancelled_by: user_ref(
                r.cancelled_by_id,
                r.cancelled_by_username,
                r.cancelled_by_email,
            ),
            cancelled_at: r.cancelled_at,
            cancel_reason: r.cancel_reason,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct LineRow {
    id: Uuid,
    line_no: i32,
    line_type: String,
    uom_code: Option<String>,
    uom_name: Option<String>,
    conversion_factor: Option<Decimal>,
    description: Option<String>,
    qty: Decimal,
    qty_base: Option<Decimal>,
    unit_price: Decimal,
    vat_rate_pct: Decimal,
    line_amount: Decimal,
    line_vat_amount: Decimal,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    issue_line_id: Option<Uuid>,
    issue_id: Option<Uuid>,
    issue_number: Option<String>,
    issue_line_no: Option<i32>,
    issue_lot_code: Option<String>,
    return_line_id: Option<Uuid>,
    return_id: Option<Uuid>,
    return_number: Option<String>,
    return_line_no: Option<i32>,
    return_lot_code: Option<String>,
    so_id: Option<Uuid>,
    so_number: Option<String>,
    item_id: Option<Uuid>,
    item_code: Option<String>,
    item_name: Option<String>,
    item_type: Option<String>,
    item_is_active: Option<bool>,
    base_uom_code: Option<String>,
}

impl TryFrom<LineRow> for CustomerInvoiceLineRecord {
    type Error = DomainError;
    fn try_from(r: LineRow) -> Result<Self, Self::Error> {
        let item = match (
            r.item_id,
            r.item_code,
            r.item_name,
            r.item_type,
            r.base_uom_code,
            r.item_is_active,
        ) {
            (Some(id), Some(code), Some(name), Some(t), Some(uom), Some(active)) => {
                Some(item_ref(id, code, name, &t, uom, active)?)
            }
            _ => None,
        };
        let issue_line = match (r.issue_line_id, r.issue_id, r.issue_number, r.issue_line_no) {
            (Some(id), Some(issue_id), Some(issue_number), Some(line_no)) => {
                Some(InvoiceIssueLineRef {
                    id,
                    issue_id,
                    issue_number,
                    line_no,
                    lot_code: r.issue_lot_code,
                })
            }
            _ => None,
        };
        let return_line = match (
            r.return_line_id,
            r.return_id,
            r.return_number,
            r.return_line_no,
        ) {
            (Some(id), Some(return_id), Some(return_number), Some(line_no)) => {
                Some(InvoiceReturnLineRef {
                    id,
                    return_id,
                    return_number,
                    line_no,
                    lot_code: r.return_lot_code,
                })
            }
            _ => None,
        };
        Ok(CustomerInvoiceLineRecord {
            id: r.id,
            line_no: r.line_no,
            line_type: CustomerInvoiceLineType::from_str(&r.line_type)?,
            issue_line,
            return_line,
            sales_order: sales_order_ref(r.so_id, r.so_number),
            item,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor,
            description: r.description,
            qty: r.qty,
            qty_base: r.qty_base,
            unit_price: r.unit_price,
            vat_rate_pct: r.vat_rate_pct,
            line_amount: r.line_amount,
            line_vat_amount: r.line_vat_amount,
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct SettlementRow {
    id: Uuid,
    amount: Decimal,
    source_kind: String,
    source_id: Uuid,
    source_number: String,
    source_date: NaiveDate,
    source_status: String,
    target_id: Uuid,
    target_invoice_number: String,
    target_kind: String,
    target_series: Option<String>,
    target_number: Option<String>,
    target_invoice_date: NaiveDate,
    target_due_date: Option<NaiveDate>,
}

impl TryFrom<SettlementRow> for CustomerSettlement {
    type Error = DomainError;
    fn try_from(r: SettlementRow) -> Result<Self, Self::Error> {
        Ok(CustomerSettlement {
            id: r.id,
            amount: r.amount,
            source_kind: SettlementSourceKind::from_str(&r.source_kind)?,
            source_id: r.source_id,
            source_number: r.source_number,
            source_date: r.source_date,
            source_status: PaymentStatus::from_str(&r.source_status)?,
            target: SettlementTarget {
                id: r.target_id,
                invoice_number: r.target_invoice_number,
                kind: CustomerInvoiceKind::from_str(&r.target_kind)?,
                series: r.target_series,
                number: r.target_number,
                invoice_date: r.target_invoice_date,
                due_date: r.target_due_date,
            },
        })
    }
}

#[derive(sqlx::FromRow)]
struct InvoiceableRow {
    issue_line_id: Uuid,
    issue_id: Uuid,
    issue_number: String,
    issued_at: DateTime<Utc>,
    #[sqlx(flatten)]
    customer: CustomerCols,
    so_id: Option<Uuid>,
    so_number: Option<String>,
    line_no: i32,
    lot_code: Option<String>,
    uom_code: String,
    conversion_factor: Decimal,
    issued_base: Decimal,
    invoiced_base: Decimal,
    unit_price: Option<Decimal>,
    vat_rate_pct: Decimal,
    currency: String,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<InvoiceableRow> for InvoiceableLine {
    type Error = RepoError;
    fn try_from(r: InvoiceableRow) -> Result<Self, Self::Error> {
        Ok(InvoiceableLine {
            issue_line_id: r.issue_line_id,
            issue_id: r.issue_id,
            issue_number: r.issue_number,
            issued_at: r.issued_at,
            customer: r.customer.into_ref().ok_or_else(|| missing("khách hàng"))?,
            sales_order: sales_order_ref(r.so_id, r.so_number),
            line_no: r.line_no,
            item: r.item.try_into()?,
            lot_code: r.lot_code,
            uom_code: r.uom_code,
            issued_qty: invoice_qty(r.issued_base, r.conversion_factor),
            invoiced_qty: invoice_qty(r.invoiced_base, r.conversion_factor),
            remaining_qty: invoice_qty(r.issued_base - r.invoiced_base, r.conversion_factor),
            unit_price: r.unit_price,
            vat_rate_pct: r.vat_rate_pct,
            currency: Currency::from_str(&r.currency)?,
        })
    }
}

#[derive(sqlx::FromRow)]
struct CreditableRow {
    return_line_id: Uuid,
    return_id: Uuid,
    return_number: String,
    returned_at: DateTime<Utc>,
    line_no: i32,
    lot_code: Option<String>,
    uom_code: Option<String>,
    conversion_factor: Option<Decimal>,
    returned_base: Decimal,
    original_base: Option<Decimal>,
    unit_price: Decimal,
    vat_rate_pct: Decimal,
    credited_base: Decimal,
    credited_issue_base: Decimal,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl CreditableRow {
    fn into_line(self) -> Result<Option<CreditableLine>, RepoError> {
        let factor = self.conversion_factor.unwrap_or(Decimal::ONE);
        let remaining_base = (self.returned_base - self.credited_base)
            .min(self.original_base.unwrap_or_default() - self.credited_issue_base);
        let remaining_qty = invoice_qty(remaining_base, factor);
        if remaining_qty <= Decimal::ZERO {
            return Ok(None);
        }
        Ok(Some(CreditableLine {
            return_line_id: self.return_line_id,
            return_id: self.return_id,
            return_number: self.return_number,
            returned_at: self.returned_at,
            line_no: self.line_no,
            item: self.item.try_into()?,
            lot_code: self.lot_code,
            uom_code: self.uom_code.unwrap_or_default(),
            returned_qty: invoice_qty(self.returned_base, factor),
            credited_qty: invoice_qty(self.credited_base, factor),
            remaining_qty,
            unit_price: self.unit_price,
            vat_rate_pct: self.vat_rate_pct,
        }))
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &CustomerInvoiceFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &[
                "inv.invoice_number",
                "inv.series",
                "inv.number",
                "c.code",
                "c.name",
            ],
            q,
        );
    }
    if let Some(kind) = f.kind {
        cond.next(qb).push("inv.kind = ").push_bind(kind.as_str());
    }
    if let Some(status) = f.status {
        cond.next(qb)
            .push("inv.status = ")
            .push_bind(status.as_str());
    }
    if let Some(customer_id) = f.customer_id {
        cond.next(qb)
            .push("inv.customer_id = ")
            .push_bind(customer_id);
    }
    if let Some(from) = f.date_from {
        cond.next(qb).push("inv.invoice_date >= ").push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb).push("inv.invoice_date <= ").push_bind(to);
    }
    if let Some(payment_status) = f.payment_status {
        cond.next(qb)
            .push("inv.status = 'POSTED' AND inv.kind IN ('INVOICE', 'OPENING')");
        let qb = cond.next(qb).push(DEBT_PAID);
        match payment_status {
            InvoicePaymentStatus::Paid => qb.push(" >= inv.total_amount"),
            InvoicePaymentStatus::Unpaid => qb.push(" = 0 AND inv.total_amount > 0"),
            InvoicePaymentStatus::Partial => {
                qb.push(" > 0 AND inv.total_amount > ").push(DEBT_PAID)
            }
        };
    }
}

fn invoice_order_by(f: &CustomerInvoiceFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            CustomerInvoiceSort::InvoiceNumber => ("inv.invoice_number", ""),
            CustomerInvoiceSort::InvoiceDate => ("inv.invoice_date", ""),
            CustomerInvoiceSort::DueDate => ("inv.due_date", " NULLS LAST"),
            CustomerInvoiceSort::TotalAmount => ("inv.total_amount", ""),
            CustomerInvoiceSort::TotalAmountVnd => ("inv.total_amount_vnd", ""),
            CustomerInvoiceSort::Status => (
                "CASE inv.status WHEN 'DRAFT' THEN 0 WHEN 'POSTED' THEN 1 ELSE 2 END",
                "",
            ),
            CustomerInvoiceSort::CustomerCode => ("c.code", ""),
            CustomerInvoiceSort::CreatedAt => ("inv.created_at", ""),
            CustomerInvoiceSort::UpdatedAt => ("inv.updated_at", ""),
        },
        "inv.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<CustomerInvoiceDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_INVOICE.as_str());
    qb.push(" WHERE inv.id = ").push_bind(id);
    let row: Option<InvoiceRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let lines: Vec<LineRow> = sqlx::query_as(SELECT_LINES)
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let settlements: Vec<SettlementRow> = sqlx::query_as(SELECT_SETTLEMENTS)
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Some(CustomerInvoiceDetail {
        invoice: row.try_into()?,
        lines: lines
            .into_iter()
            .map(CustomerInvoiceLineRecord::try_from)
            .collect::<Result<_, _>>()?,
        settlements: settlements
            .into_iter()
            .map(CustomerSettlement::try_from)
            .collect::<Result<_, _>>()?,
    }))
}

async fn commit_detail(
    mut tx: Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<Write<CustomerInvoiceDetail>, RepoError> {
    let detail = fetch_detail(&mut tx, id)
        .await?
        .ok_or(RepoError::NotFound)?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(Write::Done(detail))
}

#[derive(Debug, Clone, Copy)]
struct Header {
    id: Option<Uuid>,
    kind: CustomerInvoiceKind,
    customer_id: Uuid,
    currency: Currency,
    original_id: Option<Uuid>,
}

#[derive(sqlx::FromRow)]
struct LockedRow {
    status: String,
    revision: i32,
    kind: String,
    customer_id: Uuid,
    original_invoice_id: Option<Uuid>,
    currency: String,
    total_amount: Decimal,
    applied_amount: Decimal,
    series: Option<String>,
    number: Option<String>,
}

struct Locked {
    header: Header,
    total_amount: Decimal,
    applied_amount: Decimal,
    series: Option<String>,
    number: Option<String>,
}

async fn lock_invoice<T>(
    conn: &mut PgConnection,
    id: Uuid,
    expected: CustomerInvoiceStatus,
    revision: Option<i32>,
) -> Result<Result<Locked, Write<T>>, RepoError> {
    let row: Option<LockedRow> = sqlx::query_as(
        "SELECT status, revision, kind, customer_id, original_invoice_id, \
         currency, total_amount, applied_amount, series, number \
         FROM customer_invoices WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let Some(r) = row else {
        return Ok(Err(Write::NotFound));
    };
    let status = CustomerInvoiceStatus::from_str(&r.status)?;
    if status != expected {
        return Ok(Err(Write::WrongStatus(status)));
    }
    if revision.is_some_and(|seen| seen != r.revision) {
        return Ok(Err(Write::Stale));
    }
    Ok(Ok(Locked {
        header: Header {
            id: Some(id),
            kind: CustomerInvoiceKind::from_str(&r.kind)?,
            customer_id: r.customer_id,
            currency: Currency::from_str(&r.currency)?,
            original_id: r.original_invoice_id,
        },
        total_amount: r.total_amount,
        applied_amount: r.applied_amount,
        series: r.series,
        number: r.number,
    }))
}

async fn lock_lines_draft<T>(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Result<Locked, Write<T>>, RepoError> {
    let locked = match lock_invoice(conn, id, CustomerInvoiceStatus::Draft, None).await? {
        Ok(locked) => locked,
        Err(refused) => return Ok(Err(refused)),
    };
    if !locked.header.kind.has_lines() {
        return Ok(Err(Write::WrongKind(locked.header.kind)));
    }
    Ok(Ok(locked))
}

#[derive(sqlx::FromRow)]
struct IssueFacts {
    id: Uuid,
    line_no: i32,
    qty_base: Decimal,
    item_id: Uuid,
    issue_number: String,
    status: String,
    issue_type: String,
    customer_id: Option<Uuid>,
    so_line_id: Option<Uuid>,
    so_number: Option<String>,
    so_currency: Option<String>,
    so_unit_price: Option<Decimal>,
    so_vat_rate_pct: Option<Decimal>,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    invoiced_base: Decimal,
}

#[derive(sqlx::FromRow)]
struct ReturnFacts {
    id: Uuid,
    line_no: i32,
    qty_base: Decimal,
    item_id: Uuid,
    issue_line_id: Uuid,
    return_number: String,
    status: String,
    customer_id: Uuid,
    original_base: Option<Decimal>,
    unit_price: Option<Decimal>,
    vat_rate_pct: Option<Decimal>,
    uom_id: Option<Uuid>,
    uom_code: Option<String>,
    uom_name: Option<String>,
    conversion_factor: Option<Decimal>,
    sales_order_line_id: Option<Uuid>,
    credited_base: Decimal,
    credited_issue_base: Decimal,
}

async fn issue_facts(
    conn: &mut PgConnection,
    ids: &[Uuid],
    excluded_line: Option<Uuid>,
) -> Result<Vec<IssueFacts>, RepoError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query(
        "SELECT id FROM stock_issues WHERE id IN \
         (SELECT issue_id FROM stock_issue_lines WHERE id = ANY($1)) ORDER BY id FOR SHARE",
    )
    .bind(ids)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query("SELECT id FROM stock_issue_lines WHERE id = ANY($1) ORDER BY id FOR UPDATE")
        .bind(ids)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    sqlx::query_as(ISSUE_FACTS)
        .bind(ids)
        .bind(excluded_line)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)
}

async fn return_facts(
    conn: &mut PgConnection,
    ids: &[Uuid],
    original_id: Option<Uuid>,
    excluded_line: Option<Uuid>,
) -> Result<Vec<ReturnFacts>, RepoError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query(
        "SELECT id FROM customer_returns WHERE id IN \
         (SELECT return_id FROM customer_return_lines WHERE id = ANY($1)) ORDER BY id FOR SHARE",
    )
    .bind(ids)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query(
        "SELECT id FROM stock_issue_lines WHERE id IN \
         (SELECT issue_line_id FROM customer_return_lines WHERE id = ANY($1)) \
         ORDER BY id FOR UPDATE",
    )
    .bind(ids)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query("SELECT id FROM customer_return_lines WHERE id = ANY($1) ORDER BY id FOR UPDATE")
        .bind(ids)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    sqlx::query_as(RETURN_FACTS)
        .bind(ids)
        .bind(original_id)
        .bind(excluded_line)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)
}

fn base_of(qty: Decimal, factor: Decimal) -> Decimal {
    (qty * factor).round_dp(6)
}

fn issue_rejection(
    header: Header,
    f: &IssueFacts,
    add_qty: Decimal,
) -> Result<Option<Rejection>, DomainError> {
    let issue_number = f.issue_number.clone();
    if f.issue_type != "SALE" {
        return Ok(Some(Rejection::NotASale { issue_number }));
    }
    let status = StockDocStatus::from_str(&f.status)?;
    if status != StockDocStatus::Posted {
        return Ok(Some(Rejection::IssueNotPosted {
            issue_number,
            status,
        }));
    }
    if f.customer_id != Some(header.customer_id) {
        return Ok(Some(Rejection::OtherCustomer {
            doc_number: issue_number,
        }));
    }
    if let (Some(so_number), Some(currency)) = (&f.so_number, &f.so_currency) {
        let currency = Currency::from_str(currency)?;
        if currency != header.currency {
            return Ok(Some(Rejection::CurrencyMismatch {
                so_number: so_number.clone(),
                currency,
            }));
        }
    }
    if f.invoiced_base + base_of(add_qty, f.conversion_factor) > f.qty_base {
        return Ok(Some(Rejection::OverInvoiced {
            issue_number,
            line_no: f.line_no,
            remaining: invoice_qty(f.qty_base - f.invoiced_base, f.conversion_factor).normalize(),
            uom_code: f.uom_code.clone(),
        }));
    }
    Ok(None)
}

fn credit_remaining(f: &ReturnFacts, extra_issue_base: Decimal) -> Decimal {
    (f.qty_base - f.credited_base)
        .min(f.original_base.unwrap_or_default() - f.credited_issue_base - extra_issue_base)
}

fn return_rejection(
    header: Header,
    f: &ReturnFacts,
    add_qty: Decimal,
    extra_issue_base: Decimal,
) -> Result<Option<Rejection>, DomainError> {
    let return_number = f.return_number.clone();
    let status = StockDocStatus::from_str(&f.status)?;
    if status != StockDocStatus::Posted {
        return Ok(Some(Rejection::ReturnNotPosted {
            return_number,
            status,
        }));
    }
    if f.customer_id != header.customer_id {
        return Ok(Some(Rejection::OtherCustomer {
            doc_number: return_number,
        }));
    }
    let Some(factor) = f.conversion_factor.filter(|_| f.original_base.is_some()) else {
        return Ok(Some(Rejection::NotInOriginal {
            return_number,
            line_no: f.line_no,
        }));
    };
    if base_of(add_qty, factor) > credit_remaining(f, extra_issue_base) {
        return Ok(Some(Rejection::OverCredited {
            return_number,
            line_no: f.line_no,
            remaining: invoice_qty(credit_remaining(f, extra_issue_base), factor).normalize(),
            uom_code: f.uom_code.clone().unwrap_or_default(),
        }));
    }
    Ok(None)
}

struct Draft {
    goods: Option<GoodsSnapshot>,
    description: Option<String>,
    qty: Decimal,
    unit_price: Decimal,
    vat_rate_pct: Decimal,
    notes: Option<String>,
}

struct GoodsSnapshot {
    issue_line_id: Option<Uuid>,
    return_line_id: Option<Uuid>,
    sales_order_line_id: Option<Uuid>,
    item_id: Uuid,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
}

async fn saved_targets(
    conn: &mut PgConnection,
    invoice_id: Option<Uuid>,
    excluded_line: Option<Uuid>,
) -> Result<Vec<Uuid>, RepoError> {
    let Some(invoice_id) = invoice_id else {
        return Ok(Vec::new());
    };
    sqlx::query_scalar(
        "SELECT COALESCE(issue_line_id, return_line_id) FROM customer_invoice_lines \
         WHERE invoice_id = $1 AND line_type = 'GOODS' AND id IS DISTINCT FROM $2",
    )
    .bind(invoice_id)
    .bind(excluded_line)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

async fn to_drafts(
    conn: &mut PgConnection,
    header: Header,
    lines: Vec<(i32, NewCustomerInvoiceLine)>,
) -> Result<(Vec<Draft>, Vec<(i32, Rejection)>), RepoError> {
    let mut issue_ids = Vec::new();
    let mut return_ids = Vec::new();
    for (_, l) in &lines {
        match l.target {
            CustomerInvoiceLineTarget::IssueLine(id) => issue_ids.push(id),
            CustomerInvoiceLineTarget::ReturnLine(id) => return_ids.push(id),
            CustomerInvoiceLineTarget::Other { .. } => {}
        }
    }
    let issues: HashMap<Uuid, IssueFacts> = if header.kind == CustomerInvoiceKind::Invoice {
        issue_facts(conn, &issue_ids, None)
            .await?
            .into_iter()
            .map(|f| (f.id, f))
            .collect()
    } else {
        HashMap::new()
    };
    let returns: HashMap<Uuid, ReturnFacts> = if header.kind == CustomerInvoiceKind::CreditNote {
        return_facts(conn, &return_ids, header.original_id, None)
            .await?
            .into_iter()
            .map(|f| (f.id, f))
            .collect()
    } else {
        HashMap::new()
    };
    let mut seen = saved_targets(conn, header.id, None).await?;
    let mut extra_issue: HashMap<Uuid, Decimal> = HashMap::new();
    let mut drafts = Vec::with_capacity(lines.len());
    let mut rejected = Vec::new();
    for (no, line) in lines {
        match line.target {
            CustomerInvoiceLineTarget::Other { description } => drafts.push(Draft {
                goods: None,
                description: Some(description),
                qty: line.qty,
                unit_price: line.unit_price.unwrap_or(Decimal::ZERO),
                vat_rate_pct: line.vat_rate_pct.unwrap_or(Decimal::ZERO),
                notes: line.notes,
            }),
            CustomerInvoiceLineTarget::IssueLine(id) => {
                if header.kind != CustomerInvoiceKind::Invoice {
                    rejected.push((no, Rejection::WrongTarget));
                    continue;
                }
                let Some(f) = issues.get(&id) else {
                    rejected.push((no, Rejection::IssueLineNotFound));
                    continue;
                };
                if seen.contains(&id) {
                    rejected.push((
                        no,
                        Rejection::DuplicateIssueLine {
                            issue_number: f.issue_number.clone(),
                            line_no: f.line_no,
                        },
                    ));
                    continue;
                }
                seen.push(id);
                if let Some(r) = issue_rejection(header, f, line.qty)? {
                    rejected.push((no, r));
                    continue;
                }
                drafts.push(Draft {
                    goods: Some(GoodsSnapshot {
                        issue_line_id: Some(id),
                        return_line_id: None,
                        sales_order_line_id: f.so_line_id,
                        item_id: f.item_id,
                        uom_id: f.uom_id,
                        uom_code: f.uom_code.clone(),
                        uom_name: f.uom_name.clone(),
                        conversion_factor: f.conversion_factor,
                    }),
                    description: None,
                    qty: line.qty,
                    unit_price: line.unit_price.or(f.so_unit_price).unwrap_or(Decimal::ZERO),
                    vat_rate_pct: line
                        .vat_rate_pct
                        .or(f.so_vat_rate_pct)
                        .unwrap_or(Decimal::ZERO),
                    notes: line.notes,
                });
            }
            CustomerInvoiceLineTarget::ReturnLine(id) => {
                if header.kind != CustomerInvoiceKind::CreditNote {
                    rejected.push((no, Rejection::WrongTarget));
                    continue;
                }
                let Some(f) = returns.get(&id) else {
                    rejected.push((no, Rejection::ReturnLineNotFound));
                    continue;
                };
                if seen.contains(&id) {
                    rejected.push((
                        no,
                        Rejection::DuplicateReturnLine {
                            return_number: f.return_number.clone(),
                            line_no: f.line_no,
                        },
                    ));
                    continue;
                }
                seen.push(id);
                let extra = extra_issue
                    .get(&f.issue_line_id)
                    .copied()
                    .unwrap_or_default();
                if let Some(r) = return_rejection(header, f, line.qty, extra)? {
                    rejected.push((no, r));
                    continue;
                }
                let (Some(uom_id), Some(uom_code), Some(uom_name), Some(factor)) = (
                    f.uom_id,
                    f.uom_code.clone(),
                    f.uom_name.clone(),
                    f.conversion_factor,
                ) else {
                    return Err(missing("đơn vị dòng hoá đơn gốc"));
                };
                *extra_issue.entry(f.issue_line_id).or_default() += base_of(line.qty, factor);
                drafts.push(Draft {
                    goods: Some(GoodsSnapshot {
                        issue_line_id: None,
                        return_line_id: Some(id),
                        sales_order_line_id: f.sales_order_line_id,
                        item_id: f.item_id,
                        uom_id,
                        uom_code,
                        uom_name,
                        conversion_factor: factor,
                    }),
                    description: None,
                    qty: line.qty,
                    unit_price: line.unit_price.or(f.unit_price).unwrap_or(Decimal::ZERO),
                    vat_rate_pct: line
                        .vat_rate_pct
                        .or(f.vat_rate_pct)
                        .unwrap_or(Decimal::ZERO),
                    notes: line.notes,
                });
            }
        }
    }
    Ok((drafts, rejected))
}

async fn insert_drafts(
    conn: &mut PgConnection,
    invoice_id: Uuid,
    drafts: &[Draft],
) -> Result<(), RepoError> {
    for d in drafts {
        let g = d.goods.as_ref();
        sqlx::query(
            "INSERT INTO customer_invoice_lines (invoice_id, line_no, line_type, issue_line_id, \
             return_line_id, sales_order_line_id, item_id, uom_id, uom_code, uom_name, \
             conversion_factor, description, qty, unit_price, vat_rate_pct, notes) \
             SELECT $1, COALESCE(max(line_no), 0) + 1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, \
             $12, $13, $14, $15 FROM customer_invoice_lines WHERE invoice_id = $1",
        )
        .bind(invoice_id)
        .bind(
            if g.is_some() {
                CustomerInvoiceLineType::Goods
            } else {
                CustomerInvoiceLineType::Other
            }
            .as_str(),
        )
        .bind(g.and_then(|g| g.issue_line_id))
        .bind(g.and_then(|g| g.return_line_id))
        .bind(g.and_then(|g| g.sales_order_line_id))
        .bind(g.map(|g| g.item_id))
        .bind(g.map(|g| g.uom_id))
        .bind(g.map(|g| g.uom_code.as_str()))
        .bind(g.map(|g| g.uom_name.as_str()))
        .bind(g.map(|g| g.conversion_factor))
        .bind(d.description.as_deref())
        .bind(d.qty)
        .bind(d.unit_price)
        .bind(d.vat_rate_pct)
        .bind(d.notes.as_deref())
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    }
    Ok(())
}

fn goods_line(target: CustomerInvoiceLineTarget, qty: Decimal) -> NewCustomerInvoiceLine {
    NewCustomerInvoiceLine {
        target,
        qty,
        unit_price: None,
        vat_rate_pct: None,
        notes: None,
    }
}

async fn prefill_issues(
    conn: &mut PgConnection,
    customer_id: Uuid,
    issue_ids: &[Uuid],
) -> Result<Result<Vec<NewCustomerInvoiceLine>, Write<CustomerInvoiceDetail>>, RepoError> {
    type Row = (Uuid, String, String, String, Option<Uuid>);
    let issues: Vec<Row> = sqlx::query_as(
        "SELECT id, issue_number, status, issue_type, customer_id FROM stock_issues \
         WHERE id = ANY($1) ORDER BY issue_number",
    )
    .bind(issue_ids)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut wanted = issue_ids.to_vec();
    wanted.sort_unstable();
    wanted.dedup();
    if issues.len() != wanted.len() {
        return Ok(Err(Write::IssueNotFound));
    }
    let mut rejected = Vec::new();
    for (_, issue_number, status, issue_type, customer) in issues {
        let status = StockDocStatus::from_str(&status)?;
        if issue_type != "SALE" {
            rejected.push((0, Rejection::NotASale { issue_number }));
        } else if status != StockDocStatus::Posted {
            rejected.push((
                0,
                Rejection::IssueNotPosted {
                    issue_number,
                    status,
                },
            ));
        } else if customer != Some(customer_id) {
            rejected.push((
                0,
                Rejection::OtherCustomer {
                    doc_number: issue_number,
                },
            ));
        }
    }
    if !rejected.is_empty() {
        return Ok(Err(Write::LinesRejected(rejected)));
    }
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM stock_issue_lines WHERE issue_id = ANY($1) ORDER BY id")
            .bind(&wanted)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    let lines: Vec<NewCustomerInvoiceLine> = issue_facts(conn, &ids, None)
        .await?
        .into_iter()
        .filter_map(|f| {
            let qty = invoice_qty(f.qty_base - f.invoiced_base, f.conversion_factor);
            (qty > Decimal::ZERO)
                .then(|| goods_line(CustomerInvoiceLineTarget::IssueLine(f.id), qty))
        })
        .collect();
    if lines.is_empty() {
        return Ok(Err(Write::NothingToInvoice));
    }
    Ok(Ok(lines))
}

async fn prefill_returns(
    conn: &mut PgConnection,
    customer_id: Uuid,
    original_id: Uuid,
    return_ids: &[Uuid],
) -> Result<Result<Vec<NewCustomerInvoiceLine>, Write<CustomerInvoiceDetail>>, RepoError> {
    type Row = (Uuid, String, String, Uuid);
    let returns: Vec<Row> = sqlx::query_as(
        "SELECT id, return_number, status, customer_id FROM customer_returns \
         WHERE id = ANY($1) ORDER BY return_number",
    )
    .bind(return_ids)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut wanted = return_ids.to_vec();
    wanted.sort_unstable();
    wanted.dedup();
    if returns.len() != wanted.len() {
        return Ok(Err(Write::ReturnNotFound));
    }
    let mut rejected = Vec::new();
    for (_, return_number, status, customer) in returns {
        let status = StockDocStatus::from_str(&status)?;
        if status != StockDocStatus::Posted {
            rejected.push((
                0,
                Rejection::ReturnNotPosted {
                    return_number,
                    status,
                },
            ));
        } else if customer != customer_id {
            rejected.push((
                0,
                Rejection::OtherCustomer {
                    doc_number: return_number,
                },
            ));
        }
    }
    if !rejected.is_empty() {
        return Ok(Err(Write::LinesRejected(rejected)));
    }
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM customer_return_lines WHERE return_id = ANY($1) ORDER BY id",
    )
    .bind(&wanted)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut extra_issue: HashMap<Uuid, Decimal> = HashMap::new();
    let mut lines = Vec::new();
    for f in return_facts(conn, &ids, Some(original_id), None).await? {
        let (Some(factor), Some(_)) = (f.conversion_factor, f.original_base) else {
            continue;
        };
        let extra = extra_issue
            .get(&f.issue_line_id)
            .copied()
            .unwrap_or_default();
        let qty = invoice_qty(credit_remaining(&f, extra), factor);
        if qty <= Decimal::ZERO {
            continue;
        }
        *extra_issue.entry(f.issue_line_id).or_default() += base_of(qty, factor);
        lines.push(goods_line(CustomerInvoiceLineTarget::ReturnLine(f.id), qty));
    }
    if lines.is_empty() {
        return Ok(Err(Write::NothingToInvoice));
    }
    Ok(Ok(lines))
}

async fn order_currency(
    conn: &mut PgConnection,
    lines: &[NewCustomerInvoiceLine],
) -> Result<Vec<(Currency, Decimal)>, RepoError> {
    let ids: Vec<Uuid> = lines
        .iter()
        .filter_map(|l| match l.target {
            CustomerInvoiceLineTarget::IssueLine(id) => Some(id),
            _ => None,
        })
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(String, Decimal)> = sqlx::query_as(
        "SELECT so.currency, so.exchange_rate FROM stock_issue_lines sil \
         JOIN sales_order_lines sol ON sol.id = sil.sales_order_line_id \
         JOIN sales_orders so ON so.id = sol.so_id \
         WHERE sil.id = ANY($1) GROUP BY so.id ORDER BY so.so_number",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    rows.into_iter()
        .map(|(c, r)| Ok((Currency::from_str(&c)?, r)))
        .collect::<Result<_, DomainError>>()
        .map_err(RepoError::from)
}

#[derive(sqlx::FromRow)]
struct OriginalRow {
    kind: String,
    status: String,
    customer_id: Uuid,
    currency: String,
    exchange_rate: Decimal,
}

static SELECT_OUTSTANDING: LazyLock<String> = LazyLock::new(|| {
    format!("SELECT inv.total_amount - {DEBT_PAID} FROM customer_invoices inv WHERE inv.id = $1")
});

static SELECT_TARGETS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT inv.id, inv.invoice_number, inv.kind, inv.customer_id, inv.currency, \
         inv.status, inv.total_amount - {DEBT_PAID} AS outstanding \
         FROM customer_invoices inv WHERE inv.id = ANY($1)"
    )
});

async fn debt_outstanding(conn: &mut PgConnection, id: Uuid) -> Result<Decimal, RepoError> {
    sqlx::query_scalar(SELECT_OUTSTANDING.as_str())
        .bind(id)
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_error)
}

#[derive(sqlx::FromRow)]
struct TargetFacts {
    id: Uuid,
    invoice_number: String,
    kind: String,
    customer_id: Uuid,
    currency: String,
    status: String,
    outstanding: Decimal,
}

fn settlement_rejection(
    f: &TargetFacts,
    customer_id: Uuid,
    currency: Currency,
    amount: Decimal,
    duplicate: bool,
) -> Result<Option<SettlementRejection>, DomainError> {
    let invoice_number = f.invoice_number.clone();
    if duplicate {
        return Ok(Some(SettlementRejection::Duplicate { invoice_number }));
    }
    if !CustomerInvoiceKind::from_str(&f.kind)?.is_debt() {
        return Ok(Some(SettlementRejection::NotDebt { invoice_number }));
    }
    if f.customer_id != customer_id {
        return Ok(Some(SettlementRejection::OtherCustomer { invoice_number }));
    }
    let status = CustomerInvoiceStatus::from_str(&f.status)?;
    if status != CustomerInvoiceStatus::Posted {
        return Ok(Some(SettlementRejection::NotPosted {
            invoice_number,
            status,
        }));
    }
    let target_currency = Currency::from_str(&f.currency)?;
    if target_currency != currency {
        return Ok(Some(SettlementRejection::CurrencyMismatch {
            invoice_number,
            currency: target_currency,
        }));
    }
    if amount > f.outstanding {
        return Ok(Some(SettlementRejection::OverOutstanding {
            invoice_number,
            outstanding: f.outstanding.max(Decimal::ZERO).normalize(),
        }));
    }
    Ok(None)
}

async fn insert_settlement(
    conn: &mut PgConnection,
    credit_note_id: Uuid,
    invoice_ids: &[Uuid],
    amounts: &[Decimal],
) -> Result<(), RepoError> {
    sqlx::query(
        "INSERT INTO customer_settlements (credit_note_id, invoice_id, amount) \
         SELECT $1, t.invoice_id, t.amount \
         FROM UNNEST($2::UUID[], $3::NUMERIC[]) AS t (invoice_id, amount) \
         ON CONFLICT (credit_note_id, invoice_id) \
         DO UPDATE SET amount = customer_settlements.amount + EXCLUDED.amount",
    )
    .bind(credit_note_id)
    .bind(invoice_ids)
    .bind(amounts)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn recheck_goods(
    conn: &mut PgConnection,
    id: Uuid,
    header: Header,
) -> Result<Vec<(i32, Rejection)>, RepoError> {
    type Row = (i32, Option<Uuid>, Option<Uuid>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT line_no, issue_line_id, return_line_id FROM customer_invoice_lines \
         WHERE invoice_id = $1 AND line_type = 'GOODS' ORDER BY line_no",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let issue_ids: Vec<Uuid> = rows.iter().filter_map(|r| r.1).collect();
    let return_ids: Vec<Uuid> = rows.iter().filter_map(|r| r.2).collect();
    let issues: HashMap<Uuid, IssueFacts> = issue_facts(conn, &issue_ids, None)
        .await?
        .into_iter()
        .map(|f| (f.id, f))
        .collect();
    let returns: HashMap<Uuid, ReturnFacts> =
        return_facts(conn, &return_ids, header.original_id, None)
            .await?
            .into_iter()
            .map(|f| (f.id, f))
            .collect();
    let mut rejected = Vec::new();
    for (line_no, issue_line, return_line) in rows {
        let found = match (issue_line, return_line) {
            (Some(i), _) => match issues.get(&i) {
                Some(f) => issue_rejection(header, f, Decimal::ZERO)?,
                None => Some(Rejection::IssueLineNotFound),
            },
            (None, Some(r)) => match returns.get(&r) {
                Some(f) => return_rejection(header, f, Decimal::ZERO, Decimal::ZERO)?,
                None => Some(Rejection::ReturnLineNotFound),
            },
            (None, None) => None,
        };
        if let Some(r) = found {
            rejected.push((line_no, r));
        }
    }
    Ok(rejected)
}

fn change<T>(value: &Option<Option<T>>) -> (bool, Option<&T>) {
    match value {
        None => (false, None),
        Some(v) => (true, v.as_ref()),
    }
}

impl CustomerInvoiceRepo for PgCustomerInvoiceRepo {
    async fn list(
        &self,
        filter: &CustomerInvoiceFilter,
        page: PageRequest,
    ) -> Result<Paged<CustomerInvoiceRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM customer_invoices inv JOIN customers c ON c.id = inv.customer_id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_INVOICE.as_str());
        push_filters(&mut rows, filter);
        rows.push(invoice_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<InvoiceRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(CustomerInvoiceRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<CustomerInvoiceDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        invoice: NewCustomerInvoice,
        actor: &str,
    ) -> Result<Write<CustomerInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let customer: Option<(bool, Option<i32>)> = sqlx::query_as(
            "SELECT is_active, payment_term_days FROM customers WHERE id = $1 FOR SHARE",
        )
        .bind(invoice.customer_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let term_days = match customer {
            None => return Ok(Write::CustomerNotFound),
            Some((false, _)) => return Ok(Write::CustomerInactive),
            Some((true, term)) => term,
        };
        let kind = invoice.kind;
        let (currency, exchange_rate, lines) = match kind {
            CustomerInvoiceKind::Opening => (
                invoice.currency.unwrap_or(Currency::Vnd),
                invoice.exchange_rate,
                Vec::new(),
            ),
            CustomerInvoiceKind::Invoice => {
                let lines = if invoice.issue_ids.is_empty() {
                    invoice.lines
                } else {
                    match prefill_issues(&mut tx, invoice.customer_id, &invoice.issue_ids).await? {
                        Ok(lines) => lines,
                        Err(outcome) => return Ok(outcome),
                    }
                };
                let orders = order_currency(&mut tx, &lines).await?;
                let currency = match invoice.currency {
                    Some(c) => c,
                    None => {
                        let mut found: Vec<Currency> = orders.iter().map(|(c, _)| *c).collect();
                        found.dedup();
                        match found.as_slice() {
                            [] => Currency::Vnd,
                            [only] => *only,
                            _ => return Ok(Write::MixedCurrencies),
                        }
                    }
                };
                let rate = invoice
                    .exchange_rate
                    .or_else(|| orders.iter().find(|(c, _)| *c == currency).map(|(_, r)| *r));
                (currency, rate, lines)
            }
            CustomerInvoiceKind::CreditNote => {
                let original_id = invoice.original_invoice_id.ok_or(RepoError::NotFound)?;
                let original: Option<OriginalRow> = sqlx::query_as(
                    "SELECT kind, status, customer_id, currency, exchange_rate \
                     FROM customer_invoices WHERE id = $1 FOR SHARE",
                )
                .bind(original_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
                let Some(o) = original else {
                    return Ok(Write::OriginalNotFound);
                };
                if CustomerInvoiceKind::from_str(&o.kind)? != CustomerInvoiceKind::Invoice {
                    return Ok(Write::OriginalNotInvoice);
                }
                let status = CustomerInvoiceStatus::from_str(&o.status)?;
                if status != CustomerInvoiceStatus::Posted {
                    return Ok(Write::OriginalNotPosted(status));
                }
                if o.customer_id != invoice.customer_id {
                    return Ok(Write::OriginalOtherCustomer);
                }
                let currency = Currency::from_str(&o.currency)?;
                if invoice.currency.is_some_and(|c| c != currency)
                    || invoice.exchange_rate.is_some_and(|r| r != o.exchange_rate)
                {
                    return Ok(Write::OriginalCurrency {
                        currency,
                        exchange_rate: o.exchange_rate.normalize(),
                    });
                }
                let lines = if invoice.return_ids.is_empty() {
                    invoice.lines
                } else {
                    match prefill_returns(
                        &mut tx,
                        invoice.customer_id,
                        original_id,
                        &invoice.return_ids,
                    )
                    .await?
                    {
                        Ok(lines) => lines,
                        Err(outcome) => return Ok(outcome),
                    }
                };
                (currency, Some(o.exchange_rate), lines)
            }
        };
        let Some(exchange_rate) =
            exchange_rate.or((currency == Currency::Vnd).then_some(Decimal::ONE))
        else {
            return Ok(Write::ExchangeRateRequired);
        };
        let header = Header {
            id: None,
            kind,
            customer_id: invoice.customer_id,
            currency,
            original_id: invoice.original_invoice_id,
        };
        let (drafts, mut rejected) = to_drafts(&mut tx, header, (1..).zip(lines).collect()).await?;
        if !rejected.is_empty() {
            rejected.sort_by_key(|(no, _)| *no);
            return Ok(Write::LinesRejected(rejected));
        }
        let term_days = term_days.filter(|_| kind != CustomerInvoiceKind::CreditNote);
        let number = next_document_number(&mut tx, kind.doc_type())
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO customer_invoices (invoice_number, kind, customer_id, \
             original_invoice_id, series, number, invoice_date, due_date, currency, \
             exchange_rate, subtotal, notes, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, COALESCE($8, $7 + $14::INT), $9, $10, $11, $12, \
             $13) RETURNING id",
        )
        .bind(&number)
        .bind(kind.as_str())
        .bind(invoice.customer_id)
        .bind(invoice.original_invoice_id)
        .bind(invoice.series.as_deref())
        .bind(invoice.number.as_deref())
        .bind(invoice.invoice_date)
        .bind(invoice.due_date)
        .bind(currency.as_str())
        .bind(exchange_rate)
        .bind(match kind {
            CustomerInvoiceKind::Opening => invoice.amount.unwrap_or(Decimal::ZERO),
            _ => Decimal::ZERO,
        })
        .bind(invoice.notes.as_deref())
        .bind(invoice.created_by)
        .bind(term_days)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        insert_drafts(&mut tx, id, &drafts).await?;
        commit_detail(tx, id).await
    }

    async fn update(
        &self,
        id: Uuid,
        revision: i32,
        patch: CustomerInvoicePatch,
        actor: &str,
    ) -> Result<Write<CustomerInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked =
            match lock_invoice(&mut tx, id, CustomerInvoiceStatus::Draft, Some(revision)).await? {
                Ok(locked) => locked,
                Err(refused) => return Ok(refused),
            };
        let kind = locked.header.kind;
        let money_fields = patch.currency.is_some() || patch.exchange_rate.is_some();
        if (kind == CustomerInvoiceKind::CreditNote && money_fields)
            || (kind != CustomerInvoiceKind::Opening && patch.amount.is_some())
        {
            return Ok(Write::WrongKind(kind));
        }
        let current = locked.header.currency;
        let currency = patch.currency.unwrap_or(current);
        if currency != current {
            let has_lines: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM customer_invoice_lines WHERE invoice_id = $1)",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
            if has_lines {
                return Ok(Write::CurrencyLocked);
            }
        }
        let rate = match (patch.exchange_rate, currency) {
            (Some(rate), _) => Some(rate),
            (None, Currency::Vnd) if patch.currency.is_some() => Some(Decimal::ONE),
            (None, Currency::Usd) if current == Currency::Vnd => {
                return Ok(Write::ExchangeRateRequired);
            }
            _ => None,
        };
        let (series_set, series) = change(&patch.series);
        let (number_set, number) = change(&patch.number);
        let (due_set, due) = change(&patch.due_date);
        let (notes_set, notes) = change(&patch.notes);
        sqlx::query(
            "UPDATE customer_invoices SET \
             series = CASE WHEN $2 THEN $3 ELSE series END, \
             number = CASE WHEN $4 THEN $5 ELSE number END, \
             invoice_date = COALESCE($6, invoice_date), \
             due_date = CASE WHEN $7 THEN $8 ELSE due_date END, \
             currency = $9, exchange_rate = COALESCE($10, exchange_rate), \
             subtotal = COALESCE($11, subtotal), \
             notes = CASE WHEN $12 THEN $13 ELSE notes END \
             WHERE id = $1",
        )
        .bind(id)
        .bind(series_set)
        .bind(series.map(String::as_str))
        .bind(number_set)
        .bind(number.map(String::as_str))
        .bind(patch.invoice_date)
        .bind(due_set)
        .bind(due.copied())
        .bind(currency.as_str())
        .bind(rate)
        .bind(patch.amount)
        .bind(notes_set)
        .bind(notes.map(String::as_str))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        commit_detail(tx, id).await
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<Write<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_invoice(&mut tx, id, CustomerInvoiceStatus::Draft, None).await? {
            return Ok(refused);
        }
        for sql in [
            "DELETE FROM customer_invoice_lines WHERE invoice_id = $1",
            "DELETE FROM customer_invoices WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(Write::Done(()))
    }

    async fn add_line(
        &self,
        id: Uuid,
        line: NewCustomerInvoiceLine,
        actor: &str,
    ) -> Result<Write<CustomerInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_lines_draft(&mut tx, id).await? {
            Ok(locked) => locked,
            Err(refused) => return Ok(refused),
        };
        let next_no: i32 = sqlx::query_scalar(
            "SELECT COALESCE(max(line_no), 0) + 1 FROM customer_invoice_lines \
             WHERE invoice_id = $1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let (drafts, rejected) = to_drafts(&mut tx, locked.header, vec![(next_no, line)]).await?;
        if !rejected.is_empty() {
            return Ok(Write::LinesRejected(rejected));
        }
        insert_drafts(&mut tx, id, &drafts).await?;
        commit_detail(tx, id).await
    }

    async fn update_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        patch: CustomerInvoiceLinePatch,
        actor: &str,
    ) -> Result<Write<CustomerInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_lines_draft(&mut tx, id).await? {
            Ok(locked) => locked,
            Err(refused) => return Ok(refused),
        };
        type Row = (i32, Option<Uuid>, Option<Uuid>, Decimal);
        let line: Option<Row> = sqlx::query_as(
            "SELECT line_no, issue_line_id, return_line_id, qty FROM customer_invoice_lines \
             WHERE id = $1 AND invoice_id = $2",
        )
        .bind(line_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((line_no, issue_line, return_line, old_qty)) = line else {
            return Ok(Write::LineNotFound);
        };
        let is_goods = issue_line.is_some() || return_line.is_some();
        if is_goods && patch.description.is_some() {
            return Ok(Write::LinesRejected(vec![(
                line_no,
                Rejection::DescriptionNotAllowed,
            )]));
        }
        let qty = patch.qty.unwrap_or(old_qty);
        let found = match (issue_line, return_line) {
            (Some(i), _) => issue_facts(&mut tx, &[i], Some(line_id))
                .await?
                .first()
                .map(|f| issue_rejection(locked.header, f, qty))
                .transpose()?
                .flatten(),
            (None, Some(r)) => {
                return_facts(&mut tx, &[r], locked.header.original_id, Some(line_id))
                    .await?
                    .first()
                    .map(|f| return_rejection(locked.header, f, qty, Decimal::ZERO))
                    .transpose()?
                    .flatten()
            }
            (None, None) => None,
        };
        if let Some(r) = found {
            return Ok(Write::LinesRejected(vec![(line_no, r)]));
        }
        let (notes_set, notes) = change(&patch.notes);
        sqlx::query(
            "UPDATE customer_invoice_lines SET qty = COALESCE($2, qty), \
             unit_price = COALESCE($3, unit_price), vat_rate_pct = COALESCE($4, vat_rate_pct), \
             description = COALESCE($5, description), \
             notes = CASE WHEN $6 THEN $7 ELSE notes END WHERE id = $1",
        )
        .bind(line_id)
        .bind(patch.qty)
        .bind(patch.unit_price)
        .bind(patch.vat_rate_pct)
        .bind(patch.description.as_deref())
        .bind(notes_set)
        .bind(notes.map(String::as_str))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        commit_detail(tx, id).await
    }

    async fn delete_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> Result<Write<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_lines_draft::<()>(&mut tx, id).await? {
            return Ok(refused);
        }
        let deleted =
            sqlx::query("DELETE FROM customer_invoice_lines WHERE id = $1 AND invoice_id = $2")
                .bind(line_id)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
        if deleted == 0 {
            return Ok(Write::LineNotFound);
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(Write::Done(()))
    }

    async fn reorder_lines(
        &self,
        id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> Result<Write<CustomerInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_lines_draft(&mut tx, id).await? {
            return Ok(refused);
        }
        let table = LineTable {
            table: "customer_invoice_lines",
            parent: "invoice_id",
        };
        if !apply_order(&mut tx, table, id, &line_ids).await? {
            return Ok(Write::LinesChanged);
        }

        commit_detail(tx, id).await
    }

    async fn post(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> Result<Write<CustomerInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked =
            match lock_invoice(&mut tx, id, CustomerInvoiceStatus::Draft, Some(revision)).await? {
                Ok(locked) => locked,
                Err(refused) => return Ok(refused),
            };
        let kind = locked.header.kind;
        if kind.has_lines() {
            if locked.series.is_none() || locked.number.is_none() {
                return Ok(Write::NumberRequired);
            }
            let lines: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM customer_invoice_lines WHERE invoice_id = $1",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
            if lines == 0 {
                return Ok(Write::NoLines);
            }
        }
        if locked.total_amount <= Decimal::ZERO {
            return Ok(Write::ZeroTotal);
        }
        let original = match (kind, locked.header.original_id) {
            (CustomerInvoiceKind::CreditNote, Some(original_id)) => {
                let status: String = sqlx::query_scalar(
                    "SELECT status FROM customer_invoices WHERE id = $1 FOR UPDATE",
                )
                .bind(original_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
                let status = CustomerInvoiceStatus::from_str(&status)?;
                if status != CustomerInvoiceStatus::Posted {
                    return Ok(Write::OriginalNotPosted(status));
                }
                Some(original_id)
            }
            _ => None,
        };
        if kind.has_lines() {
            let rejected = recheck_goods(&mut tx, id, locked.header).await?;
            if !rejected.is_empty() {
                return Ok(Write::LinesRejected(rejected));
            }
        }
        sqlx::query(
            "UPDATE customer_invoices SET status = 'POSTED', posted_by = $2, posted_at = now() \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if let Some(original_id) = original {
            let outstanding = debt_outstanding(&mut tx, original_id).await?;
            let amount = locked.total_amount.min(outstanding);
            if amount > Decimal::ZERO {
                insert_settlement(&mut tx, id, &[original_id], &[amount]).await?;
            }
        }
        commit_detail(tx, id).await
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<Write<CustomerInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_invoice(&mut tx, id, CustomerInvoiceStatus::Posted, None).await? {
            Ok(locked) => locked,
            Err(refused) => return Ok(refused),
        };
        if locked.header.kind.is_debt() {
            let receipts: Vec<String> = sqlx::query_scalar(
                "SELECT DISTINCT r.receipt_number FROM customer_settlements s \
                 JOIN customer_receipts r ON r.id = s.receipt_id \
                 WHERE s.invoice_id = $1 AND r.status IN ('PENDING_APPROVAL', 'POSTED') \
                 ORDER BY r.receipt_number",
            )
            .bind(id)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
            if !receipts.is_empty() {
                return Ok(Write::HasReceipts(receipts));
            }
            let credit_notes: Vec<String> = sqlx::query_scalar(
                "SELECT n.invoice_number FROM customer_invoices n \
                 WHERE n.status <> 'CANCELLED' AND (n.original_invoice_id = $1 \
                    OR n.id IN (SELECT s.credit_note_id FROM customer_settlements s \
                                WHERE s.invoice_id = $1)) \
                 ORDER BY n.invoice_number",
            )
            .bind(id)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
            if !credit_notes.is_empty() {
                return Ok(Write::HasCreditNotes(credit_notes));
            }
        } else {
            sqlx::query("DELETE FROM customer_settlements WHERE credit_note_id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        sqlx::query(
            "UPDATE customer_invoices SET status = 'CANCELLED', cancelled_by = $2, \
             cancelled_at = now(), cancel_reason = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        commit_detail(tx, id).await
    }

    async fn settle(
        &self,
        id: Uuid,
        revision: i32,
        allocations: Vec<NewSettlement>,
        actor: &str,
    ) -> Result<Write<CustomerInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked =
            match lock_invoice(&mut tx, id, CustomerInvoiceStatus::Posted, Some(revision)).await? {
                Ok(locked) => locked,
                Err(refused) => return Ok(refused),
            };
        if locked.header.kind != CustomerInvoiceKind::CreditNote {
            return Ok(Write::WrongKind(locked.header.kind));
        }
        let requested: Decimal = allocations.iter().map(|a| a.amount).sum();
        let available = locked.total_amount - locked.applied_amount;
        if requested > available {
            return Ok(Write::SettlementsExceed {
                requested: requested.normalize(),
                available: available.normalize(),
            });
        }
        let ids: Vec<Uuid> = allocations.iter().map(|a| a.invoice_id).collect();
        sqlx::query("SELECT id FROM customer_invoices WHERE id = ANY($1) ORDER BY id FOR UPDATE")
            .bind(&ids)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let facts: HashMap<Uuid, TargetFacts> =
            sqlx::query_as::<_, TargetFacts>(SELECT_TARGETS.as_str())
                .bind(&ids)
                .fetch_all(&mut *tx)
                .await
                .map_err(map_sqlx_error)?
                .into_iter()
                .map(|f| (f.id, f))
                .collect();
        let mut seen = Vec::with_capacity(allocations.len());
        let mut rejected = Vec::new();
        for (no, a) in (1..).zip(&allocations) {
            let Some(f) = facts.get(&a.invoice_id) else {
                rejected.push((no, SettlementRejection::InvoiceNotFound));
                continue;
            };
            let duplicate = seen.contains(&a.invoice_id);
            seen.push(a.invoice_id);
            if let Some(r) = settlement_rejection(
                f,
                locked.header.customer_id,
                locked.header.currency,
                a.amount,
                duplicate,
            )? {
                rejected.push((no, r));
            }
        }
        if !rejected.is_empty() {
            return Ok(Write::SettlementsRejected(rejected));
        }
        let amounts: Vec<Decimal> = allocations.iter().map(|a| a.amount).collect();
        insert_settlement(&mut tx, id, &ids, &amounts).await?;
        commit_detail(tx, id).await
    }

    async fn invoiceable(
        &self,
        filter: &InvoiceableFilter,
        page: PageRequest,
    ) -> Result<Paged<InvoiceableLine>, RepoError> {
        fn push(qb: &mut QueryBuilder<Postgres>, f: &InvoiceableFilter) {
            if let Some(customer_id) = f.customer_id {
                qb.push(" AND si.customer_id = ").push_bind(customer_id);
            }
            if let Some(q) = &f.q {
                let mut cond = Where::default();
                cond.next(&mut QueryBuilder::<Postgres>::new(""));
                push_contains_any(
                    &mut cond,
                    qb,
                    &[
                        "si.issue_number",
                        "so.so_number",
                        "i.code",
                        "i.name",
                        "i.alias",
                    ],
                    q,
                );
            }
        }
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*)");
        total.push(INVOICEABLE_FROM);
        push(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let mut rows = QueryBuilder::<Postgres>::new(SELECT_INVOICEABLE.as_str());
        push(&mut rows, filter);
        rows.push(" ORDER BY si.issued_at, si.issue_number, sil.line_no LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<InvoiceableRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(InvoiceableLine::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn creditable(&self, invoice_id: Uuid) -> Result<Write<Vec<CreditableLine>>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        let found: Option<(String, String)> =
            sqlx::query_as("SELECT kind, status FROM customer_invoices WHERE id = $1")
                .bind(invoice_id)
                .fetch_optional(&mut *conn)
                .await
                .map_err(map_sqlx_error)?;
        let Some((kind, status)) = found else {
            return Ok(Write::OriginalNotFound);
        };
        if CustomerInvoiceKind::from_str(&kind)? != CustomerInvoiceKind::Invoice {
            return Ok(Write::OriginalNotInvoice);
        }
        let status = CustomerInvoiceStatus::from_str(&status)?;
        if status != CustomerInvoiceStatus::Posted {
            return Ok(Write::OriginalNotPosted(status));
        }
        let rows: Vec<CreditableRow> = sqlx::query_as(SELECT_CREDITABLE.as_str())
            .bind(invoice_id)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        let mut lines = Vec::with_capacity(rows.len());
        for row in rows {
            if let Some(line) = row.into_line()? {
                lines.push(line);
            }
        }
        Ok(Write::Done(lines))
    }
}
