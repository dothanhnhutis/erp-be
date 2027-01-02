use std::{collections::HashMap, str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        delivery::{DeliveryBrief, DeliveryStatus},
        item::ItemRef,
        production::{ProductionOrderRef, ProductionOrderStatus, ProductionType},
        purchase_order::UserRef,
        sales_order::SoStatus,
        stock::{LotStatus, LotSummary, StockDocStatus},
        stock_issue::{
            ExpiredUse, IssueType, LineSubstitute, PickPlan, PickedLot, PieceQty, StockIssueDetail,
            StockIssueLineRecord, StockIssueRecord, plan_pick,
        },
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        stock_issue::{
            IssueLinePatch, IssueLineRejection, IssueWrite, NewIssueLine, NewStockIssue,
            NewSubstitute, PickOutcome, StockIssueFilter, StockIssuePatch, StockIssueRepo,
            StockIssueSort,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, FixedOffset, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{
    BIN_COLUMNS, BinCols, ITEM_COLUMNS, ItemCols, LOT_SUMMARY_COLUMNS, LotSummaryCols, fetch_bins,
    ledger::{
        NewMovement, Reversal, Source, check_shortfalls, consume_reservations, lock_balances,
        lock_bins, post_movements, reverse_source,
    },
    user_ref, vendor_ref,
    weighing::{
        WeighedLine, apply_weight, cancel_weighed_draft, has_weighed_lines, issue_keys,
        sync_weighed_holds,
    },
};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::line_order::{LineTable, apply_order},
    repositories::{
        catalog::{
            count,
            item::{ResolvedUnit, UnitRejection, resolve_unit},
        },
        operation_mode::operation_mode,
        sales::{
            CustomerCols,
            sales_order::{add_delivered, customer_active, lock_order, share_order},
            sales_order_ref,
        },
    },
};

pub(super) const DOC_TYPE: &str = "GI";
pub(super) const SOURCE: Source = Source::IssueLine;

#[derive(Clone)]
pub struct PgStockIssueRepo {
    pool: PgPool,
}

impl PgStockIssueRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const SELECT_ISSUE: &str = "SELECT gi.id, gi.issue_number, gi.issue_type, \
     po.id AS order_id, po.order_number, po.batch_no, gi.counterparty, gi.issued_at, gi.reason, gi.notes, gi.status, gi.posted_at, \
     gi.cancelled_at, gi.cancel_reason, gi.weighing_closed_at, gi.created_at, gi.updated_at, \
     (SELECT count(*) FROM stock_issue_lines x WHERE x.issue_id = gi.id) AS line_count, \
     v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name, \
     v.is_active AS vendor_is_active, \
     c.id AS customer_id, c.code AS customer_code, c.name AS customer_name, \
     c.is_active AS customer_is_active, so.id AS so_id, so.so_number, gi.ship_address, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     pu.id AS posted_by_id, pu.username AS posted_by_username, pu.email AS posted_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email, dc.status AS delivery_status, \
     dc.receiver_name AS delivery_receiver_name, dc.confirmed_at AS delivery_confirmed_at \
     FROM stock_issues gi \
     JOIN users cu ON cu.id = gi.created_by \
     LEFT JOIN vendors v ON v.id = gi.vendor_id \
     LEFT JOIN customers c ON c.id = gi.customer_id \
     LEFT JOIN sales_orders so ON so.id = gi.sales_order_id \
     LEFT JOIN production_orders po ON po.id = gi.production_order_id \
     LEFT JOIN users pu ON pu.id = gi.posted_by \
     LEFT JOIN users xu ON xu.id = gi.cancelled_by \
     LEFT JOIN delivery_confirmations dc ON dc.issue_id = gi.id";

pub(super) static LINES_FROM: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT gil.id, gi.issue_number, gi.status AS issue_status, gil.issue_id, gil.line_no, gil.uom_id, gil.uom_code, gil.uom_name, \
         gil.conversion_factor, gil.qty, gil.qty_base, gil.planned_qty, gil.notes, \
         gil.created_at, gil.updated_at, gil.production_order_material_id AS material_id, \
         gil.sales_order_line_id, \
         gil.verified_at, vu.id AS verified_by_id, vu.username AS verified_by_username, \
         vu.email AS verified_by_email, gil.weighed_at, wu.id AS weighed_by_id, \
         wu.username AS weighed_by_username, wu.email AS weighed_by_email, \
         gil.expired_use_reason, gil.expired_use_expiry, gil.expired_use_at, \
         xu.id AS expired_use_by_id, xu.username AS expired_use_by_username, \
         xu.email AS expired_use_by_email, \
         COALESCE(l.status = 'RETEST' OR (l.status = 'RELEASED' \
             AND LEAST(COALESCE(l.expiry_date, vl.expiry_date), l.retest_date) \
                 <= (gi.issued_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE), FALSE) \
             AS needs_expired_use, \
         gil.substitute_reason, gil.substitute_for_qty, gil.substitute_at, \
         su.id AS substitute_by_id, su.username AS substitute_by_username, \
         su.email AS substitute_by_email, mi.code AS substitute_item_code, \
         mi.display_name AS substitute_item_name, mbu.code AS substitute_uom_code, \
         {LOT_SUMMARY_COLUMNS}, {ITEM_COLUMNS}, {BIN_COLUMNS} \
         FROM stock_issue_lines gil \
         JOIN stock_issues gi ON gi.id = gil.issue_id \
         LEFT JOIN users vu ON vu.id = gil.verified_by \
         LEFT JOIN users wu ON wu.id = gil.weighed_by \
         LEFT JOIN users xu ON xu.id = gil.expired_use_by \
         LEFT JOIN users su ON su.id = gil.substitute_by \
         LEFT JOIN production_order_materials pm ON pm.id = gil.production_order_material_id \
         LEFT JOIN items mi ON mi.id = pm.item_id \
         LEFT JOIN uoms mbu ON mbu.id = mi.base_uom_id \
         JOIN lots l ON l.id = gil.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN items i ON i.id = gil.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         JOIN storage_bins sb ON sb.id = gil.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id"
    )
});

static SELECT_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{} WHERE gil.issue_id = $1 ORDER BY gil.line_no",
        LINES_FROM.as_str()
    )
});

const INSERT_LINE: &str = r#"
    INSERT INTO stock_issue_lines
        (issue_id, line_no, item_id, lot_id, storage_bin_id, uom_id, uom_code, uom_name,
         conversion_factor, qty, notes, production_order_material_id, planned_qty,
         sales_order_line_id, substitute_reason, substitute_for_qty)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $10, $13, $14, $15)
"#;

const UPDATE_LINE: &str = r#"
    UPDATE stock_issue_lines
    SET verified_by = CASE WHEN $3::UUID IS NULL AND $7::NUMERIC IS NULL THEN verified_by END,
        verified_at = CASE WHEN $3::UUID IS NULL AND $7::NUMERIC IS NULL THEN verified_at END,
        weighed_by = CASE WHEN $3::UUID IS NULL AND $7::NUMERIC IS NULL THEN weighed_by END,
        weighed_at = CASE WHEN $3::UUID IS NULL AND $7::NUMERIC IS NULL THEN weighed_at END,
        expired_use_reason = CASE WHEN $3::UUID IS NULL AND $7::NUMERIC IS NULL
                                  THEN expired_use_reason END,
        expired_use_expiry = CASE WHEN $3::UUID IS NULL AND $7::NUMERIC IS NULL
                                  THEN expired_use_expiry END,
        expired_use_by = CASE WHEN $3::UUID IS NULL AND $7::NUMERIC IS NULL THEN expired_use_by END,
        expired_use_at = CASE WHEN $3::UUID IS NULL AND $7::NUMERIC IS NULL THEN expired_use_at END,
        substitute_by = CASE WHEN $3::UUID IS NULL AND $7::NUMERIC IS NULL
                                  AND $10::NUMERIC IS NULL AND $11::VARCHAR IS NULL
                             THEN substitute_by END,
        substitute_at = CASE WHEN $3::UUID IS NULL AND $7::NUMERIC IS NULL
                                  AND $10::NUMERIC IS NULL AND $11::VARCHAR IS NULL
                             THEN substitute_at END,
        substitute_reason = COALESCE($11::VARCHAR, substitute_reason),
        substitute_for_qty = COALESCE(
            $10::NUMERIC,
            CASE WHEN substitute_for_qty IS NOT NULL THEN GREATEST(
                round(substitute_for_qty * COALESCE($7::NUMERIC, planned_qty)
                      * COALESCE($6::NUMERIC, conversion_factor)
                      / (planned_qty * conversion_factor), 6),
                0.000001) END),
        uom_id = COALESCE($3::UUID, uom_id),
        uom_code = COALESCE($4::VARCHAR, uom_code),
        uom_name = COALESCE($5::VARCHAR, uom_name),
        conversion_factor = COALESCE($6::NUMERIC, conversion_factor),
        planned_qty = COALESCE($7::NUMERIC, planned_qty),
        qty = CASE WHEN $3::UUID IS NULL AND $7::NUMERIC IS NULL THEN qty
                   ELSE COALESCE($7::NUMERIC, planned_qty) END,
        notes = CASE WHEN $8::BOOLEAN THEN $9::TEXT ELSE notes END
    WHERE id = $2 AND issue_id = $1
"#;

const SELECT_LOTS: &str = "SELECT l.id, l.item_id, l.status, l.received_at, \
     COALESCE(COALESCE(l.expiry_date, vl.expiry_date) <= $2::DATE, FALSE) AS expired, \
     COALESCE(l.status = 'RELEASED' AND l.retest_date <= $2::DATE, FALSE) AS retest_due, \
     $3::BOOLEAN AND lot_sale_blocked(l.id) AS sale_blocked \
     FROM lots l LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id WHERE l.id = ANY($1)";
static SELECT_LOTS_LOCKED: LazyLock<String> =
    LazyLock::new(|| format!("{SELECT_LOTS} ORDER BY l.id FOR SHARE OF l"));

const SELECT_CANDIDATES: &str = r#"
    SELECT sbal.lot_id, sbal.storage_bin_id,
           sbal.qty_base - sbal.reserved_qty_base + COALESCE(own.qty_base, 0)
               - COALESCE(held.qty_base, 0) AS available
    FROM stock_balances sbal
    LEFT JOIN stock_reservations own
           ON own.production_order_id = $10 AND own.status = 'ACTIVE'
          AND own.lot_id = sbal.lot_id AND own.storage_bin_id = sbal.storage_bin_id
    LEFT JOIN LATERAL (
        SELECT sum(x.qty_base) AS qty_base
        FROM stock_issue_lines x
        JOIN stock_issues g ON g.id = x.issue_id
        WHERE g.production_order_id = $10 AND g.status = 'DRAFT'
          AND g.id IS DISTINCT FROM $13 AND x.weighed_at IS NOT NULL
          AND x.lot_id = sbal.lot_id AND x.storage_bin_id = sbal.storage_bin_id
    ) held ON TRUE
    JOIN lots l ON l.id = sbal.lot_id
    LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id
    JOIN storage_bins sb ON sb.id = sbal.storage_bin_id
    JOIN warehouse_zones z ON z.id = sb.zone_id
    JOIN locations lo ON lo.id = z.location_id
    WHERE sbal.item_id = $1
      AND sbal.qty_base - sbal.reserved_qty_base + COALESCE(own.qty_base, 0)
          - COALESCE(held.qty_base, 0) > 0
      AND ($2::UUID IS NULL OR sbal.lot_id = $2)
      AND ($3::UUID IS NULL OR sbal.storage_bin_id = $3)
      AND ($4::UUID IS NULL OR z.location_id = $4)
      AND l.status = ANY($5::VARCHAR[])
      AND ($6::VARCHAR IS NULL OR sb.bin_type = $6)
      AND NOT ($7 AND COALESCE(COALESCE(l.expiry_date, vl.expiry_date) <= $8::DATE, FALSE))
      AND NOT ($11 AND COALESCE(l.status = 'RELEASED' AND l.retest_date <= $8::DATE, FALSE))
      AND NOT ($12 AND lot_sale_blocked(l.id))
      AND l.received_at <= $9
      AND NOT EXISTS (SELECT 1 FROM stock_counts sc
                      WHERE sc.status = 'COUNTING' AND sc.location_id = z.location_id
                        AND (sc.zone_id IS NULL OR sc.zone_id = z.id)
                        AND (sc.storage_bin_id IS NULL OR sc.storage_bin_id = sb.id))
    ORDER BY own.id IS NULL, COALESCE(l.expiry_date, vl.expiry_date) NULLS LAST, l.received_at,
             l.lot_code, lo.code, z.code, sb.code
"#;

static SELECT_ITEM: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT {ITEM_COLUMNS}, i.is_lot_managed, i.base_uom_id \
         FROM items i JOIN uoms bu ON bu.id = i.base_uom_id WHERE i.id = $1"
    )
});

static SELECT_LOT_SUMMARIES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT {LOT_SUMMARY_COLUMNS} FROM lots l \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id WHERE l.id = ANY($1)"
    )
});

#[derive(sqlx::FromRow)]
struct IssueRow {
    id: Uuid,
    issue_number: String,
    issue_type: String,
    order_id: Option<Uuid>,
    order_number: Option<String>,
    batch_no: Option<String>,
    counterparty: Option<String>,
    issued_at: DateTime<Utc>,
    reason: Option<String>,
    notes: Option<String>,
    status: String,
    posted_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    weighing_closed_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    line_count: i64,
    vendor_id: Option<Uuid>,
    vendor_code: Option<String>,
    vendor_name: Option<String>,
    vendor_is_active: Option<bool>,
    #[sqlx(flatten)]
    customer: CustomerCols,
    so_id: Option<Uuid>,
    so_number: Option<String>,
    ship_address: Option<String>,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    posted_by_id: Option<Uuid>,
    posted_by_username: Option<String>,
    posted_by_email: Option<String>,
    cancelled_by_id: Option<Uuid>,
    cancelled_by_username: Option<String>,
    cancelled_by_email: Option<String>,
    delivery_status: Option<String>,
    delivery_receiver_name: Option<String>,
    delivery_confirmed_at: Option<DateTime<Utc>>,
}

impl TryFrom<IssueRow> for StockIssueRecord {
    type Error = DomainError;
    fn try_from(r: IssueRow) -> Result<Self, Self::Error> {
        Ok(StockIssueRecord {
            id: r.id,
            issue_number: r.issue_number,
            issue_type: IssueType::from_str(&r.issue_type)?,
            production_order: match (r.order_id, r.order_number, r.batch_no) {
                (Some(id), Some(order_number), Some(batch_no)) => Some(ProductionOrderRef {
                    id,
                    order_number,
                    batch_no,
                }),
                _ => None,
            },
            vendor: vendor_ref(
                r.vendor_id,
                r.vendor_code,
                r.vendor_name,
                r.vendor_is_active,
            ),
            customer: r.customer.into_ref(),
            sales_order: sales_order_ref(r.so_id, r.so_number),
            ship_address: r.ship_address,
            counterparty: r.counterparty,
            issued_at: r.issued_at,
            reason: r.reason,
            notes: r.notes,
            status: StockDocStatus::from_str(&r.status)?,
            line_count: count(r.line_count),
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
            weighing_closed_at: r.weighing_closed_at,
            delivery: r
                .delivery_status
                .map(|s| -> Result<DeliveryBrief, DomainError> {
                    Ok(DeliveryBrief {
                        status: DeliveryStatus::from_str(&s)?,
                        receiver_name: r.delivery_receiver_name,
                        confirmed_at: r.delivery_confirmed_at,
                    })
                })
                .transpose()?,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct LineRow {
    id: Uuid,
    issue_id: Uuid,
    line_no: i32,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    qty: Decimal,
    qty_base: Decimal,
    planned_qty: Decimal,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    material_id: Option<Uuid>,
    sales_order_line_id: Option<Uuid>,
    verified_at: Option<DateTime<Utc>>,
    verified_by_id: Option<Uuid>,
    verified_by_username: Option<String>,
    verified_by_email: Option<String>,
    weighed_at: Option<DateTime<Utc>>,
    weighed_by_id: Option<Uuid>,
    weighed_by_username: Option<String>,
    weighed_by_email: Option<String>,
    expired_use_reason: Option<String>,
    expired_use_expiry: Option<NaiveDate>,
    expired_use_at: Option<DateTime<Utc>>,
    expired_use_by_id: Option<Uuid>,
    expired_use_by_username: Option<String>,
    expired_use_by_email: Option<String>,
    needs_expired_use: bool,
    substitute_reason: Option<String>,
    substitute_for_qty: Option<Decimal>,
    substitute_at: Option<DateTime<Utc>>,
    substitute_by_id: Option<Uuid>,
    substitute_by_username: Option<String>,
    substitute_by_email: Option<String>,
    substitute_item_code: Option<String>,
    substitute_item_name: Option<String>,
    substitute_uom_code: Option<String>,
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    item: ItemCols,
    #[sqlx(flatten)]
    bin: BinCols,
}

impl TryFrom<LineRow> for StockIssueLineRecord {
    type Error = DomainError;
    fn try_from(r: LineRow) -> Result<Self, Self::Error> {
        let expired_use_by = user_ref(
            r.expired_use_by_id,
            r.expired_use_by_username,
            r.expired_use_by_email,
        );
        Ok(StockIssueLineRecord {
            id: r.id,
            issue_id: r.issue_id,
            line_no: r.line_no,
            item: r.item.try_into()?,
            lot: r.lot.try_into()?,
            bin: r.bin.try_into()?,
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor,
            qty: r.qty,
            qty_base: r.qty_base,
            planned_qty: r.planned_qty,
            material_id: r.material_id,
            sales_order_line_id: r.sales_order_line_id,
            weighed_by: user_ref(r.weighed_by_id, r.weighed_by_username, r.weighed_by_email),
            weighed_at: r.weighed_at,
            verified_by: user_ref(
                r.verified_by_id,
                r.verified_by_username,
                r.verified_by_email,
            ),
            verified_at: r.verified_at,
            expired_use: match (r.expired_use_reason, expired_use_by, r.expired_use_at) {
                (Some(reason), Some(allowed_by), Some(allowed_at)) => Some(ExpiredUse {
                    reason,
                    expiry_date: r.expired_use_expiry,
                    allowed_by,
                    allowed_at,
                }),
                _ => None,
            },
            needs_expired_use: r.needs_expired_use,
            substitute: match (r.substitute_reason, r.substitute_for_qty) {
                (Some(reason), Some(for_qty_base)) => Some(LineSubstitute {
                    for_item_code: r.substitute_item_code.unwrap_or_default(),
                    for_item_name: r.substitute_item_name.unwrap_or_default(),
                    for_uom_code: r.substitute_uom_code.unwrap_or_default(),
                    for_qty_base,
                    reason,
                    allowed_by: user_ref(
                        r.substitute_by_id,
                        r.substitute_by_username,
                        r.substitute_by_email,
                    ),
                    allowed_at: r.substitute_at,
                }),
                _ => None,
            },
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &StockIssueFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &[
                "gi.issue_number",
                "po.order_number",
                "po.batch_no",
                "gi.counterparty",
                "c.code",
                "c.name",
                "so.so_number",
                "gi.reason",
                "gi.notes",
            ],
            q,
        );
    }
    if let Some(status) = f.status {
        cond.next(qb)
            .push("gi.status = ")
            .push_bind(status.as_str());
    }
    if let Some(t) = f.issue_type {
        cond.next(qb).push("gi.issue_type = ").push_bind(t.as_str());
    }
    if let Some(vendor_id) = f.vendor_id {
        cond.next(qb).push("gi.vendor_id = ").push_bind(vendor_id);
    }
    if let Some(order_id) = f.production_order_id {
        cond.next(qb)
            .push("gi.production_order_id = ")
            .push_bind(order_id);
    }
    if let Some(customer_id) = f.customer_id {
        cond.next(qb)
            .push("gi.customer_id = ")
            .push_bind(customer_id);
    }
    if let Some(so_id) = f.sales_order_id {
        cond.next(qb).push("gi.sales_order_id = ").push_bind(so_id);
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM stock_issue_lines x WHERE x.issue_id = gi.id \
                 AND x.item_id = ",
            )
            .push_bind(item_id)
            .push(")");
    }
    if let Some(lot_id) = f.lot_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM stock_issue_lines x WHERE x.issue_id = gi.id \
                 AND x.lot_id = ",
            )
            .push_bind(lot_id)
            .push(")");
    }
    if let Some(location_id) = f.location_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM stock_issue_lines x \
                 JOIN storage_bins xb ON xb.id = x.storage_bin_id \
                 JOIN warehouse_zones xz ON xz.id = xb.zone_id \
                 WHERE x.issue_id = gi.id AND xz.location_id = ",
            )
            .push_bind(location_id)
            .push(")");
    }
    if let Some(status) = f.delivery_status {
        cond.next(qb)
            .push("dc.status = ")
            .push_bind(status.as_str());
    }
    if let Some(from) = f.date_from {
        cond.next(qb)
            .push("(gi.issued_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE >= ")
            .push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb)
            .push("(gi.issued_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE <= ")
            .push_bind(to);
    }
}

fn issue_order_by(f: &StockIssueFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            StockIssueSort::IssueNumber => ("gi.issue_number", ""),
            StockIssueSort::IssuedAt => ("gi.issued_at", ""),
            StockIssueSort::Status => (
                "CASE gi.status WHEN 'DRAFT' THEN 0 WHEN 'POSTED' THEN 1 ELSE 2 END",
                "",
            ),
            StockIssueSort::CreatedAt => ("gi.created_at", ""),
            StockIssueSort::UpdatedAt => ("gi.updated_at", ""),
        },
        "gi.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<StockIssueDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_ISSUE);
    qb.push(" WHERE gi.id = ").push_bind(id);
    let row: Option<IssueRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let rows: Vec<LineRow> = sqlx::query_as(SELECT_LINES.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Some(StockIssueDetail {
        issue: row.try_into()?,
        lines: rows
            .into_iter()
            .map(StockIssueLineRecord::try_from)
            .collect::<Result<_, _>>()?,
    }))
}

async fn refetch(conn: &mut PgConnection, id: Uuid) -> Result<StockIssueDetail, RepoError> {
    fetch_detail(conn, id).await?.ok_or(RepoError::NotFound)
}

pub(super) struct LockedIssue {
    status: StockDocStatus,
    number: String,
    issue_type: IssueType,
    pub(super) at: DateTime<Utc>,
    order_id: Option<Uuid>,
    customer_id: Option<Uuid>,
    sales_order_id: Option<Uuid>,
}

#[derive(sqlx::FromRow)]
struct LockedIssueRow {
    status: String,
    issue_number: String,
    issue_type: String,
    issued_at: DateTime<Utc>,
    production_order_id: Option<Uuid>,
    customer_id: Option<Uuid>,
    sales_order_id: Option<Uuid>,
}

async fn lock_issue(conn: &mut PgConnection, id: Uuid) -> Result<Option<LockedIssue>, RepoError> {
    let row: Option<LockedIssueRow> = sqlx::query_as(
        "SELECT status, issue_number, issue_type, issued_at, production_order_id, customer_id, \
         sales_order_id \
         FROM stock_issues WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    row.map(|r| {
        Ok(LockedIssue {
            status: StockDocStatus::from_str(&r.status)?,
            number: r.issue_number,
            issue_type: IssueType::from_str(&r.issue_type)?,
            at: r.issued_at,
            order_id: r.production_order_id,
            customer_id: r.customer_id,
            sales_order_id: r.sales_order_id,
        })
    })
    .transpose()
}

pub(super) struct OrderCtx {
    pub(super) id: Uuid,
    item_id: Uuid,
    pub(super) production_type: ProductionType,
    status: ProductionOrderStatus,
    materials: Vec<(Uuid, Uuid)>,
}

async fn load_order(
    conn: &mut PgConnection,
    id: Uuid,
    lock: bool,
) -> Result<Option<OrderCtx>, RepoError> {
    let sql = if lock {
        "SELECT item_id, production_type, status FROM production_orders WHERE id = $1 FOR UPDATE"
    } else {
        "SELECT item_id, production_type, status FROM production_orders WHERE id = $1"
    };
    let row: Option<(Uuid, String, String)> = sqlx::query_as(sql)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some((item_id, production_type, status)) = row else {
        return Ok(None);
    };
    let materials: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, item_id FROM production_order_materials WHERE order_id = $1 ORDER BY line_no",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(Some(OrderCtx {
        id,
        item_id,
        production_type: ProductionType::from_str(&production_type)?,
        status: ProductionOrderStatus::from_str(&status)?,
        materials,
    }))
}

pub(super) async fn open_order(
    conn: &mut PgConnection,
    id: Uuid,
    lock: bool,
) -> Result<Result<OrderCtx, IssueWrite<()>>, RepoError> {
    Ok(match load_order(conn, id, lock).await? {
        None => Err(IssueWrite::OrderNotFound),
        Some(o) if !o.status.is_open() => Err(IssueWrite::OrderNotOpen(o.status)),
        Some(o) => Ok(o),
    })
}

struct SalesLine {
    id: Uuid,
    item_id: Uuid,
    remaining: Decimal,
}

pub(super) struct SalesCtx {
    id: Uuid,
    customer_id: Uuid,
    ship_address: Option<String>,
    lines: Vec<SalesLine>,
}

async fn open_sales_order(
    conn: &mut PgConnection,
    id: Uuid,
    lock: bool,
) -> Result<Result<SalesCtx, IssueWrite<()>>, RepoError> {
    let order = if lock {
        lock_order(conn, id).await?
    } else {
        share_order(conn, id).await?
    };
    let order = match order {
        None => return Ok(Err(IssueWrite::SalesOrderNotFound)),
        Some(o) if !o.status.is_open() => {
            return Ok(Err(IssueWrite::SalesOrderNotOpen(o.status)));
        }
        Some(o) => o,
    };
    let ship_address: Option<String> =
        sqlx::query_scalar("SELECT ship_address FROM sales_orders WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    let lines: Vec<(Uuid, Uuid, Decimal)> = sqlx::query_as(
        "SELECT id, item_id, ordered_qty_base - delivered_qty_base FROM sales_order_lines \
         WHERE so_id = $1 ORDER BY line_no",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(Ok(SalesCtx {
        id,
        customer_id: order.customer_id,
        ship_address,
        lines: lines
            .into_iter()
            .map(|(id, item_id, remaining)| SalesLine {
                id,
                item_id,
                remaining,
            })
            .collect(),
    }))
}

async fn check_customer(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<IssueWrite<()>>, RepoError> {
    Ok(match customer_active(conn, id).await? {
        None => Some(IssueWrite::CustomerNotFound),
        Some(false) => Some(IssueWrite::CustomerInactive),
        Some(true) => None,
    })
}

fn resolve_sales_line(
    sales: Option<&SalesCtx>,
    line: &NewIssueLine,
) -> Result<Option<Uuid>, IssueLineRejection> {
    match (sales, line.sales_order_line_id) {
        (None, None) => Ok(None),
        (None, Some(_)) => Err(IssueLineRejection::SalesLineNotAllowed),
        (Some(_), None) => Err(IssueLineRejection::SalesLineRequired),
        (Some(order), Some(id)) => match order.lines.iter().find(|l| l.id == id) {
            None => Err(IssueLineRejection::SalesLineNotFound),
            Some(l) if l.item_id != line.item_id => Err(IssueLineRejection::SalesLineItemMismatch),
            Some(_) => Ok(Some(id)),
        },
    }
}

fn delivered_by_line(lines: &[PostLine]) -> Vec<(Uuid, Decimal)> {
    let mut totals: Vec<(Uuid, Decimal)> = Vec::new();
    for l in lines {
        let Some(id) = l.sales_order_line_id else {
            continue;
        };
        match totals.iter_mut().find(|(x, _)| *x == id) {
            Some((_, qty)) => *qty += l.qty_base,
            None => totals.push((id, l.qty_base)),
        }
    }
    totals
}

fn check_delivery(order: &SalesCtx, lines: &[PostLine]) -> Vec<(i32, IssueLineRejection)> {
    let totals: HashMap<Uuid, Decimal> = delivered_by_line(lines).into_iter().collect();
    lines
        .iter()
        .filter_map(|l| {
            let Some(id) = l.sales_order_line_id else {
                return Some((l.line_no, IssueLineRejection::SalesLineRequired));
            };
            match order.lines.iter().find(|x| x.id == id) {
                None => Some((l.line_no, IssueLineRejection::SalesLineNotFound)),
                Some(x) if totals[&id] > x.remaining => Some((
                    l.line_no,
                    IssueLineRejection::OverDelivery {
                        remaining: x.remaining.max(Decimal::ZERO).normalize(),
                    },
                )),
                Some(_) => None,
            }
        })
        .collect()
}

async fn open_returns(conn: &mut PgConnection, issue_id: Uuid) -> Result<Vec<String>, RepoError> {
    sqlx::query_scalar(
        "SELECT return_number FROM customer_returns \
         WHERE issue_id = $1 AND status <> 'CANCELLED' ORDER BY return_number",
    )
    .bind(issue_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

async fn open_invoices(conn: &mut PgConnection, issue_id: Uuid) -> Result<Vec<String>, RepoError> {
    sqlx::query_scalar(
        "SELECT DISTINCT ci.invoice_number FROM customer_invoice_lines cl \
         JOIN customer_invoices ci ON ci.id = cl.invoice_id \
         JOIN stock_issue_lines il ON il.id = cl.issue_line_id \
         WHERE il.issue_id = $1 AND ci.status <> 'CANCELLED' ORDER BY ci.invoice_number",
    )
    .bind(issue_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

fn resolve_material(
    order: Option<&OrderCtx>,
    line: &NewIssueLine,
) -> Result<Option<Uuid>, IssueLineRejection> {
    let Some(order) = order else {
        return match line.material_id {
            _ if line.substitute.is_some() => Err(IssueLineRejection::SubstituteNotAllowed),
            Some(_) => Err(IssueLineRejection::MaterialNotAllowed),
            None => Ok(None),
        };
    };
    if line.substitute.is_some() {
        return resolve_substituted(order, line).map(Some);
    }
    match line.material_id {
        Some(id) => match order.materials.iter().find(|(m, _)| *m == id) {
            None => Err(IssueLineRejection::MaterialNotFound),
            Some((_, item)) if *item != line.item_id => {
                Err(IssueLineRejection::MaterialItemMismatch)
            }
            Some(_) => Ok(Some(id)),
        },
        None => {
            let mut same = order.materials.iter().filter(|(_, i)| *i == line.item_id);
            match (same.next(), same.next()) {
                (Some((m, _)), None) => Ok(Some(*m)),
                _ => Err(IssueLineRejection::MaterialRequired),
            }
        }
    }
}

fn resolve_substituted(order: &OrderCtx, line: &NewIssueLine) -> Result<Uuid, IssueLineRejection> {
    if order.production_type != ProductionType::Compounding {
        return Err(IssueLineRejection::SubstituteNotAllowed);
    }
    let id = line
        .material_id
        .ok_or(IssueLineRejection::MaterialRequired)?;
    match order.materials.iter().find(|(m, _)| *m == id) {
        None => Err(IssueLineRejection::MaterialNotFound),
        Some((_, item)) if *item == line.item_id => Err(IssueLineRejection::SubstituteSameItem),
        Some(_) if order.item_id == line.item_id => Err(IssueLineRejection::SubstituteIsOutput),
        Some(_) => Ok(id),
    }
}

pub(super) async fn lock_draft(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Result<LockedIssue, IssueWrite<()>>, RepoError> {
    Ok(match lock_issue(conn, id).await? {
        None => Err(IssueWrite::NotFound),
        Some(t) if t.status != StockDocStatus::Draft => Err(IssueWrite::WrongStatus(t.status)),
        Some(t) => Ok(t),
    })
}

pub(super) fn retype<T>(w: IssueWrite<()>) -> IssueWrite<T> {
    match w {
        IssueWrite::Done(()) => unreachable!("chỉ đổi kiểu cho kết quả lỗi"),
        IssueWrite::NotFound => IssueWrite::NotFound,
        IssueWrite::LineNotFound => IssueWrite::LineNotFound,
        IssueWrite::LinesChanged => IssueWrite::LinesChanged,
        IssueWrite::WrongStatus(s) => IssueWrite::WrongStatus(s),
        IssueWrite::LinesRejected(r) => IssueWrite::LinesRejected(r),
        IssueWrite::NoLines => IssueWrite::NoLines,
        IssueWrite::Shortfall(s) => IssueWrite::Shortfall(s),
        IssueWrite::BinsCounting(b) => IssueWrite::BinsCounting(b),
        IssueWrite::OrderNotFound => IssueWrite::OrderNotFound,
        IssueWrite::OrderNotOpen(s) => IssueWrite::OrderNotOpen(s),
        IssueWrite::SaleFieldsNotAllowed => IssueWrite::SaleFieldsNotAllowed,
        IssueWrite::CustomerRequired => IssueWrite::CustomerRequired,
        IssueWrite::CustomerNotFound => IssueWrite::CustomerNotFound,
        IssueWrite::CustomerInactive => IssueWrite::CustomerInactive,
        IssueWrite::SalesOrderNotFound => IssueWrite::SalesOrderNotFound,
        IssueWrite::SalesOrderNotOpen(s) => IssueWrite::SalesOrderNotOpen(s),
        IssueWrite::SalesOrderCustomerMismatch => IssueWrite::SalesOrderCustomerMismatch,
        IssueWrite::SalesOrderClosed(n) => IssueWrite::SalesOrderClosed(n),
        IssueWrite::HasCustomerReturns(n) => IssueWrite::HasCustomerReturns(n),
        IssueWrite::HasCustomerInvoices(n) => IssueWrite::HasCustomerInvoices(n),
        IssueWrite::HasWeighedLines => IssueWrite::HasWeighedLines,
        IssueWrite::NoOpenWeighing => IssueWrite::NoOpenWeighing,
    }
}

fn vn_date(at: DateTime<Utc>) -> NaiveDate {
    let vn = FixedOffset::east_opt(7 * 3600).expect("UTC+7 hợp lệ");
    at.with_timezone(&vn).date_naive()
}

fn unit_rejection(r: UnitRejection) -> IssueLineRejection {
    match r {
        UnitRejection::NotUsable => IssueLineRejection::UomNotUsable,
        UnitRejection::FactorTooPrecise => IssueLineRejection::FactorTooPrecise,
    }
}

pub(super) type Used = HashMap<(Uuid, Uuid), Decimal>;

struct ItemInfo {
    item: ItemRef,
    is_lot_managed: bool,
    base_uom_id: Uuid,
}

#[derive(sqlx::FromRow)]
struct ItemInfoRow {
    #[sqlx(flatten)]
    item: ItemCols,
    is_lot_managed: bool,
    base_uom_id: Uuid,
}

struct Planned {
    item: ItemInfo,
    uom_id: Uuid,
    unit: ResolvedUnit,
    base_unit: Option<ResolvedUnit>,
    candidates: Vec<(Uuid, Uuid, Decimal)>,
    plan: PickPlan,
}

impl Planned {
    fn available(&self) -> Decimal {
        self.candidates.iter().map(|(_, _, q)| *q).sum()
    }
}

#[derive(sqlx::FromRow)]
struct LotState {
    id: Uuid,
    item_id: Uuid,
    status: String,
    received_at: DateTime<Utc>,
    expired: bool,
    retest_due: bool,
    sale_blocked: bool,
}

impl LotState {
    fn status(&self) -> Result<LotStatus, DomainError> {
        LotStatus::from_str(&self.status)
    }

    fn needs_expired_use(&self) -> Result<bool, DomainError> {
        Ok(match self.status()? {
            LotStatus::Retest => true,
            LotStatus::Released => self.expired || self.retest_due,
            LotStatus::Quarantine | LotStatus::Rejected => false,
        })
    }

    fn problem(
        &self,
        issue_type: IssueType,
        relaxed: bool,
    ) -> Result<Option<IssueLineRejection>, DomainError> {
        use IssueLineRejection::*;
        let status = self.status()?;
        Ok(if relaxed && self.needs_expired_use()? {
            None
        } else if !issue_type.allows_status(status) {
            Some(LotStatusNotAllowed(status))
        } else if self.expired && issue_type.rejects_expired() {
            Some(LotExpired)
        } else if self.retest_due && issue_type.rejects_retest_due() {
            Some(LotRetestDue)
        } else if self.sale_blocked {
            Some(ExpiredInputUntested)
        } else {
            None
        })
    }
}

async fn expired_use_allowed(
    conn: &mut PgConnection,
    issue_type: IssueType,
) -> Result<bool, RepoError> {
    Ok(issue_type == IssueType::Production && operation_mode(conn).await?.allows_expired_use())
}

#[allow(clippy::too_many_arguments)]
async fn plan_line(
    conn: &mut PgConnection,
    issue_type: IssueType,
    order_id: Option<Uuid>,
    issue_id: Option<Uuid>,
    at: DateTime<Utc>,
    line: &NewIssueLine,
    used: &Used,
    require_lot: bool,
) -> Result<Result<Planned, IssueLineRejection>, RepoError> {
    use IssueLineRejection::*;
    let date = vn_date(at);
    let row: Option<ItemInfoRow> = sqlx::query_as(SELECT_ITEM.as_str())
        .bind(line.item_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(Err(ItemNotFound));
    };
    let item = ItemInfo {
        item: row.item.try_into()?,
        is_lot_managed: row.is_lot_managed,
        base_uom_id: row.base_uom_id,
    };
    if require_lot && item.is_lot_managed && line.lot_id.is_none() {
        return Ok(Err(LotRequired));
    }
    let relaxed = line.lot_id.is_some() && expired_use_allowed(conn, issue_type).await?;
    if let Some(lot_id) = line.lot_id {
        let lot: Option<LotState> = sqlx::query_as(SELECT_LOTS)
            .bind(vec![lot_id])
            .bind(date)
            .bind(issue_type == IssueType::Sale)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        let Some(lot) = lot else {
            return Ok(Err(LotNotFound));
        };
        let problem = if lot.item_id != line.item_id {
            Some(LotItemMismatch)
        } else if let Some(p) = lot.problem(issue_type, relaxed)? {
            Some(p)
        } else if at < lot.received_at {
            Some(BeforeLotReceived)
        } else {
            None
        };
        if let Some(p) = problem {
            return Ok(Err(p));
        }
    }
    if let Some(bin_id) = line.storage_bin_id {
        let bins = lock_bins(conn, &[bin_id]).await?;
        let problem = match bins.get(&bin_id) {
            None => Some(BinNotFound),
            Some(b)
                if issue_type
                    .required_bin_type()
                    .is_some_and(|t| t != b.bin_type) =>
            {
                Some(BinTypeNotAllowed)
            }
            Some(b) if b.counting => Some(BinCounting),
            Some(_) => None,
        };
        if let Some(p) = problem {
            return Ok(Err(p));
        }
    }
    let uom_id = line.uom_id.unwrap_or(item.base_uom_id);
    let unit = match resolve_unit(conn, line.item_id, uom_id).await? {
        Ok(unit) => unit,
        Err(r) => return Ok(Err(unit_rejection(r))),
    };

    let statuses: Vec<&str> = LotStatus::ALL
        .into_iter()
        .filter(|s| issue_type.allows_status(*s) || (relaxed && *s == LotStatus::Retest))
        .map(LotStatus::as_str)
        .collect();
    let rows: Vec<(Uuid, Uuid, Decimal)> = sqlx::query_as(SELECT_CANDIDATES)
        .bind(line.item_id)
        .bind(line.lot_id)
        .bind(line.storage_bin_id)
        .bind(line.location_id)
        .bind(&statuses)
        .bind(issue_type.required_bin_type().map(|t| t.as_str()))
        .bind(issue_type.rejects_expired() && !relaxed)
        .bind(date)
        .bind(at)
        .bind(order_id)
        .bind(issue_type.rejects_retest_due() && !relaxed)
        .bind(issue_type == IssueType::Sale)
        .bind(issue_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let candidates: Vec<(Uuid, Uuid, Decimal)> = rows
        .into_iter()
        .filter_map(|(lot, bin, qty)| {
            let left = qty - used.get(&(lot, bin)).copied().unwrap_or_default();
            (left > Decimal::ZERO).then_some((lot, bin, left))
        })
        .collect();
    let available: Vec<Decimal> = candidates.iter().map(|(_, _, q)| *q).collect();
    let plan = plan_pick(line.qty, unit.factor, &available);
    let base_unit = if plan
        .pieces
        .iter()
        .any(|p| matches!(p.qty, PieceQty::Base(_)))
        && uom_id != item.base_uom_id
    {
        match resolve_unit(conn, line.item_id, item.base_uom_id).await? {
            Ok(u) => Some(u),
            Err(r) => return Ok(Err(unit_rejection(r))),
        }
    } else {
        None
    };
    Ok(Ok(Planned {
        item,
        uom_id,
        unit,
        base_unit,
        candidates,
        plan,
    }))
}

pub(super) struct LineToInsert {
    item_id: Uuid,
    lot_id: Uuid,
    bin_id: Uuid,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    pub(super) factor: Decimal,
    qty: Decimal,
    qty_base: Decimal,
    material_id: Option<Uuid>,
    sales_order_line_id: Option<Uuid>,
    substitute: Option<NewSubstitute>,
}

fn split_substitute(substitute: &NewSubstitute, pieces: &[Decimal]) -> Vec<NewSubstitute> {
    let smallest = Decimal::new(1, 6);
    let total: Decimal = pieces.iter().sum();
    let mut left = substitute.for_qty_base;
    pieces
        .iter()
        .enumerate()
        .map(|(i, qty)| {
            let share = if i + 1 == pieces.len() {
                left
            } else {
                (substitute.for_qty_base * qty / total).round_dp(6)
            };
            left -= share;
            NewSubstitute {
                for_qty_base: share.max(smallest),
                reason: substitute.reason.clone(),
            }
        })
        .collect()
}

fn piece_unit(planned: &Planned, qty: PieceQty) -> (Uuid, &ResolvedUnit, Decimal) {
    match qty {
        PieceQty::Requested(q) => (planned.uom_id, &planned.unit, q),
        PieceQty::Base(q) => (
            planned.item.base_uom_id,
            planned.base_unit.as_ref().unwrap_or(&planned.unit),
            q,
        ),
    }
}

fn lines_to_insert(
    planned: &Planned,
    material_id: Option<Uuid>,
    sales_order_line_id: Option<Uuid>,
    substitute: Option<&NewSubstitute>,
) -> Result<Vec<LineToInsert>, IssueLineRejection> {
    if planned.plan.short_base > Decimal::ZERO {
        return Err(IssueLineRejection::NotEnoughStock {
            available: planned.available().normalize(),
        });
    }
    if planned.plan.unsplittable {
        return Err(IssueLineRejection::CannotSplit);
    }
    let pieces: Vec<Decimal> = planned.plan.pieces.iter().map(|p| p.qty_base).collect();
    let mut shares = substitute
        .map(|s| split_substitute(s, &pieces))
        .unwrap_or_default()
        .into_iter();
    Ok(planned
        .plan
        .pieces
        .iter()
        .map(|p| {
            let (lot_id, bin_id, _) = planned.candidates[p.index];
            let (uom_id, unit, qty) = piece_unit(planned, p.qty);
            LineToInsert {
                item_id: planned.item.item.id,
                lot_id,
                bin_id,
                uom_id,
                uom_code: unit.uom_code.clone(),
                uom_name: unit.uom_name.clone(),
                factor: unit.factor,
                qty,
                qty_base: p.qty_base,
                material_id,
                sales_order_line_id,
                substitute: shares.next(),
            }
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn plan_lines(
    conn: &mut PgConnection,
    issue_id: Option<Uuid>,
    issue_type: IssueType,
    order: Option<&OrderCtx>,
    sales: Option<&SalesCtx>,
    at: DateTime<Utc>,
    lines: &[NewIssueLine],
    mut used: Used,
    first_no: i32,
) -> Result<Result<Vec<(LineToInsert, Option<String>)>, Vec<(i32, IssueLineRejection)>>, RepoError>
{
    let mut out = Vec::new();
    let mut rejected = Vec::new();
    for (no, line) in (first_no..).zip(lines) {
        let material_id = match resolve_material(order, line) {
            Ok(m) => m,
            Err(r) => {
                rejected.push((no, r));
                continue;
            }
        };
        let so_line_id = match resolve_sales_line(sales, line) {
            Ok(l) => l,
            Err(r) => {
                rejected.push((no, r));
                continue;
            }
        };
        let order_id = order.map(|o| o.id);
        let planned =
            match plan_line(conn, issue_type, order_id, issue_id, at, line, &used, true).await? {
                Ok(p) => p,
                Err(r) => {
                    rejected.push((no, r));
                    continue;
                }
            };
        if line.substitute.is_some()
            && !ProductionType::Compounding.allows_component(planned.item.item.item_type)
        {
            rejected.push((no, IssueLineRejection::SubstituteTypeNotAllowed));
            continue;
        }
        match lines_to_insert(&planned, material_id, so_line_id, line.substitute.as_ref()) {
            Ok(rows) => {
                for row in rows {
                    *used.entry((row.lot_id, row.bin_id)).or_default() += row.qty_base;
                    out.push((row, line.notes.clone()));
                }
            }
            Err(r) => rejected.push((no, r)),
        }
    }
    Ok(if rejected.is_empty() {
        Ok(out)
    } else {
        Err(rejected)
    })
}

async fn used_by_issue(conn: &mut PgConnection, issue_id: Uuid) -> Result<Used, RepoError> {
    let rows: Vec<(Uuid, Uuid, Decimal)> = sqlx::query_as(
        "SELECT lot_id, storage_bin_id, sum(qty_base) FROM stock_issue_lines \
         WHERE issue_id = $1 GROUP BY lot_id, storage_bin_id",
    )
    .bind(issue_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(|(lot, bin, q)| ((lot, bin), q))
        .collect())
}

pub(super) async fn insert_lines(
    conn: &mut PgConnection,
    issue_id: Uuid,
    first_no: i32,
    rows: &[(LineToInsert, Option<String>)],
) -> Result<(), RepoError> {
    for (line_no, (r, notes)) in (first_no..).zip(rows) {
        sqlx::query(INSERT_LINE)
            .bind(issue_id)
            .bind(line_no)
            .bind(r.item_id)
            .bind(r.lot_id)
            .bind(r.bin_id)
            .bind(r.uom_id)
            .bind(&r.uom_code)
            .bind(&r.uom_name)
            .bind(r.factor)
            .bind(r.qty)
            .bind(notes.as_deref())
            .bind(r.material_id)
            .bind(r.sales_order_line_id)
            .bind(r.substitute.as_ref().map(|s| s.reason.as_str()))
            .bind(r.substitute.as_ref().map(|s| s.for_qty_base))
            .execute(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
struct PostLine {
    id: Uuid,
    line_no: i32,
    lot_id: Uuid,
    storage_bin_id: Uuid,
    qty_base: Decimal,
    material_id: Option<Uuid>,
    sales_order_line_id: Option<Uuid>,
    weighed: bool,
    verified: bool,
    expired_use: bool,
    substitute_pending: bool,
}

async fn check_post_lines(
    conn: &mut PgConnection,
    issue: &LockedIssue,
    lines: &[PostLine],
) -> Result<Vec<(i32, IssueLineRejection)>, RepoError> {
    use IssueLineRejection::*;
    let bin_ids: Vec<Uuid> = lines.iter().map(|l| l.storage_bin_id).collect();
    let bins = lock_bins(conn, &bin_ids).await?;
    let mut lot_ids: Vec<Uuid> = lines.iter().map(|l| l.lot_id).collect();
    lot_ids.sort_unstable();
    lot_ids.dedup();
    let t = issue.issue_type;
    let rows: Vec<LotState> = sqlx::query_as(SELECT_LOTS_LOCKED.as_str())
        .bind(&lot_ids)
        .bind(vn_date(issue.at))
        .bind(t == IssueType::Sale)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let lots: HashMap<Uuid, LotState> = rows.into_iter().map(|l| (l.id, l)).collect();
    let relaxed = expired_use_allowed(conn, t).await?;

    let mut rejected = Vec::new();
    for line in lines {
        let Some(bin) = bins.get(&line.storage_bin_id) else {
            rejected.push((line.line_no, BinNotFound));
            continue;
        };
        let Some(lot) = lots.get(&line.lot_id) else {
            rejected.push((line.line_no, LotNotFound));
            continue;
        };
        let problem = if bin.counting {
            Some(BinCounting)
        } else if let Some(p) = lot.problem(t, relaxed)? {
            Some(p)
        } else if relaxed && lot.needs_expired_use()? && !line.expired_use {
            Some(ExpiredUseNotApproved)
        } else if t.required_bin_type().is_some_and(|b| b != bin.bin_type) {
            Some(BinTypeNotAllowed)
        } else if issue.at < lot.received_at {
            Some(BeforeLotReceived)
        } else {
            None
        };
        rejected.extend(problem.map(|p| (line.line_no, p)));
    }
    Ok(rejected)
}

async fn suggest_line(
    conn: &mut PgConnection,
    issue_type: IssueType,
    order_id: Option<Uuid>,
    at: DateTime<Utc>,
    line: &NewIssueLine,
    used: &mut Used,
) -> Result<Result<PickOutcome, IssueLineRejection>, RepoError> {
    let planned = match plan_line(conn, issue_type, order_id, None, at, line, used, false).await? {
        Ok(p) => p,
        Err(r) => return Ok(Err(r)),
    };
    if planned.plan.unsplittable {
        return Ok(Err(IssueLineRejection::CannotSplit));
    }
    let lot_ids: Vec<Uuid> = planned
        .plan
        .pieces
        .iter()
        .map(|p| planned.candidates[p.index].0)
        .collect();
    let bin_ids: Vec<Uuid> = planned
        .plan
        .pieces
        .iter()
        .map(|p| planned.candidates[p.index].1)
        .collect();
    let lots: Vec<LotSummaryCols> = sqlx::query_as(SELECT_LOT_SUMMARIES.as_str())
        .bind(&lot_ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let lots: HashMap<Uuid, LotSummary> = lots
        .into_iter()
        .map(|c| {
            let lot = LotSummary::try_from(c)?;
            Ok((lot.id, lot))
        })
        .collect::<Result<_, DomainError>>()?;
    let bins = fetch_bins(conn, &bin_ids).await?;
    let mut picks = Vec::with_capacity(planned.plan.pieces.len());
    for p in &planned.plan.pieces {
        let (lot_id, bin_id, available) = planned.candidates[p.index];
        let (uom_id, unit, qty) = piece_unit(&planned, p.qty);
        let (Some(lot), Some(bin)) = (lots.get(&lot_id), bins.get(&bin_id)) else {
            return Err(RepoError::Unexpected(
                format!("thiếu lô {lot_id} / vị trí {bin_id}").into(),
            ));
        };
        *used.entry((lot_id, bin_id)).or_default() += p.qty_base;
        picks.push(PickedLot {
            lot: lot.clone(),
            bin: bin.clone(),
            uom_id,
            uom_code: unit.uom_code.clone(),
            qty,
            qty_base: p.qty_base.normalize(),
            available_qty_base: available.normalize(),
        });
    }
    Ok(Ok(PickOutcome {
        requested_qty_base: (line.qty * planned.unit.factor).normalize(),
        short_qty_base: planned.plan.short_base,
        item: planned.item.item,
        picks,
    }))
}

impl StockIssueRepo for PgStockIssueRepo {
    async fn list(
        &self,
        filter: &StockIssueFilter,
        page: PageRequest,
    ) -> Result<Paged<StockIssueRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM stock_issues gi \
             LEFT JOIN production_orders po ON po.id = gi.production_order_id \
             LEFT JOIN customers c ON c.id = gi.customer_id \
             LEFT JOIN sales_orders so ON so.id = gi.sales_order_id \
             LEFT JOIN delivery_confirmations dc ON dc.issue_id = gi.id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_ISSUE);
        push_filters(&mut rows, filter);
        rows.push(issue_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<IssueRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(StockIssueRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<StockIssueDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        issue: NewStockIssue,
        actor: &str,
    ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let at: DateTime<Utc> = match issue.issued_at {
            Some(at) => at,
            None => sqlx::query_scalar("SELECT now()")
                .fetch_one(&mut *tx)
                .await
                .map_err(map_sqlx_error)?,
        };
        let order = match issue.production_order_id {
            None => None,
            Some(order_id) => match open_order(&mut tx, order_id, false).await? {
                Ok(o) => Some(o),
                Err(w) => return Ok(retype(w)),
            },
        };
        let sales = match issue.sales_order_id {
            None => None,
            Some(so_id) => match open_sales_order(&mut tx, so_id, false).await? {
                Ok(o) => Some(o),
                Err(w) => return Ok(retype(w)),
            },
        };
        let customer_id = match (&sales, issue.customer_id) {
            (Some(o), Some(c)) if o.customer_id != c => {
                return Ok(IssueWrite::SalesOrderCustomerMismatch);
            }
            (Some(o), _) => Some(o.customer_id),
            (None, Some(c)) => {
                if let Some(w) = check_customer(&mut tx, c).await? {
                    return Ok(retype(w));
                }
                Some(c)
            }
            (None, None) => None,
        };
        let ship_address = issue
            .ship_address
            .as_deref()
            .or_else(|| sales.as_ref().and_then(|o| o.ship_address.as_deref()));
        let rows = match plan_lines(
            &mut tx,
            None,
            issue.issue_type,
            order.as_ref(),
            sales.as_ref(),
            at,
            &issue.lines,
            Used::new(),
            1,
        )
        .await?
        {
            Ok(rows) => rows,
            Err(rejected) => return Ok(IssueWrite::LinesRejected(rejected)),
        };

        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_issues (issue_number, issue_type, production_order_id, vendor_id, \
             counterparty, issued_at, reason, notes, created_by, customer_id, sales_order_id, \
             ship_address) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) RETURNING id",
        )
        .bind(&number)
        .bind(issue.issue_type.as_str())
        .bind(issue.production_order_id)
        .bind(issue.vendor_id)
        .bind(issue.counterparty.as_deref())
        .bind(at)
        .bind(issue.reason.as_deref())
        .bind(issue.notes.as_deref())
        .bind(issue.created_by)
        .bind(customer_id)
        .bind(issue.sales_order_id)
        .bind(ship_address)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        insert_lines(&mut tx, id, 1, &rows).await?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(detail))
    }

    async fn update(
        &self,
        id: Uuid,
        patch: StockIssuePatch,
        actor: &str,
    ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        if patch.touches_sale_fields() && locked.issue_type != IssueType::Sale {
            return Ok(IssueWrite::SaleFieldsNotAllowed);
        }
        if let Some(customer_id) = patch.customer_id
            && locked.customer_id != Some(customer_id)
        {
            if locked.sales_order_id.is_some() {
                return Ok(IssueWrite::SalesOrderCustomerMismatch);
            }
            if let Some(w) = check_customer(&mut tx, customer_id).await? {
                return Ok(retype(w));
            }
        }
        sqlx::query(
            "UPDATE stock_issues SET issued_at = COALESCE($2, issued_at), \
             vendor_id = CASE WHEN $3 THEN $4 ELSE vendor_id END, \
             counterparty = CASE WHEN $5 THEN $6 ELSE counterparty END, \
             reason = CASE WHEN $7 THEN $8 ELSE reason END, \
             notes = CASE WHEN $9 THEN $10 ELSE notes END, \
             customer_id = COALESCE($11, customer_id), \
             ship_address = CASE WHEN $12 THEN $13 ELSE ship_address END WHERE id = $1",
        )
        .bind(id)
        .bind(patch.issued_at)
        .bind(patch.vendor_id.is_some())
        .bind(patch.vendor_id.flatten())
        .bind(patch.counterparty.is_some())
        .bind(patch.counterparty.as_ref().and_then(|v| v.as_deref()))
        .bind(patch.reason.is_some())
        .bind(patch.reason.as_ref().and_then(|v| v.as_deref()))
        .bind(patch.notes.is_some())
        .bind(patch.notes.as_ref().and_then(|v| v.as_deref()))
        .bind(patch.customer_id)
        .bind(patch.ship_address.is_some())
        .bind(patch.ship_address.as_ref().and_then(|v| v.as_deref()))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(detail))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<IssueWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, id).await? {
            return Ok(w);
        }
        if has_weighed_lines(&mut tx, id).await? {
            return Ok(IssueWrite::HasWeighedLines);
        }
        for sql in [
            "DELETE FROM stock_issue_lines WHERE issue_id = $1",
            "DELETE FROM stock_issues WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(()))
    }

    async fn add_lines(
        &self,
        issue_id: Uuid,
        lines: Vec<NewIssueLine>,
        actor: &str,
    ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, issue_id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        let line_no: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(line_no), 0) + 1 FROM stock_issue_lines WHERE issue_id = $1",
        )
        .bind(issue_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let order = match locked.order_id {
            None => None,
            Some(order_id) => match open_order(&mut tx, order_id, false).await? {
                Ok(o) => Some(o),
                Err(w) => return Ok(retype(w)),
            },
        };
        let sales = match locked.sales_order_id {
            None => None,
            Some(so_id) => match open_sales_order(&mut tx, so_id, false).await? {
                Ok(o) => Some(o),
                Err(w) => return Ok(retype(w)),
            },
        };
        let used = used_by_issue(&mut tx, issue_id).await?;
        let rows = match plan_lines(
            &mut tx,
            Some(issue_id),
            locked.issue_type,
            order.as_ref(),
            sales.as_ref(),
            locked.at,
            &lines,
            used,
            line_no,
        )
        .await?
        {
            Ok(rows) => rows,
            Err(rejected) => return Ok(IssueWrite::LinesRejected(rejected)),
        };
        insert_lines(&mut tx, issue_id, line_no, &rows).await?;

        let detail = refetch(&mut tx, issue_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(detail))
    }

    async fn add_line(
        &self,
        issue_id: Uuid,
        line: NewIssueLine,
        actor: &str,
    ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
        self.add_lines(issue_id, vec![line], actor).await
    }

    async fn update_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        patch: IssueLinePatch,
        actor: &str,
    ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, issue_id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        let current: Option<(i32, Uuid, bool, Uuid, Uuid)> = sqlx::query_as(
            "SELECT line_no, item_id, substitute_reason IS NOT NULL, lot_id, storage_bin_id \
             FROM stock_issue_lines WHERE id = $2 AND issue_id = $1",
        )
        .bind(issue_id)
        .bind(line_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((line_no, item_id, substituted, lot_id, bin_id)) = current else {
            return Ok(IssueWrite::LineNotFound);
        };
        if patch.touches_substitute() && !substituted {
            return Ok(IssueWrite::LinesRejected(vec![(
                line_no,
                IssueLineRejection::NotSubstitute,
            )]));
        }
        let unit = match patch.uom_id {
            None => None,
            Some(uom_id) => match resolve_unit(&mut tx, item_id, uom_id).await? {
                Ok(u) => Some(u),
                Err(r) => {
                    return Ok(IssueWrite::LinesRejected(vec![(
                        line_no,
                        unit_rejection(r),
                    )]));
                }
            },
        };
        sqlx::query(UPDATE_LINE)
            .bind(issue_id)
            .bind(line_id)
            .bind(patch.uom_id)
            .bind(unit.as_ref().map(|u| u.uom_code.as_str()))
            .bind(unit.as_ref().map(|u| u.uom_name.as_str()))
            .bind(unit.as_ref().map(|u| u.factor))
            .bind(patch.qty)
            .bind(patch.notes.is_some())
            .bind(patch.notes.as_ref().and_then(|n| n.as_deref()))
            .bind(patch.substitute_for_qty)
            .bind(patch.substitute_reason.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if let Some(order_id) = locked.order_id {
            sync_weighed_holds(&mut tx, order_id, &[(lot_id, bin_id)]).await?;
        }

        let detail = refetch(&mut tx, issue_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(detail))
    }

    async fn delete_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> Result<IssueWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, issue_id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(w),
        };
        let deleted: Option<(Uuid, Uuid)> = sqlx::query_as(
            "DELETE FROM stock_issue_lines WHERE id = $2 AND issue_id = $1 \
             RETURNING lot_id, storage_bin_id",
        )
        .bind(issue_id)
        .bind(line_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some(key) = deleted else {
            return Ok(IssueWrite::LineNotFound);
        };
        if let Some(order_id) = locked.order_id {
            sync_weighed_holds(&mut tx, order_id, &[key]).await?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(()))
    }

    async fn reorder_lines(
        &self,
        issue_id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, issue_id).await? {
            return Ok(retype(w));
        }
        let table = LineTable {
            table: "stock_issue_lines",
            parent: "issue_id",
        };
        if !apply_order(&mut tx, table, issue_id, &line_ids).await? {
            return Ok(IssueWrite::LinesChanged);
        }

        let detail = refetch(&mut tx, issue_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(detail))
    }

    async fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        let order = match locked.order_id {
            None => None,
            Some(order_id) => match open_order(&mut tx, order_id, true).await? {
                Ok(o) => Some(o),
                Err(w) => return Ok(retype(w)),
            },
        };
        if locked.issue_type == IssueType::Sale && locked.customer_id.is_none() {
            return Ok(IssueWrite::CustomerRequired);
        }
        let sales = match locked.sales_order_id {
            None => None,
            Some(so_id) => match open_sales_order(&mut tx, so_id, true).await? {
                Ok(o) => Some(o),
                Err(w) => return Ok(retype(w)),
            },
        };
        let lines: Vec<PostLine> = sqlx::query_as(
            "SELECT id, line_no, lot_id, storage_bin_id, qty_base, \
             production_order_material_id AS material_id, sales_order_line_id, \
             weighed_by IS NOT NULL AS weighed, \
             verified_by IS NOT NULL AS verified, \
             expired_use_at IS NOT NULL AS expired_use, \
             substitute_reason IS NOT NULL AND substitute_at IS NULL AS substitute_pending \
             FROM stock_issue_lines WHERE issue_id = $1 ORDER BY line_no",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if lines.is_empty() {
            return Ok(IssueWrite::NoLines);
        }
        let mut rejected = Vec::new();
        if let Some(order) = &order {
            for l in &lines {
                if l.material_id.is_none() {
                    rejected.push((l.line_no, IssueLineRejection::MaterialRequired));
                } else if order.production_type == ProductionType::Compounding && !l.weighed {
                    rejected.push((l.line_no, IssueLineRejection::NotWeighed));
                } else if order.production_type == ProductionType::Compounding && !l.verified {
                    rejected.push((l.line_no, IssueLineRejection::NotVerified));
                }
            }
        }
        if let Some(sales) = &sales {
            rejected.extend(check_delivery(sales, &lines));
        }
        rejected.extend(
            lines
                .iter()
                .filter(|l| l.substitute_pending)
                .map(|l| (l.line_no, IssueLineRejection::SubstituteNotApproved)),
        );
        rejected.extend(check_post_lines(&mut tx, &locked, &lines).await?);
        if !rejected.is_empty() {
            rejected.sort_by_key(|(no, _)| *no);
            return Ok(IssueWrite::LinesRejected(rejected));
        }

        let mut delta: HashMap<(Uuid, Uuid), Decimal> = HashMap::new();
        for l in &lines {
            *delta.entry((l.lot_id, l.storage_bin_id)).or_default() -= l.qty_base;
        }
        if let Some(order) = &order {
            lock_balances(&mut tx, delta.keys().copied()).await?;
            consume_reservations(&mut tx, order.id, &delta).await?;
        }
        let short = check_shortfalls(&mut tx, &delta).await?;
        if !short.is_empty() {
            return Ok(IssueWrite::Shortfall(short));
        }

        let movement_type = locked.issue_type.movement_type();
        let moves: Vec<NewMovement> = lines
            .iter()
            .map(|l| NewMovement {
                movement_type,
                lot_id: l.lot_id,
                bin_id: l.storage_bin_id,
                qty_base: -l.qty_base,
                source_line_id: l.id,
            })
            .collect();
        post_movements(&mut tx, SOURCE, locked.at, user_id, &moves).await?;
        if let Some(sales) = &sales {
            add_delivered(&mut tx, sales.id, &delivered_by_line(&lines)).await?;
        }
        sqlx::query(
            "UPDATE stock_issues SET status = 'POSTED', posted_by = $2, posted_at = now() \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if let Some(order) = &order
            && order.status == ProductionOrderStatus::Released
        {
            sqlx::query("UPDATE production_orders SET status = 'IN_PROGRESS' WHERE id = $1")
                .bind(order.id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(detail))
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_issue(&mut tx, id).await? else {
            return Ok(IssueWrite::NotFound);
        };
        if locked.status == StockDocStatus::Draft && has_weighed_lines(&mut tx, id).await? {
            cancel_weighed_draft(&mut tx, id, user_id, &reason).await?;
            if let Some(order_id) = locked.order_id {
                let keys = issue_keys(&mut tx, id).await?;
                sync_weighed_holds(&mut tx, order_id, &keys).await?;
            }
            let detail = refetch(&mut tx, id).await?;
            tx.commit().await.map_err(map_sqlx_error)?;
            return Ok(IssueWrite::Done(detail));
        }
        if locked.status != StockDocStatus::Posted {
            return Ok(IssueWrite::WrongStatus(locked.status));
        }
        if let Some(order_id) = locked.order_id
            && let Err(w) = open_order(&mut tx, order_id, true).await?
        {
            return Ok(retype(w));
        }
        let returns = open_returns(&mut tx, id).await?;
        if !returns.is_empty() {
            return Ok(IssueWrite::HasCustomerReturns(returns));
        }
        let invoices = open_invoices(&mut tx, id).await?;
        if !invoices.is_empty() {
            return Ok(IssueWrite::HasCustomerInvoices(invoices));
        }
        if let Some(so_id) = locked.sales_order_id {
            let order = lock_order(&mut tx, so_id)
                .await?
                .ok_or(RepoError::NotFound)?;
            if order.status == SoStatus::Closed {
                let number = sqlx::query_scalar("SELECT so_number FROM sales_orders WHERE id = $1")
                    .bind(so_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(map_sqlx_error)?;
                return Ok(IssueWrite::SalesOrderClosed(number));
            }
        }
        let notes = format!("Huỷ phiếu {}", locked.number);
        match reverse_source(&mut tx, SOURCE, id, user_id, &notes).await? {
            Reversal::Done(_) => {}
            Reversal::BinsCounting(bins) => return Ok(IssueWrite::BinsCounting(bins)),
            Reversal::Shortfall(short) => return Ok(IssueWrite::Shortfall(short)),
        }
        if let Some(so_id) = locked.sales_order_id {
            let delivered: Vec<(Uuid, Decimal)> = sqlx::query_as(
                "SELECT sales_order_line_id, -sum(qty_base) FROM stock_issue_lines \
                 WHERE issue_id = $1 AND sales_order_line_id IS NOT NULL \
                 GROUP BY sales_order_line_id",
            )
            .bind(id)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
            add_delivered(&mut tx, so_id, &delivered).await?;
        }
        sqlx::query(
            "UPDATE stock_issues SET status = 'CANCELLED', cancelled_by = $2, \
             cancelled_at = now(), cancel_reason = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(detail))
    }

    async fn weigh_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        user_id: Uuid,
        uom_id: Option<Uuid>,
        qty: Decimal,
        actor: &str,
    ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, issue_id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        let Some(order_id) = locked.order_id else {
            return Ok(IssueWrite::LinesRejected(vec![(
                0,
                IssueLineRejection::WeighNotAllowed,
            )]));
        };
        if let Err(w) = open_order(&mut tx, order_id, true).await? {
            return Ok(retype(w));
        }
        let line = WeighedLine {
            issue_id,
            line_id,
            uom_id,
            qty,
        };
        if let Err(w) = apply_weight(&mut tx, order_id, user_id, line).await? {
            return Ok(retype(w));
        }

        let detail = refetch(&mut tx, issue_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(detail))
    }

    async fn verify_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, issue_id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        if locked.order_id.is_none() {
            return Ok(IssueWrite::LinesRejected(vec![(
                0,
                IssueLineRejection::WeighNotAllowed,
            )]));
        }
        let line: Option<(i32, Option<Uuid>)> = sqlx::query_as(
            "SELECT line_no, weighed_by FROM stock_issue_lines WHERE id = $2 AND issue_id = $1",
        )
        .bind(issue_id)
        .bind(line_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((line_no, weighed_by)) = line else {
            return Ok(IssueWrite::LineNotFound);
        };
        let rejection = match weighed_by {
            None => Some(IssueLineRejection::NotWeighed),
            Some(w) if w == user_id => Some(IssueLineRejection::VerifierIsWeigher),
            Some(_) => None,
        };
        if let Some(r) = rejection {
            return Ok(IssueWrite::LinesRejected(vec![(line_no, r)]));
        }
        sqlx::query(
            "UPDATE stock_issue_lines SET verified_by = $2, verified_at = now() WHERE id = $1",
        )
        .bind(line_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, issue_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(detail))
    }

    async fn allow_expired_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, issue_id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        let line: Option<(i32, Uuid)> = sqlx::query_as(
            "SELECT line_no, lot_id FROM stock_issue_lines WHERE id = $2 AND issue_id = $1",
        )
        .bind(issue_id)
        .bind(line_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((line_no, lot_id)) = line else {
            return Ok(IssueWrite::LineNotFound);
        };
        let lot: LotState = sqlx::query_as(SELECT_LOTS_LOCKED.as_str())
            .bind(vec![lot_id])
            .bind(vn_date(locked.at))
            .bind(false)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let rejection = if !expired_use_allowed(&mut tx, locked.issue_type).await? {
            Some(IssueLineRejection::ExpiredUseNotAllowed)
        } else if let Some(p) = lot.problem(locked.issue_type, true)? {
            Some(p)
        } else if !lot.needs_expired_use()? {
            Some(IssueLineRejection::ExpiredUseNotNeeded)
        } else {
            None
        };
        if let Some(r) = rejection {
            return Ok(IssueWrite::LinesRejected(vec![(line_no, r)]));
        }
        sqlx::query(
            "UPDATE stock_issue_lines gil SET expired_use_reason = $2, expired_use_by = $3, \
             expired_use_at = now(), expired_use_expiry = COALESCE(l.expiry_date, vl.expiry_date) \
             FROM lots l LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
             WHERE gil.id = $1 AND l.id = gil.lot_id",
        )
        .bind(line_id)
        .bind(&reason)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, issue_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(detail))
    }

    async fn allow_substitute_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, issue_id).await? {
            return Ok(retype(w));
        }
        let line: Option<(i32, bool)> = sqlx::query_as(
            "SELECT line_no, substitute_reason IS NOT NULL FROM stock_issue_lines \
             WHERE id = $2 AND issue_id = $1",
        )
        .bind(issue_id)
        .bind(line_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((line_no, substituted)) = line else {
            return Ok(IssueWrite::LineNotFound);
        };
        if !substituted {
            return Ok(IssueWrite::LinesRejected(vec![(
                line_no,
                IssueLineRejection::NotSubstitute,
            )]));
        }
        sqlx::query(
            "UPDATE stock_issue_lines SET substitute_by = $2, substitute_at = now() WHERE id = $1",
        )
        .bind(line_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, issue_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(detail))
    }

    async fn suggest(
        &self,
        issue_type: IssueType,
        production_order_id: Option<Uuid>,
        at: DateTime<Utc>,
        lines: &[NewIssueLine],
    ) -> Result<Vec<Result<PickOutcome, IssueLineRejection>>, RepoError> {
        let mut tx = self.pool.begin().await.map_err(map_sqlx_error)?;
        let mut used = Used::new();
        let mut out = Vec::with_capacity(lines.len());
        for line in lines {
            out.push(
                suggest_line(
                    &mut tx,
                    issue_type,
                    production_order_id,
                    at,
                    line,
                    &mut used,
                )
                .await?,
            );
        }
        tx.rollback().await.map_err(map_sqlx_error)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    #[test]
    fn substitute_quantity_is_shared_between_pieces() {
        let s = NewSubstitute {
            for_qty_base: dec("10"),
            reason: "hết hàng".into(),
        };
        let shares: Vec<Decimal> = split_substitute(&s, &[dec("1"), dec("1"), dec("1")])
            .into_iter()
            .map(|x| x.for_qty_base)
            .collect();
        assert_eq!(shares, [dec("3.333333"), dec("3.333333"), dec("3.333334")]);
        assert_eq!(split_substitute(&s, &[dec("7")]), std::slice::from_ref(&s));
        assert!(split_substitute(&s, &[]).is_empty());
    }
}
