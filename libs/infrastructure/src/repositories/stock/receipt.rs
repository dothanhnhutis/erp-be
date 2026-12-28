use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
    sync::LazyLock,
};

use domain::{
    entities::{
        currency::Currency,
        goods_receipt::{
            GoodsReceiptDetail, GoodsReceiptLineRecord, GoodsReceiptRecord, GrSourceType,
            PoLineRef, ReceiptCheck, ReceiptCheckMethod, ReceivedLot, allocate_extra_cost,
            receipt_bin_allowed, receipt_lot_status,
        },
        item::ItemType,
        notification::{NotificationEntity, NotificationType},
        operation_mode::OperationMode,
        package::split_packages,
        purchase_order::{PoStatus, UserRef},
        stock::{CoaFile, LotStatus, MovementType, StockDocStatus},
        warehouse::BinType,
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        goods_receipt::{
            GoodsReceiptFilter, GoodsReceiptPatch, GoodsReceiptRepo, GoodsReceiptSort, GrLinePatch,
            GrLineRejection, GrLineTarget, GrWrite, NewGoodsReceipt, NewGrLine,
            NewReceiptVendorLot, PoPrefill, PoRejection, VendorLotInput,
        },
        stock::NewCoaFile,
    },
};
use rust_decimal::{Decimal, RoundingStrategy};
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder, Transaction,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{
    BIN_COLUMNS, BinCols, ITEM_COLUMNS, ItemCols,
    ledger::{
        NewLot, NewMovement, Reversal, Source, create_lot, create_packages, lock_bins,
        post_movements, reverse_source, void_packages,
    },
    partial_date, user_ref,
    vendor_lot::INSERT_FILE,
    vendor_ref,
};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::catalog::{
        count,
        item::{ResolvedUnit, UnitRejection, resolve_unit},
        item_file::retire_document_files,
    },
    repositories::line_order::{LineTable, apply_order},
    repositories::{notification, operation_mode::operation_mode},
};

const DOC_TYPE: &str = "GR";
const SOURCE: Source = Source::GrLine;

#[derive(Clone)]
pub struct PgGoodsReceiptRepo {
    pool: PgPool,
    over_receipt_pct: Decimal,
}

impl PgGoodsReceiptRepo {
    pub fn new(pool: PgPool, over_receipt_pct: u32) -> Self {
        Self {
            pool,
            over_receipt_pct: Decimal::from(over_receipt_pct),
        }
    }
}

const SELECT_RECEIPT: &str = "SELECT g.id, g.gr_number, g.source_type, g.seller_name, \
     g.invoice_no, g.invoice_date, \
     CASE WHEN t.line_count = 0 THEN g.delivery_note_no ELSE \
         (SELECT string_agg(d.no, ', ' ORDER BY d.first_line) \
          FROM (SELECT x.delivery_note_no AS no, min(x.line_no) AS first_line \
                FROM goods_receipt_lines x \
                WHERE x.gr_id = g.id AND x.delivery_note_no IS NOT NULL \
                GROUP BY x.delivery_note_no) d) END AS delivery_note_no, \
     g.received_at, g.status, g.currency, \
     g.exchange_rate, g.extra_cost, g.extra_cost_notes, g.notes, g.posted_at, g.cancelled_at, \
     g.cancel_reason, g.created_at, g.updated_at, \
     t.line_count, COALESCE(t.goods_amount, 0) AS goods_amount, \
     round(COALESCE(t.goods_vnd, 0) + (g.extra_cost - COALESCE(t.allocated, 0)) * g.exchange_rate, 2) \
     AS total_amount_vnd, \
     COALESCE(t.po_numbers, '{}') AS po_numbers, \
     v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name, \
     v.is_active AS vendor_is_active, \
     ru.id AS received_by_id, ru.username AS received_by_username, ru.email AS received_by_email, \
     pu.id AS posted_by_id, pu.username AS posted_by_username, pu.email AS posted_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email, \
     f.id AS file_id, f.path AS file_key, f.original_name AS file_original_name, \
     f.mime_type AS file_mime_type, f.size AS file_size, f.created_at AS file_uploaded_at, \
     fu.id AS file_uploaded_by_id, fu.username AS file_uploaded_by_username, \
     fu.email AS file_uploaded_by_email \
     FROM goods_receipts g \
     LEFT JOIN vendors v ON v.id = g.vendor_id \
     JOIN users ru ON ru.id = g.received_by \
     LEFT JOIN users pu ON pu.id = g.posted_by \
     LEFT JOIN users xu ON xu.id = g.cancelled_by \
     LEFT JOIN files f ON f.id = g.invoice_file_id \
     LEFT JOIN users fu ON fu.id = f.uploaded_by \
     CROSS JOIN LATERAL (SELECT count(*) AS line_count, sum(gl.line_amount) AS goods_amount, \
         sum((gl.line_amount + gl.allocated_cost) * gl.exchange_rate) AS goods_vnd, \
         sum(gl.allocated_cost) AS allocated, \
         (SELECT array_agg(DISTINCT po.po_number ORDER BY po.po_number) \
          FROM goods_receipt_lines x \
          JOIN purchase_order_lines pol ON pol.id = x.po_line_id \
          JOIN purchase_orders po ON po.id = pol.po_id WHERE x.gr_id = g.id) AS po_numbers \
         FROM goods_receipt_lines gl WHERE gl.gr_id = g.id) t";

static SELECT_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT gl.id, gl.gr_id, gl.line_no, gl.uom_id, gl.uom_code, gl.uom_name, \
         gl.conversion_factor, gl.received_qty, gl.received_qty_base, gl.invoice_qty, \
         gl.invoice_qty_base, gl.unit_cost, gl.exchange_rate, \
         gl.line_amount, gl.allocated_cost, gl.package_count, gl.notes, gl.delivery_note_no, \
         gl.check_method, gl.check_matched, gl.check_notes, \
         gl.created_at, \
         gl.updated_at, i.requires_qc, vi.vendor_item_code, vi.vendor_item_name, \
         pol.id AS po_line_id, pol.po_id, po.po_number, pol.line_no AS po_line_no, \
         pol.ordered_qty AS po_ordered_qty, pol.ordered_qty_base AS po_ordered_qty_base, \
         pol.received_qty AS po_received_qty, pol.unit_price AS po_unit_price, \
         pl.id AS lot_id, pl.lot_code, pl.status AS lot_status, \
         pl.unit_cost_vnd AS lot_unit_cost_vnd, \
         vl.id AS vendor_lot_id, vl.vendor_lot_code, vl.manufacturer, vl.origin, vl.mfg_date, \
         vl.mfg_date_precision, vl.expiry_date, vl.expiry_date_precision, \
         vl.coa_file_id IS NOT NULL AS has_coa, \
         lv.id AS lot_vendor_id, lv.code AS lot_vendor_code, lv.name AS lot_vendor_name, \
         lv.is_active AS lot_vendor_is_active, {ITEM_COLUMNS}, {BIN_COLUMNS} \
         FROM goods_receipt_lines gl \
         JOIN goods_receipts g ON g.id = gl.gr_id \
         LEFT JOIN vendor_items vi ON vi.vendor_id = g.vendor_id AND vi.item_id = gl.item_id \
         JOIN items i ON i.id = gl.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         JOIN storage_bins sb ON sb.id = gl.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         LEFT JOIN purchase_order_lines pol ON pol.id = gl.po_line_id \
         LEFT JOIN purchase_orders po ON po.id = pol.po_id \
         LEFT JOIN vendor_lots vl ON vl.id = gl.vendor_lot_id \
         LEFT JOIN vendors lv ON lv.id = vl.vendor_id \
         LEFT JOIN lots pl ON pl.id = gl.lot_id \
         WHERE gl.gr_id = $1 \
         ORDER BY gl.line_no"
    )
});

const INSERT_LINE: &str = r#"
    INSERT INTO goods_receipt_lines
        (gr_id, line_no, po_line_id, item_id, uom_id, uom_code, uom_name, conversion_factor,
         received_qty, storage_bin_id, vendor_lot_id, unit_cost, package_count, notes, invoice_qty,
         delivery_note_no, check_method, check_matched, check_notes, exchange_rate)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19,
        COALESCE(
            (SELECT po.exchange_rate FROM purchase_order_lines pol
             JOIN purchase_orders po ON po.id = pol.po_id WHERE pol.id = $3),
            (SELECT exchange_rate FROM goods_receipts WHERE id = $1)))
"#;

const UPDATE_LINE: &str = r#"
    UPDATE goods_receipt_lines
    SET uom_id = $3, uom_code = $4, uom_name = $5, conversion_factor = $6, received_qty = $7,
        storage_bin_id = $8, vendor_lot_id = $9, unit_cost = $10, package_count = $11, notes = $12,
        invoice_qty = $13, delivery_note_no = $14, check_method = $15, check_matched = $16,
        check_notes = $17
    WHERE id = $2 AND gr_id = $1
"#;

const UPDATE_RECEIPT: &str = r#"
    UPDATE goods_receipts
    SET seller_name = CASE WHEN $2::BOOLEAN THEN $3::VARCHAR ELSE seller_name END,
        invoice_no = CASE WHEN $4::BOOLEAN THEN $5::VARCHAR ELSE invoice_no END,
        invoice_date = CASE WHEN $6::BOOLEAN THEN $7::DATE ELSE invoice_date END,
        delivery_note_no = CASE WHEN $8::BOOLEAN THEN $9::VARCHAR ELSE delivery_note_no END,
        received_at = COALESCE($10::TIMESTAMPTZ, received_at),
        currency = COALESCE($11::VARCHAR, currency),
        exchange_rate = CASE
            WHEN COALESCE($11::VARCHAR, currency) = 'VND' THEN COALESCE($12::NUMERIC, 1)
            ELSE COALESCE($12::NUMERIC, exchange_rate)
        END,
        extra_cost = COALESCE($13::NUMERIC, extra_cost),
        extra_cost_notes = CASE WHEN $14::BOOLEAN THEN $15::VARCHAR ELSE extra_cost_notes END,
        notes = CASE WHEN $16::BOOLEAN THEN $17::TEXT ELSE notes END
    WHERE id = $1
"#;

const SYNC_LINE_RATE: &str = "UPDATE goods_receipt_lines gl SET exchange_rate = g.exchange_rate \
     FROM goods_receipts g WHERE g.id = gl.gr_id AND gl.gr_id = $1 AND gl.po_line_id IS NULL \
     AND gl.exchange_rate <> g.exchange_rate";

const SYNC_PO_STATUS: &str = r#"
    UPDATE purchase_orders po SET status = t.status
    FROM (SELECT pol.po_id,
                 CASE WHEN NOT bool_or(pol.received_qty > 0) THEN 'CONFIRMED'
                      WHEN bool_and(pol.received_qty >= pol.ordered_qty_base) THEN 'RECEIVED'
                      ELSE 'PARTIALLY_RECEIVED' END AS status
          FROM purchase_order_lines pol WHERE pol.po_id = ANY($1) GROUP BY pol.po_id) t
    WHERE po.id = t.po_id
      AND po.status IN ('CONFIRMED', 'PARTIALLY_RECEIVED', 'RECEIVED')
      AND po.status <> t.status
"#;

const RECEIPT_PO_QTY: &str = "SELECT po_line_id, sum(invoice_qty_base) FROM goods_receipt_lines \
     WHERE gr_id = $1 AND po_line_id IS NOT NULL GROUP BY po_line_id ORDER BY po_line_id";

static APPLY_RECEIPT_QTY: LazyLock<String> = LazyLock::new(|| {
    format!(
        "UPDATE purchase_order_lines pol SET received_qty = pol.received_qty + $2 * t.qty \
         FROM ({RECEIPT_PO_QTY}) AS t (po_line_id, qty) WHERE pol.id = t.po_line_id"
    )
});

const SELECT_PO_LINES: &str = "SELECT pol.id, pol.po_id, po.po_number, pol.line_no, po.status, \
     po.vendor_id, po.currency, pol.ordered_qty_base, pol.received_qty, pol.conversion_factor, \
     pol.uom_code FROM purchase_order_lines pol JOIN purchase_orders po ON po.id = pol.po_id \
     WHERE pol.id = ANY($1) ORDER BY pol.id";

static SELECT_PO_LINES_LOCKED: LazyLock<String> =
    LazyLock::new(|| format!("{SELECT_PO_LINES} FOR UPDATE OF pol"));

#[derive(sqlx::FromRow)]
struct ReceiptRow {
    id: Uuid,
    gr_number: String,
    source_type: String,
    seller_name: Option<String>,
    invoice_no: Option<String>,
    invoice_date: Option<NaiveDate>,
    delivery_note_no: Option<String>,
    received_at: DateTime<Utc>,
    status: String,
    currency: String,
    exchange_rate: Decimal,
    extra_cost: Decimal,
    extra_cost_notes: Option<String>,
    notes: Option<String>,
    posted_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    line_count: i64,
    goods_amount: Decimal,
    total_amount_vnd: Decimal,
    po_numbers: Vec<String>,
    vendor_id: Option<Uuid>,
    vendor_code: Option<String>,
    vendor_name: Option<String>,
    vendor_is_active: Option<bool>,
    received_by_id: Uuid,
    received_by_username: Option<String>,
    received_by_email: String,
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
}

impl TryFrom<ReceiptRow> for GoodsReceiptRecord {
    type Error = DomainError;
    fn try_from(r: ReceiptRow) -> Result<Self, Self::Error> {
        let uploaded_by = user_ref(
            r.file_uploaded_by_id,
            r.file_uploaded_by_username,
            r.file_uploaded_by_email,
        );
        let invoice_file = match (
            r.file_id,
            r.file_key,
            r.file_original_name,
            r.file_mime_type,
            r.file_size,
            r.file_uploaded_at,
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
        };
        Ok(GoodsReceiptRecord {
            id: r.id,
            gr_number: r.gr_number,
            source_type: GrSourceType::from_str(&r.source_type)?,
            vendor: vendor_ref(
                r.vendor_id,
                r.vendor_code,
                r.vendor_name,
                r.vendor_is_active,
            ),
            seller_name: r.seller_name,
            invoice_no: r.invoice_no,
            invoice_date: r.invoice_date,
            invoice_file,
            delivery_note_no: r.delivery_note_no,
            received_at: r.received_at,
            received_by: UserRef {
                id: r.received_by_id,
                username: r.received_by_username,
                email: r.received_by_email,
            },
            status: StockDocStatus::from_str(&r.status)?,
            currency: Currency::from_str(&r.currency)?,
            exchange_rate: r.exchange_rate,
            extra_cost: r.extra_cost,
            extra_cost_notes: r.extra_cost_notes,
            notes: r.notes,
            line_count: count(r.line_count),
            goods_amount: r.goods_amount,
            total_amount_vnd: r.total_amount_vnd,
            po_numbers: r.po_numbers,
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
    gr_id: Uuid,
    line_no: i32,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    received_qty: Decimal,
    received_qty_base: Decimal,
    invoice_qty: Decimal,
    invoice_qty_base: Decimal,
    unit_cost: Decimal,
    exchange_rate: Decimal,
    line_amount: Decimal,
    allocated_cost: Decimal,
    package_count: Option<i32>,
    notes: Option<String>,
    delivery_note_no: Option<String>,
    vendor_item_code: Option<String>,
    vendor_item_name: Option<String>,
    check_method: Option<String>,
    check_matched: bool,
    check_notes: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    requires_qc: bool,
    po_line_id: Option<Uuid>,
    po_id: Option<Uuid>,
    po_number: Option<String>,
    po_line_no: Option<i32>,
    po_ordered_qty: Option<Decimal>,
    po_ordered_qty_base: Option<Decimal>,
    po_received_qty: Option<Decimal>,
    po_unit_price: Option<Decimal>,
    lot_id: Option<Uuid>,
    lot_code: Option<String>,
    lot_status: Option<String>,
    lot_unit_cost_vnd: Option<Decimal>,
    vendor_lot_id: Option<Uuid>,
    vendor_lot_code: Option<String>,
    manufacturer: Option<String>,
    origin: Option<String>,
    mfg_date: Option<NaiveDate>,
    mfg_date_precision: Option<String>,
    expiry_date: Option<NaiveDate>,
    expiry_date_precision: Option<String>,
    has_coa: Option<bool>,
    lot_vendor_id: Option<Uuid>,
    lot_vendor_code: Option<String>,
    lot_vendor_name: Option<String>,
    lot_vendor_is_active: Option<bool>,
    #[sqlx(flatten)]
    item: ItemCols,
    #[sqlx(flatten)]
    bin: BinCols,
}

fn receipt_check(
    method: Option<String>,
    matched: bool,
    notes: Option<String>,
) -> Result<ReceiptCheck, DomainError> {
    Ok(ReceiptCheck {
        method: method
            .as_deref()
            .map(ReceiptCheckMethod::from_str)
            .transpose()?,
        matched,
        notes,
    })
}

impl TryFrom<LineRow> for GoodsReceiptLineRecord {
    type Error = DomainError;
    fn try_from(r: LineRow) -> Result<Self, Self::Error> {
        let vendor_lot = match (r.vendor_lot_id, r.vendor_lot_code) {
            (Some(id), Some(vendor_lot_code)) => Some(domain::entities::stock::VendorLotRef {
                id,
                vendor_lot_code,
                vendor: vendor_ref(
                    r.lot_vendor_id,
                    r.lot_vendor_code,
                    r.lot_vendor_name,
                    r.lot_vendor_is_active,
                ),
                manufacturer: r.manufacturer,
                origin: r.origin,
                mfg: partial_date(r.mfg_date, r.mfg_date_precision.as_deref())?,
                expiry: partial_date(r.expiry_date, r.expiry_date_precision.as_deref())?,
                has_coa: r.has_coa.unwrap_or(false),
            }),
            _ => None,
        };
        let po_line = match (
            r.po_line_id,
            r.po_id,
            r.po_number,
            r.po_line_no,
            r.po_ordered_qty,
            r.po_ordered_qty_base,
            r.po_received_qty,
            r.po_unit_price,
        ) {
            (
                Some(id),
                Some(po_id),
                Some(po_number),
                Some(line_no),
                Some(ordered_qty),
                Some(ordered_qty_base),
                Some(received_qty_base),
                Some(unit_price),
            ) => Some(PoLineRef {
                id,
                po_id,
                po_number,
                line_no,
                ordered_qty,
                ordered_qty_base,
                received_qty_base,
                unit_price,
            }),
            _ => None,
        };
        let lot = match (r.lot_id, r.lot_code, r.lot_status, r.lot_unit_cost_vnd) {
            (Some(id), Some(lot_code), Some(status), Some(unit_cost_vnd)) => Some(ReceivedLot {
                id,
                lot_code,
                status: LotStatus::from_str(&status)?,
                unit_cost_vnd,
            }),
            _ => None,
        };
        Ok(GoodsReceiptLineRecord {
            id: r.id,
            gr_id: r.gr_id,
            line_no: r.line_no,
            po_line,
            item: r.item.try_into()?,
            vendor_item_code: r.vendor_item_code,
            vendor_item_name: r.vendor_item_name,
            requires_qc: r.requires_qc,
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor,
            received_qty: r.received_qty,
            received_qty_base: r.received_qty_base,
            invoice_qty: r.invoice_qty,
            invoice_qty_base: r.invoice_qty_base,
            bin: r.bin.try_into()?,
            vendor_lot,
            unit_cost: r.unit_cost,
            line_amount: r.line_amount,
            allocated_cost: r.allocated_cost,
            exchange_rate: r.exchange_rate,
            package_count: r.package_count,
            lot,
            check: receipt_check(r.check_method, r.check_matched, r.check_notes)?,
            delivery_note_no: r.delivery_note_no,
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &GoodsReceiptFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &[
                "g.gr_number",
                "g.invoice_no",
                "g.delivery_note_no",
                "(SELECT string_agg(x.delivery_note_no, ' ') FROM goods_receipt_lines x \
                 WHERE x.gr_id = g.id)",
                "g.seller_name",
                "v.code",
                "v.name",
            ],
            q,
        );
    }
    if let Some(status) = f.status {
        cond.next(qb).push("g.status = ").push_bind(status.as_str());
    }
    if let Some(source) = f.source_type {
        cond.next(qb)
            .push("g.source_type = ")
            .push_bind(source.as_str());
    }
    if let Some(vendor_id) = f.vendor_id {
        cond.next(qb).push("g.vendor_id = ").push_bind(vendor_id);
    }
    if let Some(po_id) = f.po_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM goods_receipt_lines x \
                 JOIN purchase_order_lines pol ON pol.id = x.po_line_id \
                 WHERE x.gr_id = g.id AND pol.po_id = ",
            )
            .push_bind(po_id)
            .push(")");
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM goods_receipt_lines x WHERE x.gr_id = g.id AND x.item_id = ",
            )
            .push_bind(item_id)
            .push(")");
    }
    if let Some(from) = f.date_from {
        cond.next(qb)
            .push("(g.received_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE >= ")
            .push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb)
            .push("(g.received_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE <= ")
            .push_bind(to);
    }
}

fn receipt_order_by(f: &GoodsReceiptFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            GoodsReceiptSort::GrNumber => ("g.gr_number", ""),
            GoodsReceiptSort::ReceivedAt => ("g.received_at", ""),
            GoodsReceiptSort::Status => (
                "CASE g.status WHEN 'DRAFT' THEN 0 WHEN 'POSTED' THEN 1 ELSE 2 END",
                "",
            ),
            GoodsReceiptSort::VendorCode => ("v.code", " NULLS LAST"),
            GoodsReceiptSort::CreatedAt => ("g.created_at", ""),
            GoodsReceiptSort::UpdatedAt => ("g.updated_at", ""),
        },
        "g.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<GoodsReceiptDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_RECEIPT);
    qb.push(" WHERE g.id = ").push_bind(id);
    let row: Option<ReceiptRow> = qb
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
    Ok(Some(GoodsReceiptDetail {
        receipt: row.try_into()?,
        lines: lines
            .into_iter()
            .map(GoodsReceiptLineRecord::try_from)
            .collect::<Result<_, _>>()?,
    }))
}

async fn refetch(conn: &mut PgConnection, id: Uuid) -> Result<GoodsReceiptDetail, RepoError> {
    fetch_detail(conn, id).await?.ok_or(RepoError::NotFound)
}

async fn commit_detail(
    mut tx: Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
    let detail = refetch(&mut tx, id).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(GrWrite::Done(detail))
}

#[derive(sqlx::FromRow)]
struct LockedRow {
    status: String,
    gr_number: String,
    source_type: String,
    vendor_id: Option<Uuid>,
    currency: String,
    exchange_rate: Decimal,
    received_at: DateTime<Utc>,
    invoice_no: Option<String>,
    invoice_date: Option<NaiveDate>,
    extra_cost: Decimal,
    invoice_file_id: Option<Uuid>,
}

struct Locked {
    status: StockDocStatus,
    number: String,
    ctx: Header,
    exchange_rate: Decimal,
    received_at: DateTime<Utc>,
    has_invoice: bool,
    extra_cost: Decimal,
    invoice_file_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy)]
struct Header {
    source_type: GrSourceType,
    vendor_id: Option<Uuid>,
    currency: Currency,
}

async fn lock_receipt(conn: &mut PgConnection, id: Uuid) -> Result<Option<Locked>, RepoError> {
    let row: Option<LockedRow> = sqlx::query_as(
        "SELECT status, gr_number, source_type, vendor_id, currency, exchange_rate, received_at, \
         invoice_no, invoice_date, extra_cost, invoice_file_id \
         FROM goods_receipts WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    row.map(|r| {
        Ok::<_, DomainError>(Locked {
            status: StockDocStatus::from_str(&r.status)?,
            number: r.gr_number,
            ctx: Header {
                source_type: GrSourceType::from_str(&r.source_type)?,
                vendor_id: r.vendor_id,
                currency: Currency::from_str(&r.currency)?,
            },
            exchange_rate: r.exchange_rate,
            received_at: r.received_at,
            has_invoice: r.invoice_no.is_some() && r.invoice_date.is_some(),
            extra_cost: r.extra_cost,
            invoice_file_id: r.invoice_file_id,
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

struct LineInput {
    line_no: i32,
    item_id: Uuid,
    bin_id: Uuid,
    vendor_lot_id: Option<Uuid>,
    po_line_id: Option<Uuid>,
    qty_base: Decimal,
    checked: bool,
    matched: bool,
}

#[derive(sqlx::FromRow)]
struct PoLineState {
    id: Uuid,
    po_id: Uuid,
    po_number: String,
    line_no: i32,
    status: String,
    vendor_id: Uuid,
    currency: String,
    ordered_qty_base: Decimal,
    received_qty: Decimal,
    conversion_factor: Decimal,
    uom_code: String,
}

struct Scope {
    gr_id: Option<Uuid>,
    exclude_line: Option<Uuid>,
    posting: bool,
}

struct LineChecks {
    rejected: Vec<(i32, GrLineRejection)>,
    quarantine: HashMap<i32, bool>,
    mode: OperationMode,
    po_ids: Vec<Uuid>,
}

async fn po_lines(
    conn: &mut PgConnection,
    ids: &[Uuid],
    lock: bool,
) -> Result<HashMap<Uuid, PoLineState>, RepoError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    if lock {
        sqlx::query(
            "SELECT id FROM purchase_orders WHERE id IN \
             (SELECT po_id FROM purchase_order_lines WHERE id = ANY($1)) ORDER BY id FOR UPDATE",
        )
        .bind(ids)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    }
    let sql = if lock {
        SELECT_PO_LINES_LOCKED.as_str()
    } else {
        SELECT_PO_LINES
    };
    let rows: Vec<PoLineState> = sqlx::query_as(sql)
        .bind(ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

fn remaining_in_uom(left_base: Decimal, factor: Decimal) -> Decimal {
    (left_base.max(Decimal::ZERO) / factor)
        .round_dp_with_strategy(3, RoundingStrategy::ToZero)
        .normalize()
}

async fn check_lines(
    conn: &mut PgConnection,
    header: Header,
    scope: Scope,
    over_receipt_pct: Decimal,
    lines: &[LineInput],
) -> Result<LineChecks, RepoError> {
    let mode = operation_mode(conn).await?;
    let mut po_line_ids: Vec<Uuid> = lines.iter().filter_map(|l| l.po_line_id).collect();
    po_line_ids.sort_unstable();
    po_line_ids.dedup();
    let pols = po_lines(conn, &po_line_ids, scope.posting).await?;

    let mut item_ids: Vec<Uuid> = lines.iter().map(|l| l.item_id).collect();
    item_ids.sort_unstable();
    item_ids.dedup();
    #[allow(clippy::type_complexity)]
    let items: HashMap<Uuid, (bool, bool, String, bool, bool, bool)> = sqlx::query_as(
        "SELECT i.id, i.is_active, i.is_stock_tracked, i.item_type, i.requires_qc, \
         i.is_lot_managed, $2::UUID IS NULL OR EXISTS (SELECT 1 FROM vendor_items vi \
                                     WHERE vi.vendor_id = $2 AND vi.item_id = i.id) \
         FROM items i WHERE i.id = ANY($1) ORDER BY i.id FOR SHARE OF i",
    )
    .bind(&item_ids)
    .bind(header.vendor_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?
    .into_iter()
    .map(
        |(id, active, tracked, t, qc, managed, supplied): (
            Uuid,
            bool,
            bool,
            String,
            bool,
            bool,
            bool,
        )| { (id, (active, tracked, t, qc, managed, supplied)) },
    )
    .collect();

    let bin_ids: Vec<Uuid> = lines.iter().map(|l| l.bin_id).collect();
    let bins = lock_bins(conn, &bin_ids).await?;

    let vendor_lot_ids: Vec<Uuid> = lines.iter().filter_map(|l| l.vendor_lot_id).collect();
    let vendor_lots: HashMap<Uuid, (Uuid, Option<Uuid>)> = if vendor_lot_ids.is_empty() {
        HashMap::new()
    } else {
        sqlx::query_as("SELECT id, item_id, vendor_id FROM vendor_lots WHERE id = ANY($1)")
            .bind(&vendor_lot_ids)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?
            .into_iter()
            .map(|(id, item, vendor): (Uuid, Uuid, Option<Uuid>)| (id, (item, vendor)))
            .collect()
    };

    let mut others: HashMap<Uuid, Decimal> = HashMap::new();
    if let (Some(gr_id), false) = (scope.gr_id, po_line_ids.is_empty()) {
        others = sqlx::query_as(
            "SELECT po_line_id, sum(invoice_qty_base) FROM goods_receipt_lines \
             WHERE gr_id = $1 AND po_line_id = ANY($2) AND id IS DISTINCT FROM $3 \
             GROUP BY po_line_id",
        )
        .bind(gr_id)
        .bind(&po_line_ids)
        .bind(scope.exclude_line)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?
        .into_iter()
        .collect();
    }
    let mut incoming: HashMap<Uuid, Decimal> = HashMap::new();
    for line in lines {
        if let Some(id) = line.po_line_id {
            *incoming.entry(id).or_default() += line.qty_base;
        }
    }
    let factor = (Decimal::ONE_HUNDRED + over_receipt_pct) / Decimal::ONE_HUNDRED;
    let over: HashMap<Uuid, GrLineRejection> = pols
        .values()
        .filter_map(|p| {
            let limit = p.ordered_qty_base * factor;
            let other = others.get(&p.id).copied().unwrap_or_default();
            let total = p.received_qty + other + incoming.get(&p.id).copied().unwrap_or_default();
            (total > limit).then(|| {
                (
                    p.id,
                    GrLineRejection::OverReceipt {
                        po_number: p.po_number.clone(),
                        po_line_no: p.line_no,
                        remaining: remaining_in_uom(
                            limit - p.received_qty - other,
                            p.conversion_factor,
                        ),
                        uom_code: p.uom_code.clone(),
                    },
                )
            })
        })
        .collect();

    let mut rejected = Vec::new();
    let mut quarantine = HashMap::new();
    for line in lines {
        let reject = |r: GrLineRejection| Some((line.line_no, r));
        let po_problem = match (header.source_type, line.po_line_id) {
            (GrSourceType::PurchaseOrder, None) => reject(GrLineRejection::PoLineRequired),
            (GrSourceType::Direct, Some(_)) => reject(GrLineRejection::PoLineNotAllowed),
            (GrSourceType::Direct, None) => None,
            (GrSourceType::PurchaseOrder, Some(id)) => match pols.get(&id) {
                None => reject(GrLineRejection::PoLineNotFound),
                Some(p) => {
                    let po = |reason| {
                        reject(GrLineRejection::Po {
                            po_number: p.po_number.clone(),
                            reason,
                        })
                    };
                    let status = PoStatus::from_str(&p.status)?;
                    let currency = Currency::from_str(&p.currency)?;
                    if !status.is_open() {
                        po(PoRejection::NotOpen(status))
                    } else if Some(p.vendor_id) != header.vendor_id {
                        po(PoRejection::OtherVendor)
                    } else if currency != header.currency {
                        po(PoRejection::CurrencyMismatch(currency))
                    } else {
                        None
                    }
                }
            },
        };
        let mut item_problem = || -> Result<Option<(i32, GrLineRejection)>, DomainError> {
            Ok(match items.get(&line.item_id) {
                None => reject(GrLineRejection::ItemNotFound),
                Some((false, ..)) => reject(GrLineRejection::ItemInactive),
                Some((true, false, ..)) => reject(GrLineRejection::ItemUntracked),
                Some((.., false)) if line.po_line_id.is_none() => {
                    reject(GrLineRejection::ItemNotSupplied)
                }
                Some((_, _, item_type, qc, managed, _)) => {
                    let hold = mode.needs_quarantine(*qc, line.matched);
                    quarantine.insert(line.line_no, hold);
                    let must_check = scope.posting && mode == OperationMode::Basic && *managed;
                    let zone_type = ItemType::from_str(item_type)?.zone_type();
                    match bins.get(&line.bin_id) {
                        None => reject(GrLineRejection::BinNotFound),
                        Some(b) if !b.usable => reject(GrLineRejection::BinInactive),
                        Some(b) if b.zone_type != zone_type => {
                            reject(GrLineRejection::BinZoneMismatch)
                        }
                        _ if must_check && line.vendor_lot_id.is_none() => {
                            reject(GrLineRejection::VendorLotRequired)
                        }
                        _ if must_check && !line.checked => reject(GrLineRejection::CheckRequired),
                        Some(b) if !receipt_bin_allowed(hold, b.bin_type) => {
                            reject(GrLineRejection::BinTypeMismatch { requires_qc: hold })
                        }
                        Some(b) if scope.posting && b.counting => {
                            reject(GrLineRejection::BinCounting)
                        }
                        Some(_) => None,
                    }
                }
            })
        };
        let problem = match po_problem {
            Some(p) => Some(p),
            None => item_problem()?,
        };
        let problem = problem
            .or_else(|| {
                let id = line.vendor_lot_id?;
                match vendor_lots.get(&id) {
                    Some((item, _)) if *item != line.item_id => {
                        reject(GrLineRejection::VendorLotNotFound)
                    }
                    None => reject(GrLineRejection::VendorLotNotFound),
                    Some((_, vendor)) if *vendor != header.vendor_id => {
                        reject(GrLineRejection::VendorLotOtherVendor)
                    }
                    Some(_) => None,
                }
            })
            .or_else(|| {
                line.po_line_id
                    .and_then(|id| over.get(&id).cloned())
                    .and_then(reject)
            });
        rejected.extend(problem);
    }
    let mut po_ids: Vec<Uuid> = pols.values().map(|p| p.po_id).collect();
    po_ids.sort_unstable();
    po_ids.dedup();
    Ok(LineChecks {
        rejected,
        quarantine,
        mode,
        po_ids,
    })
}

struct Draft {
    line_no: i32,
    po_line_id: Option<Uuid>,
    item_id: Uuid,
    uom_id: Uuid,
    unit: Option<ResolvedUnit>,
    received_qty: Decimal,
    invoice_qty: Decimal,
    bin_id: Uuid,
    vendor_lot: Option<VendorLotInput>,
    unit_cost: Decimal,
    package_count: Option<i32>,
    notes: Option<String>,
    delivery_note_no: Option<String>,
    check: ReceiptCheck,
}

#[derive(sqlx::FromRow)]
struct PoLineSource {
    id: Uuid,
    item_id: Uuid,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    unit_price: Decimal,
}

async fn to_drafts(
    conn: &mut PgConnection,
    lines: Vec<(i32, NewGrLine)>,
) -> Result<(Vec<Draft>, Vec<(i32, GrLineRejection)>), RepoError> {
    let ids: Vec<Uuid> = lines
        .iter()
        .filter_map(|(_, l)| match l.target {
            GrLineTarget::PoLine(id) => Some(id),
            GrLineTarget::Item { .. } => None,
        })
        .collect();
    let sources: HashMap<Uuid, PoLineSource> = if ids.is_empty() {
        HashMap::new()
    } else {
        sqlx::query_as::<_, PoLineSource>(
            "SELECT id, item_id, uom_id, uom_code, uom_name, conversion_factor, unit_price \
             FROM purchase_order_lines WHERE id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?
        .into_iter()
        .map(|s| (s.id, s))
        .collect()
    };
    let mut drafts = Vec::with_capacity(lines.len());
    let mut rejected = Vec::new();
    for (line_no, line) in lines {
        let (po_line_id, item_id, uom_id, unit, default_cost) = match line.target {
            GrLineTarget::PoLine(id) => match sources.get(&id) {
                None => {
                    rejected.push((line_no, GrLineRejection::PoLineNotFound));
                    continue;
                }
                Some(s) => (
                    Some(id),
                    s.item_id,
                    s.uom_id,
                    Some(ResolvedUnit {
                        uom_code: s.uom_code.clone(),
                        uom_name: s.uom_name.clone(),
                        factor: s.conversion_factor,
                    }),
                    s.unit_price,
                ),
            },
            GrLineTarget::Item { item_id, uom_id } => (None, item_id, uom_id, None, Decimal::ZERO),
        };
        drafts.push(Draft {
            line_no,
            po_line_id,
            item_id,
            uom_id,
            unit,
            received_qty: line.received_qty,
            invoice_qty: line.invoice_qty.unwrap_or(line.received_qty),
            bin_id: line.storage_bin_id,
            vendor_lot: line.vendor_lot,
            unit_cost: line.unit_cost.unwrap_or(default_cost),
            package_count: line.package_count,
            notes: line.notes,
            delivery_note_no: line.delivery_note_no,
            check: line.check,
        });
    }
    Ok((drafts, rejected))
}

fn unit_rejection(r: UnitRejection) -> GrLineRejection {
    match r {
        UnitRejection::NotUsable => GrLineRejection::UomNotUsable,
        UnitRejection::FactorTooPrecise => GrLineRejection::FactorTooPrecise,
    }
}

const FIND_VENDOR_LOT: &str = r#"
    SELECT id, manufacturer, mfg_date, mfg_date_precision, expiry_date, expiry_date_precision,
           coa_name, origin
    FROM vendor_lots
    WHERE item_id = $1 AND vendor_id IS NOT DISTINCT FROM $2 AND vendor_lot_code = $3
    ORDER BY id
"#;

#[allow(clippy::type_complexity)]
type VendorLotRow = (
    Uuid,
    Option<String>,
    Option<NaiveDate>,
    Option<String>,
    Option<NaiveDate>,
    Option<String>,
    Option<String>,
    Option<String>,
);

async fn resolve_vendor_lot(
    conn: &mut PgConnection,
    item_id: Uuid,
    vendor_id: Option<Uuid>,
    lot: &NewReceiptVendorLot,
) -> Result<Result<Uuid, GrLineRejection>, RepoError> {
    let matches = |row: &VendorLotRow| -> Result<bool, DomainError> {
        let mfg = partial_date(row.2, row.3.as_deref())?;
        let expiry = partial_date(row.4, row.5.as_deref())?;
        Ok(lot
            .manufacturer
            .as_ref()
            .is_none_or(|m| row.1.as_ref() == Some(m))
            && lot.mfg.is_none_or(|d| mfg == Some(d))
            && lot.expiry.is_none_or(|d| expiry == Some(d))
            && (row.7.is_none() || lot.origin.is_none() || row.7 == lot.origin))
    };
    for attempt in 0..2 {
        let rows: Vec<VendorLotRow> = sqlx::query_as(FIND_VENDOR_LOT)
            .bind(item_id)
            .bind(vendor_id)
            .bind(&lot.vendor_lot_code)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        let mut matching = Vec::new();
        for row in &rows {
            if matches(row)? {
                matching.push(row);
            }
        }
        match matching.as_slice() {
            [row] => {
                if (row.6.is_none() && lot.coa_name.is_some())
                    || (row.7.is_none() && lot.origin.is_some())
                {
                    sqlx::query(
                        "UPDATE vendor_lots SET coa_name = COALESCE(coa_name, $2), \
                         origin = COALESCE(origin, $3) WHERE id = $1",
                    )
                    .bind(row.0)
                    .bind(&lot.coa_name)
                    .bind(&lot.origin)
                    .execute(&mut *conn)
                    .await
                    .map_err(map_sqlx_error)?;
                }
                return Ok(Ok(row.0));
            }
            [_, _, ..] => return Ok(Err(GrLineRejection::VendorLotAmbiguous)),
            [] => {}
        }
        let mfg = lot.mfg.map(|d| d.date());
        let expiry = lot.expiry.map(|d| d.date());
        let dated = mfg.is_some() || expiry.is_some();
        if !rows.is_empty() && (!dated || rows.iter().any(|r| r.2 == mfg && r.4 == expiry)) {
            return Ok(Err(GrLineRejection::VendorLotConflict));
        }
        if attempt == 1 {
            break;
        }
        let created: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO vendor_lots (item_id, vendor_id, vendor_lot_code, manufacturer, \
             mfg_date, mfg_date_precision, expiry_date, expiry_date_precision, coa_name, origin) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
             ON CONFLICT ON CONSTRAINT uq_vendor_lots_item_vendor_code_dates DO NOTHING RETURNING id",
        )
        .bind(item_id)
        .bind(vendor_id)
        .bind(&lot.vendor_lot_code)
        .bind(&lot.manufacturer)
        .bind(lot.mfg.map(|d| d.date()))
        .bind(lot.mfg.map(|d| d.precision().as_str()))
        .bind(lot.expiry.map(|d| d.date()))
        .bind(lot.expiry.map(|d| d.precision().as_str()))
        .bind(&lot.coa_name)
        .bind(&lot.origin)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        if let Some(id) = created {
            return Ok(Ok(id));
        }
    }
    Err(RepoError::Unexpected(
        "lô NCC vừa bị xoá giữa lúc tạo và lúc đọc lại".into(),
    ))
}

async fn vet(
    conn: &mut PgConnection,
    header: Header,
    scope: Scope,
    over_receipt_pct: Decimal,
    drafts: &mut [Draft],
) -> Result<Vec<(i32, GrLineRejection)>, RepoError> {
    let inputs: Vec<LineInput> = drafts
        .iter()
        .map(|d| LineInput {
            line_no: d.line_no,
            item_id: d.item_id,
            bin_id: d.bin_id,
            vendor_lot_id: match &d.vendor_lot {
                Some(VendorLotInput::Existing(id)) => Some(*id),
                _ => None,
            },
            po_line_id: d.po_line_id,
            qty_base: d
                .unit
                .as_ref()
                .map_or(Decimal::ZERO, |u| d.invoice_qty * u.factor),
            checked: d.check.method.is_some(),
            matched: d.check.matched,
        })
        .collect();
    let mut rejected = check_lines(conn, header, scope, over_receipt_pct, &inputs)
        .await?
        .rejected;
    let bad: HashSet<i32> = rejected.iter().map(|(no, _)| *no).collect();
    for d in drafts.iter_mut().filter(|d| !bad.contains(&d.line_no)) {
        if d.unit.is_none() {
            match resolve_unit(conn, d.item_id, d.uom_id).await? {
                Ok(unit) => d.unit = Some(unit),
                Err(r) => {
                    rejected.push((d.line_no, unit_rejection(r)));
                    continue;
                }
            }
        }
        if let Some(VendorLotInput::New(lot)) = &d.vendor_lot {
            match resolve_vendor_lot(conn, d.item_id, header.vendor_id, lot).await? {
                Ok(id) => d.vendor_lot = Some(VendorLotInput::Existing(id)),
                Err(r) => rejected.push((d.line_no, r)),
            }
        }
    }
    rejected.sort_by_key(|(no, _)| *no);
    Ok(rejected)
}

fn vendor_lot_id(d: &Draft) -> Option<Uuid> {
    match &d.vendor_lot {
        Some(VendorLotInput::Existing(id)) => Some(*id),
        _ => None,
    }
}

async fn order_rate(
    conn: &mut PgConnection,
    drafts: &[Draft],
) -> Result<Option<Decimal>, RepoError> {
    let Some(po_line_id) = drafts.iter().find_map(|d| d.po_line_id) else {
        return Ok(None);
    };
    sqlx::query_scalar(
        "SELECT po.exchange_rate FROM purchase_order_lines pol \
         JOIN purchase_orders po ON po.id = pol.po_id WHERE pol.id = $1",
    )
    .bind(po_line_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

async fn insert_draft(conn: &mut PgConnection, gr_id: Uuid, d: &Draft) -> Result<(), RepoError> {
    let unit = d
        .unit
        .as_ref()
        .ok_or_else(|| RepoError::Unexpected("dòng chưa có đơn vị".into()))?;
    sqlx::query(INSERT_LINE)
        .bind(gr_id)
        .bind(d.line_no)
        .bind(d.po_line_id)
        .bind(d.item_id)
        .bind(d.uom_id)
        .bind(&unit.uom_code)
        .bind(&unit.uom_name)
        .bind(unit.factor)
        .bind(d.received_qty)
        .bind(d.bin_id)
        .bind(vendor_lot_id(d))
        .bind(d.unit_cost)
        .bind(d.package_count)
        .bind(d.notes.as_deref())
        .bind(d.invoice_qty)
        .bind(d.delivery_note_no.as_deref())
        .bind(d.check.method.map(ReceiptCheckMethod::as_str))
        .bind(d.check.matched)
        .bind(d.check.notes.as_deref())
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct PrefillOrder {
    po_number: String,
    status: String,
    vendor_id: Uuid,
    currency: String,
    exchange_rate: Decimal,
}

#[derive(sqlx::FromRow)]
struct PrefillLine {
    id: Uuid,
    po_number: String,
    line_no: i32,
    item_type: String,
    remaining: Decimal,
}

struct Prefilled {
    currency: Currency,
    exchange_rate: Decimal,
    lines: Vec<NewGrLine>,
    labels: Vec<(String, i32)>,
}

async fn prefill(
    conn: &mut PgConnection,
    vendor_id: Option<Uuid>,
    currency: Option<Currency>,
    p: &PoPrefill,
) -> Result<Result<Prefilled, GrWrite<GoodsReceiptDetail>>, RepoError> {
    let mut ids = p.po_ids.clone();
    ids.sort_unstable();
    ids.dedup();
    let orders: Vec<PrefillOrder> = sqlx::query_as(
        "SELECT po_number, status, vendor_id, currency, exchange_rate FROM purchase_orders \
         WHERE id = ANY($1) ORDER BY po_number",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    if orders.len() != ids.len() {
        return Ok(Err(GrWrite::PoNotFound));
    }
    let currency = match currency {
        Some(c) => c,
        None => Currency::from_str(&orders[0].currency)?,
    };
    let mut rejected = Vec::new();
    for o in &orders {
        let status = PoStatus::from_str(&o.status)?;
        let po_currency = Currency::from_str(&o.currency)?;
        let reason = if !status.is_open() {
            Some(PoRejection::NotOpen(status))
        } else if Some(o.vendor_id) != vendor_id {
            Some(PoRejection::OtherVendor)
        } else if po_currency != currency {
            Some(PoRejection::CurrencyMismatch(po_currency))
        } else {
            None
        };
        rejected.extend(reason.map(|r| (o.po_number.clone(), r)));
    }
    if !rejected.is_empty() {
        return Ok(Err(GrWrite::OrdersRejected(rejected)));
    }
    let exchange_rate = match currency {
        Currency::Vnd => Decimal::ONE,
        Currency::Usd => orders[0].exchange_rate,
    };

    let lines: Vec<PrefillLine> = sqlx::query_as(
        "SELECT pol.id, po.po_number, pol.line_no, i.item_type, \
         trunc((pol.ordered_qty_base - pol.received_qty) / pol.conversion_factor, 3) AS remaining \
         FROM purchase_order_lines pol \
         JOIN purchase_orders po ON po.id = pol.po_id \
         JOIN items i ON i.id = pol.item_id \
         WHERE pol.po_id = ANY($1) AND pol.received_qty < pol.ordered_qty_base \
         ORDER BY po.po_number, pol.line_no",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let lines: Vec<PrefillLine> = lines
        .into_iter()
        .filter(|l| l.remaining > Decimal::ZERO)
        .collect();
    if lines.is_empty() {
        return Ok(Err(GrWrite::NothingToReceive));
    }

    let bin_type = match operation_mode(conn).await? {
        OperationMode::Basic => BinType::Preservation,
        OperationMode::Gmp => BinType::Temporary,
    };
    let receiving: Vec<(String, Uuid)> = sqlx::query_as(
        "SELECT z.zone_type, sb.id \
         FROM storage_bins sb \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         WHERE z.location_id = $1 AND sb.bin_type = $2 \
           AND sb.is_active AND z.is_active AND lo.is_active \
         ORDER BY z.zone_type, z.code, sb.code",
    )
    .bind(p.location_id)
    .bind(bin_type.as_str())
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut chosen: HashMap<String, Uuid> = HashMap::new();
    for id in &p.receiving_bin_ids {
        let Some((zone, _)) = receiving.iter().find(|(_, b)| b == id) else {
            return Ok(Err(GrWrite::ReceivingBinInvalid));
        };
        if chosen.insert(zone.clone(), *id).is_some() {
            return Ok(Err(GrWrite::ReceivingBinInvalid));
        }
    }
    let mut bins = chosen;
    for (zone, id) in receiving {
        bins.entry(zone).or_insert(id);
    }

    let mut out = Prefilled {
        currency,
        exchange_rate,
        lines: Vec::with_capacity(lines.len()),
        labels: Vec::with_capacity(lines.len()),
    };
    let mut no_bin = Vec::new();
    for l in lines {
        let zone = ItemType::from_str(&l.item_type)?.zone_type();
        match bins.get(zone.as_str()) {
            None => no_bin.push((l.po_number, l.line_no, GrLineRejection::NoReceivingBin)),
            Some(bin) => {
                out.lines.push(NewGrLine {
                    target: GrLineTarget::PoLine(l.id),
                    received_qty: l.remaining,
                    invoice_qty: Some(l.remaining),
                    storage_bin_id: *bin,
                    vendor_lot: None,
                    unit_cost: None,
                    package_count: None,
                    notes: None,
                    delivery_note_no: None,
                    check: ReceiptCheck::default(),
                });
                out.labels.push((l.po_number, l.line_no));
            }
        }
    }
    if !no_bin.is_empty() {
        return Ok(Err(GrWrite::PrefillRejected(no_bin)));
    }
    Ok(Ok(out))
}

#[derive(sqlx::FromRow)]
struct EditLine {
    line_no: i32,
    po_line_id: Option<Uuid>,
    item_id: Uuid,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    received_qty: Decimal,
    storage_bin_id: Uuid,
    vendor_lot_id: Option<Uuid>,
    unit_cost: Decimal,
    package_count: Option<i32>,
    notes: Option<String>,
    invoice_qty: Decimal,
    delivery_note_no: Option<String>,
    check_method: Option<String>,
    check_matched: bool,
    check_notes: Option<String>,
}

#[derive(sqlx::FromRow)]
struct PostLine {
    id: Uuid,
    line_no: i32,
    po_line_id: Option<Uuid>,
    item_id: Uuid,
    storage_bin_id: Uuid,
    vendor_lot_id: Option<Uuid>,
    received_qty_base: Decimal,
    invoice_qty_base: Decimal,
    line_amount: Decimal,
    package_count: Option<i32>,
    check_method: Option<String>,
    check_matched: bool,
    check_notes: Option<String>,
}

async fn apply_to_orders(
    conn: &mut PgConnection,
    gr_id: Uuid,
    po_ids: &[Uuid],
    sign: Decimal,
) -> Result<(), RepoError> {
    if po_ids.is_empty() {
        return Ok(());
    }
    sqlx::query(APPLY_RECEIPT_QTY.as_str())
        .bind(gr_id)
        .bind(sign)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    sqlx::query(SYNC_PO_STATUS)
        .bind(po_ids)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

fn accept_notes(
    mode: OperationMode,
    number: &str,
    line: &PostLine,
    quarantine: bool,
) -> Result<Option<String>, DomainError> {
    let method = line
        .check_method
        .as_deref()
        .map(ReceiptCheckMethod::from_str)
        .transpose()?
        .map_or("chưa ghi cách đối chiếu", ReceiptCheckMethod::label);
    let notes = line.check_notes.as_deref().unwrap_or_default();
    Ok(if !line.check_matched {
        Some(format!(
            "Giữ lại: đối chiếu {method} không khớp ({notes}), phiếu nhập {number}"
        ))
    } else if quarantine {
        None
    } else if mode == OperationMode::Basic {
        Some(format!(
            "Kho tiếp nhận, đối chiếu {method}, phiếu nhập {number}"
        ))
    } else {
        Some(format!("Hàng không cần kiểm nhập, phiếu nhập {number}"))
    })
}

fn change<T>(value: &Option<Option<T>>) -> (bool, Option<&T>) {
    match value {
        Some(v) => (true, v.as_ref()),
        None => (false, None),
    }
}

impl GoodsReceiptRepo for PgGoodsReceiptRepo {
    async fn list(
        &self,
        filter: &GoodsReceiptFilter,
        page: PageRequest,
    ) -> Result<Paged<GoodsReceiptRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM goods_receipts g LEFT JOIN vendors v ON v.id = g.vendor_id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_RECEIPT);
        push_filters(&mut rows, filter);
        rows.push(receipt_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<ReceiptRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(GoodsReceiptRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<GoodsReceiptDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        receipt: NewGoodsReceipt,
        actor: &str,
    ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Some(vendor_id) = receipt.vendor_id {
            match vendor_active(&mut tx, vendor_id).await? {
                None => return Ok(GrWrite::VendorNotFound),
                Some(false) => return Ok(GrWrite::VendorInactive),
                Some(true) => {}
            }
        }

        let (currency, exchange_rate, lines, labels) = match &receipt.prefill {
            Some(_) if !receipt.lines.is_empty() => {
                return Err(RepoError::Unexpected(
                    "điền sẵn từ PO thì không gửi kèm dòng".into(),
                ));
            }
            Some(p) => match prefill(&mut tx, receipt.vendor_id, receipt.currency, p).await? {
                Err(outcome) => return Ok(outcome),
                Ok(f) => (f.currency, Some(f.exchange_rate), f.lines, Some(f.labels)),
            },
            None => {
                let currency = receipt.currency.unwrap_or(Currency::Vnd);
                let rate = receipt
                    .exchange_rate
                    .or((currency == Currency::Vnd).then_some(Decimal::ONE));
                (currency, rate, receipt.lines, None)
            }
        };
        let header = Header {
            source_type: receipt.source_type,
            vendor_id: receipt.vendor_id,
            currency,
        };

        let (mut drafts, mut rejected) = to_drafts(&mut tx, (1..).zip(lines).collect()).await?;
        let scope = Scope {
            gr_id: None,
            exclude_line: None,
            posting: false,
        };
        rejected.extend(vet(&mut tx, header, scope, self.over_receipt_pct, &mut drafts).await?);
        if !rejected.is_empty() {
            rejected.sort_by_key(|(no, _)| *no);
            return Ok(match labels {
                None => GrWrite::LinesRejected(rejected),
                Some(labels) => GrWrite::PrefillRejected(
                    rejected
                        .into_iter()
                        .map(|(no, r)| {
                            let (po, line) = labels[(no - 1) as usize].clone();
                            (po, line, r)
                        })
                        .collect(),
                ),
            });
        }
        let exchange_rate = match exchange_rate {
            Some(rate) => Some(rate),
            None => order_rate(&mut tx, &drafts).await?,
        };
        let Some(exchange_rate) = exchange_rate else {
            return Ok(GrWrite::ExchangeRateRequired);
        };

        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO goods_receipts (gr_number, source_type, vendor_id, seller_name, \
             invoice_no, invoice_date, delivery_note_no, received_at, received_by, currency, \
             exchange_rate, extra_cost, extra_cost_notes, notes) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, COALESCE($8, now()), $9, $10, $11, $12, $13, $14) \
             RETURNING id",
        )
        .bind(&number)
        .bind(receipt.source_type.as_str())
        .bind(receipt.vendor_id)
        .bind(receipt.seller_name.as_deref())
        .bind(receipt.invoice_no.as_deref())
        .bind(receipt.invoice_date)
        .bind(receipt.delivery_note_no.as_deref())
        .bind(receipt.received_at)
        .bind(receipt.received_by)
        .bind(currency.as_str())
        .bind(exchange_rate)
        .bind(receipt.extra_cost)
        .bind(receipt.extra_cost_notes.as_deref())
        .bind(receipt.notes.as_deref())
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        for d in &mut drafts {
            if d.delivery_note_no.is_none() {
                d.delivery_note_no.clone_from(&receipt.delivery_note_no);
            }
            insert_draft(&mut tx, id, d).await?;
        }
        commit_detail(tx, id).await
    }

    async fn update(
        &self,
        id: Uuid,
        patch: GoodsReceiptPatch,
        actor: &str,
    ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_receipt(&mut tx, id).await? else {
            return Ok(GrWrite::NotFound);
        };
        let allowed = match locked.status {
            StockDocStatus::Draft => true,
            StockDocStatus::Posted => !patch.touches_draft_only_fields(),
            StockDocStatus::Cancelled => false,
        };
        if !allowed {
            return Ok(GrWrite::WrongStatus(locked.status));
        }
        if let Some(rate) = patch.exchange_rate
            && locked.ctx.source_type == GrSourceType::PurchaseOrder
            && rate != locked.exchange_rate
        {
            return Ok(GrWrite::RateFromOrders);
        }
        if let Some(currency) = patch.currency
            && currency != locked.ctx.currency
        {
            let has_lines: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM goods_receipt_lines WHERE gr_id = $1)",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
            if has_lines {
                return Ok(GrWrite::CurrencyLocked);
            }
        }
        let (seller_set, seller) = change(&patch.seller_name);
        let (invoice_set, invoice) = change(&patch.invoice_no);
        let (date_set, date) = change(&patch.invoice_date);
        let (note_no_set, note_no) = change(&patch.delivery_note_no);
        let (extra_notes_set, extra_notes) = change(&patch.extra_cost_notes);
        let (notes_set, notes) = change(&patch.notes);
        sqlx::query(UPDATE_RECEIPT)
            .bind(id)
            .bind(seller_set)
            .bind(seller)
            .bind(invoice_set)
            .bind(invoice)
            .bind(date_set)
            .bind(date)
            .bind(note_no_set)
            .bind(note_no)
            .bind(patch.received_at)
            .bind(patch.currency.map(Currency::as_str))
            .bind(patch.exchange_rate)
            .bind(patch.extra_cost)
            .bind(extra_notes_set)
            .bind(extra_notes)
            .bind(notes_set)
            .bind(notes)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query(SYNC_LINE_RATE)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if note_no_set {
            sqlx::query("UPDATE goods_receipt_lines SET delivery_note_no = $2 WHERE gr_id = $1")
                .bind(id)
                .bind(note_no)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        commit_detail(tx, id).await
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<GrWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_receipt(&mut tx, id).await? else {
            return Ok(GrWrite::NotFound);
        };
        if locked.status != StockDocStatus::Draft {
            return Ok(GrWrite::WrongStatus(locked.status));
        }
        for sql in [
            "DELETE FROM goods_receipt_lines WHERE gr_id = $1",
            "DELETE FROM goods_receipts WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        retire_document_files(&mut tx, locked.invoice_file_id.as_slice()).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(GrWrite::Done(()))
    }

    async fn add_line(
        &self,
        gr_id: Uuid,
        line: NewGrLine,
        actor: &str,
    ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_receipt(&mut tx, gr_id).await? else {
            return Ok(GrWrite::NotFound);
        };
        if locked.status != StockDocStatus::Draft {
            return Ok(GrWrite::WrongStatus(locked.status));
        }
        let line_no: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(line_no), 0) + 1 FROM goods_receipt_lines WHERE gr_id = $1",
        )
        .bind(gr_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let (mut drafts, rejected) = to_drafts(&mut tx, vec![(line_no, line)]).await?;
        if !rejected.is_empty() {
            return Ok(GrWrite::LinesRejected(rejected));
        }
        let scope = Scope {
            gr_id: Some(gr_id),
            exclude_line: None,
            posting: false,
        };
        let rejected = vet(
            &mut tx,
            locked.ctx,
            scope,
            self.over_receipt_pct,
            &mut drafts,
        )
        .await?;
        if !rejected.is_empty() {
            return Ok(GrWrite::LinesRejected(rejected));
        }
        insert_draft(&mut tx, gr_id, &drafts[0]).await?;
        commit_detail(tx, gr_id).await
    }

    async fn update_line(
        &self,
        gr_id: Uuid,
        line_id: Uuid,
        patch: GrLinePatch,
        actor: &str,
    ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_receipt(&mut tx, gr_id).await? else {
            return Ok(GrWrite::NotFound);
        };
        if locked.status != StockDocStatus::Draft {
            return Ok(GrWrite::WrongStatus(locked.status));
        }
        let current: Option<EditLine> = sqlx::query_as(
            "SELECT line_no, po_line_id, item_id, uom_id, uom_code, uom_name, conversion_factor, \
             received_qty, storage_bin_id, vendor_lot_id, unit_cost, package_count, notes, \
             invoice_qty, delivery_note_no, check_method, check_matched, check_notes \
             FROM goods_receipt_lines WHERE id = $2 AND gr_id = $1",
        )
        .bind(gr_id)
        .bind(line_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some(line) = current else {
            return Ok(GrWrite::LineNotFound);
        };
        let new_uom = patch.uom_id.filter(|u| *u != line.uom_id);
        if new_uom.is_some() && line.po_line_id.is_some() {
            return Ok(GrWrite::LinesRejected(vec![(
                line.line_no,
                GrLineRejection::UomFixedByPo,
            )]));
        }
        let mut drafts = [Draft {
            line_no: line.line_no,
            po_line_id: line.po_line_id,
            item_id: line.item_id,
            uom_id: new_uom.unwrap_or(line.uom_id),
            unit: new_uom.is_none().then_some(ResolvedUnit {
                uom_code: line.uom_code,
                uom_name: line.uom_name,
                factor: line.conversion_factor,
            }),
            received_qty: patch.received_qty.unwrap_or(line.received_qty),
            invoice_qty: patch.invoice_qty.unwrap_or(line.invoice_qty),
            bin_id: patch.storage_bin_id.unwrap_or(line.storage_bin_id),
            vendor_lot: match patch.vendor_lot {
                Some(v) => v,
                None => line.vendor_lot_id.map(VendorLotInput::Existing),
            },
            unit_cost: patch.unit_cost.unwrap_or(line.unit_cost),
            package_count: patch.package_count.unwrap_or(line.package_count),
            notes: patch.notes.unwrap_or(line.notes),
            delivery_note_no: patch.delivery_note_no.unwrap_or(line.delivery_note_no),
            check: match patch.check {
                Some(c) => c,
                None => receipt_check(line.check_method, line.check_matched, line.check_notes)?,
            },
        }];
        let scope = Scope {
            gr_id: Some(gr_id),
            exclude_line: Some(line_id),
            posting: false,
        };
        let rejected = vet(
            &mut tx,
            locked.ctx,
            scope,
            self.over_receipt_pct,
            &mut drafts,
        )
        .await?;
        if !rejected.is_empty() {
            return Ok(GrWrite::LinesRejected(rejected));
        }
        let d = &drafts[0];
        let unit = d
            .unit
            .as_ref()
            .ok_or_else(|| RepoError::Unexpected("dòng chưa có đơn vị".into()))?;
        sqlx::query(UPDATE_LINE)
            .bind(gr_id)
            .bind(line_id)
            .bind(d.uom_id)
            .bind(&unit.uom_code)
            .bind(&unit.uom_name)
            .bind(unit.factor)
            .bind(d.received_qty)
            .bind(d.bin_id)
            .bind(vendor_lot_id(d))
            .bind(d.unit_cost)
            .bind(d.package_count)
            .bind(d.notes.as_deref())
            .bind(d.invoice_qty)
            .bind(d.delivery_note_no.as_deref())
            .bind(d.check.method.map(ReceiptCheckMethod::as_str))
            .bind(d.check.matched)
            .bind(d.check.notes.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        commit_detail(tx, gr_id).await
    }

    async fn delete_line(
        &self,
        gr_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> Result<GrWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_receipt(&mut tx, gr_id).await? else {
            return Ok(GrWrite::NotFound);
        };
        if locked.status != StockDocStatus::Draft {
            return Ok(GrWrite::WrongStatus(locked.status));
        }
        let deleted = sqlx::query("DELETE FROM goods_receipt_lines WHERE id = $2 AND gr_id = $1")
            .bind(gr_id)
            .bind(line_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
        if deleted == 0 {
            return Ok(GrWrite::LineNotFound);
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(GrWrite::Done(()))
    }

    async fn reorder_lines(
        &self,
        gr_id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_receipt(&mut tx, gr_id).await? else {
            return Ok(GrWrite::NotFound);
        };
        if locked.status != StockDocStatus::Draft {
            return Ok(GrWrite::WrongStatus(locked.status));
        }
        let table = LineTable {
            table: "goods_receipt_lines",
            parent: "gr_id",
        };
        if !apply_order(&mut tx, table, gr_id, &line_ids).await? {
            return Ok(GrWrite::LinesChanged);
        }

        commit_detail(tx, gr_id).await
    }

    async fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_receipt(&mut tx, id).await? else {
            return Ok(GrWrite::NotFound);
        };
        if locked.status != StockDocStatus::Draft {
            return Ok(GrWrite::WrongStatus(locked.status));
        }
        let lines: Vec<PostLine> = sqlx::query_as(
            "SELECT id, line_no, po_line_id, item_id, storage_bin_id, vendor_lot_id, \
             received_qty_base, invoice_qty_base, line_amount, package_count, \
             check_method, check_matched, check_notes \
             FROM goods_receipt_lines \
             WHERE gr_id = $1 ORDER BY line_no",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if lines.is_empty() {
            return Ok(GrWrite::NoLines);
        }
        if locked.ctx.source_type == GrSourceType::Direct && !locked.has_invoice {
            return Ok(GrWrite::InvoiceRequired);
        }

        let inputs: Vec<LineInput> = lines
            .iter()
            .map(|l| LineInput {
                line_no: l.line_no,
                item_id: l.item_id,
                bin_id: l.storage_bin_id,
                vendor_lot_id: l.vendor_lot_id,
                po_line_id: l.po_line_id,
                qty_base: l.invoice_qty_base,
                checked: l.check_method.is_some(),
                matched: l.check_matched,
            })
            .collect();
        let scope = Scope {
            gr_id: None,
            exclude_line: None,
            posting: true,
        };
        let checks =
            check_lines(&mut tx, locked.ctx, scope, self.over_receipt_pct, &inputs).await?;
        let mut packages: HashMap<Uuid, Vec<Decimal>> = HashMap::new();
        let mut rejected = checks.rejected;
        for line in &lines {
            let Some(count) = line.package_count else {
                continue;
            };
            match split_packages(line.received_qty_base, count.max(0) as u32) {
                Some(parts) => {
                    packages.insert(line.id, parts);
                }
                None if !rejected.iter().any(|(no, _)| *no == line.line_no) => {
                    rejected.push((line.line_no, GrLineRejection::PackageCountTooHigh));
                }
                None => {}
            }
        }
        if !rejected.is_empty() {
            rejected.sort_by_key(|(no, _)| *no);
            return Ok(GrWrite::LinesRejected(rejected));
        }

        let allocated = allocate_extra_cost(
            locked.extra_cost,
            &lines
                .iter()
                .map(|l| (l.line_amount, l.received_qty_base))
                .collect::<Vec<_>>(),
        );
        let line_ids: Vec<Uuid> = lines.iter().map(|l| l.id).collect();
        let costs: HashMap<Uuid, Decimal> = sqlx::query_as(
            "UPDATE goods_receipt_lines gl SET allocated_cost = t.allocated \
             FROM UNNEST($1::UUID[], $2::NUMERIC[]) AS t (id, allocated) WHERE gl.id = t.id \
             RETURNING gl.id, \
             round((gl.line_amount + gl.allocated_cost) * gl.exchange_rate / gl.received_qty_base, 6)",
        )
        .bind(&line_ids)
        .bind(&allocated)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?
        .into_iter()
        .collect();

        let created_note = format!("Phiếu nhập {}", locked.number);
        let mut moves = Vec::with_capacity(lines.len());
        let mut lot_ids = Vec::with_capacity(lines.len());
        let mut qc_pending = false;
        for line in &lines {
            let hold = checks
                .quarantine
                .get(&line.line_no)
                .copied()
                .unwrap_or(true);
            let status = receipt_lot_status(hold);
            let qc_notes = accept_notes(checks.mode, &locked.number, line, hold)?;
            qc_pending |= status == LotStatus::Quarantine;
            let unit_cost_vnd = costs
                .get(&line.id)
                .copied()
                .ok_or_else(|| RepoError::Unexpected("thiếu giá vốn của dòng".into()))?;
            let (lot_id, _) = create_lot(
                &mut tx,
                &NewLot {
                    item_id: line.item_id,
                    lot_code: None,
                    vendor_lot_id: line.vendor_lot_id,
                    status,
                    unit_cost_vnd,
                    received_at: locked.received_at,
                    qc_by: user_id,
                    qc_notes: qc_notes.as_deref(),
                    created_note: &created_note,
                    mfg_date: None,
                    expiry_date: None,
                    production_order_id: None,
                },
            )
            .await?;
            if let Some(parts) = packages.get(&line.id) {
                create_packages(&mut tx, lot_id, Some((SOURCE, line.id)), parts, user_id).await?;
            }
            lot_ids.push(lot_id);
            moves.push(NewMovement {
                movement_type: MovementType::Receipt,
                lot_id,
                bin_id: line.storage_bin_id,
                qty_base: line.received_qty_base,
                source_line_id: line.id,
            });
        }
        sqlx::query(
            "UPDATE goods_receipt_lines gl SET lot_id = t.lot_id \
             FROM UNNEST($1::UUID[], $2::UUID[]) AS t (id, lot_id) WHERE gl.id = t.id",
        )
        .bind(&line_ids)
        .bind(&lot_ids)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        post_movements(&mut tx, SOURCE, locked.received_at, user_id, &moves).await?;
        apply_to_orders(&mut tx, id, &checks.po_ids, Decimal::ONE).await?;
        sqlx::query(
            "UPDATE goods_receipts SET status = 'POSTED', posted_by = $2, posted_at = now() \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if qc_pending {
            notification::enqueue(
                &mut tx,
                &CreateNotificationJob::new(
                    NotificationType::LotQcPending,
                    NotificationEntity::GoodsReceipt,
                    id,
                    Some(user_id),
                ),
            )
            .await?;
        }
        commit_detail(tx, id).await
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_receipt(&mut tx, id).await? else {
            return Ok(GrWrite::NotFound);
        };
        if locked.status != StockDocStatus::Posted {
            return Ok(GrWrite::WrongStatus(locked.status));
        }
        let invoiced: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT inv.invoice_number FROM vendor_invoices inv \
             JOIN vendor_invoice_lines il ON il.invoice_id = inv.id \
             JOIN goods_receipt_lines gl ON gl.id = il.gr_line_id \
             WHERE gl.gr_id = $1 AND inv.status IN ('PENDING_APPROVAL', 'POSTED') \
             ORDER BY 1",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if !invoiced.is_empty() {
            return Ok(GrWrite::Invoiced(invoiced));
        }
        let po_line_ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT po_line_id FROM goods_receipt_lines \
             WHERE gr_id = $1 AND po_line_id IS NOT NULL",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let pols = po_lines(&mut tx, &po_line_ids, true).await?;
        let mut po_ids: Vec<Uuid> = pols.values().map(|p| p.po_id).collect();
        po_ids.sort_unstable();
        po_ids.dedup();

        let notes = format!("Huỷ phiếu {}", locked.number);
        match reverse_source(&mut tx, SOURCE, id, user_id, &notes).await? {
            Reversal::Done(_) => {}
            Reversal::BinsCounting(bins) => return Ok(GrWrite::BinsCounting(bins)),
            Reversal::Shortfall(short) => return Ok(GrWrite::Shortfall(short)),
        }
        apply_to_orders(&mut tx, id, &po_ids, Decimal::NEGATIVE_ONE).await?;
        void_packages(&mut tx, SOURCE, id, user_id, &notes).await?;
        sqlx::query(
            "UPDATE goods_receipts SET status = 'CANCELLED', cancelled_by = $2, \
             cancelled_at = now(), cancel_reason = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        notification::enqueue_recall(&mut tx, NotificationEntity::GoodsReceipt, id).await?;
        commit_detail(tx, id).await
    }

    async fn attach_invoice_file(
        &self,
        id: Uuid,
        file: NewCoaFile,
        uploader: Uuid,
    ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, &uploader.to_string())
            .await
            .map_err(map_sqlx_error)?;
        let Some(locked) = lock_receipt(&mut tx, id).await? else {
            return Ok(GrWrite::NotFound);
        };
        if locked.status == StockDocStatus::Cancelled {
            return Ok(GrWrite::WrongStatus(locked.status));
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
        sqlx::query("UPDATE goods_receipts SET invoice_file_id = $2 WHERE id = $1")
            .bind(id)
            .bind(file.file_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        retire_document_files(&mut tx, locked.invoice_file_id.as_slice()).await?;
        commit_detail(tx, id).await
    }

    async fn remove_invoice_file(
        &self,
        id: Uuid,
        actor: &str,
    ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_receipt(&mut tx, id).await? else {
            return Ok(GrWrite::NotFound);
        };
        if locked.status == StockDocStatus::Cancelled {
            return Ok(GrWrite::WrongStatus(locked.status));
        }
        let Some(old) = locked.invoice_file_id else {
            return Ok(GrWrite::NoInvoiceFile);
        };
        sqlx::query("UPDATE goods_receipts SET invoice_file_id = NULL WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        retire_document_files(&mut tx, &[old]).await?;
        commit_detail(tx, id).await
    }
}
