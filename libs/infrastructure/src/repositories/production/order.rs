use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
    sync::LazyLock,
};

use domain::{
    entities::{
        item::ItemType,
        notification::{NotificationEntity, NotificationType},
        package::split_packages,
        production::{
            BomRef, BomStatus, MaterialShortage, MaterialSubstitute, OrderIssueRef,
            OrderLossRecord, OrderMaterialRecord, OrderPhaseRecord, ProductionOrderDetail,
            ProductionOrderRecord, ProductionOrderStatus, ProductionReceiptRecord,
            ProductionReturnLineRecord, ProductionReturnRecord, ProductionType, ReservationRecord,
            ReservationStatus, material_requirement, output_expiry, packaging_variance,
        },
        purchase_order::UserRef,
        scheduled_job::vn_date,
        stock::{LotStatus, MovementType, StockDocStatus, transfer_bin_allowed},
        warehouse::BinType,
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        production::{
            CompletionDefaults, CompletionInput, NewProductionOrder, NewProductionReturn,
            OrderProblem, OrderWrite, ProductionOrderFilter, ProductionOrderPatch,
            ProductionOrderRepo, ProductionOrderSort, ReservationProblem, ReservationRequest,
            ReserveOutcome, ReturnLineProblem, UQ_PRODUCTION_ORDERS_BATCH_NO,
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

use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::{
        catalog::{
            count,
            item::{UnitRejection, resolve_unit},
        },
        notification,
        operation_mode::operation_mode,
        stock::{
            BIN_COLUMNS, BinCols, ITEM_COLUMNS, ItemCols, LOT_SUMMARY_COLUMNS, LotSummaryCols,
            TODAY_VN,
            ledger::{
                NewLot, NewMovement, Reversal, Source, create_lot, create_packages, lock_balances,
                lock_bins, post_movements, reverse_source,
            },
            user_ref,
            weighing::sync_weighed_holds,
        },
    },
};

const ORDER_DOC_TYPE: &str = "MO";
const RECEIPT_DOC_TYPE: &str = "PR";
const RETURN_DOC_TYPE: &str = "RT";
const LOT_DOC_TYPE: &str = "LOT";

#[derive(Clone)]
pub struct PgProductionOrderRepo {
    pool: PgPool,
}

impl PgProductionOrderRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

static SELECT_ORDER: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT o.id, o.order_number, o.production_type, o.batch_no, o.market_lot_code, o.planned_qty, o.uom_id, \
         o.uom_code, o.uom_name, o.conversion_factor, o.planned_qty_base, o.planned_start, \
         o.planned_end, o.status, o.notes, o.produced_qty_base, o.released_at, o.completed_at, \
         o.cancelled_at, o.cancel_reason, o.created_at, o.updated_at, \
         ARRAY(SELECT DISTINCT xl.lot_code FROM stock_issues xi \
               JOIN stock_issue_lines xg ON xg.issue_id = xi.id \
               JOIN lots xl ON xl.id = xg.lot_id \
               WHERE xi.production_order_id = o.id AND xi.status = 'POSTED' \
                 AND xg.expired_use_at IS NOT NULL ORDER BY xl.lot_code) AS used_expired_lots, \
         b.id AS bom_id, b.version AS bom_version, b.status AS bom_status, \
         cu.id AS created_by_id, cu.username AS created_by_username, \
         cu.email AS created_by_email, \
         ru.id AS released_by_id, ru.username AS released_by_username, \
         ru.email AS released_by_email, \
         mu.id AS completed_by_id, mu.username AS completed_by_username, \
         mu.email AS completed_by_email, \
         xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
         xu.email AS cancelled_by_email, {ITEM_COLUMNS} \
         FROM production_orders o \
         JOIN boms b ON b.id = o.bom_id \
         JOIN items i ON i.id = o.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         JOIN users cu ON cu.id = o.created_by \
         LEFT JOIN users ru ON ru.id = o.released_by \
         LEFT JOIN users mu ON mu.id = o.completed_by \
         LEFT JOIN users xu ON xu.id = o.cancelled_by"
    )
});

const ISSUED_FOR_MATERIAL: &str = "-m.qty_base \
     * COALESCE(gil.substitute_for_qty / (gil.planned_qty * gil.conversion_factor), 1)";
const RETURNED_FOR_MATERIAL: &str = "m.qty_base * COALESCE(rl.substitute_for_qty / rl.qty_base, 1)";

pub(crate) static MATERIAL_ISSUED: LazyLock<String> = LazyLock::new(|| {
    format!(
        "COALESCE((SELECT round(sum({ISSUED_FOR_MATERIAL}), 6) FROM inventory_movements m \
         JOIN stock_issue_lines gil ON gil.id = m.issue_line_id \
         WHERE gil.production_order_material_id = pm.id), 0)"
    )
});
pub(crate) static MATERIAL_RETURNED: LazyLock<String> = LazyLock::new(|| {
    format!(
        "COALESCE((SELECT round(sum({RETURNED_FOR_MATERIAL}), 6) FROM inventory_movements m \
         JOIN production_return_lines rl ON rl.id = m.production_return_line_id \
         WHERE rl.material_id = pm.id), 0)"
    )
});

static SELECT_SUBSTITUTES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT gil.production_order_material_id AS material_id, gil.id AS issue_line_id, \
         gi.id AS issue_id, gi.issue_number, i.is_lot_managed, l.id AS lot_id, l.lot_code, \
         gil.qty_base, \
         round(gil.qty_base * gil.substitute_for_qty \
               / (gil.planned_qty * gil.conversion_factor), 6) AS for_qty_base, \
         gil.substitute_reason AS reason, gil.substitute_at AS allowed_at, \
         su.id AS allowed_by_id, su.username AS allowed_by_username, \
         su.email AS allowed_by_email, {ITEM_COLUMNS} \
         FROM stock_issue_lines gil \
         JOIN stock_issues gi ON gi.id = gil.issue_id \
         JOIN lots l ON l.id = gil.lot_id \
         JOIN items i ON i.id = gil.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         LEFT JOIN users su ON su.id = gil.substitute_by \
         WHERE gi.production_order_id = $1 AND gi.status = 'POSTED' \
           AND gil.substitute_reason IS NOT NULL \
         ORDER BY gi.issued_at, gi.issue_number, gil.line_no"
    )
});

static SELECT_MATERIALS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT pm.id, pm.line_no, pp.code AS phase_code, pm.standard_qty_base, pm.scrap_rate, \
         pm.required_qty_base, pm.used_qty_base, pm.damaged_qty_base, pm.variance_notes, \
         i.is_stock_tracked, i.is_lot_managed, \
         {issued} AS issued_qty_base, {returned} AS returned_qty_base, {ITEM_COLUMNS} \
         FROM production_order_materials pm \
         LEFT JOIN production_order_phases pp ON pp.id = pm.phase_id \
         JOIN items i ON i.id = pm.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         WHERE pm.order_id = $1 ORDER BY pp.seq NULLS FIRST, pm.line_no",
        issued = MATERIAL_ISSUED.as_str(),
        returned = MATERIAL_RETURNED.as_str()
    )
});

static SELECT_RESERVATIONS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT r.id, r.qty_base, r.weighed_qty_base, r.status, r.created_at, r.updated_at, \
         cu.id AS created_by_id, cu.username AS created_by_username, \
         cu.email AS created_by_email, \
         {ITEM_COLUMNS}, {LOT_SUMMARY_COLUMNS}, {BIN_COLUMNS} \
         FROM stock_reservations r \
         JOIN users cu ON cu.id = r.created_by \
         JOIN lots l ON l.id = r.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN items i ON i.id = r.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         JOIN storage_bins sb ON sb.id = r.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         WHERE r.production_order_id = $1 AND r.status = 'ACTIVE' \
         ORDER BY i.code, l.lot_code, lo.code, z.code, sb.code"
    )
});

static SELECT_LOSSES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT x.id, x.issue_line_id, x.qty_base, x.created_at, l.id AS lot_id, l.lot_code, \
         cu.id AS created_by_id, cu.username AS created_by_username, \
         cu.email AS created_by_email, {ITEM_COLUMNS} \
         FROM production_order_losses x \
         JOIN users cu ON cu.id = x.created_by \
         JOIN lots l ON l.id = x.lot_id \
         JOIN items i ON i.id = x.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         WHERE x.production_order_id = $1 ORDER BY x.id"
    )
});

const SELECT_ISSUES: &str = "SELECT gi.id, gi.issue_number, gi.status, gi.issued_at, \
     (SELECT count(*) FROM stock_issue_lines x WHERE x.issue_id = gi.id) AS line_count \
     FROM stock_issues gi WHERE gi.production_order_id = $1 \
     ORDER BY gi.issued_at, gi.issue_number";

const SELECT_RETURNS: &str = "SELECT rt.id, rt.return_number, rt.returned_at, rt.status, \
     rt.notes, rt.cancelled_at, rt.cancel_reason, rt.created_at, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email \
     FROM production_returns rt \
     JOIN users cu ON cu.id = rt.created_by \
     LEFT JOIN users xu ON xu.id = rt.cancelled_by \
     WHERE rt.production_order_id = $1 ORDER BY rt.returned_at, rt.return_number";

static SELECT_RETURN_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT rl.id, rl.return_id, rl.line_no, rl.material_id, rl.uom_id, rl.uom_code, \
         rl.uom_name, rl.conversion_factor, rl.qty, rl.qty_base, rl.notes, \
         {ITEM_COLUMNS}, {LOT_SUMMARY_COLUMNS}, {BIN_COLUMNS} \
         FROM production_return_lines rl \
         JOIN production_returns rt ON rt.id = rl.return_id \
         JOIN lots l ON l.id = rl.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN items i ON i.id = rl.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         JOIN storage_bins sb ON sb.id = rl.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         WHERE rt.production_order_id = $1 ORDER BY rl.return_id, rl.line_no"
    )
});

static SELECT_RECEIPT: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT pr.id, pr.receipt_number, pr.uom_id, pr.uom_code, pr.uom_name, \
         pr.conversion_factor, pr.qty, pr.qty_base, pr.unit_cost_vnd, pr.received_at, pr.notes, \
         pr.created_at, l.mfg_date, \
         cu.id AS created_by_id, cu.username AS created_by_username, \
         cu.email AS created_by_email, {LOT_SUMMARY_COLUMNS}, {BIN_COLUMNS} \
         FROM production_receipts pr \
         JOIN users cu ON cu.id = pr.created_by \
         JOIN lots l ON l.id = pr.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN storage_bins sb ON sb.id = pr.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         WHERE pr.production_order_id = $1"
    )
});

pub(crate) static ELIGIBLE_STOCK: LazyLock<String> = LazyLock::new(|| {
    format!(
        "l.status = 'RELEASED' AND NOT COALESCE(l.retest_date <= {TODAY_VN}, FALSE) \
         AND sb.bin_type = 'PRESERVATION' AND sb.is_active AND z.is_active AND lo.is_active \
         AND NOT COALESCE(COALESCE(l.expiry_date, vl.expiry_date) <= $2::DATE, FALSE) \
     AND NOT EXISTS (SELECT 1 FROM stock_counts sc \
                     WHERE sc.status = 'COUNTING' AND sc.location_id = z.location_id \
                       AND (sc.zone_id IS NULL OR sc.zone_id = z.id) \
                       AND (sc.storage_bin_id IS NULL OR sc.storage_bin_id = sb.id))"
    )
});

static SELECT_MATERIAL_STATUS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "WITH req AS ( \
             SELECT pm.item_id, sum(pm.required_qty_base) AS qty \
             FROM production_order_materials pm JOIN items i ON i.id = pm.item_id \
             WHERE pm.order_id = $1 AND i.is_stock_tracked GROUP BY pm.item_id), \
         iss AS ( \
             SELECT pm.item_id, round(sum({ISSUED_FOR_MATERIAL}), 6) AS qty \
             FROM inventory_movements m \
             JOIN stock_issue_lines gil ON gil.id = m.issue_line_id \
             JOIN production_order_materials pm ON pm.id = gil.production_order_material_id \
             WHERE pm.order_id = $1 GROUP BY pm.item_id), \
         ret AS ( \
             SELECT pm.item_id, round(sum({RETURNED_FOR_MATERIAL}), 6) AS qty \
             FROM inventory_movements m \
             JOIN production_return_lines rl ON rl.id = m.production_return_line_id \
             JOIN production_order_materials pm ON pm.id = rl.material_id \
             WHERE pm.order_id = $1 GROUP BY pm.item_id), \
         res AS ( \
             SELECT item_id, sum(qty_base) AS qty FROM stock_reservations \
             WHERE production_order_id = $1 AND status = 'ACTIVE' GROUP BY item_id), \
         avl AS ( \
             SELECT sbal.item_id, sum(sbal.qty_base - sbal.reserved_qty_base) AS qty \
             FROM stock_balances sbal \
             JOIN lots l ON l.id = sbal.lot_id \
             LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
             JOIN storage_bins sb ON sb.id = sbal.storage_bin_id \
             JOIN warehouse_zones z ON z.id = sb.zone_id \
             JOIN locations lo ON lo.id = z.location_id \
             WHERE sbal.item_id IN (SELECT item_id FROM req) \
               AND sbal.qty_base > sbal.reserved_qty_base AND {eligible} \
             GROUP BY sbal.item_id) \
         SELECT req.qty AS required_qty_base, \
                COALESCE(iss.qty, 0) - COALESCE(ret.qty, 0) AS issued_qty_base, \
                COALESCE(res.qty, 0) AS reserved_qty_base, \
                COALESCE(avl.qty, 0) AS available_qty_base, i.is_lot_managed, {ITEM_COLUMNS} \
         FROM req JOIN items i ON i.id = req.item_id JOIN uoms bu ON bu.id = i.base_uom_id \
         LEFT JOIN iss ON iss.item_id = req.item_id \
         LEFT JOIN ret ON ret.item_id = req.item_id \
         LEFT JOIN res ON res.item_id = req.item_id \
         LEFT JOIN avl ON avl.item_id = req.item_id \
         ORDER BY i.code",
        eligible = ELIGIBLE_STOCK.as_str()
    )
});

static SELECT_RESERVE_LOTS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT l.id, l.item_id, l.status, \
         COALESCE(COALESCE(l.expiry_date, vl.expiry_date) <= $2::DATE, FALSE), \
         COALESCE(l.retest_date <= {TODAY_VN}, FALSE) \
         FROM lots l LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         WHERE l.id = ANY($1) ORDER BY l.id FOR SHARE OF l"
    )
});

static SELECT_RESERVE_CANDIDATES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT sbal.lot_id, sbal.storage_bin_id FROM stock_balances sbal \
         JOIN lots l ON l.id = sbal.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN storage_bins sb ON sb.id = sbal.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         WHERE sbal.item_id = $1 AND sbal.qty_base > sbal.reserved_qty_base \
           AND {eligible} \
         ORDER BY COALESCE(l.expiry_date, vl.expiry_date) NULLS LAST, l.received_at, \
                  l.lot_code, lo.code, z.code, sb.code",
        eligible = ELIGIBLE_STOCK.as_str()
    )
});

#[derive(sqlx::FromRow)]
struct OrderRow {
    id: Uuid,
    order_number: String,
    production_type: String,
    batch_no: String,
    market_lot_code: Option<String>,
    planned_qty: Decimal,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    planned_qty_base: Decimal,
    planned_start: NaiveDate,
    planned_end: NaiveDate,
    status: String,
    notes: Option<String>,
    produced_qty_base: Option<Decimal>,
    released_at: Option<DateTime<Utc>>,
    completed_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    used_expired_lots: Vec<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    bom_id: Uuid,
    bom_version: i32,
    bom_status: String,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    released_by_id: Option<Uuid>,
    released_by_username: Option<String>,
    released_by_email: Option<String>,
    completed_by_id: Option<Uuid>,
    completed_by_username: Option<String>,
    completed_by_email: Option<String>,
    cancelled_by_id: Option<Uuid>,
    cancelled_by_username: Option<String>,
    cancelled_by_email: Option<String>,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<OrderRow> for ProductionOrderRecord {
    type Error = DomainError;
    fn try_from(r: OrderRow) -> Result<Self, Self::Error> {
        Ok(ProductionOrderRecord {
            id: r.id,
            order_number: r.order_number,
            production_type: ProductionType::from_str(&r.production_type)?,
            item: r.item.try_into()?,
            bom: BomRef {
                id: r.bom_id,
                version: r.bom_version,
                status: BomStatus::from_str(&r.bom_status)?,
            },
            batch_no: r.batch_no,
            market_lot_code: r.market_lot_code,
            planned_qty: r.planned_qty,
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor,
            planned_qty_base: r.planned_qty_base,
            planned_start: r.planned_start,
            planned_end: r.planned_end,
            status: ProductionOrderStatus::from_str(&r.status)?,
            notes: r.notes,
            produced_qty_base: r.produced_qty_base,
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
            released_by: user_ref(
                r.released_by_id,
                r.released_by_username,
                r.released_by_email,
            ),
            released_at: r.released_at,
            completed_by: user_ref(
                r.completed_by_id,
                r.completed_by_username,
                r.completed_by_email,
            ),
            completed_at: r.completed_at,
            cancelled_by: user_ref(
                r.cancelled_by_id,
                r.cancelled_by_username,
                r.cancelled_by_email,
            ),
            cancelled_at: r.cancelled_at,
            cancel_reason: r.cancel_reason,
            used_expired_lots: r.used_expired_lots,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct MaterialRow {
    id: Uuid,
    line_no: i32,
    phase_code: Option<String>,
    standard_qty_base: Decimal,
    scrap_rate: Decimal,
    required_qty_base: Decimal,
    used_qty_base: Option<Decimal>,
    damaged_qty_base: Option<Decimal>,
    variance_notes: Option<String>,
    is_stock_tracked: bool,
    is_lot_managed: bool,
    issued_qty_base: Decimal,
    returned_qty_base: Decimal,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<MaterialRow> for OrderMaterialRecord {
    type Error = DomainError;
    fn try_from(r: MaterialRow) -> Result<Self, Self::Error> {
        Ok(OrderMaterialRecord {
            id: r.id,
            line_no: r.line_no,
            phase_code: r.phase_code,
            item: r.item.try_into()?,
            is_stock_tracked: r.is_stock_tracked,
            is_lot_managed: r.is_lot_managed,
            standard_qty_base: r.standard_qty_base,
            scrap_rate: r.scrap_rate,
            required_qty_base: r.required_qty_base,
            issued_qty_base: r.issued_qty_base.normalize(),
            returned_qty_base: r.returned_qty_base.normalize(),
            used_qty_base: r.used_qty_base,
            damaged_qty_base: r.damaged_qty_base,
            variance_notes: r.variance_notes,
            substitutes: Vec::new(),
        })
    }
}

#[derive(sqlx::FromRow)]
struct SubstituteRow {
    material_id: Uuid,
    issue_line_id: Uuid,
    issue_id: Uuid,
    issue_number: String,
    is_lot_managed: bool,
    lot_id: Uuid,
    lot_code: String,
    qty_base: Decimal,
    for_qty_base: Decimal,
    reason: String,
    allowed_at: Option<DateTime<Utc>>,
    allowed_by_id: Option<Uuid>,
    allowed_by_username: Option<String>,
    allowed_by_email: Option<String>,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<SubstituteRow> for MaterialSubstitute {
    type Error = DomainError;
    fn try_from(r: SubstituteRow) -> Result<Self, Self::Error> {
        Ok(MaterialSubstitute {
            issue_line_id: r.issue_line_id,
            issue_id: r.issue_id,
            issue_number: r.issue_number,
            item: r.item.try_into()?,
            is_lot_managed: r.is_lot_managed,
            lot_id: r.lot_id,
            lot_code: r.lot_code,
            qty_base: r.qty_base,
            for_qty_base: r.for_qty_base,
            reason: r.reason,
            allowed_by: user_ref(r.allowed_by_id, r.allowed_by_username, r.allowed_by_email),
            allowed_at: r.allowed_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ReservationRow {
    id: Uuid,
    qty_base: Decimal,
    weighed_qty_base: Decimal,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    #[sqlx(flatten)]
    item: ItemCols,
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    bin: BinCols,
}

#[derive(sqlx::FromRow)]
struct LossRow {
    id: Uuid,
    issue_line_id: Uuid,
    qty_base: Decimal,
    created_at: DateTime<Utc>,
    lot_id: Uuid,
    lot_code: String,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<LossRow> for OrderLossRecord {
    type Error = DomainError;
    fn try_from(r: LossRow) -> Result<Self, Self::Error> {
        Ok(OrderLossRecord {
            id: r.id,
            issue_line_id: r.issue_line_id,
            item: r.item.try_into()?,
            lot_id: r.lot_id,
            lot_code: r.lot_code,
            qty_base: r.qty_base,
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
            created_at: r.created_at,
        })
    }
}

impl TryFrom<ReservationRow> for ReservationRecord {
    type Error = DomainError;
    fn try_from(r: ReservationRow) -> Result<Self, Self::Error> {
        Ok(ReservationRecord {
            id: r.id,
            item: r.item.try_into()?,
            lot: r.lot.try_into()?,
            bin: r.bin.try_into()?,
            qty_base: r.qty_base,
            weighed_qty_base: r.weighed_qty_base,
            status: ReservationStatus::from_str(&r.status)?,
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ReturnRow {
    id: Uuid,
    return_number: String,
    returned_at: DateTime<Utc>,
    status: String,
    notes: Option<String>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    created_at: DateTime<Utc>,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    cancelled_by_id: Option<Uuid>,
    cancelled_by_username: Option<String>,
    cancelled_by_email: Option<String>,
}

#[derive(sqlx::FromRow)]
struct ReturnLineRow {
    id: Uuid,
    return_id: Uuid,
    line_no: i32,
    material_id: Uuid,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    qty: Decimal,
    qty_base: Decimal,
    notes: Option<String>,
    #[sqlx(flatten)]
    item: ItemCols,
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    bin: BinCols,
}

#[derive(sqlx::FromRow)]
struct ReceiptRow {
    id: Uuid,
    receipt_number: String,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    qty: Decimal,
    qty_base: Decimal,
    unit_cost_vnd: Decimal,
    received_at: DateTime<Utc>,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    mfg_date: Option<NaiveDate>,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    bin: BinCols,
}

#[derive(sqlx::FromRow)]
struct StatusRow {
    required_qty_base: Decimal,
    issued_qty_base: Decimal,
    reserved_qty_base: Decimal,
    available_qty_base: Decimal,
    is_lot_managed: bool,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<StatusRow> for MaterialShortage {
    type Error = DomainError;
    fn try_from(r: StatusRow) -> Result<Self, Self::Error> {
        let mut short = r.required_qty_base - r.issued_qty_base - r.reserved_qty_base;
        if r.is_lot_managed {
            short -= r.available_qty_base;
        }
        Ok(MaterialShortage {
            item: r.item.try_into()?,
            is_lot_managed: r.is_lot_managed,
            required_qty_base: r.required_qty_base.normalize(),
            issued_qty_base: r.issued_qty_base.normalize(),
            reserved_qty_base: r.reserved_qty_base.normalize(),
            available_qty_base: r.available_qty_base.normalize(),
            short_qty_base: short.max(Decimal::ZERO).normalize(),
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &ProductionOrderFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &[
                "o.order_number",
                "o.batch_no",
                "i.code",
                "i.name",
                "i.alias",
                "o.notes",
            ],
            q,
        );
    }
    if let Some(status) = f.status {
        cond.next(qb).push("o.status = ").push_bind(status.as_str());
    }
    if let Some(t) = f.production_type {
        cond.next(qb)
            .push("o.production_type = ")
            .push_bind(t.as_str());
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb).push("o.item_id = ").push_bind(item_id);
    }
    if let Some(bom_id) = f.bom_id {
        cond.next(qb).push("o.bom_id = ").push_bind(bom_id);
    }
    if let Some(material) = f.material_item_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM production_order_materials x WHERE x.order_id = o.id \
                 AND x.item_id = ",
            )
            .push_bind(material)
            .push(")");
    }
    if let Some(from) = f.planned_from {
        cond.next(qb).push("o.planned_start >= ").push_bind(from);
    }
    if let Some(to) = f.planned_to {
        cond.next(qb).push("o.planned_start <= ").push_bind(to);
    }
}

fn order_order_by(f: &ProductionOrderFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            ProductionOrderSort::OrderNumber => ("o.order_number", ""),
            ProductionOrderSort::PlannedStart => ("o.planned_start", ""),
            ProductionOrderSort::PlannedEnd => ("o.planned_end", ""),
            ProductionOrderSort::Status => (
                "CASE o.status WHEN 'DRAFT' THEN 0 WHEN 'RELEASED' THEN 1 \
                 WHEN 'IN_PROGRESS' THEN 2 WHEN 'COMPLETED' THEN 3 ELSE 4 END",
                "",
            ),
            ProductionOrderSort::CreatedAt => ("o.created_at", ""),
            ProductionOrderSort::UpdatedAt => ("o.updated_at", ""),
        },
        "o.id",
    )
}

pub(crate) async fn fetch_record(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<ProductionOrderRecord>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_ORDER.as_str());
    qb.push(" WHERE o.id = ").push_bind(id);
    let row: Option<OrderRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    row.map(ProductionOrderRecord::try_from)
        .transpose()
        .map_err(RepoError::from)
}

pub(crate) async fn fetch_records(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<Vec<ProductionOrderRecord>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_ORDER.as_str());
    qb.push(" WHERE o.id = ANY(")
        .push_bind(ids.to_vec())
        .push(") ORDER BY o.order_number");
    let rows: Vec<OrderRow> = qb
        .build_query_as()
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(ProductionOrderRecord::try_from)
        .collect::<Result<_, _>>()?)
}

async fn fetch_materials(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Vec<OrderMaterialRecord>, RepoError> {
    let rows: Vec<MaterialRow> = sqlx::query_as(SELECT_MATERIALS.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let substitutes: Vec<SubstituteRow> = sqlx::query_as(SELECT_SUBSTITUTES.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let mut by_material: HashMap<Uuid, Vec<MaterialSubstitute>> = HashMap::new();
    for s in substitutes {
        by_material
            .entry(s.material_id)
            .or_default()
            .push(s.try_into()?);
    }
    rows.into_iter()
        .map(|r| {
            let substitutes = by_material.remove(&r.id).unwrap_or_default();
            Ok(OrderMaterialRecord {
                substitutes,
                ..r.try_into()?
            })
        })
        .collect()
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<ProductionOrderDetail>, RepoError> {
    let Some(order) = fetch_record(conn, id).await? else {
        return Ok(None);
    };
    let phases: Vec<(Uuid, i32, String)> = sqlx::query_as(
        "SELECT id, seq, code FROM production_order_phases WHERE order_id = $1 ORDER BY seq",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let process_doc: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT CASE WHEN o.status = 'DRAFT' THEN b.process_doc ELSE o.process_doc END \
             FROM production_orders o JOIN boms b ON b.id = o.bom_id WHERE o.id = $1",
    )
    .bind(id)
    .fetch_one(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let materials = fetch_materials(conn, id).await?;
    let reservations: Vec<ReservationRow> = sqlx::query_as(SELECT_RESERVATIONS.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let issues: Vec<(Uuid, String, String, DateTime<Utc>, i64)> = sqlx::query_as(SELECT_ISSUES)
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let returns: Vec<ReturnRow> = sqlx::query_as(SELECT_RETURNS)
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let return_lines: Vec<ReturnLineRow> = sqlx::query_as(SELECT_RETURN_LINES.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let receipt: Option<ReceiptRow> = sqlx::query_as(SELECT_RECEIPT.as_str())
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;

    let losses: Vec<LossRow> = sqlx::query_as(SELECT_LOSSES.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;

    let mut lines_by_return: HashMap<Uuid, Vec<ProductionReturnLineRecord>> = HashMap::new();
    for r in return_lines {
        lines_by_return
            .entry(r.return_id)
            .or_default()
            .push(ProductionReturnLineRecord {
                id: r.id,
                line_no: r.line_no,
                material_id: r.material_id,
                item: r.item.try_into()?,
                lot: r.lot.try_into()?,
                bin: r.bin.try_into()?,
                uom_id: r.uom_id,
                uom_code: r.uom_code,
                uom_name: r.uom_name,
                conversion_factor: r.conversion_factor,
                qty: r.qty,
                qty_base: r.qty_base,
                notes: r.notes,
            });
    }
    Ok(Some(ProductionOrderDetail {
        order,
        phases: phases
            .into_iter()
            .map(|(id, seq, code)| OrderPhaseRecord { id, seq, code })
            .collect(),
        process_doc,
        materials,
        reservations: reservations
            .into_iter()
            .map(ReservationRecord::try_from)
            .collect::<Result<_, _>>()?,
        issues: issues
            .into_iter()
            .map(|(id, issue_number, status, issued_at, line_count)| {
                Ok(OrderIssueRef {
                    id,
                    issue_number,
                    status: StockDocStatus::from_str(&status)?,
                    issued_at,
                    line_count: count(line_count),
                })
            })
            .collect::<Result<_, DomainError>>()?,
        returns: returns
            .into_iter()
            .map(|r| {
                Ok(ProductionReturnRecord {
                    lines: lines_by_return.remove(&r.id).unwrap_or_default(),
                    id: r.id,
                    return_number: r.return_number,
                    returned_at: r.returned_at,
                    status: StockDocStatus::from_str(&r.status)?,
                    notes: r.notes,
                    created_by: UserRef {
                        id: r.created_by_id,
                        username: r.created_by_username,
                        email: r.created_by_email,
                    },
                    cancelled_by: user_ref(
                        r.cancelled_by_id,
                        r.cancelled_by_username,
                        r.cancelled_by_email,
                    ),
                    cancelled_at: r.cancelled_at,
                    cancel_reason: r.cancel_reason,
                    created_at: r.created_at,
                })
            })
            .collect::<Result<_, DomainError>>()?,
        losses: losses
            .into_iter()
            .map(OrderLossRecord::try_from)
            .collect::<Result<_, _>>()?,
        receipt: receipt
            .map(|r| {
                Ok::<_, DomainError>(ProductionReceiptRecord {
                    id: r.id,
                    receipt_number: r.receipt_number,
                    lot: r.lot.try_into()?,
                    mfg_date: r.mfg_date,
                    bin: r.bin.try_into()?,
                    uom_id: r.uom_id,
                    uom_code: r.uom_code,
                    uom_name: r.uom_name,
                    conversion_factor: r.conversion_factor,
                    qty: r.qty,
                    qty_base: r.qty_base,
                    unit_cost_vnd: r.unit_cost_vnd,
                    received_at: r.received_at,
                    notes: r.notes,
                    created_by: UserRef {
                        id: r.created_by_id,
                        username: r.created_by_username,
                        email: r.created_by_email,
                    },
                    created_at: r.created_at,
                })
            })
            .transpose()?,
    }))
}

pub(crate) async fn refetch(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<ProductionOrderDetail, RepoError> {
    fetch_detail(conn, id).await?.ok_or(RepoError::NotFound)
}

pub(crate) async fn material_status(
    conn: &mut PgConnection,
    id: Uuid,
    planned_end: NaiveDate,
) -> Result<Vec<MaterialShortage>, RepoError> {
    let rows: Vec<StatusRow> = sqlx::query_as(SELECT_MATERIAL_STATUS.as_str())
        .bind(id)
        .bind(planned_end)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(MaterialShortage::try_from)
        .collect::<Result<_, _>>()?)
}

pub(crate) async fn semi_finished_expiries(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Vec<NaiveDate>, RepoError> {
    sqlx::query_scalar(
        "SELECT COALESCE(l.expiry_date, vl.expiry_date) FROM lots l \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN items i ON i.id = l.item_id \
         WHERE i.item_type = 'SEMI_FINISHED' \
           AND COALESCE(l.expiry_date, vl.expiry_date) IS NOT NULL \
           AND l.id IN ( \
               SELECT m.lot_id FROM inventory_movements m \
               JOIN stock_issue_lines gil ON gil.id = m.issue_line_id \
               JOIN stock_issues gi ON gi.id = gil.issue_id \
               WHERE gi.production_order_id = $1 \
               GROUP BY m.lot_id HAVING sum(m.qty_base) < 0)",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

pub(crate) struct LockedOrder {
    number: String,
    production_type: ProductionType,
    status: ProductionOrderStatus,
    item_id: Uuid,
    bom_id: Uuid,
    batch_no: String,
    market_lot_code: Option<String>,
    planned_qty_base: Decimal,
    planned_start: NaiveDate,
    planned_end: NaiveDate,
}

type LockedOrderRow = (
    String,
    String,
    String,
    Uuid,
    Uuid,
    String,
    Option<String>,
    Decimal,
    NaiveDate,
    NaiveDate,
);

async fn lock_order(conn: &mut PgConnection, id: Uuid) -> Result<Option<LockedOrder>, RepoError> {
    let row: Option<LockedOrderRow> = sqlx::query_as(
        "SELECT order_number, production_type, status, item_id, bom_id, batch_no, \
         market_lot_code, planned_qty_base, planned_start, planned_end FROM production_orders \
         WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    row.map(
        |(number, t, status, item_id, bom_id, batch_no, market_lot_code, planned, start, end)| {
            Ok(LockedOrder {
                number,
                production_type: ProductionType::from_str(&t)?,
                status: ProductionOrderStatus::from_str(&status)?,
                item_id,
                bom_id,
                batch_no,
                market_lot_code,
                planned_qty_base: planned,
                planned_start: start,
                planned_end: end,
            })
        },
    )
    .transpose()
}

pub(crate) async fn lock_with(
    conn: &mut PgConnection,
    id: Uuid,
    ok: impl Fn(ProductionOrderStatus) -> bool,
) -> Result<Result<LockedOrder, OrderWrite<()>>, RepoError> {
    Ok(match lock_order(conn, id).await? {
        None => Err(OrderWrite::NotFound),
        Some(o) if !ok(o.status) => Err(OrderWrite::WrongStatus(o.status)),
        Some(o) => Ok(o),
    })
}

pub(crate) fn retype<T>(w: OrderWrite<()>) -> OrderWrite<T> {
    match w {
        OrderWrite::Done(()) => unreachable!("chỉ đổi kiểu cho kết quả lỗi"),
        OrderWrite::NotFound => OrderWrite::NotFound,
        OrderWrite::WrongStatus(s) => OrderWrite::WrongStatus(s),
        OrderWrite::Rejected(p) => OrderWrite::Rejected(p),
        OrderWrite::Shortfall(s) => OrderWrite::Shortfall(s),
        OrderWrite::BinsCounting(b) => OrderWrite::BinsCounting(b),
        OrderWrite::ReservationNotFound => OrderWrite::ReservationNotFound,
        OrderWrite::ReturnNotFound => OrderWrite::ReturnNotFound,
        OrderWrite::ReturnWrongStatus(s) => OrderWrite::ReturnWrongStatus(s),
    }
}

fn unit_problem(r: UnitRejection) -> OrderProblem {
    match r {
        UnitRejection::NotUsable => OrderProblem::UomNotUsable,
        UnitRejection::FactorTooPrecise => OrderProblem::FactorTooPrecise,
    }
}

async fn pick_bom(
    conn: &mut PgConnection,
    bom_id: Option<Uuid>,
    item_id: Option<Uuid>,
    start: NaiveDate,
) -> Result<Result<(Uuid, Uuid, ProductionType), OrderProblem>, RepoError> {
    let row: Option<(Uuid, Uuid, String, String, bool)> = match bom_id {
        Some(id) => sqlx::query_as(
            "SELECT id, item_id, production_type, status, \
             daterange(effective_from, effective_to, '[)') @> $2::DATE \
             FROM boms WHERE id = $1 FOR SHARE",
        )
        .bind(id)
        .bind(start)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?,
        None => sqlx::query_as(
            "SELECT id, item_id, production_type, status, TRUE FROM boms \
             WHERE item_id = $1 AND status = 'ACTIVE' \
             AND daterange(effective_from, effective_to, '[)') @> $2::DATE FOR SHARE",
        )
        .bind(item_id)
        .bind(start)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?,
    };
    let Some((id, bom_item, t, status, effective)) = row else {
        return Ok(Err(if bom_id.is_some() {
            OrderProblem::BomNotFound
        } else {
            OrderProblem::NoActiveBom
        }));
    };
    let status = BomStatus::from_str(&status)?;
    if item_id.is_some_and(|i| i != bom_item) {
        return Ok(Err(OrderProblem::BomItemMismatch));
    }
    if status != BomStatus::Active {
        return Ok(Err(OrderProblem::BomNotActive(status)));
    }
    if !effective {
        return Ok(Err(OrderProblem::BomNotEffective));
    }
    Ok(Ok((id, bom_item, ProductionType::from_str(&t)?)))
}

async fn batch_no_taken(
    conn: &mut PgConnection,
    batch_no: &str,
    except_order: Option<Uuid>,
) -> Result<bool, RepoError> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM lots WHERE lot_code = $1) \
         OR EXISTS (SELECT 1 FROM production_orders WHERE batch_no = $1 \
                    AND id IS DISTINCT FROM $2)",
    )
    .bind(batch_no)
    .bind(except_order)
    .fetch_one(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

fn batch_taken_or<T>(e: RepoError) -> Result<OrderWrite<T>, RepoError> {
    match e {
        RepoError::UniqueViolation(c) if c == UQ_PRODUCTION_ORDERS_BATCH_NO => {
            Ok(OrderWrite::Rejected(vec![OrderProblem::BatchNoTaken]))
        }
        e => Err(e),
    }
}

async fn remaining_by_item(
    conn: &mut PgConnection,
    order_id: Uuid,
    planned_end: NaiveDate,
) -> Result<HashMap<Uuid, (Decimal, bool)>, RepoError> {
    Ok(material_status(conn, order_id, planned_end)
        .await?
        .into_iter()
        .map(|s| {
            let left =
                (s.required_qty_base - s.issued_qty_base - s.reserved_qty_base).max(Decimal::ZERO);
            (s.item.id, (left, s.is_lot_managed))
        })
        .collect())
}

async fn upsert_reservation(
    conn: &mut PgConnection,
    order_id: Uuid,
    item_id: Uuid,
    lot_id: Uuid,
    bin_id: Uuid,
    qty: Decimal,
    user_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query(
        "INSERT INTO stock_reservations (production_order_id, item_id, lot_id, storage_bin_id, \
         qty_base, created_by) VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (production_order_id, lot_id, storage_bin_id) WHERE status = 'ACTIVE' \
         DO UPDATE SET qty_base = stock_reservations.qty_base + EXCLUDED.qty_base",
    )
    .bind(order_id)
    .bind(item_id)
    .bind(lot_id)
    .bind(bin_id)
    .bind(qty)
    .bind(user_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn reserve_stock(
    conn: &mut PgConnection,
    order_id: Uuid,
    planned_end: NaiveDate,
    user_id: Uuid,
    requests: &[ReservationRequest],
) -> Result<Result<Vec<MaterialShortage>, Vec<OrderProblem>>, RepoError> {
    use ReservationProblem as RP;
    let mut remaining = remaining_by_item(conn, order_id, planned_end).await?;

    if !requests.is_empty() {
        let bin_ids: Vec<Uuid> = requests.iter().map(|r| r.storage_bin_id).collect();
        let bins = lock_bins(conn, &bin_ids).await?;
        let mut lot_ids: Vec<Uuid> = requests.iter().map(|r| r.lot_id).collect();
        lot_ids.sort_unstable();
        lot_ids.dedup();
        let lots: HashMap<Uuid, (Uuid, LotStatus, bool, bool)> =
            sqlx::query_as::<_, (Uuid, Uuid, String, bool, bool)>(SELECT_RESERVE_LOTS.as_str())
                .bind(&lot_ids)
                .bind(planned_end)
                .fetch_all(&mut *conn)
                .await
                .map_err(map_sqlx_error)?
                .into_iter()
                .map(|(id, item, status, expired, retest_due)| {
                    Ok((
                        id,
                        (item, LotStatus::from_str(&status)?, expired, retest_due),
                    ))
                })
                .collect::<Result<_, DomainError>>()?;
        let keys: Vec<(Uuid, Uuid)> = requests
            .iter()
            .map(|r| (r.lot_id, r.storage_bin_id))
            .collect();
        lock_balances(conn, keys.iter().copied()).await?;
        let (klots, kbins): (Vec<Uuid>, Vec<Uuid>) = keys.iter().copied().unzip();
        let mut free: HashMap<(Uuid, Uuid), Decimal> = sqlx::query_as::<_, (Uuid, Uuid, Decimal)>(
            "SELECT lot_id, storage_bin_id, qty_base - reserved_qty_base FROM stock_balances \
                 WHERE (lot_id, storage_bin_id) IN (SELECT * FROM UNNEST($1::UUID[], $2::UUID[]))",
        )
        .bind(&klots)
        .bind(&kbins)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?
        .into_iter()
        .map(|(l, b, q)| ((l, b), q))
        .collect();

        let mut problems = Vec::new();
        let mut accepted = Vec::new();
        for (index, req) in (1..).zip(requests) {
            let problem = |p| OrderProblem::Reservation { index, problem: p };
            let Some((item_id, status, expired, retest_due)) = lots.get(&req.lot_id).copied()
            else {
                problems.push(problem(RP::LotNotFound));
                continue;
            };
            let Some((left, _)) = remaining.get(&item_id).copied() else {
                problems.push(problem(RP::NotAMaterial));
                continue;
            };
            let p = match bins.get(&req.storage_bin_id) {
                _ if status != LotStatus::Released => Some(RP::LotStatus(status)),
                _ if retest_due => Some(RP::LotRetestDue),
                _ if expired => Some(RP::LotExpired),
                None => Some(RP::BinNotFound),
                Some(b) if b.bin_type != BinType::Preservation || !b.usable => {
                    Some(RP::BinTypeNotAllowed)
                }
                Some(b) if b.counting => Some(RP::BinCounting),
                Some(_) => None,
            };
            if let Some(p) = p {
                problems.push(problem(p));
                continue;
            }
            let key = (req.lot_id, req.storage_bin_id);
            let available = free.get(&key).copied().unwrap_or_default();
            if available < req.qty_base {
                problems.push(problem(RP::NotEnoughStock {
                    available: available.max(Decimal::ZERO).normalize(),
                }));
                continue;
            }
            if left < req.qty_base {
                problems.push(problem(RP::ExceedsRequirement {
                    remaining: left.normalize(),
                }));
                continue;
            }
            *free.entry(key).or_default() -= req.qty_base;
            if let Some(entry) = remaining.get_mut(&item_id) {
                entry.0 -= req.qty_base;
            }
            accepted.push((item_id, req));
        }
        if !problems.is_empty() {
            return Ok(Err(problems));
        }
        for (item_id, req) in accepted {
            upsert_reservation(
                conn,
                order_id,
                item_id,
                req.lot_id,
                req.storage_bin_id,
                req.qty_base,
                user_id,
            )
            .await?;
        }
    }

    let mut auto: Vec<(Uuid, Decimal)> = remaining
        .iter()
        .filter(|(_, (left, lot_managed))| *left > Decimal::ZERO && !lot_managed)
        .map(|(item, (left, _))| (*item, *left))
        .collect();
    auto.sort_unstable_by_key(|(item, _)| *item);
    for (item_id, mut left) in auto {
        let candidates: Vec<(Uuid, Uuid)> = sqlx::query_as(SELECT_RESERVE_CANDIDATES.as_str())
            .bind(item_id)
            .bind(planned_end)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        if candidates.is_empty() {
            continue;
        }
        let lot_ids: Vec<Uuid> = candidates.iter().map(|(l, _)| *l).collect();
        sqlx::query("SELECT id FROM lots WHERE id = ANY($1) ORDER BY id FOR SHARE")
            .bind(&lot_ids)
            .execute(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        lock_balances(conn, candidates.iter().copied()).await?;
        for (lot_id, bin_id) in candidates {
            if left <= Decimal::ZERO {
                break;
            }
            let free: Option<Decimal> = sqlx::query_scalar(
                "SELECT qty_base - reserved_qty_base FROM stock_balances \
                 WHERE lot_id = $1 AND storage_bin_id = $2",
            )
            .bind(lot_id)
            .bind(bin_id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
            let take = free.unwrap_or_default().min(left);
            if take <= Decimal::ZERO {
                continue;
            }
            upsert_reservation(conn, order_id, item_id, lot_id, bin_id, take, user_id).await?;
            left -= take;
        }
    }

    Ok(Ok(material_status(conn, order_id, planned_end)
        .await?
        .into_iter()
        .filter(|s| s.short_qty_base > Decimal::ZERO)
        .collect()))
}

pub(crate) async fn release_all_reservations(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<(), RepoError> {
    let keys: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT lot_id, storage_bin_id FROM stock_reservations \
         WHERE production_order_id = $1 AND status = 'ACTIVE'",
    )
    .bind(order_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    if keys.is_empty() {
        return Ok(());
    }
    lock_balances(conn, keys).await?;
    sqlx::query(
        "UPDATE stock_reservations SET status = 'RELEASED' \
         WHERE production_order_id = $1 AND status = 'ACTIVE'",
    )
    .bind(order_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn draft_issues(conn: &mut PgConnection, order_id: Uuid) -> Result<Vec<String>, RepoError> {
    sqlx::query_scalar(
        "SELECT issue_number FROM stock_issues WHERE production_order_id = $1 \
         AND status = 'DRAFT' ORDER BY issue_number",
    )
    .bind(order_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

async fn snapshot_bom(
    conn: &mut PgConnection,
    order_id: Uuid,
    bom_id: Uuid,
    planned_qty_base: Decimal,
) -> Result<(), RepoError> {
    let (output_qty_base, yield_rate): (Decimal, Decimal) =
        sqlx::query_as("SELECT output_qty_base, yield_rate FROM boms WHERE id = $1")
            .bind(bom_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    sqlx::query(
        "INSERT INTO production_order_phases (order_id, seq, code) \
         SELECT $2, seq, code FROM bom_phases WHERE bom_id = $1",
    )
    .bind(bom_id)
    .bind(order_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query(
        "UPDATE production_orders SET process_doc = (SELECT process_doc FROM boms WHERE id = $1) \
         WHERE id = $2",
    )
    .bind(bom_id)
    .bind(order_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    type LineRow = (Uuid, i32, Option<String>, Uuid, Decimal, Decimal, bool);
    let lines: Vec<LineRow> = sqlx::query_as(
        "SELECT bl.id, bl.line_no, ph.code, bl.component_item_id, bl.qty_base, bl.scrap_rate, \
         u.dimension IN ('COUNT', 'PACK') \
         FROM bom_lines bl LEFT JOIN bom_phases ph ON ph.id = bl.phase_id \
         JOIN items i ON i.id = bl.component_item_id JOIN uoms u ON u.id = i.base_uom_id \
         WHERE bl.bom_id = $1 ORDER BY bl.line_no",
    )
    .bind(bom_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    for (bom_line_id, line_no, phase_code, item_id, qty_base, scrap_rate, counted) in lines {
        let req = material_requirement(
            qty_base,
            output_qty_base,
            planned_qty_base,
            yield_rate,
            scrap_rate,
            counted,
        );
        sqlx::query(
            "INSERT INTO production_order_materials (order_id, line_no, phase_id, bom_line_id, \
             item_id, standard_qty_base, scrap_rate, required_qty_base) \
             SELECT $1, $2, (SELECT id FROM production_order_phases \
                             WHERE order_id = $1 AND code = $3), $4, $5, $6, $7, $8",
        )
        .bind(order_id)
        .bind(line_no)
        .bind(phase_code)
        .bind(bom_line_id)
        .bind(item_id)
        .bind(req.standard_qty_base)
        .bind(scrap_rate)
        .bind(req.required_qty_base)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    }
    Ok(())
}

async fn enqueue(
    tx: &mut Transaction<'_, Postgres>,
    kind: NotificationType,
    order_id: Uuid,
    user_id: Uuid,
) -> Result<(), RepoError> {
    notification::enqueue(
        tx,
        &CreateNotificationJob::new(
            kind,
            NotificationEntity::ProductionOrder,
            order_id,
            Some(user_id),
        ),
    )
    .await
}

#[derive(Default, sqlx::FromRow)]
pub(crate) struct IssuedLot {
    material_id: Uuid,
    lot_id: Uuid,
    pub(crate) qty: Decimal,
    for_qty: Decimal,
    substituted: bool,
    first_at: Option<DateTime<Utc>>,
}

impl IssuedLot {
    fn take(&mut self, qty: Decimal) -> Option<Decimal> {
        let share = if qty == self.qty {
            self.for_qty
        } else {
            (self.for_qty * qty / self.qty).round_dp(6)
        };
        self.qty -= qty;
        self.for_qty -= share;
        self.substituted.then_some(share.max(Decimal::ZERO))
    }
}

pub(crate) async fn issued_by_material_lot(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<HashMap<(Uuid, Uuid), IssuedLot>, RepoError> {
    let rows: Vec<IssuedLot> = sqlx::query_as(ISSUED_BY_MATERIAL_LOT.as_str())
        .bind(order_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(|r| ((r.material_id, r.lot_id), r))
        .collect())
}

static ISSUED_BY_MATERIAL_LOT: LazyLock<String> = LazyLock::new(|| {
    format!(
        "WITH mv AS ( \
             SELECT gil.production_order_material_id AS material_id, m.lot_id, \
                    -m.qty_base AS qty, {ISSUED_FOR_MATERIAL} AS for_qty, \
                    gil.substitute_reason IS NOT NULL AS substituted, \
                    m.movement_at, m.reverses_movement_id \
             FROM inventory_movements m \
             JOIN stock_issue_lines gil ON gil.id = m.issue_line_id \
             JOIN production_order_materials pm ON pm.id = gil.production_order_material_id \
             WHERE pm.order_id = $1 \
             UNION ALL \
             SELECT rl.material_id, m.lot_id, -m.qty_base, -({RETURNED_FOR_MATERIAL}), \
                    FALSE, NULL, m.reverses_movement_id \
             FROM inventory_movements m \
             JOIN production_return_lines rl ON rl.id = m.production_return_line_id \
             JOIN production_returns rt ON rt.id = rl.return_id \
             WHERE rt.production_order_id = $1) \
         SELECT material_id, lot_id, sum(qty) AS qty, round(sum(for_qty), 6) AS for_qty, \
                bool_or(substituted) AS substituted, \
                min(movement_at) FILTER (WHERE reverses_movement_id IS NULL) AS first_at \
         FROM mv GROUP BY material_id, lot_id"
    )
});

const SELECT_NOT_RETURNED: &str = "WITH mv AS ( \
         SELECT m.item_id, -m.qty_base AS qty FROM inventory_movements m \
         JOIN stock_issue_lines gil ON gil.id = m.issue_line_id \
         JOIN stock_issues gi ON gi.id = gil.issue_id \
         WHERE gi.production_order_id = $1 \
         UNION ALL \
         SELECT m.item_id, -m.qty_base FROM inventory_movements m \
         JOIN production_return_lines rl ON rl.id = m.production_return_line_id \
         JOIN production_returns rt ON rt.id = rl.return_id \
         WHERE rt.production_order_id = $1) \
     SELECT i.code, sum(mv.qty) FROM mv JOIN items i ON i.id = mv.item_id \
     GROUP BY i.code HAVING sum(mv.qty) > 0 ORDER BY i.code";

pub(crate) async fn insert_return(
    conn: &mut PgConnection,
    id: Uuid,
    ret: NewProductionReturn,
) -> Result<Result<(), Vec<OrderProblem>>, RepoError> {
    use ReturnLineProblem as P;
    if ret.lines.is_empty() {
        return Ok(Err(vec![OrderProblem::NoReturnLines]));
    }
    let at: DateTime<Utc> = match ret.returned_at {
        Some(at) => at,
        None => sqlx::query_scalar("SELECT now()")
            .fetch_one(&mut *conn)
            .await
            .map_err(map_sqlx_error)?,
    };
    let materials: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, item_id FROM production_order_materials WHERE order_id = $1 \
         ORDER BY line_no",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut issued = issued_by_material_lot(&mut *conn, id).await?;

    let bin_ids: Vec<Uuid> = ret.lines.iter().map(|l| l.storage_bin_id).collect();
    let bins = lock_bins(&mut *conn, &bin_ids).await?;
    let mut lot_ids: Vec<Uuid> = ret.lines.iter().map(|l| l.lot_id).collect();
    lot_ids.sort_unstable();
    lot_ids.dedup();
    let lots: HashMap<Uuid, (Uuid, LotStatus, ItemType, Uuid)> =
        sqlx::query_as::<_, (Uuid, Uuid, String, String, Uuid)>(
            "SELECT l.id, l.item_id, l.status, i.item_type, i.base_uom_id FROM lots l \
             JOIN items i ON i.id = l.item_id WHERE l.id = ANY($1) ORDER BY l.id \
             FOR SHARE OF l",
        )
        .bind(&lot_ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?
        .into_iter()
        .map(|(id, item, status, t, base)| {
            Ok((
                id,
                (
                    item,
                    LotStatus::from_str(&status)?,
                    ItemType::from_str(&t)?,
                    base,
                ),
            ))
        })
        .collect::<Result<_, DomainError>>()?;

    struct Row {
        material_id: Uuid,
        item_id: Uuid,
        lot_id: Uuid,
        bin_id: Uuid,
        uom_id: Uuid,
        uom_code: String,
        uom_name: String,
        factor: Decimal,
        qty: Decimal,
        qty_base: Decimal,
        substitute_for_qty: Option<Decimal>,
        notes: Option<String>,
    }
    let mut problems = Vec::new();
    let mut rows = Vec::new();
    for (line, l) in (1..).zip(&ret.lines) {
        let problem = |p| OrderProblem::ReturnLine { line, problem: p };
        let Some((item_id, status, item_type, base_uom)) = lots.get(&l.lot_id).copied() else {
            problems.push(problem(P::LotNotFound));
            continue;
        };
        let substituted = |m: Uuid| {
            issued
                .get(&(m, l.lot_id))
                .is_some_and(|x| x.substituted && x.qty > Decimal::ZERO)
        };
        let material_id = match l.material_id {
            Some(m) => match materials.iter().find(|(id, _)| *id == m) {
                Some((_, item)) if *item == item_id || substituted(m) => m,
                _ => {
                    problems.push(problem(P::MaterialNotFound));
                    continue;
                }
            },
            None => {
                let mut same = materials
                    .iter()
                    .filter(|(m, i)| *i == item_id || substituted(*m));
                match (same.next(), same.next()) {
                    (Some((m, _)), None) => *m,
                    _ => {
                        problems.push(problem(P::MaterialRequired));
                        continue;
                    }
                }
            }
        };
        let bin_problem = match bins.get(&l.storage_bin_id) {
            None => Some(P::BinNotFound),
            Some(b) if !b.usable => Some(P::BinNotUsable),
            Some(b) if b.counting => Some(P::BinCounting),
            Some(b) if !transfer_bin_allowed(status, b.bin_type) => Some(P::BinTypeNotAllowed),
            Some(b) if b.zone_type != item_type.zone_type() => Some(P::ZoneMismatch),
            Some(_) => None,
        };
        if let Some(p) = bin_problem {
            problems.push(problem(p));
            continue;
        }
        let uom_id = l.uom_id.unwrap_or(base_uom);
        let unit = match resolve_unit(&mut *conn, item_id, uom_id).await? {
            Ok(u) => u,
            Err(UnitRejection::NotUsable) => {
                problems.push(problem(P::UomNotUsable));
                continue;
            }
            Err(UnitRejection::FactorTooPrecise) => {
                problems.push(problem(P::FactorTooPrecise));
                continue;
            }
        };
        let qty_base = (l.qty * unit.factor).round_dp(6);
        let entry = issued.entry((material_id, l.lot_id)).or_default();
        if entry.first_at.is_some_and(|first| at < first) {
            problems.push(problem(P::BeforeIssued));
            continue;
        }
        if entry.qty < qty_base {
            problems.push(problem(P::ExceedsIssued {
                available: entry.qty.max(Decimal::ZERO).normalize(),
            }));
            continue;
        }
        let substitute_for_qty = entry.take(qty_base);
        rows.push(Row {
            material_id,
            item_id,
            lot_id: l.lot_id,
            bin_id: l.storage_bin_id,
            uom_id,
            uom_code: unit.uom_code,
            uom_name: unit.uom_name,
            factor: unit.factor,
            qty: l.qty,
            qty_base,
            substitute_for_qty,
            notes: l.notes.clone(),
        });
    }
    if !problems.is_empty() {
        return Ok(Err(problems));
    }

    let number = next_document_number(&mut *conn, RETURN_DOC_TYPE)
        .await
        .map_err(map_sqlx_error)?;
    let return_id: Uuid = sqlx::query_scalar(
        "INSERT INTO production_returns (return_number, production_order_id, returned_at, \
         notes, created_by) VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(&number)
    .bind(id)
    .bind(at)
    .bind(ret.notes.as_deref())
    .bind(ret.user_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut moves = Vec::with_capacity(rows.len());
    for (line_no, r) in (1..).zip(&rows) {
        let line_id: Uuid = sqlx::query_scalar(
            "INSERT INTO production_return_lines (return_id, line_no, material_id, item_id, \
             lot_id, storage_bin_id, uom_id, uom_code, uom_name, conversion_factor, qty, \
             notes, substitute_for_qty) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING id",
        )
        .bind(return_id)
        .bind(line_no)
        .bind(r.material_id)
        .bind(r.item_id)
        .bind(r.lot_id)
        .bind(r.bin_id)
        .bind(r.uom_id)
        .bind(&r.uom_code)
        .bind(&r.uom_name)
        .bind(r.factor)
        .bind(r.qty)
        .bind(r.notes.as_deref())
        .bind(r.substitute_for_qty)
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        moves.push(NewMovement {
            movement_type: MovementType::ProductionReturn,
            lot_id: r.lot_id,
            bin_id: r.bin_id,
            qty_base: r.qty_base,
            source_line_id: line_id,
        });
    }
    post_movements(
        &mut *conn,
        Source::ProductionReturnLine,
        at,
        ret.user_id,
        &moves,
    )
    .await?;
    Ok(Ok(()))
}

impl ProductionOrderRepo for PgProductionOrderRepo {
    async fn list(
        &self,
        filter: &ProductionOrderFilter,
        page: PageRequest,
    ) -> Result<Paged<ProductionOrderRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM production_orders o JOIN items i ON i.id = o.item_id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let mut rows = QueryBuilder::<Postgres>::new(SELECT_ORDER.as_str());
        push_filters(&mut rows, filter);
        rows.push(order_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<OrderRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(ProductionOrderRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<ProductionOrderDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn materials_status(&self, id: Uuid) -> Result<Option<Vec<MaterialShortage>>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        let end: Option<NaiveDate> =
            sqlx::query_scalar("SELECT planned_end FROM production_orders WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut *conn)
                .await
                .map_err(map_sqlx_error)?;
        let Some(end) = end else {
            return Ok(None);
        };
        Ok(Some(material_status(&mut conn, id, end).await?))
    }

    async fn create(
        &self,
        order: NewProductionOrder,
        actor: &str,
    ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let (bom_id, item_id, production_type) =
            match pick_bom(&mut tx, order.bom_id, order.item_id, order.planned_start).await? {
                Ok(b) => b,
                Err(p) => return Ok(OrderWrite::Rejected(vec![p])),
            };
        let item: (bool, Uuid) =
            sqlx::query_as("SELECT is_active, base_uom_id FROM items WHERE id = $1")
                .bind(item_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if !item.0 {
            return Ok(OrderWrite::Rejected(vec![OrderProblem::ItemInactive]));
        }
        let uom_id = order.uom_id.unwrap_or(item.1);
        let unit = match resolve_unit(&mut tx, item_id, uom_id).await? {
            Ok(u) => u,
            Err(r) => return Ok(OrderWrite::Rejected(vec![unit_problem(r)])),
        };
        let batch_no = match order.batch_no {
            Some(b) => {
                if batch_no_taken(&mut tx, &b, None).await? {
                    return Ok(OrderWrite::Rejected(vec![OrderProblem::BatchNoTaken]));
                }
                b
            }
            None => next_document_number(&mut tx, LOT_DOC_TYPE)
                .await
                .map_err(map_sqlx_error)?,
        };
        let number = next_document_number(&mut tx, ORDER_DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = match sqlx::query_scalar(
            "INSERT INTO production_orders (order_number, production_type, item_id, bom_id, \
             batch_no, planned_qty, uom_id, uom_code, uom_name, conversion_factor, planned_start, \
             planned_end, notes, created_by, market_lot_code) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) RETURNING id",
        )
        .bind(&number)
        .bind(production_type.as_str())
        .bind(item_id)
        .bind(bom_id)
        .bind(&batch_no)
        .bind(order.planned_qty)
        .bind(uom_id)
        .bind(&unit.uom_code)
        .bind(&unit.uom_name)
        .bind(unit.factor)
        .bind(order.planned_start)
        .bind(order.planned_end)
        .bind(order.notes.as_deref())
        .bind(order.created_by)
        .bind(order.market_lot_code.as_deref())
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)
        {
            Ok(id) => id,
            Err(e) => return batch_taken_or(e),
        };
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OrderWrite::Done(detail))
    }

    async fn update(
        &self,
        id: Uuid,
        patch: ProductionOrderPatch,
        actor: &str,
    ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_with(&mut tx, id, |s| {
            matches!(
                s,
                ProductionOrderStatus::Draft
                    | ProductionOrderStatus::Released
                    | ProductionOrderStatus::InProgress
            )
        })
        .await?
        {
            Ok(o) => o,
            Err(w) => return Ok(retype(w)),
        };
        if locked.status != ProductionOrderStatus::Draft {
            if !patch.only_market_lot_code() {
                return Ok(OrderWrite::WrongStatus(locked.status));
            }
            if let Some(code) = &patch.market_lot_code {
                sqlx::query("UPDATE production_orders SET market_lot_code = $2 WHERE id = $1")
                    .bind(id)
                    .bind(code.as_deref())
                    .execute(&mut *tx)
                    .await
                    .map_err(map_sqlx_error)?;
            }
            let detail = refetch(&mut tx, id).await?;
            tx.commit().await.map_err(map_sqlx_error)?;
            return Ok(OrderWrite::Done(detail));
        }
        let start = patch.planned_start.unwrap_or(locked.planned_start);
        let (bom_id, production_type) = if patch.bom_id.is_some() || patch.planned_start.is_some() {
            match pick_bom(
                &mut tx,
                Some(patch.bom_id.unwrap_or(locked.bom_id)),
                Some(locked.item_id),
                start,
            )
            .await?
            {
                Ok((bom, _, t)) => (bom, t),
                Err(p) => return Ok(OrderWrite::Rejected(vec![p])),
            }
        } else {
            (locked.bom_id, locked.production_type)
        };
        let unit = match patch.uom_id {
            None => None,
            Some(uom_id) => match resolve_unit(&mut tx, locked.item_id, uom_id).await? {
                Ok(u) => Some(u),
                Err(r) => return Ok(OrderWrite::Rejected(vec![unit_problem(r)])),
            },
        };
        if let Some(b) = &patch.batch_no
            && *b != locked.batch_no
            && batch_no_taken(&mut tx, b, Some(id)).await?
        {
            return Ok(OrderWrite::Rejected(vec![OrderProblem::BatchNoTaken]));
        }
        if let Err(e) = sqlx::query(
            "UPDATE production_orders SET bom_id = $2, production_type = $3, \
             batch_no = COALESCE($4, batch_no), planned_qty = COALESCE($5, planned_qty), \
             uom_id = COALESCE($6, uom_id), uom_code = COALESCE($7, uom_code), \
             uom_name = COALESCE($8, uom_name), \
             conversion_factor = COALESCE($9, conversion_factor), planned_start = $10, \
             planned_end = COALESCE($11, planned_end), \
             notes = CASE WHEN $12 THEN $13 ELSE notes END, \
             market_lot_code = CASE WHEN $14 THEN $15 ELSE market_lot_code END WHERE id = $1",
        )
        .bind(id)
        .bind(bom_id)
        .bind(production_type.as_str())
        .bind(patch.batch_no.as_deref())
        .bind(patch.planned_qty)
        .bind(patch.uom_id)
        .bind(unit.as_ref().map(|u| u.uom_code.as_str()))
        .bind(unit.as_ref().map(|u| u.uom_name.as_str()))
        .bind(unit.as_ref().map(|u| u.factor))
        .bind(start)
        .bind(patch.planned_end)
        .bind(patch.notes.is_some())
        .bind(patch.notes.as_ref().and_then(|n| n.as_deref()))
        .bind(patch.market_lot_code.is_some())
        .bind(patch.market_lot_code.as_ref().and_then(|n| n.as_deref()))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)
        {
            return batch_taken_or(e);
        }
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OrderWrite::Done(detail))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<OrderWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_with(&mut tx, id, |s| s == ProductionOrderStatus::Draft).await? {
            return Ok(w);
        }
        sqlx::query("DELETE FROM production_orders WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OrderWrite::Done(()))
    }

    async fn release(
        &self,
        id: Uuid,
        user_id: Uuid,
        reservations: Vec<ReservationRequest>,
        actor: &str,
    ) -> Result<OrderWrite<ReserveOutcome>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_with(&mut tx, id, |s| s == ProductionOrderStatus::Draft).await? {
            Ok(o) => o,
            Err(w) => return Ok(retype(w)),
        };
        if let Err(p) = pick_bom(
            &mut tx,
            Some(locked.bom_id),
            Some(locked.item_id),
            locked.planned_start,
        )
        .await?
        {
            return Ok(OrderWrite::Rejected(vec![p]));
        }
        snapshot_bom(&mut tx, id, locked.bom_id, locked.planned_qty_base).await?;
        sqlx::query(
            "UPDATE production_orders SET status = 'RELEASED', released_at = now(), \
             released_by = $2 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let shortages =
            match reserve_stock(&mut tx, id, locked.planned_end, user_id, &reservations).await? {
                Ok(s) => s,
                Err(problems) => return Ok(OrderWrite::Rejected(problems)),
            };
        enqueue(
            &mut tx,
            NotificationType::ProductionOrderReleased,
            id,
            user_id,
        )
        .await?;
        if !shortages.is_empty() {
            enqueue(&mut tx, NotificationType::ProductionShortage, id, user_id).await?;
        }
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OrderWrite::Done(ReserveOutcome { detail, shortages }))
    }

    async fn reserve(
        &self,
        id: Uuid,
        user_id: Uuid,
        reservations: Vec<ReservationRequest>,
        actor: &str,
    ) -> Result<OrderWrite<ReserveOutcome>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_with(&mut tx, id, ProductionOrderStatus::is_open).await? {
            Ok(o) => o,
            Err(w) => return Ok(retype(w)),
        };
        let shortages =
            match reserve_stock(&mut tx, id, locked.planned_end, user_id, &reservations).await? {
                Ok(s) => s,
                Err(problems) => return Ok(OrderWrite::Rejected(problems)),
            };
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OrderWrite::Done(ReserveOutcome { detail, shortages }))
    }

    async fn unreserve(
        &self,
        id: Uuid,
        reservation_id: Uuid,
        actor: &str,
    ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_with(&mut tx, id, ProductionOrderStatus::is_open).await? {
            return Ok(retype(w));
        }
        let held: Option<(Uuid, Uuid, bool)> = sqlx::query_as(
            "SELECT lot_id, storage_bin_id, weighed_qty_base = qty_base FROM stock_reservations \
             WHERE id = $1 AND production_order_id = $2 AND status = 'ACTIVE'",
        )
        .bind(reservation_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((lot_id, bin_id, only_weighed)) = held else {
            return Ok(OrderWrite::ReservationNotFound);
        };
        if only_weighed {
            return Ok(OrderWrite::Rejected(vec![OrderProblem::ReservationWeighed]));
        }
        let key = (lot_id, bin_id);
        lock_balances(&mut tx, [key]).await?;
        sqlx::query("UPDATE stock_reservations SET status = 'RELEASED' WHERE id = $1")
            .bind(reservation_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sync_weighed_holds(&mut tx, id, &[key]).await?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OrderWrite::Done(detail))
    }

    async fn create_return(
        &self,
        id: Uuid,
        ret: NewProductionReturn,
        actor: &str,
    ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_with(&mut tx, id, ProductionOrderStatus::is_open).await? {
            return Ok(retype(w));
        }
        if let Err(problems) = insert_return(&mut tx, id, ret).await? {
            return Ok(OrderWrite::Rejected(problems));
        }
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OrderWrite::Done(detail))
    }

    async fn cancel_return(
        &self,
        id: Uuid,
        return_id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_with(&mut tx, id, ProductionOrderStatus::is_open).await? {
            return Ok(retype(w));
        }
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT status, return_number FROM production_returns \
             WHERE id = $1 AND production_order_id = $2 FOR UPDATE",
        )
        .bind(return_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((status, number)) = row else {
            return Ok(OrderWrite::ReturnNotFound);
        };
        let status = StockDocStatus::from_str(&status)?;
        if status != StockDocStatus::Posted {
            return Ok(OrderWrite::ReturnWrongStatus(status));
        }
        let notes = format!("Huỷ phiếu {number}");
        match reverse_source(
            &mut tx,
            Source::ProductionReturnLine,
            return_id,
            user_id,
            &notes,
        )
        .await?
        {
            Reversal::Done(_) => {}
            Reversal::BinsCounting(b) => return Ok(OrderWrite::BinsCounting(b)),
            Reversal::Shortfall(s) => return Ok(OrderWrite::Shortfall(s)),
        }
        sqlx::query(
            "UPDATE production_returns SET status = 'CANCELLED', cancelled_at = now(), \
             cancelled_by = $2, cancel_reason = $3 WHERE id = $1",
        )
        .bind(return_id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OrderWrite::Done(detail))
    }

    async fn completion_defaults(
        &self,
        id: Uuid,
        mfg_date: Option<NaiveDate>,
    ) -> Result<Option<CompletionDefaults>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        let row: Option<(String, Option<i32>, Option<String>, NaiveDate)> = sqlx::query_as(
            "SELECT o.production_type, i.shelf_life_months, o.market_lot_code, \
                    (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE \
             FROM production_orders o JOIN items i ON i.id = o.item_id WHERE o.id = $1",
        )
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        let Some((t, shelf_life_months, market_lot_code, today)) = row else {
            return Ok(None);
        };
        let production_type = ProductionType::from_str(&t)?;
        let mfg_date = mfg_date.unwrap_or(today);
        let semi = semi_finished_expiries(&mut conn, id).await?;
        Ok(Some(CompletionDefaults {
            production_type,
            shelf_life_months,
            bulk_expiry_min: semi.iter().min().copied(),
            mfg_date,
            expiry_date: output_expiry(
                production_type,
                mfg_date,
                shelf_life_months.map(|m| m as u32),
                &semi,
            ),
            market_lot_code,
        }))
    }

    async fn complete(
        &self,
        id: Uuid,
        input: CompletionInput,
        actor: &str,
    ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked =
            match lock_with(&mut tx, id, |s| s == ProductionOrderStatus::InProgress).await? {
                Ok(o) => o,
                Err(OrderWrite::WrongStatus(ProductionOrderStatus::Released)) => {
                    return Ok(OrderWrite::Rejected(vec![OrderProblem::NothingIssued]));
                }
                Err(w) => return Ok(retype(w)),
            };
        let mut problems = Vec::new();
        let drafts = draft_issues(&mut tx, id).await?;
        if !drafts.is_empty() {
            problems.push(OrderProblem::DraftIssues(drafts));
        }
        let at: DateTime<Utc> = match input.completed_at {
            Some(at) => at,
            None => sqlx::query_scalar("SELECT now()")
                .fetch_one(&mut *tx)
                .await
                .map_err(map_sqlx_error)?,
        };

        let materials = fetch_materials(&mut tx, id).await?;
        if !materials
            .iter()
            .any(|m| m.is_stock_tracked && m.net_issued_qty_base() > Decimal::ZERO)
        {
            problems.push(OrderProblem::NothingIssued);
        }
        let known: HashSet<Uuid> = materials.iter().map(|m| m.id).collect();
        for u in &input.materials {
            if !known.contains(&u.material_id) {
                problems.push(OrderProblem::MaterialNotFound(u.material_id));
            }
        }
        let usage: HashMap<Uuid, &domain::repositories::production::MaterialUsage> =
            input.materials.iter().map(|u| (u.material_id, u)).collect();
        if locked.production_type == ProductionType::Packaging {
            for m in materials
                .iter()
                .filter(|m| m.is_stock_tracked && m.item.item_type == ItemType::Packaging)
            {
                let u = usage.get(&m.id);
                let (Some(used), Some(damaged)) = (
                    u.and_then(|u| u.used_qty_base),
                    u.and_then(|u| u.damaged_qty_base),
                ) else {
                    problems.push(OrderProblem::UsageRequired { line_no: m.line_no });
                    continue;
                };
                let variance = packaging_variance(m.net_issued_qty_base(), used, damaged);
                let noted = u
                    .and_then(|u| u.notes.as_deref())
                    .is_some_and(|n| !n.trim().is_empty());
                if !variance.is_zero() && !noted {
                    problems.push(OrderProblem::VarianceNotesRequired {
                        line_no: m.line_no,
                        variance,
                    });
                }
            }
        }

        let last_issue: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT max(m.movement_at) FROM inventory_movements m \
             JOIN stock_issue_lines gil ON gil.id = m.issue_line_id \
             JOIN stock_issues gi ON gi.id = gil.issue_id \
             WHERE gi.production_order_id = $1 AND gi.status = 'POSTED' \
               AND m.reverses_movement_id IS NULL",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if last_issue.is_some_and(|last| at < last) {
            problems.push(OrderProblem::CompletedBeforeLastIssue);
        }
        let mfg_date = input.mfg_date.unwrap_or_else(|| vn_date(at));
        if mfg_date > vn_date(at) {
            problems.push(OrderProblem::MfgDateAfterCompletion);
        }
        let (item_type, requires_qc, shelf_life, base_uom): (String, bool, Option<i32>, Uuid) =
            sqlx::query_as(
                "SELECT item_type, requires_qc, shelf_life_months, base_uom_id FROM items \
                 WHERE id = $1",
            )
            .bind(locked.item_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let item_type = ItemType::from_str(&item_type)?;
        let semi_expiries = semi_finished_expiries(&mut tx, id).await?;
        let expiry = match input.expiry_date {
            None => output_expiry(
                locked.production_type,
                mfg_date,
                shelf_life.map(|m| m as u32),
                &semi_expiries,
            ),
            Some(e) => {
                let bulk = semi_expiries.iter().min().copied();
                if locked.production_type == ProductionType::Packaging
                    && let Some(b) = bulk
                    && e > b
                {
                    problems.push(OrderProblem::ExpiryAfterBulk(b));
                }
                Some(e)
            }
        };
        if let Some(e) = expiry
            && e <= mfg_date
        {
            problems.push(OrderProblem::ExpiryNotAfterMfg(e));
        }
        let market_lot_code = input
            .market_lot_code
            .clone()
            .or_else(|| locked.market_lot_code.clone());

        let bins = lock_bins(&mut tx, &[input.storage_bin_id]).await?;
        let quarantine = operation_mode(&mut tx)
            .await?
            .output_needs_quarantine(requires_qc);
        let wanted = if quarantine {
            BinType::Temporary
        } else {
            BinType::Preservation
        };
        match bins.get(&input.storage_bin_id) {
            None => problems.push(OrderProblem::BinNotFound),
            Some(b) if !b.usable => problems.push(OrderProblem::BinNotUsable),
            Some(b) if b.counting => problems.push(OrderProblem::BinCounting),
            Some(b) if b.bin_type != wanted => {
                problems.push(OrderProblem::BinTypeNotAllowed(wanted))
            }
            Some(b) if b.zone_type != item_type.zone_type() => {
                problems.push(OrderProblem::ZoneMismatch)
            }
            Some(_) => {}
        }
        let uom_id = input.uom_id.unwrap_or(base_uom);
        let unit = match resolve_unit(&mut tx, locked.item_id, uom_id).await? {
            Ok(u) => Some(u),
            Err(r) => {
                problems.push(unit_problem(r));
                None
            }
        };
        let qty_base = unit
            .as_ref()
            .map(|u| (input.produced_qty * u.factor).round_dp(6))
            .unwrap_or_default();
        let packages = match input.package_count {
            None => None,
            Some(n) => match u32::try_from(n)
                .ok()
                .and_then(|n| split_packages(qty_base, n))
            {
                Some(parts) => Some(parts),
                None => {
                    problems.push(OrderProblem::InvalidPackageCount);
                    None
                }
            },
        };
        if unit.is_some() && qty_base <= Decimal::ZERO {
            problems.push(OrderProblem::FactorTooPrecise);
        }
        let (Some(unit), true) = (unit, problems.is_empty()) else {
            return Ok(OrderWrite::Rejected(problems));
        };

        let value: Decimal = sqlx::query_scalar(
            "SELECT COALESCE(-sum(m.value_vnd), 0) FROM inventory_movements m \
             WHERE m.movement_type <> 'COST_ADJUSTMENT' \
               AND (m.issue_line_id IN (SELECT gil.id FROM stock_issue_lines gil \
                                        JOIN stock_issues gi ON gi.id = gil.issue_id \
                                        WHERE gi.production_order_id = $1) \
                    OR m.production_return_line_id IN ( \
                           SELECT rl.id FROM production_return_lines rl \
                           JOIN production_returns rt ON rt.id = rl.return_id \
                           WHERE rt.production_order_id = $1))",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let unit_cost = (value.max(Decimal::ZERO) / qty_base).round_dp(6);

        let status = if quarantine {
            LotStatus::Quarantine
        } else {
            LotStatus::Released
        };
        let receipt_number = next_document_number(&mut tx, RECEIPT_DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let created_note = format!("Nhập kho {receipt_number} (lệnh {})", locked.number);
        let lot_id = match create_lot(
            &mut tx,
            &NewLot {
                item_id: locked.item_id,
                lot_code: Some(&locked.batch_no),
                vendor_lot_id: None,
                status,
                unit_cost_vnd: unit_cost,
                received_at: at,
                qc_by: input.user_id,
                qc_notes: (status == LotStatus::Released).then_some(created_note.as_str()),
                created_note: &created_note,
                mfg_date: Some(mfg_date),
                expiry_date: expiry,
                production_order_id: Some(id),
            },
        )
        .await
        {
            Ok((lot_id, _)) => lot_id,
            Err(RepoError::UniqueViolation(_)) => {
                return Ok(OrderWrite::Rejected(vec![OrderProblem::BatchNoTaken]));
            }
            Err(e) => return Err(e),
        };
        if market_lot_code.is_some() {
            sqlx::query("UPDATE lots SET market_lot_code = $2 WHERE id = $1")
                .bind(lot_id)
                .bind(market_lot_code.as_deref())
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
            sqlx::query("UPDATE production_orders SET market_lot_code = $2 WHERE id = $1")
                .bind(id)
                .bind(market_lot_code.as_deref())
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        let receipt_id: Uuid = sqlx::query_scalar(
            "INSERT INTO production_receipts (receipt_number, production_order_id, item_id, \
             lot_id, storage_bin_id, uom_id, uom_code, uom_name, conversion_factor, qty, \
             unit_cost_vnd, received_at, notes, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) RETURNING id",
        )
        .bind(&receipt_number)
        .bind(id)
        .bind(locked.item_id)
        .bind(lot_id)
        .bind(input.storage_bin_id)
        .bind(uom_id)
        .bind(&unit.uom_code)
        .bind(&unit.uom_name)
        .bind(unit.factor)
        .bind(input.produced_qty)
        .bind(unit_cost)
        .bind(at)
        .bind(input.notes.as_deref())
        .bind(input.user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        post_movements(
            &mut tx,
            Source::ProductionReceipt,
            at,
            input.user_id,
            &[NewMovement {
                movement_type: MovementType::ProductionIn,
                lot_id,
                bin_id: input.storage_bin_id,
                qty_base,
                source_line_id: receipt_id,
            }],
        )
        .await?;
        if let Some(parts) = packages {
            create_packages(
                &mut tx,
                lot_id,
                Some((Source::ProductionReceipt, receipt_id)),
                &parts,
                input.user_id,
            )
            .await?;
        }
        for u in &input.materials {
            sqlx::query(
                "UPDATE production_order_materials SET used_qty_base = $2, \
                 damaged_qty_base = $3, variance_notes = $4 WHERE id = $1",
            )
            .bind(u.material_id)
            .bind(u.used_qty_base)
            .bind(u.damaged_qty_base)
            .bind(u.notes.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        }
        release_all_reservations(&mut tx, id).await?;
        sqlx::query(
            "UPDATE production_orders SET status = 'COMPLETED', completed_at = $2, \
             completed_by = $3, produced_qty_base = $4 WHERE id = $1",
        )
        .bind(id)
        .bind(at)
        .bind(input.user_id)
        .bind(qty_base)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if status == LotStatus::Quarantine {
            enqueue(&mut tx, NotificationType::LotQcPending, id, input.user_id).await?;
        }
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OrderWrite::Done(detail))
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_with(&mut tx, id, ProductionOrderStatus::is_open).await? {
            return Ok(retype(w));
        }
        let mut problems = Vec::new();
        let drafts = draft_issues(&mut tx, id).await?;
        if !drafts.is_empty() {
            problems.push(OrderProblem::DraftIssues(drafts));
        }
        let open: Vec<(String, Decimal)> = sqlx::query_as(SELECT_NOT_RETURNED)
            .bind(id)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if !open.is_empty() {
            let open = open.into_iter().map(|(c, q)| (c, q.normalize())).collect();
            problems.push(OrderProblem::MaterialsNotReturned(open));
        }
        if !problems.is_empty() {
            return Ok(OrderWrite::Rejected(problems));
        }
        release_all_reservations(&mut tx, id).await?;
        sqlx::query(
            "UPDATE production_orders SET status = 'CANCELLED', cancelled_at = now(), \
             cancelled_by = $2, cancel_reason = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        notification::enqueue_recall(&mut tx, NotificationEntity::ProductionOrder, id).await?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OrderWrite::Done(detail))
    }
}
