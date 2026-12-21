use std::{
    collections::{BTreeMap, HashMap, HashSet},
    str::FromStr,
    sync::LazyLock,
};

use domain::{
    entities::{
        currency::Currency,
        item::{ItemRef, ItemType},
        item_price::PriceUnit,
        production::{BomRef, BomStatus},
        production_plan::{
            DraftPurchaseOrder, LastPurchase, MrpBom, MrpBomLine, MrpDemand, MrpInput, MrpNeed,
            MrpOptions, MrpStock, PlanAction, PlanDetail, PlanLineRecord, PlanMaterial,
            PlanPurchaseOrderRef, PlanRecord, PlanRequirements, PlanStatus, plan_requirements,
        },
        purchase_order::UserRef,
        vendor::VendorRef,
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        production_plan::{
            NewPlanLine, PlanFilter, PlanInput, PlanLineProblem, PlanPurchaseLine,
            PlanPurchaseProblem, PlanPurchaseWrite, PlanSort, PlanWrite, ProductionPlanRepo,
        },
        purchasing::{LineRejection, NewPoLine, NewPurchaseOrder, PoWrite},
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

use super::order::ELIGIBLE_STOCK;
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
        purchasing::{
            item_price::{POINTS, PRICE_UNIT_JOIN},
            purchase_order::insert_purchase_order,
        },
        stock::{ITEM_COLUMNS, ItemCols, user_ref},
    },
};

const DOC_TYPE: &str = "PP";

#[derive(Clone)]
pub struct PgProductionPlanRepo {
    pool: PgPool,
}

impl PgProductionPlanRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const SELECT_PLAN: &str = "SELECT p.id, p.plan_number, p.title, p.status, p.revision, \
     p.include_incoming, p.include_min_stock, p.notes, p.confirmed_at, p.cancelled_at, \
     p.created_at, p.updated_at, \
     (SELECT min(x.planned_date) FROM production_plan_lines x WHERE x.plan_id = p.id) AS first_date, \
     (SELECT count(*) FROM production_plan_lines x WHERE x.plan_id = p.id) AS line_count, \
     (SELECT count(*) FROM purchase_orders x WHERE x.production_plan_id = p.id) AS po_count, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     fu.id AS confirmed_by_id, fu.username AS confirmed_by_username, \
     fu.email AS confirmed_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email \
     FROM production_plans p \
     JOIN users cu ON cu.id = p.created_by \
     LEFT JOIN users fu ON fu.id = p.confirmed_by \
     LEFT JOIN users xu ON xu.id = p.cancelled_by";

static SELECT_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT pl.id, pl.line_no, pl.qty, pl.uom_id, pl.uom_code, pl.uom_name, \
         pl.conversion_factor, pl.qty_base, pl.planned_date, pl.notes, \
         b.id AS bom_id, b.version AS bom_version, b.status AS bom_status, \
         b.effective_from AS bom_effective_from, b.effective_to AS bom_effective_to, \
         {ITEM_COLUMNS} \
         FROM production_plan_lines pl \
         JOIN boms b ON b.id = pl.bom_id \
         JOIN items i ON i.id = pl.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         WHERE pl.plan_id = $1 ORDER BY pl.line_no"
    )
});

const SELECT_PURCHASE_ORDERS: &str = "SELECT po.id, po.po_number, po.status, \
     v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name, \
     v.is_active AS vendor_is_active, \
     (SELECT count(*) FROM purchase_order_lines x WHERE x.po_id = po.id) AS line_count \
     FROM purchase_orders po JOIN vendors v ON v.id = po.vendor_id \
     WHERE po.production_plan_id = $1 ORDER BY po.po_number";

static SELECT_STOCK: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT i.id, i.item_type = 'SEMI_FINISHED' AS makeable, \
         bu.dimension IN ('COUNT', 'PACK') AS counted, i.min_stock_qty_base, \
         COALESCE((SELECT sum(sbal.qty_base - sbal.reserved_qty_base) \
                   FROM stock_balances sbal \
                   JOIN lots l ON l.id = sbal.lot_id \
                   LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
                   JOIN storage_bins sb ON sb.id = sbal.storage_bin_id \
                   JOIN warehouse_zones z ON z.id = sb.zone_id \
                   JOIN locations lo ON lo.id = z.location_id \
                   WHERE sbal.item_id = i.id AND sbal.qty_base > sbal.reserved_qty_base \
                     AND {eligible}), 0) AS available, \
         COALESCE((SELECT sum(sbal.qty_base) FROM stock_balances sbal \
                   JOIN lots l ON l.id = sbal.lot_id \
                   WHERE sbal.item_id = i.id AND l.status = 'QUARANTINE'), 0) AS quarantine, \
         COALESCE((SELECT sum(GREATEST(pol.ordered_qty_base - pol.received_qty, 0)) \
                   FROM purchase_order_lines pol \
                   JOIN purchase_orders po ON po.id = pol.po_id \
                   WHERE pol.item_id = i.id \
                     AND po.status IN ('CONFIRMED', 'PARTIALLY_RECEIVED')), 0) AS incoming \
         FROM items i JOIN uoms bu ON bu.id = i.base_uom_id WHERE i.id = ANY($1)",
        eligible = ELIGIBLE_STOCK.as_str()
    )
});

static SELECT_MATERIAL_ITEMS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "WITH {POINTS} \
         SELECT {ITEM_COLUMNS}, i.id AS material_item_id, pu.code AS unit_code, pu.name AS unit_name, pu.base_per_unit, \
         lp.vendor_id, lp.vendor_code, lp.vendor_name, lp.vendor_is_active, lp.received_at, \
         lp.price_base * lp.exchange_rate AS price_base_vnd, lp.vat_rate_pct \
         FROM items i JOIN uoms bu ON bu.id = i.base_uom_id{unit} \
         LEFT JOIN LATERAL (SELECT * FROM pts p WHERE p.item_id = i.id \
                            ORDER BY p.received_at DESC, p.gr_line_id DESC LIMIT 1) lp ON TRUE \
         WHERE i.id = ANY($1)",
        unit = PRICE_UNIT_JOIN.as_str()
    )
});

static SELECT_LAST_PRICE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "WITH {POINTS} SELECT p.price_base * p.exchange_rate, p.vat_rate_pct FROM pts p \
         WHERE p.item_id = $1 ORDER BY p.received_at DESC, p.gr_line_id DESC LIMIT 1"
    )
});

const SELECT_EFFECTIVE_BOM: &str = "SELECT id FROM boms WHERE item_id = $1 AND status = 'ACTIVE' \
     AND effective_from <= $2 AND (effective_to IS NULL OR effective_to > $2) \
     ORDER BY effective_from DESC LIMIT 1";

#[derive(sqlx::FromRow)]
struct PlanRow {
    id: Uuid,
    plan_number: String,
    title: Option<String>,
    status: String,
    revision: i32,
    include_incoming: bool,
    include_min_stock: bool,
    notes: Option<String>,
    confirmed_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    first_date: Option<NaiveDate>,
    line_count: i64,
    po_count: i64,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    confirmed_by_id: Option<Uuid>,
    confirmed_by_username: Option<String>,
    confirmed_by_email: Option<String>,
    cancelled_by_id: Option<Uuid>,
    cancelled_by_username: Option<String>,
    cancelled_by_email: Option<String>,
}

impl TryFrom<PlanRow> for PlanRecord {
    type Error = DomainError;
    fn try_from(r: PlanRow) -> Result<Self, Self::Error> {
        Ok(PlanRecord {
            id: r.id,
            plan_number: r.plan_number,
            title: r.title,
            status: PlanStatus::from_str(&r.status)?,
            revision: r.revision,
            include_incoming: r.include_incoming,
            include_min_stock: r.include_min_stock,
            notes: r.notes,
            first_date: r.first_date,
            line_count: count(r.line_count),
            purchase_order_count: count(r.po_count),
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
            confirmed_by: user_ref(
                r.confirmed_by_id,
                r.confirmed_by_username,
                r.confirmed_by_email,
            ),
            confirmed_at: r.confirmed_at,
            cancelled_by: user_ref(
                r.cancelled_by_id,
                r.cancelled_by_username,
                r.cancelled_by_email,
            ),
            cancelled_at: r.cancelled_at,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct LineRow {
    id: Uuid,
    line_no: i32,
    qty: Decimal,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    qty_base: Decimal,
    planned_date: NaiveDate,
    notes: Option<String>,
    bom_id: Uuid,
    bom_version: i32,
    bom_status: String,
    bom_effective_from: NaiveDate,
    bom_effective_to: Option<NaiveDate>,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<LineRow> for PlanLineRecord {
    type Error = DomainError;
    fn try_from(r: LineRow) -> Result<Self, Self::Error> {
        Ok(PlanLineRecord {
            id: r.id,
            line_no: r.line_no,
            item: ItemRef::try_from(r.item)?,
            bom: BomRef {
                id: r.bom_id,
                version: r.bom_version,
                status: BomStatus::from_str(&r.bom_status)?,
            },
            bom_effective_from: r.bom_effective_from,
            bom_effective_to: r.bom_effective_to,
            qty: r.qty,
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor,
            qty_base: r.qty_base,
            planned_date: r.planned_date,
            notes: r.notes,
        })
    }
}

#[derive(sqlx::FromRow)]
struct PoRefRow {
    id: Uuid,
    po_number: String,
    status: String,
    vendor_id: Uuid,
    vendor_code: String,
    vendor_name: String,
    vendor_is_active: bool,
    line_count: i64,
}

#[derive(sqlx::FromRow)]
struct StockRow {
    id: Uuid,
    makeable: bool,
    counted: bool,
    min_stock_qty_base: Option<Decimal>,
    available: Decimal,
    quarantine: Decimal,
    incoming: Decimal,
}

#[derive(sqlx::FromRow)]
struct MaterialItemRow {
    #[sqlx(flatten)]
    item: ItemCols,
    material_item_id: Uuid,
    unit_code: Option<String>,
    unit_name: Option<String>,
    base_per_unit: Option<Decimal>,
    vendor_id: Option<Uuid>,
    vendor_code: Option<String>,
    vendor_name: Option<String>,
    vendor_is_active: Option<bool>,
    received_at: Option<DateTime<Utc>>,
    price_base_vnd: Option<Decimal>,
    vat_rate_pct: Option<Decimal>,
}

#[derive(sqlx::FromRow)]
struct NeedRow {
    item_id: Uuid,
    action: String,
    bom_id: Option<Uuid>,
    level: i32,
    required_qty_base: Decimal,
    available_qty_base: Decimal,
    quarantine_qty_base: Decimal,
    incoming_qty_base: Decimal,
    min_stock_qty_base: Decimal,
    shortage_qty_base: Decimal,
    suggested_qty_base: Decimal,
}

impl TryFrom<NeedRow> for MrpNeed {
    type Error = DomainError;
    fn try_from(r: NeedRow) -> Result<Self, Self::Error> {
        Ok(MrpNeed {
            item_id: r.item_id,
            action: PlanAction::from_str(&r.action)?,
            bom_id: r.bom_id,
            level: r.level.max(0) as u32,
            required: r.required_qty_base.normalize(),
            available: r.available_qty_base.normalize(),
            quarantine: r.quarantine_qty_base.normalize(),
            incoming: r.incoming_qty_base.normalize(),
            min_stock: r.min_stock_qty_base.normalize(),
            shortage: r.shortage_qty_base.normalize(),
            suggested: r.suggested_qty_base.normalize(),
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &PlanFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(&mut cond, qb, &["p.plan_number", "p.title", "p.notes"], q);
    }
    if let Some(status) = f.status {
        cond.next(qb).push("p.status = ").push_bind(status.as_str());
    }
}

fn plan_order_by(f: &PlanFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            PlanSort::PlanNumber => ("p.plan_number", ""),
            PlanSort::FirstDate => (
                "(SELECT min(x.planned_date) FROM production_plan_lines x WHERE x.plan_id = p.id)",
                "",
            ),
            PlanSort::Status => (
                "CASE p.status WHEN 'DRAFT' THEN 0 WHEN 'CONFIRMED' THEN 1 ELSE 2 END",
                "",
            ),
            PlanSort::CreatedAt => ("p.created_at", ""),
            PlanSort::UpdatedAt => ("p.updated_at", ""),
        },
        "p.id",
    )
}

async fn fetch_record(conn: &mut PgConnection, id: Uuid) -> Result<Option<PlanRecord>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_PLAN);
    qb.push(" WHERE p.id = ").push_bind(id);
    let row: Option<PlanRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    row.map(PlanRecord::try_from)
        .transpose()
        .map_err(RepoError::from)
}

async fn fetch_detail(conn: &mut PgConnection, id: Uuid) -> Result<Option<PlanDetail>, RepoError> {
    let Some(plan) = fetch_record(conn, id).await? else {
        return Ok(None);
    };
    let lines: Vec<LineRow> = sqlx::query_as(SELECT_LINES.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let pos: Vec<PoRefRow> = sqlx::query_as(SELECT_PURCHASE_ORDERS)
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Some(PlanDetail {
        plan,
        lines: lines
            .into_iter()
            .map(PlanLineRecord::try_from)
            .collect::<Result<_, _>>()?,
        purchase_orders: pos
            .into_iter()
            .map(|r| PlanPurchaseOrderRef {
                id: r.id,
                po_number: r.po_number,
                status: r.status,
                vendor: VendorRef {
                    id: r.vendor_id,
                    code: r.vendor_code,
                    name: r.vendor_name,
                    is_active: r.vendor_is_active,
                },
                line_count: count(r.line_count),
            })
            .collect(),
    }))
}

async fn refetch(conn: &mut PgConnection, id: Uuid) -> Result<PlanDetail, RepoError> {
    fetch_detail(conn, id).await?.ok_or(RepoError::NotFound)
}

struct LockedPlan {
    status: PlanStatus,
    revision: i32,
    plan_number: String,
    include_incoming: bool,
    include_min_stock: bool,
}

async fn lock_plan(conn: &mut PgConnection, id: Uuid) -> Result<Option<LockedPlan>, RepoError> {
    let row: Option<(String, i32, String, bool, bool)> = sqlx::query_as(
        "SELECT status, revision, plan_number, include_incoming, include_min_stock \
         FROM production_plans WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    row.map(
        |(status, revision, plan_number, include_incoming, include_min_stock)| {
            Ok(LockedPlan {
                status: PlanStatus::from_str(&status)?,
                revision,
                plan_number,
                include_incoming,
                include_min_stock,
            })
        },
    )
    .transpose()
    .map_err(|e: DomainError| RepoError::from(e))
}

async fn lock_draft<T>(
    conn: &mut PgConnection,
    id: Uuid,
    revision: Option<i32>,
) -> Result<Result<LockedPlan, PlanWrite<T>>, RepoError> {
    Ok(match lock_plan(conn, id).await? {
        None => Err(PlanWrite::NotFound),
        Some(p) if p.status != PlanStatus::Draft => Err(PlanWrite::WrongStatus(p.status)),
        Some(p) if revision.is_some_and(|r| r != p.revision) => Err(PlanWrite::Stale),
        Some(p) => Ok(p),
    })
}

struct ResolvedLine {
    item_id: Uuid,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    factor: Decimal,
}

async fn resolve_lines(
    conn: &mut PgConnection,
    lines: &[NewPlanLine],
) -> Result<Result<Vec<ResolvedLine>, Vec<(i32, PlanLineProblem)>>, RepoError> {
    let mut out = Vec::with_capacity(lines.len());
    let mut problems = Vec::new();
    for (line_no, line) in (1..).zip(lines) {
        let bom: Option<(Uuid, String, NaiveDate, Option<NaiveDate>, Uuid)> = sqlx::query_as(
            "SELECT item_id, status, effective_from, effective_to, uom_id FROM boms \
             WHERE id = $1 FOR SHARE",
        )
        .bind(line.bom_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        let Some((item_id, status, from, to, bom_uom)) = bom else {
            problems.push((line_no, PlanLineProblem::BomNotFound));
            continue;
        };
        if status != BomStatus::Active.as_str() {
            problems.push((line_no, PlanLineProblem::BomNotActive));
            continue;
        }
        if line.planned_date < from || to.is_some_and(|to| line.planned_date >= to) {
            problems.push((line_no, PlanLineProblem::BomNotInEffect));
            continue;
        }
        let uom_id = line.uom_id.unwrap_or(bom_uom);
        match resolve_unit(conn, item_id, uom_id).await? {
            Ok(u) => out.push(ResolvedLine {
                item_id,
                uom_id,
                uom_code: u.uom_code,
                uom_name: u.uom_name,
                factor: u.factor,
            }),
            Err(UnitRejection::NotUsable) => {
                problems.push((line_no, PlanLineProblem::UomNotUsable));
            }
            Err(UnitRejection::FactorTooPrecise) => {
                problems.push((line_no, PlanLineProblem::FactorTooPrecise));
            }
        }
    }
    Ok(if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    })
}

async fn write_lines(
    conn: &mut PgConnection,
    plan_id: Uuid,
    lines: &[NewPlanLine],
    resolved: &[ResolvedLine],
) -> Result<(), RepoError> {
    sqlx::query("DELETE FROM production_plan_lines WHERE plan_id = $1")
        .bind(plan_id)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    for ((line_no, line), unit) in (1..).zip(lines).zip(resolved) {
        sqlx::query(
            "INSERT INTO production_plan_lines (plan_id, line_no, item_id, bom_id, qty, uom_id, \
             uom_code, uom_name, conversion_factor, planned_date, notes) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(plan_id)
        .bind(line_no)
        .bind(unit.item_id)
        .bind(line.bom_id)
        .bind(line.qty)
        .bind(unit.uom_id)
        .bind(&unit.uom_code)
        .bind(&unit.uom_name)
        .bind(unit.factor)
        .bind(line.planned_date)
        .bind(line.notes.as_deref())
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    }
    Ok(())
}

async fn load_bom(conn: &mut PgConnection, id: Uuid) -> Result<Option<MrpBom>, RepoError> {
    let head: Option<(Uuid, Decimal, Decimal)> =
        sqlx::query_as("SELECT item_id, output_qty_base, yield_rate FROM boms WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    let Some((item_id, output_qty_base, yield_rate)) = head else {
        return Ok(None);
    };
    let lines: Vec<(Uuid, Decimal, Decimal)> = sqlx::query_as(
        "SELECT bl.component_item_id, bl.qty_base, bl.scrap_rate FROM bom_lines bl \
         JOIN items i ON i.id = bl.component_item_id \
         WHERE bl.bom_id = $1 AND i.is_stock_tracked ORDER BY bl.line_no",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(Some(MrpBom {
        id,
        item_id,
        output_qty_base,
        yield_rate,
        lines: lines
            .into_iter()
            .map(|(item_id, qty_base, scrap_rate)| MrpBomLine {
                item_id,
                qty_base,
                scrap_rate,
            })
            .collect(),
    }))
}

async fn compute(
    conn: &mut PgConnection,
    plan_id: Uuid,
    options: MrpOptions,
) -> Result<(Option<NaiveDate>, Vec<MrpNeed>), RepoError> {
    let lines: Vec<(Uuid, Decimal, NaiveDate)> = sqlx::query_as(
        "SELECT bom_id, qty_base, planned_date FROM production_plan_lines \
         WHERE plan_id = $1 ORDER BY line_no",
    )
    .bind(plan_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let Some(stock_date) = lines.iter().map(|l| l.2).min() else {
        return Ok((None, Vec::new()));
    };
    let demands: Vec<MrpDemand> = lines
        .iter()
        .map(|(bom_id, qty_base, _)| MrpDemand {
            bom_id: *bom_id,
            qty_base: *qty_base,
        })
        .collect();

    let mut boms: HashMap<Uuid, MrpBom> = HashMap::new();
    let mut sub_boms: HashMap<Uuid, Uuid> = HashMap::new();
    let mut checked: HashSet<Uuid> = HashSet::new();
    let mut queue: Vec<Uuid> = demands.iter().map(|d| d.bom_id).collect();
    while let Some(bom_id) = queue.pop() {
        if boms.contains_key(&bom_id) {
            continue;
        }
        let Some(bom) = load_bom(conn, bom_id).await? else {
            continue;
        };
        for line in &bom.lines {
            if !checked.insert(line.item_id) {
                continue;
            }
            let sub: Option<Uuid> = sqlx::query_scalar(SELECT_EFFECTIVE_BOM)
                .bind(line.item_id)
                .bind(stock_date)
                .fetch_optional(&mut *conn)
                .await
                .map_err(map_sqlx_error)?;
            if let Some(sub) = sub {
                sub_boms.insert(line.item_id, sub);
                queue.push(sub);
            }
        }
        boms.insert(bom_id, bom);
    }

    let items: Vec<Uuid> = checked.into_iter().collect();
    let rows: Vec<StockRow> = sqlx::query_as(SELECT_STOCK.as_str())
        .bind(&items)
        .bind(stock_date)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let stock: HashMap<Uuid, MrpStock> = rows
        .into_iter()
        .map(|r| {
            (
                r.id,
                MrpStock {
                    makeable: r.makeable,
                    counted_in_units: r.counted,
                    available: r.available,
                    quarantine: r.quarantine,
                    incoming: r.incoming,
                    min_stock: r.min_stock_qty_base,
                },
            )
        })
        .collect();
    let needs = plan_requirements(&MrpInput {
        demands: &demands,
        boms: &boms,
        sub_boms: &sub_boms,
        stock: &stock,
        options,
    });
    Ok((Some(stock_date), needs))
}

fn vendor_of(
    id: Option<Uuid>,
    code: Option<String>,
    name: Option<String>,
    active: Option<bool>,
) -> Option<VendorRef> {
    match (id, code, name, active) {
        (Some(id), Some(code), Some(name), Some(is_active)) => Some(VendorRef {
            id,
            code,
            name,
            is_active,
        }),
        _ => None,
    }
}

async fn enrich(
    conn: &mut PgConnection,
    plan_id: Uuid,
    needs: Vec<MrpNeed>,
) -> Result<Vec<PlanMaterial>, RepoError> {
    let ids: Vec<Uuid> = needs.iter().map(|n| n.item_id).collect();
    let rows: Vec<MaterialItemRow> = sqlx::query_as(SELECT_MATERIAL_ITEMS.as_str())
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let mut info: HashMap<Uuid, MaterialItemRow> = HashMap::new();
    for r in rows {
        info.insert(r.material_item_id, r);
    }

    let vendor_rows: Vec<(Uuid, Uuid, String, String, bool)> = sqlx::query_as(
        "SELECT vi.item_id, v.id, v.code, v.name, v.is_active FROM vendor_items vi \
         JOIN vendors v ON v.id = vi.vendor_id \
         WHERE vi.item_id = ANY($1) AND v.is_active ORDER BY v.code",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut vendors: HashMap<Uuid, Vec<VendorRef>> = HashMap::new();
    for (item_id, id, code, name, is_active) in vendor_rows {
        vendors.entry(item_id).or_default().push(VendorRef {
            id,
            code,
            name,
            is_active,
        });
    }

    let last_po: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT DISTINCT ON (pol.item_id) pol.item_id, po.vendor_id \
         FROM purchase_order_lines pol JOIN purchase_orders po ON po.id = pol.po_id \
         WHERE pol.item_id = ANY($1) AND po.status NOT IN ('DRAFT', 'CANCELLED') \
         ORDER BY pol.item_id, po.order_date DESC, po.created_at DESC",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let last_po: HashMap<Uuid, Uuid> = last_po.into_iter().collect();

    let ordered: Vec<(Uuid, Decimal)> = sqlx::query_as(
        "SELECT pol.item_id, sum(pol.ordered_qty_base) FROM purchase_order_lines pol \
         JOIN purchase_orders po ON po.id = pol.po_id \
         WHERE po.production_plan_id = $1 AND po.status <> 'CANCELLED' GROUP BY pol.item_id",
    )
    .bind(plan_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let ordered: HashMap<Uuid, Decimal> = ordered.into_iter().collect();

    let bom_ids: Vec<Uuid> = needs.iter().filter_map(|n| n.bom_id).collect();
    let bom_rows: Vec<(Uuid, i32, String)> =
        sqlx::query_as("SELECT id, version, status FROM boms WHERE id = ANY($1)")
            .bind(&bom_ids)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    let mut bom_refs: HashMap<Uuid, BomRef> = HashMap::new();
    for (id, version, status) in bom_rows {
        bom_refs.insert(
            id,
            BomRef {
                id,
                version,
                status: BomStatus::from_str(&status)?,
            },
        );
    }

    let mut out = Vec::with_capacity(needs.len());
    for n in needs {
        let Some(r) = info.remove(&n.item_id) else {
            continue;
        };
        let item = ItemRef::try_from(r.item)?;
        let item_vendors = vendors.remove(&n.item_id).unwrap_or_default();
        let last_purchase = match (r.received_at, r.price_base_vnd) {
            (Some(received_at), Some(price_base_vnd)) => Some(LastPurchase {
                vendor: vendor_of(
                    r.vendor_id,
                    r.vendor_code,
                    r.vendor_name,
                    r.vendor_is_active,
                ),
                received_at,
                price_base_vnd: price_base_vnd.normalize(),
                vat_rate_pct: r.vat_rate_pct.unwrap_or_default().normalize(),
            }),
            _ => None,
        };
        let pick =
            |id: Option<Uuid>| id.and_then(|id| item_vendors.iter().find(|v| v.id == id).cloned());
        let suggested_vendor = pick(
            last_purchase
                .as_ref()
                .and_then(|l| l.vendor.as_ref().map(|v| v.id)),
        )
        .or_else(|| pick(last_po.get(&n.item_id).copied()))
        .or_else(|| item_vendors.first().cloned());
        let unit = match (r.unit_code, r.unit_name, r.base_per_unit) {
            (Some(code), Some(name), Some(base_per_unit)) => Some(PriceUnit {
                code,
                name,
                base_per_unit: base_per_unit.normalize(),
            }),
            _ => None,
        };
        out.push(PlanMaterial {
            is_semi_finished: item.item_type == ItemType::SemiFinished,
            item,
            action: n.action,
            bom: n.bom_id.and_then(|id| bom_refs.get(&id).cloned()),
            level: n.level,
            unit,
            required: n.required,
            available: n.available,
            quarantine: n.quarantine,
            incoming: n.incoming,
            min_stock: n.min_stock,
            shortage: n.shortage,
            suggested: n.suggested,
            ordered: ordered
                .get(&n.item_id)
                .copied()
                .unwrap_or_default()
                .normalize(),
            last_purchase,
            suggested_vendor,
            vendors: item_vendors,
        });
    }
    out.sort_by(|a, b| a.item.code.cmp(&b.item.code));
    Ok(out)
}

async fn save_snapshot(
    conn: &mut PgConnection,
    plan_id: Uuid,
    needs: &[MrpNeed],
) -> Result<(), RepoError> {
    sqlx::query("DELETE FROM production_plan_materials WHERE plan_id = $1")
        .bind(plan_id)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    for n in needs {
        sqlx::query(
            "INSERT INTO production_plan_materials (plan_id, item_id, action, bom_id, level, \
             required_qty_base, available_qty_base, quarantine_qty_base, incoming_qty_base, \
             min_stock_qty_base, shortage_qty_base, suggested_qty_base) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(plan_id)
        .bind(n.item_id)
        .bind(n.action.as_str())
        .bind(n.bom_id)
        .bind(i32::try_from(n.level).unwrap_or(i32::MAX))
        .bind(n.required)
        .bind(n.available)
        .bind(n.quarantine)
        .bind(n.incoming)
        .bind(n.min_stock)
        .bind(n.shortage)
        .bind(n.suggested)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    }
    Ok(())
}

async fn load_snapshot(conn: &mut PgConnection, plan_id: Uuid) -> Result<Vec<MrpNeed>, RepoError> {
    let rows: Vec<NeedRow> = sqlx::query_as(
        "SELECT item_id, action, bom_id, level, required_qty_base, available_qty_base, \
         quarantine_qty_base, incoming_qty_base, min_stock_qty_base, shortage_qty_base, \
         suggested_qty_base FROM production_plan_materials WHERE plan_id = $1",
    )
    .bind(plan_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    rows.into_iter()
        .map(|r| MrpNeed::try_from(r).map_err(RepoError::from))
        .collect()
}

fn ceil_dp(qty: Decimal, dp: u32) -> Decimal {
    qty.round_dp_with_strategy(dp, RoundingStrategy::AwayFromZero)
        .normalize()
}

struct PurchaseTerms {
    currency: Currency,
    exchange_rate: Decimal,
}

async fn vendor_terms(
    conn: &mut PgConnection,
    vendor_id: Uuid,
) -> Result<PurchaseTerms, RepoError> {
    let row: Option<(String, Decimal)> = sqlx::query_as(
        "SELECT currency, exchange_rate FROM purchase_orders \
         WHERE vendor_id = $1 AND status NOT IN ('DRAFT', 'CANCELLED') \
         ORDER BY order_date DESC, created_at DESC LIMIT 1",
    )
    .bind(vendor_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(match row {
        Some((currency, exchange_rate)) => PurchaseTerms {
            currency: Currency::from_str(&currency)?,
            exchange_rate,
        },
        None => PurchaseTerms {
            currency: Currency::Vnd,
            exchange_rate: Decimal::ONE,
        },
    })
}

async fn draft_line(
    conn: &mut PgConnection,
    item_id: Uuid,
    vendor_id: Uuid,
    qty_base: Decimal,
    terms: &PurchaseTerms,
) -> Result<NewPoLine, RepoError> {
    type LastLine = (Uuid, Decimal, Decimal, Decimal, String, Decimal);
    let last: Option<LastLine> = sqlx::query_as(
        "SELECT pl.uom_id, pl.conversion_factor, pl.unit_price, pl.vat_rate_pct, po.currency, \
         po.exchange_rate FROM purchase_order_lines pl \
         JOIN purchase_orders po ON po.id = pl.po_id \
         WHERE pl.item_id = $1 AND po.vendor_id = $2 \
           AND po.status NOT IN ('DRAFT', 'CANCELLED') \
         ORDER BY po.order_date DESC, po.created_at DESC, pl.line_no LIMIT 1",
    )
    .bind(item_id)
    .bind(vendor_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    if let Some((uom_id, factor, unit_price, vat_rate_pct, currency, rate)) = last
        && resolve_unit(conn, item_id, uom_id).await?.is_ok()
    {
        let unit_price = if currency == terms.currency.as_str() {
            unit_price
        } else {
            (unit_price * rate / terms.exchange_rate).round_dp(4)
        };
        return Ok(NewPoLine {
            item_id,
            uom_id,
            ordered_qty: ceil_dp(qty_base / factor, 3),
            unit_price: unit_price.normalize(),
            vat_rate_pct,
            notes: None,
        });
    }

    let price_unit: Option<Uuid> = sqlx::query_scalar(
        "SELECT u.id FROM items i JOIN uoms bu ON bu.id = i.base_uom_id \
         JOIN uoms u ON u.dimension = bu.dimension AND u.is_active \
         AND u.ratio_to_anchor IS NOT NULL AND bu.ratio_to_anchor IS NOT NULL \
         AND u.code = CASE bu.dimension WHEN 'MASS' THEN 'KG' WHEN 'VOLUME' THEN 'L' \
                      WHEN 'COUNT' THEN 'PCS' WHEN 'LENGTH' THEN 'M' END \
         WHERE i.id = $1",
    )
    .bind(item_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let base_uom: Uuid = sqlx::query_scalar("SELECT base_uom_id FROM items WHERE id = $1")
        .bind(item_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let mut uom_id = base_uom;
    let mut factor = Decimal::ONE;
    if let Some(candidate) = price_unit
        && let Ok(u) = resolve_unit(conn, item_id, candidate).await?
    {
        uom_id = candidate;
        factor = u.factor;
    }
    let last_price: Option<(Decimal, Decimal)> = sqlx::query_as(SELECT_LAST_PRICE.as_str())
        .bind(item_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let (unit_price, vat_rate_pct) = match last_price {
        Some((price_vnd, vat)) => (
            (price_vnd * factor / terms.exchange_rate)
                .round_dp(4)
                .normalize(),
            vat,
        ),
        None => (Decimal::ZERO, Decimal::ZERO),
    };
    Ok(NewPoLine {
        item_id,
        uom_id,
        ordered_qty: ceil_dp(qty_base / factor, 3),
        unit_price,
        vat_rate_pct,
        notes: None,
    })
}

fn purchase_problem(rejection: LineRejection) -> PlanPurchaseProblem {
    match rejection {
        LineRejection::ItemNotFound => PlanPurchaseProblem::NotInPlan,
        LineRejection::ItemInactive => PlanPurchaseProblem::ItemInactive,
        LineRejection::ItemNotSupplied => PlanPurchaseProblem::NotSupplied,
        LineRejection::UomNotUsable | LineRejection::FactorTooPrecise => {
            PlanPurchaseProblem::NotPurchasable
        }
    }
}

impl ProductionPlanRepo for PgProductionPlanRepo {
    async fn list(
        &self,
        filter: &PlanFilter,
        page: PageRequest,
    ) -> Result<Paged<PlanRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*) FROM production_plans p");
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let mut rows = QueryBuilder::<Postgres>::new(SELECT_PLAN);
        push_filters(&mut rows, filter);
        rows.push(plan_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<PlanRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(PlanRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<PlanDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        input: PlanInput,
        created_by: Uuid,
        actor: &str,
    ) -> Result<PlanWrite<PlanDetail>, RepoError> {
        if input.lines.is_empty() {
            return Ok(PlanWrite::NoLines);
        }
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let resolved = match resolve_lines(&mut tx, &input.lines).await? {
            Ok(r) => r,
            Err(p) => return Ok(PlanWrite::LinesRejected(p)),
        };
        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO production_plans (plan_number, title, include_incoming, \
             include_min_stock, notes, created_by) VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
        )
        .bind(&number)
        .bind(input.title.as_deref())
        .bind(input.include_incoming)
        .bind(input.include_min_stock)
        .bind(input.notes.as_deref())
        .bind(created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        write_lines(&mut tx, id, &input.lines, &resolved).await?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PlanWrite::Done(detail))
    }

    async fn update(
        &self,
        id: Uuid,
        revision: i32,
        input: PlanInput,
        actor: &str,
    ) -> Result<PlanWrite<PlanDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, id, Some(revision)).await? {
            return Ok(w);
        }
        if input.lines.is_empty() {
            return Ok(PlanWrite::NoLines);
        }
        let resolved = match resolve_lines(&mut tx, &input.lines).await? {
            Ok(r) => r,
            Err(p) => return Ok(PlanWrite::LinesRejected(p)),
        };
        sqlx::query(
            "UPDATE production_plans SET title = $2, include_incoming = $3, \
             include_min_stock = $4, notes = $5 WHERE id = $1",
        )
        .bind(id)
        .bind(input.title.as_deref())
        .bind(input.include_incoming)
        .bind(input.include_min_stock)
        .bind(input.notes.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        write_lines(&mut tx, id, &input.lines, &resolved).await?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PlanWrite::Done(detail))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<PlanWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, id, None).await? {
            return Ok(w);
        }
        for sql in [
            "DELETE FROM production_plan_lines WHERE plan_id = $1",
            "DELETE FROM production_plans WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PlanWrite::Done(()))
    }

    async fn confirm(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> Result<PlanWrite<PlanDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, id, Some(revision)).await? {
            Ok(p) => p,
            Err(w) => return Ok(w),
        };
        let (stock_date, needs) = compute(
            &mut tx,
            id,
            MrpOptions {
                include_incoming: locked.include_incoming,
                include_min_stock: locked.include_min_stock,
            },
        )
        .await?;
        if stock_date.is_none() {
            return Ok(PlanWrite::NoLines);
        }
        save_snapshot(&mut tx, id, &needs).await?;
        sqlx::query(
            "UPDATE production_plans SET status = 'CONFIRMED', confirmed_by = $2, \
             confirmed_at = now(), computed_at = now(), stock_date = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(stock_date)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PlanWrite::Done(detail))
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<PlanWrite<PlanDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        match lock_plan(&mut tx, id).await? {
            None => return Ok(PlanWrite::NotFound),
            Some(p) if p.status != PlanStatus::Confirmed => {
                return Ok(PlanWrite::WrongStatus(p.status));
            }
            Some(_) => {}
        }
        sqlx::query(
            "UPDATE production_plans SET status = 'CANCELLED', cancelled_by = $2, \
             cancelled_at = now() WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PlanWrite::Done(detail))
    }

    async fn requirements(&self, id: Uuid) -> Result<Option<PlanRequirements>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        type Head = (String, bool, bool, Option<NaiveDate>, Option<DateTime<Utc>>);
        let head: Option<Head> = sqlx::query_as(
            "SELECT status, include_incoming, include_min_stock, stock_date, computed_at \
             FROM production_plans WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        let Some((status, include_incoming, include_min_stock, stock_date, computed_at)) = head
        else {
            return Ok(None);
        };
        let live = PlanStatus::from_str(&status)? == PlanStatus::Draft;
        let (stock_date, needs, computed_at) = match (live, computed_at) {
            (false, Some(at)) => (stock_date, load_snapshot(&mut conn, id).await?, at),
            _ => {
                let (date, needs) = compute(
                    &mut conn,
                    id,
                    MrpOptions {
                        include_incoming,
                        include_min_stock,
                    },
                )
                .await?;
                (date, needs, Utc::now())
            }
        };
        let materials = enrich(&mut conn, id, needs).await?;
        Ok(Some(PlanRequirements {
            live,
            computed_at,
            stock_date,
            materials,
        }))
    }

    async fn create_purchase_orders(
        &self,
        id: Uuid,
        lines: Vec<PlanPurchaseLine>,
        user_id: Uuid,
        actor: &str,
    ) -> Result<PlanPurchaseWrite, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_plan(&mut tx, id).await? {
            None => return Ok(PlanPurchaseWrite::NotFound),
            Some(p) if p.status != PlanStatus::Confirmed => {
                return Ok(PlanPurchaseWrite::WrongStatus(p.status));
            }
            Some(p) => p,
        };
        let snapshot: Vec<(Uuid, String, String)> = sqlx::query_as(
            "SELECT m.item_id, m.action, i.code FROM production_plan_materials m \
             JOIN items i ON i.id = m.item_id WHERE m.plan_id = $1",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let snapshot: HashMap<Uuid, (String, String)> = snapshot
            .into_iter()
            .map(|(item, action, code)| (item, (action, code)))
            .collect();

        let mut problems: Vec<(String, PlanPurchaseProblem)> = Vec::new();
        let mut groups: BTreeMap<Uuid, Vec<PlanPurchaseLine>> = BTreeMap::new();
        for line in lines {
            let Some((action, code)) = snapshot.get(&line.item_id) else {
                problems.push((line.item_id.to_string(), PlanPurchaseProblem::NotInPlan));
                continue;
            };
            if action == PlanAction::Make.as_str() {
                problems.push((code.clone(), PlanPurchaseProblem::NotPurchasable));
                continue;
            }
            if line.qty_base <= Decimal::ZERO {
                problems.push((code.clone(), PlanPurchaseProblem::QtyTooSmall));
                continue;
            }
            groups.entry(line.vendor_id).or_default().push(line);
        }
        if !problems.is_empty() {
            return Ok(PlanPurchaseWrite::Rejected(problems));
        }
        let code_of = |item: Uuid| {
            snapshot
                .get(&item)
                .map(|(_, code)| code.clone())
                .unwrap_or_else(|| item.to_string())
        };

        let mut created = Vec::new();
        for (vendor_id, group) in groups {
            let terms = vendor_terms(&mut tx, vendor_id).await?;
            let mut po_lines = Vec::with_capacity(group.len());
            for l in &group {
                let line = draft_line(&mut tx, l.item_id, vendor_id, l.qty_base, &terms).await?;
                if line.ordered_qty <= Decimal::ZERO {
                    problems.push((code_of(l.item_id), PlanPurchaseProblem::QtyTooSmall));
                }
                po_lines.push(line);
            }
            if !problems.is_empty() {
                continue;
            }
            let order = NewPurchaseOrder {
                vendor_id,
                order_date: None,
                expected_delivery_date: None,
                currency: terms.currency,
                exchange_rate: terms.exchange_rate,
                shipping_fee: Decimal::ZERO,
                discount_amount: Decimal::ZERO,
                notes: Some(format!("Tạo từ kế hoạch sản xuất {}", locked.plan_number)),
                created_by: user_id,
                lines: po_lines,
            };
            match insert_purchase_order::<()>(&mut tx, &order).await? {
                Ok(po_id) => {
                    let (po_number, vendor_code, vendor_name, vendor_active): (
                        String,
                        String,
                        String,
                        bool,
                    ) = sqlx::query_as(
                        "UPDATE purchase_orders po SET production_plan_id = $2 \
                         FROM vendors v WHERE po.id = $1 AND v.id = po.vendor_id \
                         RETURNING po.po_number, v.code, v.name, v.is_active",
                    )
                    .bind(po_id)
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(map_sqlx_error)?;
                    created.push(DraftPurchaseOrder {
                        id: po_id,
                        po_number,
                        vendor: VendorRef {
                            id: vendor_id,
                            code: vendor_code,
                            name: vendor_name,
                            is_active: vendor_active,
                        },
                        currency: terms.currency,
                        line_count: group.len() as u64,
                    });
                }
                Err(PoWrite::VendorNotFound) => {
                    for l in &group {
                        problems.push((code_of(l.item_id), PlanPurchaseProblem::VendorNotFound));
                    }
                }
                Err(PoWrite::VendorInactive) => {
                    for l in &group {
                        problems.push((code_of(l.item_id), PlanPurchaseProblem::VendorInactive));
                    }
                }
                Err(PoWrite::LinesRejected(rejected)) => {
                    for (line_no, rejection) in rejected {
                        let item = usize::try_from(line_no - 1)
                            .ok()
                            .and_then(|i| group.get(i))
                            .map(|l| code_of(l.item_id))
                            .unwrap_or_default();
                        problems.push((item, purchase_problem(rejection)));
                    }
                }
                Err(_) => {
                    for l in &group {
                        problems.push((code_of(l.item_id), PlanPurchaseProblem::NotPurchasable));
                    }
                }
            }
        }
        if !problems.is_empty() {
            return Ok(PlanPurchaseWrite::Rejected(problems));
        }
        commit(tx).await?;
        Ok(PlanPurchaseWrite::Done(created))
    }
}

async fn commit(tx: Transaction<'_, Postgres>) -> Result<(), RepoError> {
    tx.commit().await.map_err(map_sqlx_error)
}
