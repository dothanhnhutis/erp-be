use std::{
    collections::{BTreeMap, HashMap},
    str::FromStr,
    sync::LazyLock,
};

use domain::{
    entities::{
        currency::Currency,
        document_event::{DocumentAction, DocumentType},
        einvoice::{EInvoice, InvoiceFacts, InvoiceLineFacts, XmlIssue},
        notification::{NotificationEntity, NotificationType},
        payable::{InvoicePaymentStatus, InvoiceSettlement},
        purchase_order::UserRef,
        stock::{CoaFile, StockDocStatus},
        vendor_invoice::{
            CostLine, InvoiceGrLineRef, InvoiceLineType, InvoiceMatch, InvoiceStatus, MatchIssue,
            MatchLine, MatchPoLine, MatchStatus, UninvoicedLine, VendorInvoiceDetail,
            VendorInvoiceLineRecord, VendorInvoiceRecord, cost_deltas, price_diff_pct,
            price_exceeds, qty_exceeds,
        },
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        stock::NewCoaFile,
        vendor_invoice::{
            InvoiceFileKind, InvoiceLinePatch, InvoiceLineRejection, InvoiceLineTarget,
            InvoiceWrite, NewInvoiceLine, NewVendorInvoice, UninvoicedFilter, VendorInvoiceFilter,
            VendorInvoicePatch, VendorInvoiceRepo, VendorInvoiceSort,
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

use super::{item_ref, vendor_payment::INVOICE_PAID};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::line_order::{LineTable, apply_order},
    repositories::{
        catalog::{count, item_file::retire_document_files},
        document_event::{fetch_events, record_event},
        notification,
        stock::{
            ITEM_COLUMNS, ItemCols,
            lot_cost::{NewCostAdjustment, apply_cost_adjustment},
            user_ref,
            vendor_lot::INSERT_FILE,
        },
    },
};

const DOC_TYPE: &str = "VI";
const TODAY_VN: &str = "(now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE";
const HOLDING: &str = "('PENDING_APPROVAL', 'POSTED')";

#[derive(Clone)]
pub struct PgVendorInvoiceRepo {
    pool: PgPool,
    price_tolerance_pct: Decimal,
    qty_tolerance_pct: Decimal,
}

impl PgVendorInvoiceRepo {
    pub fn new(pool: PgPool, price_tolerance_pct: u32, qty_tolerance_pct: u32) -> Self {
        Self {
            pool,
            price_tolerance_pct: Decimal::from(price_tolerance_pct),
            qty_tolerance_pct: Decimal::from(qty_tolerance_pct),
        }
    }
}

static SELECT_INVOICE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT inv.id, inv.invoice_number, inv.series, inv.number, \
     inv.invoice_date, inv.received_date, inv.due_date, inv.currency, inv.exchange_rate, \
     inv.subtotal, inv.tax_amount, inv.total_amount, inv.total_amount_vnd, inv.status, \
     {INVOICE_PAID} AS paid_amount, \
     inv.match_status, inv.notes, inv.submitted_at, inv.approved_at, inv.rejected_at, \
     inv.reject_reason, inv.posted_at, inv.cancelled_at, inv.cancel_reason, inv.created_at, \
     inv.updated_at, t.line_count, COALESCE(t.gr_numbers, '{{}}') AS gr_numbers, \
     v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name, \
     v.is_active AS vendor_is_active, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     su.id AS submitted_by_id, su.username AS submitted_by_username, \
     su.email AS submitted_by_email, \
     au.id AS approved_by_id, au.username AS approved_by_username, au.email AS approved_by_email, \
     ru.id AS rejected_by_id, ru.username AS rejected_by_username, ru.email AS rejected_by_email, \
     pu.id AS posted_by_id, pu.username AS posted_by_username, pu.email AS posted_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email, \
     f.id AS file_id, f.path AS file_key, f.original_name AS file_original_name, \
     f.mime_type AS file_mime_type, f.size AS file_size, f.created_at AS file_uploaded_at, \
     fu.id AS file_uploaded_by_id, fu.username AS file_uploaded_by_username, \
     fu.email AS file_uploaded_by_email, \
     xf.id AS xml_id, xf.path AS xml_key, xf.original_name AS xml_original_name, \
     xf.mime_type AS xml_mime_type, xf.size AS xml_size, xf.created_at AS xml_uploaded_at, \
     xfu.id AS xml_uploaded_by_id, xfu.username AS xml_uploaded_by_username, \
     xfu.email AS xml_uploaded_by_email \
     FROM vendor_invoices inv \
     JOIN vendors v ON v.id = inv.vendor_id \
     JOIN users cu ON cu.id = inv.created_by \
     LEFT JOIN users su ON su.id = inv.submitted_by \
     LEFT JOIN users au ON au.id = inv.approved_by \
     LEFT JOIN users ru ON ru.id = inv.rejected_by \
     LEFT JOIN users pu ON pu.id = inv.posted_by \
     LEFT JOIN users xu ON xu.id = inv.cancelled_by \
     LEFT JOIN files f ON f.id = inv.file_id \
     LEFT JOIN users fu ON fu.id = f.uploaded_by \
     LEFT JOIN files xf ON xf.id = inv.xml_file_id \
     LEFT JOIN users xfu ON xfu.id = xf.uploaded_by \
     CROSS JOIN LATERAL (SELECT count(*) AS line_count, \
         (SELECT array_agg(DISTINCT g.gr_number ORDER BY g.gr_number) \
          FROM vendor_invoice_lines x \
          JOIN goods_receipt_lines gl ON gl.id = x.gr_line_id \
          JOIN goods_receipts g ON g.id = gl.gr_id WHERE x.invoice_id = inv.id) AS gr_numbers \
         FROM vendor_invoice_lines il WHERE il.invoice_id = inv.id) t"
    )
});

const GR_LINE_COLUMNS: &str = "gl.id AS gr_line_id, gl.gr_id, g.gr_number, g.status AS gr_status, \
     gl.line_no AS gr_line_no, gl.invoice_qty AS gr_received_qty, \
     gl.unit_cost AS gr_unit_cost, gl.lot_id AS gr_lot_id, l.lot_code AS gr_lot_code, \
     po.po_number AS gr_po_number, pol.unit_price AS gr_po_unit_price";

static SELECT_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT il.id, il.invoice_id, il.line_no, il.line_type, il.uom_code, il.uom_name, \
         il.conversion_factor, il.description, il.qty, il.qty_base, il.unit_price, \
         il.vat_rate_pct, il.line_amount, il.line_vat_amount, il.notes, il.created_at, \
         il.updated_at, {GR_LINE_COLUMNS}, \
         i.id AS item_id, i.code AS item_code, i.display_name AS item_name, i.item_type, \
         i.is_active AS item_is_active, bu.code AS base_uom_code \
         FROM vendor_invoice_lines il \
         LEFT JOIN goods_receipt_lines gl ON gl.id = il.gr_line_id \
         LEFT JOIN goods_receipts g ON g.id = gl.gr_id \
         LEFT JOIN lots l ON l.id = gl.lot_id \
         LEFT JOIN purchase_order_lines pol ON pol.id = gl.po_line_id \
         LEFT JOIN purchase_orders po ON po.id = pol.po_id \
         LEFT JOIN items i ON i.id = il.item_id \
         LEFT JOIN uoms bu ON bu.id = i.base_uom_id \
         WHERE il.invoice_id = $1 \
         ORDER BY il.line_no"
    )
});

static SELECT_MATCH: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT il.id, il.line_no, il.qty, il.qty_base, il.unit_price, il.uom_code, \
         il.line_amount, {GR_LINE_COLUMNS}, g.vendor_id AS gr_vendor_id, \
         g.currency AS gr_currency, gl.exchange_rate AS gr_exchange_rate, gl.po_line_id, \
         pol.po_id, pol.line_no AS po_line_no, pol.ordered_qty, pol.ordered_qty_base, \
         pol.unit_price AS po_unit_price, pol.uom_code AS po_uom_code, \
         COALESCE(ge.qty, 0) AS invoiced_elsewhere_qty, \
         COALESCE(pe.qty_base, 0) AS po_invoiced_elsewhere_base, {ITEM_COLUMNS} \
         FROM vendor_invoice_lines il \
         JOIN goods_receipt_lines gl ON gl.id = il.gr_line_id \
         JOIN goods_receipts g ON g.id = gl.gr_id \
         LEFT JOIN lots l ON l.id = gl.lot_id \
         LEFT JOIN purchase_order_lines pol ON pol.id = gl.po_line_id \
         LEFT JOIN purchase_orders po ON po.id = pol.po_id \
         JOIN items i ON i.id = il.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         LEFT JOIN LATERAL (SELECT sum(x.qty) AS qty FROM vendor_invoice_lines x \
             JOIN vendor_invoices xi ON xi.id = x.invoice_id \
             WHERE x.gr_line_id = gl.id AND xi.id <> il.invoice_id \
               AND xi.status IN {HOLDING}) ge ON TRUE \
         LEFT JOIN LATERAL (SELECT sum(x.qty_base) AS qty_base FROM vendor_invoice_lines x \
             JOIN vendor_invoices xi ON xi.id = x.invoice_id \
             JOIN goods_receipt_lines xg ON xg.id = x.gr_line_id \
             WHERE xg.po_line_id = gl.po_line_id AND xi.id <> il.invoice_id \
               AND xi.status IN {HOLDING}) pe ON TRUE \
         WHERE il.invoice_id = $1 AND il.line_type = 'GOODS' \
         ORDER BY il.line_no"
    )
});

static SELECT_GR_FACTS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT gl.id, gl.line_no, gl.invoice_qty AS received_qty, gl.unit_cost, gl.item_id, gl.uom_id, \
         gl.uom_code, gl.uom_name, gl.conversion_factor, gl.po_line_id, pol.vat_rate_pct, \
         g.gr_number, g.status, g.vendor_id, g.currency, \
         COALESCE((SELECT sum(x.qty) FROM vendor_invoice_lines x \
             JOIN vendor_invoices xi ON xi.id = x.invoice_id \
             WHERE x.gr_line_id = gl.id AND xi.status IN {HOLDING} \
               AND xi.id IS DISTINCT FROM $2), 0) AS invoiced_qty \
         FROM goods_receipt_lines gl \
         JOIN goods_receipts g ON g.id = gl.gr_id \
         LEFT JOIN purchase_order_lines pol ON pol.id = gl.po_line_id \
         WHERE gl.id = ANY($1)"
    )
});

static UNINVOICED_FROM: LazyLock<String> = LazyLock::new(|| {
    format!(
        " FROM goods_receipt_lines gl \
         JOIN goods_receipts g ON g.id = gl.gr_id AND g.status = 'POSTED' \
         JOIN vendors v ON v.id = g.vendor_id \
         JOIN purchase_order_lines pol ON pol.id = gl.po_line_id \
         JOIN purchase_orders po ON po.id = pol.po_id \
         JOIN items i ON i.id = gl.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         LEFT JOIN lots l ON l.id = gl.lot_id \
         LEFT JOIN LATERAL (SELECT sum(x.qty) AS qty FROM vendor_invoice_lines x \
             JOIN vendor_invoices xi ON xi.id = x.invoice_id \
             WHERE x.gr_line_id = gl.id AND xi.status IN {HOLDING}) x ON TRUE \
         WHERE gl.invoice_qty > COALESCE(x.qty, 0)"
    )
});

static SELECT_UNINVOICED: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT gl.id AS gr_line_id, g.id AS gr_id, g.gr_number, g.received_at, \
         v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name, \
         v.is_active AS vendor_is_active, po.po_number, pol.unit_price AS po_unit_price, gl.line_no, gl.uom_code, \
         gl.invoice_qty AS received_qty, COALESCE(x.qty, 0) AS invoiced_qty, gl.unit_cost, \
         g.currency, \
         l.lot_code, {ITEM_COLUMNS}{}",
        *UNINVOICED_FROM
    )
});

static PREFILL_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT gl.id, gl.invoice_qty - COALESCE(x.qty, 0){} AND gl.gr_id = ANY($1) \
         ORDER BY g.gr_number, gl.line_no",
        *UNINVOICED_FROM
    )
});

#[allow(clippy::too_many_arguments)]
fn attached_file(
    id: Option<Uuid>,
    key: Option<String>,
    original_name: Option<String>,
    mime_type: Option<String>,
    size: Option<i64>,
    uploaded_at: Option<DateTime<Utc>>,
    uploaded_by: Option<UserRef>,
) -> Option<CoaFile> {
    match (
        id,
        key,
        original_name,
        mime_type,
        size,
        uploaded_at,
        uploaded_by,
    ) {
        (
            Some(file_id),
            Some(key),
            Some(original_name),
            Some(mime_type),
            Some(size),
            Some(uploaded_at),
            Some(uploaded_by),
        ) => Some(CoaFile {
            file_id,
            key,
            original_name,
            mime_type,
            size,
            uploaded_by,
            uploaded_at,
        }),
        _ => None,
    }
}

#[derive(sqlx::FromRow)]
struct InvoiceRow {
    id: Uuid,
    invoice_number: String,
    series: Option<String>,
    number: String,
    invoice_date: NaiveDate,
    received_date: Option<NaiveDate>,
    due_date: Option<NaiveDate>,
    currency: String,
    exchange_rate: Decimal,
    subtotal: Decimal,
    tax_amount: Decimal,
    total_amount: Decimal,
    total_amount_vnd: Decimal,
    paid_amount: Decimal,
    status: String,
    match_status: Option<String>,
    notes: Option<String>,
    submitted_at: Option<DateTime<Utc>>,
    approved_at: Option<DateTime<Utc>>,
    rejected_at: Option<DateTime<Utc>>,
    reject_reason: Option<String>,
    posted_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    line_count: i64,
    gr_numbers: Vec<String>,
    vendor_id: Uuid,
    vendor_code: String,
    vendor_name: String,
    vendor_is_active: bool,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    submitted_by_id: Option<Uuid>,
    submitted_by_username: Option<String>,
    submitted_by_email: Option<String>,
    approved_by_id: Option<Uuid>,
    approved_by_username: Option<String>,
    approved_by_email: Option<String>,
    rejected_by_id: Option<Uuid>,
    rejected_by_username: Option<String>,
    rejected_by_email: Option<String>,
    posted_by_id: Option<Uuid>,
    posted_by_username: Option<String>,
    posted_by_email: Option<String>,
    cancelled_by_id: Option<Uuid>,
    cancelled_by_username: Option<String>,
    cancelled_by_email: Option<String>,
    file_id: Option<Uuid>,
    file_key: Option<String>,
    file_original_name: Option<String>,
    file_mime_type: Option<String>,
    file_size: Option<i64>,
    file_uploaded_at: Option<DateTime<Utc>>,
    file_uploaded_by_id: Option<Uuid>,
    file_uploaded_by_username: Option<String>,
    file_uploaded_by_email: Option<String>,
    xml_id: Option<Uuid>,
    xml_key: Option<String>,
    xml_original_name: Option<String>,
    xml_mime_type: Option<String>,
    xml_size: Option<i64>,
    xml_uploaded_at: Option<DateTime<Utc>>,
    xml_uploaded_by_id: Option<Uuid>,
    xml_uploaded_by_username: Option<String>,
    xml_uploaded_by_email: Option<String>,
}

impl TryFrom<InvoiceRow> for VendorInvoiceRecord {
    type Error = DomainError;
    fn try_from(r: InvoiceRow) -> Result<Self, Self::Error> {
        let file = attached_file(
            r.file_id,
            r.file_key,
            r.file_original_name,
            r.file_mime_type,
            r.file_size,
            r.file_uploaded_at,
            user_ref(
                r.file_uploaded_by_id,
                r.file_uploaded_by_username,
                r.file_uploaded_by_email,
            ),
        );
        let xml_file = attached_file(
            r.xml_id,
            r.xml_key,
            r.xml_original_name,
            r.xml_mime_type,
            r.xml_size,
            r.xml_uploaded_at,
            user_ref(
                r.xml_uploaded_by_id,
                r.xml_uploaded_by_username,
                r.xml_uploaded_by_email,
            ),
        );
        let status = InvoiceStatus::from_str(&r.status)?;
        Ok(VendorInvoiceRecord {
            id: r.id,
            invoice_number: r.invoice_number,
            vendor: domain::entities::vendor::VendorRef {
                id: r.vendor_id,
                code: r.vendor_code,
                name: r.vendor_name,
                is_active: r.vendor_is_active,
            },
            series: r.series,
            number: r.number,
            invoice_date: r.invoice_date,
            received_date: r.received_date,
            due_date: r.due_date,
            currency: Currency::from_str(&r.currency)?,
            exchange_rate: r.exchange_rate,
            subtotal: r.subtotal,
            tax_amount: r.tax_amount,
            total_amount: r.total_amount,
            total_amount_vnd: r.total_amount_vnd,
            settlement: (status == InvoiceStatus::Posted)
                .then(|| InvoiceSettlement::of(r.total_amount, r.paid_amount)),
            file,
            xml_file,
            status,
            match_status: r
                .match_status
                .as_deref()
                .map(MatchStatus::from_str)
                .transpose()?,
            notes: r.notes,
            line_count: count(r.line_count),
            gr_numbers: r.gr_numbers,
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
            submitted_by: user_ref(
                r.submitted_by_id,
                r.submitted_by_username,
                r.submitted_by_email,
            ),
            submitted_at: r.submitted_at,
            approved_by: user_ref(
                r.approved_by_id,
                r.approved_by_username,
                r.approved_by_email,
            ),
            approved_at: r.approved_at,
            rejected_by: user_ref(
                r.rejected_by_id,
                r.rejected_by_username,
                r.rejected_by_email,
            ),
            rejected_at: r.rejected_at,
            reject_reason: r.reject_reason,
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
struct GrLineCols {
    gr_line_id: Option<Uuid>,
    gr_id: Option<Uuid>,
    gr_number: Option<String>,
    gr_status: Option<String>,
    gr_line_no: Option<i32>,
    gr_received_qty: Option<Decimal>,
    gr_unit_cost: Option<Decimal>,
    gr_lot_id: Option<Uuid>,
    gr_lot_code: Option<String>,
    gr_po_number: Option<String>,
    gr_po_unit_price: Option<Decimal>,
}

impl GrLineCols {
    fn into_ref(self) -> Result<Option<InvoiceGrLineRef>, DomainError> {
        let (
            Some(id),
            Some(gr_id),
            Some(gr_number),
            Some(status),
            Some(line_no),
            Some(received_qty),
            Some(unit_cost),
        ) = (
            self.gr_line_id,
            self.gr_id,
            self.gr_number,
            self.gr_status,
            self.gr_line_no,
            self.gr_received_qty,
            self.gr_unit_cost,
        )
        else {
            return Ok(None);
        };
        Ok(Some(InvoiceGrLineRef {
            id,
            gr_id,
            gr_number,
            gr_status: StockDocStatus::from_str(&status)?,
            line_no,
            received_qty,
            unit_cost,
            lot_id: self.gr_lot_id,
            lot_code: self.gr_lot_code,
            po_number: self.gr_po_number,
            po_unit_price: self.gr_po_unit_price,
        }))
    }
}

#[derive(sqlx::FromRow)]
struct LineRow {
    id: Uuid,
    invoice_id: Uuid,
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
    #[sqlx(flatten)]
    gr: GrLineCols,
    item_id: Option<Uuid>,
    item_code: Option<String>,
    item_name: Option<String>,
    item_type: Option<String>,
    item_is_active: Option<bool>,
    base_uom_code: Option<String>,
}

impl TryFrom<LineRow> for VendorInvoiceLineRecord {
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
        Ok(VendorInvoiceLineRecord {
            id: r.id,
            invoice_id: r.invoice_id,
            line_no: r.line_no,
            line_type: InvoiceLineType::from_str(&r.line_type)?,
            gr_line: r.gr.into_ref()?,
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
struct MatchRow {
    id: Uuid,
    line_no: i32,
    qty: Decimal,
    qty_base: Decimal,
    unit_price: Decimal,
    uom_code: String,
    line_amount: Decimal,
    #[sqlx(flatten)]
    gr: GrLineCols,
    gr_vendor_id: Option<Uuid>,
    gr_currency: String,
    gr_exchange_rate: Decimal,
    po_line_id: Option<Uuid>,
    po_id: Option<Uuid>,
    po_line_no: Option<i32>,
    ordered_qty: Option<Decimal>,
    ordered_qty_base: Option<Decimal>,
    po_unit_price: Option<Decimal>,
    po_uom_code: Option<String>,
    invoiced_elsewhere_qty: Decimal,
    po_invoiced_elsewhere_base: Decimal,
    #[sqlx(flatten)]
    item: ItemCols,
}

#[derive(sqlx::FromRow)]
struct UninvoicedRow {
    gr_line_id: Uuid,
    gr_id: Uuid,
    gr_number: String,
    received_at: DateTime<Utc>,
    vendor_id: Uuid,
    vendor_code: String,
    vendor_name: String,
    vendor_is_active: bool,
    po_number: String,
    po_unit_price: Decimal,
    line_no: i32,
    uom_code: String,
    received_qty: Decimal,
    invoiced_qty: Decimal,
    unit_cost: Decimal,
    currency: String,
    lot_code: Option<String>,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<UninvoicedRow> for UninvoicedLine {
    type Error = DomainError;
    fn try_from(r: UninvoicedRow) -> Result<Self, Self::Error> {
        Ok(UninvoicedLine {
            gr_line_id: r.gr_line_id,
            gr_id: r.gr_id,
            gr_number: r.gr_number,
            received_at: r.received_at,
            vendor: domain::entities::vendor::VendorRef {
                id: r.vendor_id,
                code: r.vendor_code,
                name: r.vendor_name,
                is_active: r.vendor_is_active,
            },
            po_number: r.po_number,
            po_unit_price: r.po_unit_price,
            line_no: r.line_no,
            item: r.item.try_into()?,
            uom_code: r.uom_code,
            received_qty: r.received_qty,
            invoiced_qty: r.invoiced_qty,
            remaining_qty: r.received_qty - r.invoiced_qty,
            unit_cost: r.unit_cost,
            currency: Currency::from_str(&r.currency)?,
            lot_code: r.lot_code,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &VendorInvoiceFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &[
                "inv.invoice_number",
                "inv.series",
                "inv.number",
                "v.code",
                "v.name",
            ],
            q,
        );
    }
    if let Some(status) = f.status {
        cond.next(qb)
            .push("inv.status = ")
            .push_bind(status.as_str());
    }
    if let Some(m) = f.match_status {
        cond.next(qb)
            .push("inv.match_status = ")
            .push_bind(m.as_str());
    }
    if let Some(vendor_id) = f.vendor_id {
        cond.next(qb).push("inv.vendor_id = ").push_bind(vendor_id);
    }
    if let Some(gr_id) = f.gr_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM vendor_invoice_lines x \
                 JOIN goods_receipt_lines gl ON gl.id = x.gr_line_id \
                 WHERE x.invoice_id = inv.id AND gl.gr_id = ",
            )
            .push_bind(gr_id)
            .push(")");
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM vendor_invoice_lines x \
                 WHERE x.invoice_id = inv.id AND x.item_id = ",
            )
            .push_bind(item_id)
            .push(")");
    }
    if let Some(from) = f.date_from {
        cond.next(qb).push("inv.invoice_date >= ").push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb).push("inv.invoice_date <= ").push_bind(to);
    }
    if let Some(payment_status) = f.payment_status {
        cond.next(qb).push("inv.status = 'POSTED'");
        let qb = cond.next(qb).push(INVOICE_PAID);
        match payment_status {
            InvoicePaymentStatus::Paid => qb.push(" >= inv.total_amount"),
            InvoicePaymentStatus::Unpaid => qb.push(" = 0 AND inv.total_amount > 0"),
            InvoicePaymentStatus::Partial => {
                qb.push(" > 0 AND inv.total_amount > ").push(INVOICE_PAID)
            }
        };
    }
    if let Some(overdue) = f.overdue {
        cond.next(qb)
            .push("(inv.status = 'POSTED' AND inv.due_date IS NOT NULL AND inv.due_date < ")
            .push(TODAY_VN)
            .push(" AND inv.total_amount > ")
            .push(INVOICE_PAID)
            .push(") = ")
            .push_bind(overdue);
    }
}

fn invoice_order_by(f: &VendorInvoiceFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            VendorInvoiceSort::InvoiceNumber => ("inv.invoice_number", ""),
            VendorInvoiceSort::InvoiceDate => ("inv.invoice_date", ""),
            VendorInvoiceSort::DueDate => ("inv.due_date", " NULLS LAST"),
            VendorInvoiceSort::Status => (
                "CASE inv.status WHEN 'DRAFT' THEN 0 WHEN 'PENDING_APPROVAL' THEN 1 \
                 WHEN 'POSTED' THEN 2 ELSE 3 END",
                "",
            ),
            VendorInvoiceSort::VendorCode => ("v.code", ""),
            VendorInvoiceSort::CreatedAt => ("inv.created_at", ""),
            VendorInvoiceSort::UpdatedAt => ("inv.updated_at", ""),
        },
        "inv.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<VendorInvoiceDetail>, RepoError> {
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
    let lines: Vec<LineRow> = sqlx::query_as(SELECT_LINES.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let events = fetch_events(conn, DocumentType::VendorInvoice, id).await?;
    let xml_check = xml_facts(conn, id)
        .await?
        .map(|(xml, facts)| xml.check(&facts));
    Ok(Some(VendorInvoiceDetail {
        invoice: row.try_into()?,
        lines: lines
            .into_iter()
            .map(VendorInvoiceLineRecord::try_from)
            .collect::<Result<_, _>>()?,
        events,
        xml_check,
    }))
}

#[derive(sqlx::FromRow)]
struct XmlHeadRow {
    xml_data: serde_json::Value,
    tax_code: Option<String>,
    series: Option<String>,
    number: String,
    invoice_date: NaiveDate,
    currency: String,
    total_amount: Decimal,
}

#[derive(sqlx::FromRow)]
struct XmlLineRow {
    id: Uuid,
    line_no: i32,
    names: Vec<String>,
    uom_code: Option<String>,
    uom_name: Option<String>,
    qty: Decimal,
    unit_price: Decimal,
    vat_rate_pct: Decimal,
}

async fn xml_facts(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<(EInvoice, InvoiceFacts)>, RepoError> {
    let head: Option<XmlHeadRow> = sqlx::query_as(
        "SELECT inv.xml_data, v.tax_code, inv.series, inv.number, inv.invoice_date, \
         inv.currency, inv.total_amount \
         FROM vendor_invoices inv JOIN vendors v ON v.id = inv.vendor_id \
         WHERE inv.id = $1 AND inv.xml_data IS NOT NULL",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let Some(head) = head else {
        return Ok(None);
    };
    let xml: EInvoice = match serde_json::from_value(head.xml_data) {
        Ok(xml) => xml,
        Err(e) => {
            tracing::warn!(invoice_id = %id, "không đọc lại được dữ liệu XML hoá đơn: {e}");
            return Ok(None);
        }
    };
    let lines: Vec<XmlLineRow> = sqlx::query_as(
        "SELECT il.id, il.line_no, il.uom_code, il.uom_name, il.qty, il.unit_price, \
         il.vat_rate_pct, array_remove(ARRAY[i.code, i.name, i.alias, vi.vendor_item_code, \
             vi.vendor_item_name, il.description]::TEXT[], NULL) AS names \
         FROM vendor_invoice_lines il \
         JOIN vendor_invoices inv ON inv.id = il.invoice_id \
         LEFT JOIN items i ON i.id = il.item_id \
         LEFT JOIN vendor_items vi ON vi.vendor_id = inv.vendor_id AND vi.item_id = il.item_id \
         WHERE il.invoice_id = $1 ORDER BY il.line_no",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let facts = InvoiceFacts {
        vendor_tax_code: head.tax_code,
        series: head.series,
        number: head.number,
        invoice_date: head.invoice_date,
        currency: Currency::from_str(&head.currency)?,
        total_amount: head.total_amount,
        lines: lines
            .into_iter()
            .map(|l| InvoiceLineFacts {
                id: l.id,
                line_no: l.line_no,
                names: l.names,
                uom_code: l.uom_code,
                uom_name: l.uom_name,
                qty: l.qty,
                unit_price: l.unit_price,
                vat_rate_pct: l.vat_rate_pct,
            })
            .collect(),
    };
    Ok(Some((xml, facts)))
}

async fn commit_detail(
    mut tx: Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
    let detail = fetch_detail(&mut tx, id)
        .await?
        .ok_or(RepoError::NotFound)?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(InvoiceWrite::Done(detail))
}

#[derive(sqlx::FromRow)]
struct LockedRow {
    status: String,
    invoice_number: String,
    vendor_id: Uuid,
    currency: String,
    exchange_rate: Decimal,
    created_by: Uuid,
    file_id: Option<Uuid>,
    xml_file_id: Option<Uuid>,
}

struct Locked {
    status: InvoiceStatus,
    number: String,
    header: Header,
    exchange_rate: Decimal,
    created_by: Uuid,
    file_id: Option<Uuid>,
    xml_file_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy)]
struct Header {
    id: Option<Uuid>,
    vendor_id: Uuid,
    currency: Currency,
}

async fn lock_invoice(conn: &mut PgConnection, id: Uuid) -> Result<Option<Locked>, RepoError> {
    let row: Option<LockedRow> = sqlx::query_as(
        "SELECT status, invoice_number, vendor_id, currency, exchange_rate, created_by, file_id, \
         xml_file_id FROM vendor_invoices WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    row.map(|r| {
        Ok::<_, DomainError>(Locked {
            status: InvoiceStatus::from_str(&r.status)?,
            number: r.invoice_number,
            header: Header {
                id: Some(id),
                vendor_id: r.vendor_id,
                currency: Currency::from_str(&r.currency)?,
            },
            exchange_rate: r.exchange_rate,
            created_by: r.created_by,
            file_id: r.file_id,
            xml_file_id: r.xml_file_id,
        })
    })
    .transpose()
    .map_err(RepoError::from)
}

async fn vendor_active(conn: &mut PgConnection, id: Uuid) -> Result<Option<bool>, RepoError> {
    sqlx::query_scalar("SELECT is_active FROM vendors WHERE id = $1 FOR SHARE")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)
}

#[derive(sqlx::FromRow)]
struct GrFacts {
    id: Uuid,
    line_no: i32,
    received_qty: Decimal,
    unit_cost: Decimal,
    item_id: Uuid,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    po_line_id: Option<Uuid>,
    vat_rate_pct: Option<Decimal>,
    gr_number: String,
    status: String,
    vendor_id: Option<Uuid>,
    currency: String,
    invoiced_qty: Decimal,
}

async fn gr_facts(
    conn: &mut PgConnection,
    ids: &[Uuid],
    invoice_id: Option<Uuid>,
) -> Result<HashMap<Uuid, GrFacts>, RepoError> {
    let rows: Vec<GrFacts> = sqlx::query_as(SELECT_GR_FACTS.as_str())
        .bind(ids)
        .bind(invoice_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

fn goods_rejection(
    header: Header,
    f: &GrFacts,
    qty: Decimal,
) -> Result<Option<InvoiceLineRejection>, DomainError> {
    let gr_number = f.gr_number.clone();
    let status = StockDocStatus::from_str(&f.status)?;
    if status != StockDocStatus::Posted {
        return Ok(Some(InvoiceLineRejection::GrNotPosted {
            gr_number,
            status,
        }));
    }
    if f.vendor_id != Some(header.vendor_id) {
        return Ok(Some(InvoiceLineRejection::OtherVendor { gr_number }));
    }
    if f.po_line_id.is_none() {
        return Ok(Some(InvoiceLineRejection::NotFromPo { gr_number }));
    }
    let currency = Currency::from_str(&f.currency)?;
    if currency != header.currency {
        return Ok(Some(InvoiceLineRejection::CurrencyMismatch {
            gr_number,
            currency,
        }));
    }
    if f.invoiced_qty + qty > f.received_qty {
        return Ok(Some(InvoiceLineRejection::OverInvoiced {
            gr_number,
            line_no: f.line_no,
            remaining: (f.received_qty - f.invoiced_qty)
                .max(Decimal::ZERO)
                .normalize(),
            uom_code: f.uom_code.clone(),
        }));
    }
    Ok(None)
}

struct Draft {
    line_type: InvoiceLineType,
    gr: Option<GoodsSnapshot>,
    description: Option<String>,
    qty: Decimal,
    unit_price: Decimal,
    vat_rate_pct: Decimal,
    notes: Option<String>,
}

struct GoodsSnapshot {
    gr_line_id: Uuid,
    item_id: Uuid,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
}

async fn to_drafts(
    conn: &mut PgConnection,
    header: Header,
    lines: Vec<(i32, NewInvoiceLine)>,
    existing: &[Uuid],
) -> Result<(Vec<Draft>, Vec<(i32, InvoiceLineRejection)>), RepoError> {
    let ids: Vec<Uuid> = lines
        .iter()
        .filter_map(|(_, l)| match l.target {
            InvoiceLineTarget::GrLine(id) => Some(id),
            InvoiceLineTarget::Charge { .. } => None,
        })
        .collect();
    let facts = if ids.is_empty() {
        HashMap::new()
    } else {
        gr_facts(conn, &ids, header.id).await?
    };
    let mut seen: Vec<Uuid> = existing.to_vec();
    let mut drafts = Vec::with_capacity(lines.len());
    let mut rejected = Vec::new();
    for (no, line) in lines {
        match line.target {
            InvoiceLineTarget::Charge {
                line_type,
                description,
            } => drafts.push(Draft {
                line_type,
                gr: None,
                description: Some(description),
                qty: line.qty,
                unit_price: line.unit_price.unwrap_or(Decimal::ZERO),
                vat_rate_pct: line.vat_rate_pct.unwrap_or(Decimal::ZERO),
                notes: line.notes,
            }),
            InvoiceLineTarget::GrLine(id) => {
                let Some(f) = facts.get(&id) else {
                    rejected.push((no, InvoiceLineRejection::GrLineNotFound));
                    continue;
                };
                if seen.contains(&id) {
                    rejected.push((
                        no,
                        InvoiceLineRejection::DuplicateGrLine {
                            gr_number: f.gr_number.clone(),
                            line_no: f.line_no,
                        },
                    ));
                    continue;
                }
                seen.push(id);
                if let Some(r) = goods_rejection(header, f, line.qty)? {
                    rejected.push((no, r));
                    continue;
                }
                drafts.push(Draft {
                    line_type: InvoiceLineType::Goods,
                    gr: Some(GoodsSnapshot {
                        gr_line_id: id,
                        item_id: f.item_id,
                        uom_id: f.uom_id,
                        uom_code: f.uom_code.clone(),
                        uom_name: f.uom_name.clone(),
                        conversion_factor: f.conversion_factor,
                    }),
                    description: None,
                    qty: line.qty,
                    unit_price: line.unit_price.unwrap_or(f.unit_cost),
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
        let gr = d.gr.as_ref();
        sqlx::query(
            "INSERT INTO vendor_invoice_lines (invoice_id, line_no, line_type, gr_line_id, \
             item_id, uom_id, uom_code, uom_name, conversion_factor, description, qty, \
             unit_price, vat_rate_pct, notes) \
             SELECT $1, COALESCE(max(line_no), 0) + 1, $2, $3, $4, $5, $6, $7, $8, $9, $10, \
             $11, $12, $13 FROM vendor_invoice_lines WHERE invoice_id = $1",
        )
        .bind(invoice_id)
        .bind(d.line_type.as_str())
        .bind(gr.map(|g| g.gr_line_id))
        .bind(gr.map(|g| g.item_id))
        .bind(gr.map(|g| g.uom_id))
        .bind(gr.map(|g| g.uom_code.as_str()))
        .bind(gr.map(|g| g.uom_name.as_str()))
        .bind(gr.map(|g| g.conversion_factor))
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

async fn prefill(
    conn: &mut PgConnection,
    vendor_id: Uuid,
    currency: Option<Currency>,
    gr_ids: &[Uuid],
) -> Result<Result<(Currency, Vec<NewInvoiceLine>), InvoiceWrite<VendorInvoiceDetail>>, RepoError> {
    type Row = (Uuid, String, String, Option<Uuid>, String, String);
    let receipts: Vec<Row> = sqlx::query_as(
        "SELECT id, gr_number, status, vendor_id, source_type, currency FROM goods_receipts \
         WHERE id = ANY($1) ORDER BY gr_number",
    )
    .bind(gr_ids)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut wanted = gr_ids.to_vec();
    wanted.sort_unstable();
    wanted.dedup();
    if receipts.len() != wanted.len() {
        return Ok(Err(InvoiceWrite::GrNotFound));
    }
    let mut rejected = Vec::new();
    let mut currencies: Vec<Currency> = Vec::new();
    for (_, gr_number, status, gr_vendor, source, gr_currency) in &receipts {
        let status = StockDocStatus::from_str(status)?;
        let gr_number = gr_number.clone();
        if status != StockDocStatus::Posted {
            rejected.push((0, InvoiceLineRejection::GrNotPosted { gr_number, status }));
        } else if *gr_vendor != Some(vendor_id) {
            rejected.push((0, InvoiceLineRejection::OtherVendor { gr_number }));
        } else if source != "PURCHASE_ORDER" {
            rejected.push((0, InvoiceLineRejection::NotFromPo { gr_number }));
        } else {
            let c = Currency::from_str(gr_currency)?;
            if !currencies.contains(&c) {
                currencies.push(c);
            }
        }
    }
    if !rejected.is_empty() {
        return Ok(Err(InvoiceWrite::LinesRejected(rejected)));
    }
    let currency = match (currency, currencies.as_slice()) {
        (Some(c), _) => c,
        (None, [only]) => *only,
        (None, []) => Currency::Vnd,
        (None, _) => return Ok(Err(InvoiceWrite::MixedCurrencies)),
    };
    let lines: Vec<(Uuid, Decimal)> = sqlx::query_as(PREFILL_LINES.as_str())
        .bind(gr_ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    if lines.is_empty() {
        return Ok(Err(InvoiceWrite::NothingToInvoice));
    }
    Ok(Ok((
        currency,
        lines
            .into_iter()
            .map(|(id, remaining)| NewInvoiceLine {
                target: InvoiceLineTarget::GrLine(id),
                qty: remaining,
                unit_price: None,
                vat_rate_pct: None,
                notes: None,
            })
            .collect(),
    )))
}

async fn build_match(
    conn: &mut PgConnection,
    id: Uuid,
    header: Header,
    price_tol: Decimal,
    qty_tol: Decimal,
) -> Result<(InvoiceMatch, Vec<MatchRowCost>), RepoError> {
    let rows: Vec<MatchRow> = sqlx::query_as(SELECT_MATCH.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let mut po_here: HashMap<Uuid, Decimal> = HashMap::new();
    for r in &rows {
        if let Some(pol) = r.po_line_id {
            *po_here.entry(pol).or_default() += r.qty_base;
        }
    }
    let mut lines = Vec::with_capacity(rows.len());
    let mut costs = Vec::with_capacity(rows.len());
    for r in rows {
        let gr_currency = Currency::from_str(&r.gr_currency)?;
        let gr_line =
            r.gr.into_ref()?
                .ok_or_else(|| RepoError::Unexpected("dòng hàng thiếu dòng phiếu nhập".into()))?;
        let mut issues = Vec::new();
        if gr_line.gr_status != StockDocStatus::Posted {
            issues.push(MatchIssue::GrNotPosted(gr_line.gr_status));
        }
        if r.gr_vendor_id != Some(header.vendor_id) {
            issues.push(MatchIssue::OtherVendor);
        }
        if r.po_line_id.is_none() {
            issues.push(MatchIssue::NotFromPo);
        }
        if gr_currency != header.currency {
            issues.push(MatchIssue::CurrencyMismatch(gr_currency));
        }
        if r.invoiced_elsewhere_qty + r.qty > gr_line.received_qty {
            issues.push(MatchIssue::OverInvoiced {
                remaining: (gr_line.received_qty - r.invoiced_elsewhere_qty)
                    .max(Decimal::ZERO)
                    .normalize(),
            });
        }
        if price_exceeds(gr_line.unit_cost, r.unit_price, price_tol) {
            issues.push(MatchIssue::PriceVariance {
                gr_price: gr_line.unit_cost.normalize(),
                invoice_price: r.unit_price.normalize(),
                diff_pct: price_diff_pct(gr_line.unit_cost, r.unit_price),
            });
        }
        let po_line = match (
            r.po_id,
            r.po_line_no,
            r.ordered_qty,
            r.ordered_qty_base,
            r.po_unit_price,
            r.po_uom_code,
            gr_line.po_number.clone(),
        ) {
            (
                Some(po_id),
                Some(line_no),
                Some(ordered_qty),
                Some(ordered_qty_base),
                Some(unit_price),
                Some(uom_code),
                Some(po_number),
            ) => {
                let invoiced = r.po_invoiced_elsewhere_base
                    + r.po_line_id
                        .and_then(|p| po_here.get(&p).copied())
                        .unwrap_or_default();
                if price_exceeds(unit_price, r.unit_price, price_tol) {
                    issues.push(MatchIssue::PoPriceVariance {
                        po_price: unit_price.normalize(),
                        invoice_price: r.unit_price.normalize(),
                        diff_pct: price_diff_pct(unit_price, r.unit_price),
                    });
                }
                if qty_exceeds(ordered_qty_base, invoiced, qty_tol) {
                    issues.push(MatchIssue::QtyOverOrdered {
                        ordered_qty_base: ordered_qty_base.normalize(),
                        invoiced_qty_base: invoiced.normalize(),
                    });
                }
                Some(MatchPoLine {
                    po_id,
                    po_number,
                    line_no,
                    ordered_qty,
                    ordered_qty_base,
                    unit_price,
                    uom_code,
                })
            }
            _ => None,
        };
        costs.push(MatchRowCost {
            lot_id: gr_line.lot_id,
            gr_line_id: gr_line.id,
            line: CostLine {
                qty: r.qty,
                qty_base: r.qty_base,
                invoice_price: r.unit_price,
                line_amount: r.line_amount,
                gr_price: gr_line.unit_cost,
                gr_rate: r.gr_exchange_rate,
            },
        });
        let po_price_diff_pct = po_line
            .as_ref()
            .and_then(|p| price_diff_pct(p.unit_price, r.unit_price));
        lines.push(MatchLine {
            line_id: r.id,
            line_no: r.line_no,
            item: r.item.try_into()?,
            uom_code: r.uom_code,
            po_line,
            price_diff_pct: price_diff_pct(gr_line.unit_cost, r.unit_price),
            po_price_diff_pct,
            gr_line,
            gr_currency,
            invoiced_elsewhere_qty: r.invoiced_elsewhere_qty,
            qty: r.qty,
            unit_price: r.unit_price,
            issues,
        });
    }
    Ok((InvoiceMatch { lines }, costs))
}

struct MatchRowCost {
    lot_id: Option<Uuid>,
    gr_line_id: Uuid,
    line: CostLine,
}

async fn lock_receipts(conn: &mut PgConnection, invoice_id: Uuid) -> Result<(), RepoError> {
    sqlx::query(
        "SELECT g.id FROM goods_receipts g WHERE g.id IN (SELECT gl.gr_id \
         FROM vendor_invoice_lines il JOIN goods_receipt_lines gl ON gl.id = il.gr_line_id \
         WHERE il.invoice_id = $1) ORDER BY g.id FOR SHARE",
    )
    .bind(invoice_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query(
        "SELECT gl.id FROM goods_receipt_lines gl WHERE gl.id IN (SELECT il.gr_line_id \
         FROM vendor_invoice_lines il WHERE il.invoice_id = $1) ORDER BY gl.id FOR UPDATE",
    )
    .bind(invoice_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn post_invoice(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    locked: &Locked,
    costs: &[MatchRowCost],
    status: MatchStatus,
    user_id: Uuid,
    approved_by: Option<Uuid>,
) -> Result<(), RepoError> {
    let freight: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(sum(line_amount), 0) FROM vendor_invoice_lines \
         WHERE invoice_id = $1 AND line_type = 'FREIGHT'",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    let deltas = cost_deltas(
        &costs.iter().map(|c| c.line).collect::<Vec<_>>(),
        locked.exchange_rate,
        freight,
    );
    let gr_line_ids: Vec<Uuid> = costs.iter().map(|c| c.gr_line_id).collect();
    let lot_qty: HashMap<Uuid, Decimal> = sqlx::query_as::<_, (Uuid, Decimal)>(
        "SELECT lot_id, received_qty_base FROM goods_receipt_lines \
         WHERE id = ANY($1) AND lot_id IS NOT NULL",
    )
    .bind(&gr_line_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?
    .into_iter()
    .collect();
    let mut per_lot: BTreeMap<Uuid, Decimal> = BTreeMap::new();
    for (c, delta) in costs.iter().zip(deltas) {
        let lot_id = c
            .lot_id
            .ok_or_else(|| RepoError::Unexpected("dòng phiếu nhập đã ghi sổ thiếu lô".into()))?;
        *per_lot.entry(lot_id).or_default() += delta;
    }
    for (lot_id, amount) in per_lot {
        let qty = lot_qty
            .get(&lot_id)
            .copied()
            .ok_or_else(|| RepoError::Unexpected("không tìm thấy lượng nhập của lô".into()))?;
        apply_cost_adjustment(
            tx,
            &NewCostAdjustment {
                lot_id,
                invoice_id: id,
                lot_qty_base: qty,
                amount_vnd: amount,
                reverses: None,
            },
            user_id,
            &format!("Hoá đơn NCC {}", locked.number),
        )
        .await?;
    }
    sqlx::query(
        "UPDATE vendor_invoices SET status = 'POSTED', match_status = $2, \
         submitted_by = COALESCE(submitted_by, $3), submitted_at = COALESCE(submitted_at, now()), \
         approved_by = $4, approved_at = CASE WHEN $4::UUID IS NULL THEN NULL ELSE now() END, \
         posted_by = $3, posted_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(status.as_str())
    .bind(user_id)
    .bind(approved_by)
    .execute(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    if let Some(approver) = approved_by {
        record_event(
            tx,
            DocumentType::VendorInvoice,
            id,
            DocumentAction::Approve,
            None,
            approver,
        )
        .await?;
    }
    record_event(
        tx,
        DocumentType::VendorInvoice,
        id,
        DocumentAction::Post,
        None,
        user_id,
    )
    .await?;
    Ok(())
}

fn change<T>(value: &Option<Option<T>>) -> (bool, Option<&T>) {
    match value {
        None => (false, None),
        Some(v) => (true, v.as_ref()),
    }
}

impl VendorInvoiceRepo for PgVendorInvoiceRepo {
    async fn list(
        &self,
        filter: &VendorInvoiceFilter,
        page: PageRequest,
    ) -> Result<Paged<VendorInvoiceRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM vendor_invoices inv JOIN vendors v ON v.id = inv.vendor_id",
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
                .map(VendorInvoiceRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<VendorInvoiceDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        invoice: NewVendorInvoice,
        actor: &str,
    ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        match vendor_active(&mut tx, invoice.vendor_id).await? {
            None => return Ok(InvoiceWrite::VendorNotFound),
            Some(false) => return Ok(InvoiceWrite::VendorInactive),
            Some(true) => {}
        }
        let (currency, lines) = if invoice.prefill_gr_ids.is_empty() {
            (invoice.currency.unwrap_or(Currency::Vnd), invoice.lines)
        } else {
            if !invoice.lines.is_empty() {
                return Err(RepoError::Unexpected(
                    "điền sẵn từ phiếu nhập thì không gửi kèm dòng".into(),
                ));
            }
            match prefill(
                &mut tx,
                invoice.vendor_id,
                invoice.currency,
                &invoice.prefill_gr_ids,
            )
            .await?
            {
                Err(outcome) => return Ok(outcome),
                Ok(found) => found,
            }
        };
        let Some(exchange_rate) = invoice
            .exchange_rate
            .or((currency == Currency::Vnd).then_some(Decimal::ONE))
        else {
            return Ok(InvoiceWrite::ExchangeRateRequired);
        };
        let header = Header {
            id: None,
            vendor_id: invoice.vendor_id,
            currency,
        };
        let (drafts, mut rejected) =
            to_drafts(&mut tx, header, (1..).zip(lines).collect(), &[]).await?;
        if !rejected.is_empty() {
            rejected.sort_by_key(|(no, _)| *no);
            return Ok(InvoiceWrite::LinesRejected(rejected));
        }

        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO vendor_invoices (invoice_number, vendor_id, series, number, \
             invoice_date, received_date, due_date, currency, exchange_rate, notes, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING id",
        )
        .bind(&number)
        .bind(invoice.vendor_id)
        .bind(invoice.series.as_deref())
        .bind(&invoice.number)
        .bind(invoice.invoice_date)
        .bind(invoice.received_date)
        .bind(invoice.due_date)
        .bind(currency.as_str())
        .bind(exchange_rate)
        .bind(invoice.notes.as_deref())
        .bind(invoice.created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        insert_drafts(&mut tx, id, &drafts).await?;
        commit_detail(tx, id).await
    }

    async fn update(
        &self,
        id: Uuid,
        patch: VendorInvoicePatch,
        actor: &str,
    ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        match locked.status {
            InvoiceStatus::Draft => {}
            InvoiceStatus::PendingApproval | InvoiceStatus::Posted
                if !patch.touches_draft_only_fields() => {}
            other => return Ok(InvoiceWrite::WrongStatus(other)),
        }
        let currency = patch.currency.unwrap_or(locked.header.currency);
        if currency != locked.header.currency {
            let has_lines: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM vendor_invoice_lines WHERE invoice_id = $1)",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
            if has_lines {
                return Ok(InvoiceWrite::CurrencyLocked);
            }
        }
        let rate = match (patch.exchange_rate, currency) {
            (Some(rate), _) => Some(rate),
            (None, Currency::Vnd) if patch.currency.is_some() => Some(Decimal::ONE),
            (None, Currency::Usd) if locked.header.currency == Currency::Vnd => {
                return Ok(InvoiceWrite::ExchangeRateRequired);
            }
            _ => None,
        };
        let (series_set, series) = change(&patch.series);
        let (received_set, received) = change(&patch.received_date);
        let (due_set, due) = change(&patch.due_date);
        let (notes_set, notes) = change(&patch.notes);
        sqlx::query(
            "UPDATE vendor_invoices SET \
             series = CASE WHEN $2 THEN $3 ELSE series END, \
             number = COALESCE($4, number), \
             invoice_date = COALESCE($5, invoice_date), \
             received_date = CASE WHEN $6 THEN $7 ELSE received_date END, \
             due_date = CASE WHEN $8 THEN $9 ELSE due_date END, \
             currency = $10, exchange_rate = COALESCE($11, exchange_rate), \
             notes = CASE WHEN $12 THEN $13 ELSE notes END \
             WHERE id = $1",
        )
        .bind(id)
        .bind(series_set)
        .bind(series.map(String::as_str))
        .bind(patch.number.as_deref())
        .bind(patch.invoice_date)
        .bind(received_set)
        .bind(received.copied())
        .bind(due_set)
        .bind(due.copied())
        .bind(currency.as_str())
        .bind(rate)
        .bind(notes_set)
        .bind(notes.map(String::as_str))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        commit_detail(tx, id).await
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<InvoiceWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        if locked.status != InvoiceStatus::Draft {
            return Ok(InvoiceWrite::WrongStatus(locked.status));
        }
        sqlx::query("DELETE FROM vendor_invoice_lines WHERE invoice_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query("DELETE FROM vendor_invoices WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let files: Vec<Uuid> = [locked.file_id, locked.xml_file_id]
            .into_iter()
            .flatten()
            .collect();
        retire_document_files(&mut tx, &files).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(InvoiceWrite::Done(()))
    }

    async fn add_line(
        &self,
        id: Uuid,
        line: NewInvoiceLine,
        actor: &str,
    ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        if locked.status != InvoiceStatus::Draft {
            return Ok(InvoiceWrite::WrongStatus(locked.status));
        }
        let existing: Vec<Uuid> = sqlx::query_scalar(
            "SELECT gr_line_id FROM vendor_invoice_lines \
             WHERE invoice_id = $1 AND gr_line_id IS NOT NULL",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let next_no: i32 = sqlx::query_scalar(
            "SELECT COALESCE(max(line_no), 0) + 1 FROM vendor_invoice_lines WHERE invoice_id = $1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let (drafts, rejected) =
            to_drafts(&mut tx, locked.header, vec![(next_no, line)], &existing).await?;
        if !rejected.is_empty() {
            return Ok(InvoiceWrite::LinesRejected(rejected));
        }
        insert_drafts(&mut tx, id, &drafts).await?;
        commit_detail(tx, id).await
    }

    async fn update_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        patch: InvoiceLinePatch,
        actor: &str,
    ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        if locked.status != InvoiceStatus::Draft {
            return Ok(InvoiceWrite::WrongStatus(locked.status));
        }
        type Row = (i32, String, Option<Uuid>, Decimal);
        let line: Option<Row> = sqlx::query_as(
            "SELECT line_no, line_type, gr_line_id, qty FROM vendor_invoice_lines \
             WHERE id = $1 AND invoice_id = $2",
        )
        .bind(line_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((line_no, line_type, gr_line_id, old_qty)) = line else {
            return Ok(InvoiceWrite::LineNotFound);
        };
        if let Some(gr_line_id) = gr_line_id {
            if patch.description.is_some() {
                return Ok(InvoiceWrite::LinesRejected(vec![(
                    line_no,
                    InvoiceLineRejection::DescriptionNotAllowed,
                )]));
            }
            let qty = patch.qty.unwrap_or(old_qty);
            let facts = gr_facts(&mut tx, &[gr_line_id], Some(id)).await?;
            let f = facts.get(&gr_line_id).ok_or(RepoError::NotFound)?;
            if let Some(r) = goods_rejection(locked.header, f, qty)? {
                return Ok(InvoiceWrite::LinesRejected(vec![(line_no, r)]));
            }
        } else {
            debug_assert_ne!(line_type, InvoiceLineType::Goods.as_str());
        }
        let (notes_set, notes) = change(&patch.notes);
        sqlx::query(
            "UPDATE vendor_invoice_lines SET qty = COALESCE($2, qty), \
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
    ) -> Result<InvoiceWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        if locked.status != InvoiceStatus::Draft {
            return Ok(InvoiceWrite::WrongStatus(locked.status));
        }
        let deleted =
            sqlx::query("DELETE FROM vendor_invoice_lines WHERE id = $1 AND invoice_id = $2")
                .bind(line_id)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
        if deleted == 0 {
            return Ok(InvoiceWrite::LineNotFound);
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(InvoiceWrite::Done(()))
    }

    async fn reorder_lines(
        &self,
        id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        if locked.status != InvoiceStatus::Draft {
            return Ok(InvoiceWrite::WrongStatus(locked.status));
        }
        let table = LineTable {
            table: "vendor_invoice_lines",
            parent: "invoice_id",
        };
        if !apply_order(&mut tx, table, id, &line_ids).await? {
            return Ok(InvoiceWrite::LinesChanged);
        }

        commit_detail(tx, id).await
    }

    async fn apply_xml(
        &self,
        id: Uuid,
        mapping: Vec<(Uuid, i32)>,
        actor: &str,
    ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        if locked.status != InvoiceStatus::Draft {
            return Ok(InvoiceWrite::WrongStatus(locked.status));
        }
        let Some((xml, facts)) = xml_facts(&mut tx, id).await? else {
            return Ok(InvoiceWrite::XmlNotRead);
        };
        if let Some(issue @ XmlIssue::Currency { .. }) = xml.total_issue(&facts) {
            return Ok(InvoiceWrite::XmlMismatch(issue));
        }
        let mut unusable = Vec::new();
        let mut prices = Vec::new();
        for (line_id, _, price) in xml.prices(&facts.lines, &mapping) {
            let Some(line) = facts.lines.iter().find(|l| l.id == line_id) else {
                return Ok(InvoiceWrite::LinesChanged);
            };
            match price {
                Some(price) => prices.push((line_id, price)),
                None => unusable.push(line.line_no),
            }
        }
        if !unusable.is_empty() {
            unusable.sort_unstable();
            return Ok(InvoiceWrite::XmlLinesUnusable(unusable));
        }
        for (line_id, price) in prices {
            sqlx::query(
                "UPDATE vendor_invoice_lines SET unit_price = $3, \
                 vat_rate_pct = COALESCE($4, vat_rate_pct) \
                 WHERE id = $1 AND invoice_id = $2",
            )
            .bind(line_id)
            .bind(id)
            .bind(price.unit_price)
            .bind(price.vat_rate_pct)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        }
        commit_detail(tx, id).await
    }

    async fn match_lines(&self, id: Uuid) -> Result<Option<InvoiceMatch>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        type Row = (Uuid, String);
        let header: Option<Row> =
            sqlx::query_as("SELECT vendor_id, currency FROM vendor_invoices WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut *conn)
                .await
                .map_err(map_sqlx_error)?;
        let Some((vendor_id, currency)) = header else {
            return Ok(None);
        };
        let header = Header {
            id: Some(id),
            vendor_id,
            currency: Currency::from_str(&currency)?,
        };
        let (m, _) = build_match(
            &mut conn,
            id,
            header,
            self.price_tolerance_pct,
            self.qty_tolerance_pct,
        )
        .await?;
        Ok(Some(m))
    }

    async fn submit(
        &self,
        id: Uuid,
        user_id: Uuid,
        can_approve: bool,
        actor: &str,
    ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        if locked.status != InvoiceStatus::Draft {
            return Ok(InvoiceWrite::WrongStatus(locked.status));
        }
        lock_receipts(&mut tx, id).await?;
        let (matched, costs) = build_match(
            &mut tx,
            id,
            locked.header,
            self.price_tolerance_pct,
            self.qty_tolerance_pct,
        )
        .await?;
        if matched.lines.is_empty() {
            return Ok(InvoiceWrite::NoGoodsLines);
        }
        if matched.is_blocked() {
            return Ok(InvoiceWrite::MatchBlocked(Box::new(matched)));
        }
        if let Some((xml, facts)) = xml_facts(&mut tx, id).await?
            && let Some(issue) = xml.total_issue(&facts)
        {
            return Ok(InvoiceWrite::XmlMismatch(issue));
        }
        let status = matched.status();
        record_event(
            &mut tx,
            DocumentType::VendorInvoice,
            id,
            DocumentAction::Submit,
            None,
            user_id,
        )
        .await?;
        match status {
            MatchStatus::Matched => {
                post_invoice(&mut tx, id, &locked, &costs, status, user_id, None).await?;
            }
            MatchStatus::Variance if can_approve && user_id != locked.created_by => {
                post_invoice(&mut tx, id, &locked, &costs, status, user_id, Some(user_id)).await?;
            }
            MatchStatus::Variance => {
                sqlx::query(
                    "UPDATE vendor_invoices SET status = 'PENDING_APPROVAL', \
                     match_status = 'VARIANCE', submitted_by = $2, submitted_at = now() \
                     WHERE id = $1",
                )
                .bind(id)
                .bind(user_id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
                notification::enqueue(
                    &mut tx,
                    &CreateNotificationJob::new(
                        NotificationType::VendorInvoiceVariance,
                        NotificationEntity::VendorInvoice,
                        id,
                        Some(user_id),
                    ),
                )
                .await?;
            }
        }
        commit_detail(tx, id).await
    }

    async fn approve(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        if locked.status != InvoiceStatus::PendingApproval {
            return Ok(InvoiceWrite::WrongStatus(locked.status));
        }
        if locked.created_by == user_id {
            return Ok(InvoiceWrite::SelfApproval);
        }
        lock_receipts(&mut tx, id).await?;
        let (matched, costs) = build_match(
            &mut tx,
            id,
            locked.header,
            self.price_tolerance_pct,
            self.qty_tolerance_pct,
        )
        .await?;
        if matched.is_blocked() {
            return Ok(InvoiceWrite::MatchBlocked(Box::new(matched)));
        }
        if let Some((xml, facts)) = xml_facts(&mut tx, id).await?
            && let Some(issue) = xml.total_issue(&facts)
        {
            return Ok(InvoiceWrite::XmlMismatch(issue));
        }
        let status = matched.status();
        let approver = (status == MatchStatus::Variance).then_some(user_id);
        post_invoice(&mut tx, id, &locked, &costs, status, user_id, approver).await?;
        commit_detail(tx, id).await
    }

    async fn reject(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        if locked.status != InvoiceStatus::PendingApproval {
            return Ok(InvoiceWrite::WrongStatus(locked.status));
        }
        sqlx::query(
            "UPDATE vendor_invoices SET status = 'DRAFT', match_status = NULL, \
             rejected_by = $2, rejected_at = now(), reject_reason = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::VendorInvoice,
            id,
            DocumentAction::Reject,
            Some(&reason),
            user_id,
        )
        .await?;
        commit_detail(tx, id).await
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        if locked.status != InvoiceStatus::Posted {
            return Ok(InvoiceWrite::WrongStatus(locked.status));
        }
        let payments: Vec<String> = sqlx::query_scalar(
            "SELECT p.payment_number FROM vendor_payment_allocations a \
             JOIN vendor_payments p ON p.id = a.payment_id \
             WHERE a.invoice_id = $1 AND p.status IN ('PENDING_APPROVAL', 'POSTED') \
             ORDER BY p.payment_number",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if !payments.is_empty() {
            return Ok(InvoiceWrite::HasPayments(payments));
        }
        lock_receipts(&mut tx, id).await?;
        type Row = (Uuid, Uuid, Decimal, Decimal, Decimal);
        let open: Vec<Row> = sqlx::query_as(
            "SELECT a.id, a.lot_id, a.lot_qty_base, a.amount_vnd, a.unit_cost_delta_vnd \
             FROM lot_cost_adjustments a WHERE a.invoice_id = $1 \
               AND a.reverses_adjustment_id IS NULL AND NOT EXISTS \
               (SELECT 1 FROM lot_cost_adjustments r WHERE r.reverses_adjustment_id = a.id) \
             ORDER BY a.lot_id",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let notes = format!("Huỷ hoá đơn NCC {}", locked.number);
        for (adj_id, lot_id, lot_qty, amount, delta) in open {
            apply_cost_adjustment(
                &mut tx,
                &NewCostAdjustment {
                    lot_id,
                    invoice_id: id,
                    lot_qty_base: lot_qty,
                    amount_vnd: -amount,
                    reverses: Some((adj_id, -delta)),
                },
                user_id,
                &notes,
            )
            .await?;
        }
        sqlx::query(
            "UPDATE vendor_invoices SET status = 'CANCELLED', cancelled_by = $2, \
             cancelled_at = now(), cancel_reason = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::VendorInvoice,
            id,
            DocumentAction::Cancel,
            Some(&reason),
            user_id,
        )
        .await?;
        notification::enqueue_recall(&mut tx, NotificationEntity::VendorInvoice, id).await?;
        commit_detail(tx, id).await
    }

    async fn attach_file(
        &self,
        id: Uuid,
        kind: InvoiceFileKind,
        file: NewCoaFile,
        xml: Option<EInvoice>,
        uploader: Uuid,
    ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, &uploader.to_string())
            .await
            .map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        if locked.status == InvoiceStatus::Cancelled {
            return Ok(InvoiceWrite::WrongStatus(locked.status));
        }
        sqlx::query(INSERT_FILE)
            .bind(file.file_id)
            .bind(&file.original_name)
            .bind(file.mime_type)
            .bind(&file.destination)
            .bind(&file.file_name)
            .bind(format!("{}/{}", file.destination, file.file_name))
            .bind(file.size)
            .bind(uploader)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let (sql, old) = match kind {
            InvoiceFileKind::Document => (
                "UPDATE vendor_invoices SET file_id = $2 WHERE id = $1",
                locked.file_id,
            ),
            InvoiceFileKind::Xml => (
                "UPDATE vendor_invoices SET xml_file_id = $2, xml_data = $3 WHERE id = $1",
                locked.xml_file_id,
            ),
        };
        let mut query = sqlx::query(sql).bind(id).bind(file.file_id);
        if kind == InvoiceFileKind::Xml {
            query = query.bind(xml.map(sqlx::types::Json));
        }
        query.execute(&mut *tx).await.map_err(map_sqlx_error)?;
        retire_document_files(&mut tx, old.as_slice()).await?;
        commit_detail(tx, id).await
    }

    async fn remove_file(
        &self,
        id: Uuid,
        kind: InvoiceFileKind,
        actor: &str,
    ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_invoice(&mut tx, id).await? else {
            return Ok(InvoiceWrite::NotFound);
        };
        if locked.status == InvoiceStatus::Cancelled {
            return Ok(InvoiceWrite::WrongStatus(locked.status));
        }
        let (sql, old) = match kind {
            InvoiceFileKind::Document => (
                "UPDATE vendor_invoices SET file_id = NULL WHERE id = $1",
                locked.file_id,
            ),
            InvoiceFileKind::Xml => (
                "UPDATE vendor_invoices SET xml_file_id = NULL, xml_data = NULL WHERE id = $1",
                locked.xml_file_id,
            ),
        };
        let Some(old) = old else {
            return Ok(InvoiceWrite::NoFile);
        };
        sqlx::query(sql)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        retire_document_files(&mut tx, &[old]).await?;
        commit_detail(tx, id).await
    }

    async fn uninvoiced(
        &self,
        filter: &UninvoicedFilter,
        page: PageRequest,
    ) -> Result<Paged<UninvoicedLine>, RepoError> {
        fn push(qb: &mut QueryBuilder<Postgres>, f: &UninvoicedFilter) {
            if let Some(vendor_id) = f.vendor_id {
                qb.push(" AND g.vendor_id = ").push_bind(vendor_id);
            }
            if let Some(gr_id) = f.gr_id {
                qb.push(" AND g.id = ").push_bind(gr_id);
            }
            if let Some(q) = &f.q {
                let mut cond = Where::default();
                cond.next(&mut QueryBuilder::<Postgres>::new(""));
                push_contains_any(
                    &mut cond,
                    qb,
                    &["g.gr_number", "po.po_number", "i.code", "i.name", "i.alias"],
                    q,
                );
            }
        }
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*)");
        total.push(UNINVOICED_FROM.as_str());
        push(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let mut rows = QueryBuilder::<Postgres>::new(SELECT_UNINVOICED.as_str());
        push(&mut rows, filter);
        rows.push(" ORDER BY g.received_at, g.gr_number, gl.line_no LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<UninvoicedRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(UninvoicedLine::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }
}
