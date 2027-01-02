use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
    sync::LazyLock,
};

use domain::{
    entities::{
        notification::NotificationEntity,
        production::{ProductionOrderDetail, ProductionOrderStatus, ProductionType},
        stock::{MovementType, StockDocStatus},
        stock_issue::{IssueType, StockIssueLineRecord},
        weighing::{
            WeighingLine, WeighingMaterial, WeighingOutcome, WeighingSlip, WeighingView,
            convert_planned, share_left,
        },
    },
    errors::DomainError,
    repositories::{
        RepoError,
        production::{NewProductionReturn, NewReturnLine, OrderProblem, OrderWrite},
        stock_issue::{IssueLineRejection, IssueWrite, NewIssueLine},
        weighing::{AbortInput, AbortLine, NewWeighing, WeighingRepo},
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{
    ITEM_COLUMNS, ItemCols,
    issue::{
        DOC_TYPE, LINES_FROM, LineRow, OrderCtx, SOURCE, Used, insert_lines, lock_draft,
        open_order, plan_lines, retype,
    },
    ledger::{
        NewMovement, check_shortfalls, consume_reservations, lock_balances, lock_bins,
        post_movements,
    },
};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{doc_number::next_document_number, tx::begin_as},
    repositories::{
        catalog::item::{UnitRejection, resolve_unit},
        notification,
        production::order::{
            self, MATERIAL_ISSUED, MATERIAL_RETURNED, insert_return, issued_by_material_lot,
            release_all_reservations,
        },
    },
};

const MAX_ATTEMPTS: usize = 3;
const MAX_PLANNED: Decimal = Decimal::from_parts(3567587328, 232, 0, false, 0);

#[derive(Clone)]
pub struct PgWeighingRepo {
    pool: PgPool,
}

impl PgWeighingRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const DRAFT_WEIGHED: &str = "SELECT COALESCE(sum(x.qty_base), 0) FROM stock_issue_lines x \
     JOIN stock_issues g ON g.id = x.issue_id \
     WHERE g.production_order_id = $1 AND g.status = 'DRAFT' AND x.weighed_at IS NOT NULL \
       AND x.lot_id = $2 AND x.storage_bin_id = $3";

const INSERT_HOLD: &str = "INSERT INTO stock_reservations (production_order_id, item_id, lot_id, \
     storage_bin_id, qty_base, weighed_qty_base, created_by) \
     SELECT $1, x.item_id, $2, $3, $4, $4, x.weighed_by FROM stock_issue_lines x \
     JOIN stock_issues g ON g.id = x.issue_id \
     WHERE g.production_order_id = $1 AND g.status = 'DRAFT' AND x.weighed_at IS NOT NULL \
       AND x.lot_id = $2 AND x.storage_bin_id = $3 \
     ORDER BY x.weighed_at DESC, x.id LIMIT 1";

pub(crate) async fn sync_weighed_holds(
    conn: &mut PgConnection,
    order_id: Uuid,
    keys: &[(Uuid, Uuid)],
) -> Result<(), RepoError> {
    let mut keys = keys.to_vec();
    keys.sort_unstable();
    keys.dedup();
    lock_balances(conn, keys.iter().copied()).await?;
    for (lot_id, bin_id) in keys {
        let weighed: Decimal = sqlx::query_scalar(DRAFT_WEIGHED)
            .bind(order_id)
            .bind(lot_id)
            .bind(bin_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        let hold: Option<(Uuid, Decimal, Decimal)> = sqlx::query_as(
            "SELECT id, qty_base, weighed_qty_base FROM stock_reservations \
             WHERE production_order_id = $1 AND lot_id = $2 AND storage_bin_id = $3 \
               AND status = 'ACTIVE' FOR UPDATE",
        )
        .bind(order_id)
        .bind(lot_id)
        .bind(bin_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        let Some((id, held, auto)) = hold else {
            if weighed > Decimal::ZERO {
                sqlx::query(INSERT_HOLD)
                    .bind(order_id)
                    .bind(lot_id)
                    .bind(bin_id)
                    .bind(weighed)
                    .execute(&mut *conn)
                    .await
                    .map_err(map_sqlx_error)?;
            }
            continue;
        };
        let manual = held - auto;
        let auto_next = (weighed - manual).max(Decimal::ZERO);
        if auto_next == auto {
            continue;
        }
        let sql = if manual + auto_next > Decimal::ZERO {
            "UPDATE stock_reservations SET qty_base = $2, weighed_qty_base = $3 WHERE id = $1"
        } else {
            "UPDATE stock_reservations SET status = 'RELEASED', qty_base = $2, \
             weighed_qty_base = $3 WHERE id = $1"
        };
        sqlx::query(sql)
            .bind(id)
            .bind(manual + auto_next)
            .bind(auto_next)
            .execute(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    }
    Ok(())
}

pub(super) async fn has_weighed_lines(
    conn: &mut PgConnection,
    issue_id: Uuid,
) -> Result<bool, RepoError> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM stock_issue_lines \
         WHERE issue_id = $1 AND weighed_at IS NOT NULL)",
    )
    .bind(issue_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

pub(super) async fn issue_keys(
    conn: &mut PgConnection,
    issue_id: Uuid,
) -> Result<Vec<(Uuid, Uuid)>, RepoError> {
    sqlx::query_as(
        "SELECT DISTINCT lot_id, storage_bin_id FROM stock_issue_lines WHERE issue_id = $1",
    )
    .bind(issue_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

pub(super) async fn cancel_weighed_draft(
    conn: &mut PgConnection,
    issue_id: Uuid,
    user_id: Uuid,
    reason: &str,
) -> Result<(), RepoError> {
    sqlx::query(
        "UPDATE stock_issues SET status = 'CANCELLED', cancelled_by = $2, \
         cancelled_at = now(), cancel_reason = $3 WHERE id = $1",
    )
    .bind(issue_id)
    .bind(user_id)
    .bind(reason)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn drop_unweighed(
    conn: &mut PgConnection,
    issue_id: Uuid,
    material_id: Option<Uuid>,
) -> Result<u64, RepoError> {
    Ok(sqlx::query(
        "DELETE FROM stock_issue_lines WHERE issue_id = $1 AND weighed_at IS NULL \
         AND ($2::UUID IS NULL OR production_order_material_id = $2)",
    )
    .bind(issue_id)
    .bind(material_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?
    .rows_affected())
}

pub(super) struct WeighedLine {
    pub issue_id: Uuid,
    pub line_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
}

#[derive(sqlx::FromRow)]
struct LineState {
    line_no: i32,
    item_id: Uuid,
    lot_id: Uuid,
    storage_bin_id: Uuid,
    uom_id: Uuid,
    conversion_factor: Decimal,
    planned_qty: Decimal,
    substitute_for_qty: Option<Decimal>,
}

fn rejected(line_no: i32, r: IssueLineRejection) -> IssueWrite<()> {
    IssueWrite::LinesRejected(vec![(line_no, r)])
}

pub(super) async fn apply_weight(
    conn: &mut PgConnection,
    order_id: Uuid,
    user_id: Uuid,
    input: WeighedLine,
) -> Result<Result<(), IssueWrite<()>>, RepoError> {
    use IssueLineRejection::*;
    let line: Option<LineState> = sqlx::query_as(
        "SELECT line_no, item_id, lot_id, storage_bin_id, uom_id, conversion_factor, \
         planned_qty, substitute_for_qty FROM stock_issue_lines WHERE id = $2 AND issue_id = $1",
    )
    .bind(input.issue_id)
    .bind(input.line_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let Some(line) = line else {
        return Ok(Err(IssueWrite::LineNotFound));
    };
    let unit = match input.uom_id.filter(|u| *u != line.uom_id) {
        None => None,
        Some(uom_id) => match resolve_unit(conn, line.item_id, uom_id).await? {
            Ok(u) => Some((uom_id, u)),
            Err(UnitRejection::NotUsable) => return Ok(Err(rejected(line.line_no, UomNotUsable))),
            Err(UnitRejection::FactorTooPrecise) => {
                return Ok(Err(rejected(line.line_no, FactorTooPrecise)));
            }
        },
    };
    let factor = unit
        .as_ref()
        .map_or(line.conversion_factor, |(_, u)| u.factor);
    let qty_base = (input.qty * factor).round_dp(6);
    let planned = convert_planned(line.planned_qty, line.conversion_factor, factor);
    if qty_base <= Decimal::ZERO || planned >= MAX_PLANNED {
        return Ok(Err(rejected(line.line_no, FactorTooPrecise)));
    }
    let substitute_for = line.substitute_for_qty.map(|q| {
        (q * planned * factor / (line.planned_qty * line.conversion_factor))
            .round_dp(6)
            .max(Decimal::new(1, 6))
    });

    let key = (line.lot_id, line.storage_bin_id);
    lock_balances(conn, [key]).await?;
    let available: Decimal = sqlx::query_scalar(
        "SELECT COALESCE((SELECT sb.qty_base - sb.reserved_qty_base FROM stock_balances sb \
                          WHERE sb.lot_id = $2 AND sb.storage_bin_id = $3), 0) \
              + COALESCE((SELECT sum(r.qty_base) FROM stock_reservations r \
                          WHERE r.production_order_id = $1 AND r.lot_id = $2 \
                            AND r.storage_bin_id = $3 AND r.status = 'ACTIVE'), 0) \
              - COALESCE((SELECT sum(x.qty_base) FROM stock_issue_lines x \
                          JOIN stock_issues g ON g.id = x.issue_id \
                          WHERE g.production_order_id = $1 AND g.status = 'DRAFT' \
                            AND x.weighed_at IS NOT NULL AND x.id <> $4 \
                            AND x.lot_id = $2 AND x.storage_bin_id = $3), 0)",
    )
    .bind(order_id)
    .bind(line.lot_id)
    .bind(line.storage_bin_id)
    .bind(input.line_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    if qty_base > available {
        return Ok(Err(rejected(
            line.line_no,
            NotEnoughStock {
                available: available.max(Decimal::ZERO).normalize(),
            },
        )));
    }
    sqlx::query(
        "UPDATE stock_issue_lines SET qty = $2, planned_qty = $3, conversion_factor = $4, \
         substitute_for_qty = $5, uom_id = COALESCE($6, uom_id), \
         uom_code = COALESCE($7, uom_code), uom_name = COALESCE($8, uom_name), \
         weighed_by = $9, weighed_at = now(), verified_by = NULL, verified_at = NULL \
         WHERE id = $1",
    )
    .bind(input.line_id)
    .bind(input.qty)
    .bind(planned)
    .bind(factor)
    .bind(substitute_for)
    .bind(unit.as_ref().map(|(id, _)| *id))
    .bind(unit.as_ref().map(|(_, u)| u.uom_code.as_str()))
    .bind(unit.as_ref().map(|(_, u)| u.uom_name.as_str()))
    .bind(user_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    sync_weighed_holds(conn, order_id, &[key]).await?;
    Ok(Ok(()))
}

static SELECT_MATERIALS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT pm.id, pm.line_no, pp.code AS phase_code, pm.required_qty_base, \
         i.is_stock_tracked, {issued} - {returned} AS issued_qty_base, \
         COALESCE((SELECT round(sum(gil.qty_base * COALESCE(gil.substitute_for_qty \
                          / (gil.planned_qty * gil.conversion_factor), 1)), 6) \
                   FROM stock_issue_lines gil JOIN stock_issues gi ON gi.id = gil.issue_id \
                   WHERE gil.production_order_material_id = pm.id AND gi.status = 'DRAFT' \
                     AND gil.weighed_at IS NOT NULL), 0) AS weighed_qty_base, {ITEM_COLUMNS} \
         FROM production_order_materials pm \
         LEFT JOIN production_order_phases pp ON pp.id = pm.phase_id \
         JOIN items i ON i.id = pm.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         WHERE pm.order_id = $1 ORDER BY pp.seq NULLS FIRST, pm.line_no",
        issued = MATERIAL_ISSUED.as_str(),
        returned = MATERIAL_RETURNED.as_str()
    )
});

static SELECT_ORDER_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{} WHERE gi.production_order_id = $1 \
         AND (gil.weighed_at IS NOT NULL OR gi.status <> 'CANCELLED') \
         ORDER BY gi.created_at, gi.issue_number, gil.weighed_at NULLS LAST, gil.line_no",
        LINES_FROM.as_str()
    )
});

#[derive(sqlx::FromRow)]
struct MaterialRow {
    id: Uuid,
    line_no: i32,
    phase_code: Option<String>,
    required_qty_base: Decimal,
    is_stock_tracked: bool,
    issued_qty_base: Decimal,
    weighed_qty_base: Decimal,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<MaterialRow> for WeighingMaterial {
    type Error = DomainError;
    fn try_from(r: MaterialRow) -> Result<Self, Self::Error> {
        Ok(WeighingMaterial {
            id: r.id,
            line_no: r.line_no,
            phase_code: r.phase_code,
            item: r.item.try_into()?,
            is_stock_tracked: r.is_stock_tracked,
            required_qty_base: r.required_qty_base,
            issued_qty_base: r.issued_qty_base,
            weighed_qty_base: r.weighed_qty_base,
        })
    }
}

#[derive(sqlx::FromRow)]
struct OrderLineRow {
    issue_number: String,
    issue_status: String,
    #[sqlx(flatten)]
    line: LineRow,
}

async fn load_materials(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Vec<WeighingMaterial>, RepoError> {
    let rows: Vec<MaterialRow> = sqlx::query_as(SELECT_MATERIALS.as_str())
        .bind(order_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(WeighingMaterial::try_from)
        .collect::<Result<_, _>>()?)
}

async fn load_lines(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Vec<WeighingLine>, RepoError> {
    let rows: Vec<OrderLineRow> = sqlx::query_as(SELECT_ORDER_LINES.as_str())
        .bind(order_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let mut net: HashMap<(Uuid, Uuid), Decimal> = issued_by_material_lot(conn, order_id)
        .await?
        .into_iter()
        .map(|(key, lot)| (key, lot.qty))
        .collect();
    rows.into_iter()
        .map(|r| {
            let issue_status = StockDocStatus::from_str(&r.issue_status)?;
            let line = StockIssueLineRecord::try_from(r.line)?;
            let left_qty_base = match issue_status {
                StockDocStatus::Draft if line.weighed_by.is_some() => line.qty_base,
                StockDocStatus::Draft | StockDocStatus::Cancelled => Decimal::ZERO,
                StockDocStatus::Posted => line
                    .material_id
                    .and_then(|m| net.get_mut(&(m, line.lot.id)))
                    .map_or(Decimal::ZERO, |left| share_left(left, line.qty_base)),
            };
            Ok(WeighingLine {
                issue_id: line.issue_id,
                issue_number: r.issue_number,
                issue_status,
                line,
                left_qty_base,
            })
        })
        .collect::<Result<_, DomainError>>()
        .map_err(RepoError::from)
}

async fn open_slip(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<WeighingSlip>, RepoError> {
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id, issue_number FROM stock_issues WHERE production_order_id = $1 \
         AND status = 'DRAFT' AND weighing_closed_at IS NULL \
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(order_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(row.map(|(id, issue_number)| WeighingSlip { id, issue_number }))
}

async fn load_view(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<WeighingView>, RepoError> {
    let Some(order) = order::fetch_record(conn, order_id).await? else {
        return Ok(None);
    };
    Ok(Some(WeighingView {
        order,
        open_slip: open_slip(conn, order_id).await?,
        materials: load_materials(conn, order_id).await?,
        lines: load_lines(conn, order_id).await?,
    }))
}

async fn reload(conn: &mut PgConnection, order_id: Uuid) -> Result<WeighingView, RepoError> {
    load_view(conn, order_id).await?.ok_or(RepoError::NotFound)
}

async fn create_slip(
    conn: &mut PgConnection,
    order_id: Uuid,
    user_id: Uuid,
) -> Result<Uuid, RepoError> {
    let number = next_document_number(conn, DOC_TYPE)
        .await
        .map_err(map_sqlx_error)?;
    sqlx::query_scalar(
        "INSERT INTO stock_issues (issue_number, issue_type, production_order_id, issued_at, \
         created_by) VALUES ($1, 'PRODUCTION', $2, now(), $3) RETURNING id",
    )
    .bind(&number)
    .bind(order_id)
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

async fn lock_slip(conn: &mut PgConnection, id: Uuid) -> Result<bool, RepoError> {
    if lock_draft(conn, id).await?.is_err() {
        return Ok(false);
    }
    sqlx::query_scalar("SELECT weighing_closed_at IS NULL FROM stock_issues WHERE id = $1")
        .bind(id)
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_error)
}

async fn add_weighed_line(
    conn: &mut PgConnection,
    order: &OrderCtx,
    issue_id: Uuid,
    user_id: Uuid,
    w: &NewWeighing,
) -> Result<Result<Uuid, IssueWrite<()>>, RepoError> {
    let item_id: Option<Uuid> = sqlx::query_scalar("SELECT item_id FROM lots WHERE id = $1")
        .bind(w.lot_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(item_id) = item_id else {
        return Ok(Err(rejected(0, IssueLineRejection::LotNotFound)));
    };
    let (at, line_no): (DateTime<Utc>, i32) = sqlx::query_as(
        "SELECT now(), COALESCE(MAX(line_no), 0) + 1 FROM stock_issue_lines WHERE issue_id = $1",
    )
    .bind(issue_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let used: Used = sqlx::query_as(
        "SELECT lot_id, storage_bin_id, sum(qty_base) FROM stock_issue_lines \
         WHERE issue_id = $1 AND weighed_at IS NOT NULL GROUP BY lot_id, storage_bin_id",
    )
    .bind(issue_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?
    .into_iter()
    .map(|(lot, bin, qty): (Uuid, Uuid, Decimal)| ((lot, bin), qty))
    .collect();
    let line = NewIssueLine {
        item_id,
        lot_id: Some(w.lot_id),
        storage_bin_id: Some(w.storage_bin_id),
        location_id: None,
        uom_id: w.uom_id,
        qty: w.qty,
        material_id: w.material_id,
        sales_order_line_id: None,
        notes: None,
        substitute: None,
    };
    lock_balances(conn, [(w.lot_id, w.storage_bin_id)]).await?;
    let rows = match plan_lines(
        conn,
        Some(issue_id),
        IssueType::Production,
        Some(order),
        None,
        at,
        &[line],
        used,
        line_no,
    )
    .await?
    {
        Ok(rows) => rows,
        Err(problems) => {
            return Ok(Err(IssueWrite::LinesRejected(
                problems.into_iter().map(|(_, r)| (0, r)).collect(),
            )));
        }
    };
    if rows
        .iter()
        .any(|(r, _)| (w.qty * r.factor).round_dp(6) <= Decimal::ZERO)
    {
        return Ok(Err(rejected(0, IssueLineRejection::FactorTooPrecise)));
    }
    insert_lines(conn, issue_id, line_no, &rows).await?;
    let id: Uuid = sqlx::query_scalar(
        "UPDATE stock_issue_lines SET weighed_by = $3, weighed_at = now() \
         WHERE issue_id = $1 AND line_no = $2 RETURNING id",
    )
    .bind(issue_id)
    .bind(line_no)
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    sync_weighed_holds(conn, order.id, &[(w.lot_id, w.storage_bin_id)]).await?;
    Ok(Ok(id))
}

async fn record(
    conn: &mut PgConnection,
    order: &OrderCtx,
    issue_id: Uuid,
    user_id: Uuid,
    w: &NewWeighing,
) -> Result<Result<Uuid, IssueWrite<()>>, RepoError> {
    let prepared: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM stock_issue_lines WHERE issue_id = $1 AND lot_id = $2 \
         AND storage_bin_id = $3 AND weighed_at IS NULL \
         AND ($4::UUID IS NULL OR production_order_material_id = $4) \
         ORDER BY line_no LIMIT 1",
    )
    .bind(issue_id)
    .bind(w.lot_id)
    .bind(w.storage_bin_id)
    .bind(w.material_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let Some(line_id) = prepared else {
        return add_weighed_line(conn, order, issue_id, user_id, w).await;
    };
    let line = WeighedLine {
        issue_id,
        line_id,
        uom_id: w.uom_id,
        qty: w.qty,
    };
    Ok(apply_weight(conn, order.id, user_id, line)
        .await?
        .map(|()| line_id))
}

#[derive(sqlx::FromRow)]
struct AbortDraft {
    id: Uuid,
    issued_at: DateTime<Utc>,
}

async fn lock_drafts(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Vec<AbortDraft>, RepoError> {
    sqlx::query_as(
        "SELECT id, issued_at FROM stock_issues WHERE production_order_id = $1 \
         AND status = 'DRAFT' ORDER BY id FOR UPDATE",
    )
    .bind(order_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

async fn post_spoiled_draft(
    conn: &mut PgConnection,
    order_id: Uuid,
    draft: &AbortDraft,
    lines: &[&WeighingLine],
    user_id: Uuid,
) -> Result<Result<(), OrderWrite<()>>, RepoError> {
    drop_unweighed(conn, draft.id, None).await?;
    let bin_ids: Vec<Uuid> = lines.iter().map(|l| l.line.bin.id).collect();
    let mut counting: Vec<String> = lock_bins(conn, &bin_ids)
        .await?
        .into_values()
        .filter(|b| b.counting)
        .map(|b| b.path)
        .collect();
    if !counting.is_empty() {
        counting.sort();
        return Ok(Err(OrderWrite::BinsCounting(counting)));
    }
    let mut delta: HashMap<(Uuid, Uuid), Decimal> = HashMap::new();
    for l in lines {
        *delta.entry((l.line.lot.id, l.line.bin.id)).or_default() -= l.line.qty_base;
    }
    lock_balances(conn, delta.keys().copied()).await?;
    consume_reservations(conn, order_id, &delta).await?;
    let short = check_shortfalls(conn, &delta).await?;
    if !short.is_empty() {
        return Ok(Err(OrderWrite::Shortfall(short)));
    }
    let moves: Vec<NewMovement> = lines
        .iter()
        .map(|l| NewMovement {
            movement_type: MovementType::Issue,
            lot_id: l.line.lot.id,
            bin_id: l.line.bin.id,
            qty_base: -l.line.qty_base,
            source_line_id: l.line.id,
        })
        .collect();
    post_movements(conn, SOURCE, draft.issued_at, user_id, &moves).await?;
    sqlx::query(
        "UPDATE stock_issues SET status = 'POSTED', posted_by = $2, posted_at = now() \
         WHERE id = $1",
    )
    .bind(draft.id)
    .bind(user_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(Ok(()))
}

fn match_abort_lines<'a>(
    taken: &[&'a WeighingLine],
    input: &'a [AbortLine],
) -> Result<Vec<(&'a WeighingLine, &'a AbortLine)>, Vec<OrderProblem>> {
    let ids: HashSet<Uuid> = input.iter().map(|l| l.issue_line_id).collect();
    if ids.len() != input.len() || input.len() != taken.len() {
        return Err(vec![OrderProblem::AbortLinesChanged]);
    }
    let mut out = Vec::with_capacity(input.len());
    let mut problems = Vec::new();
    for (line, l) in (1..).zip(input) {
        let Some(found) = taken.iter().find(|t| t.line.id == l.issue_line_id) else {
            return Err(vec![OrderProblem::AbortLinesChanged]);
        };
        let available = found.left_qty();
        if l.return_qty > available {
            problems.push(OrderProblem::AbortReturnTooMuch {
                line,
                available: available.normalize(),
            });
        }
        out.push((*found, l));
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

fn returned_base(line: &WeighingLine, l: &AbortLine) -> Decimal {
    (l.return_qty * line.line.conversion_factor).round_dp(6)
}

async fn return_rest(
    conn: &mut PgConnection,
    order_id: Uuid,
    input: &AbortInput,
    matched: &[(&WeighingLine, &AbortLine)],
    cancelled: &HashSet<Uuid>,
) -> Result<Result<(), Vec<OrderProblem>>, RepoError> {
    let mut numbers = Vec::new();
    let mut lines = Vec::new();
    for (no, (found, l)) in (1..).zip(matched) {
        if cancelled.contains(&found.issue_id) || l.return_qty <= Decimal::ZERO {
            continue;
        }
        numbers.push(no);
        lines.push(NewReturnLine {
            material_id: found.line.material_id,
            lot_id: found.line.lot.id,
            storage_bin_id: l.storage_bin_id.unwrap_or(found.line.bin.id),
            uom_id: Some(found.line.uom_id),
            qty: l.return_qty,
            notes: None,
        });
    }
    if lines.is_empty() {
        return Ok(Ok(()));
    }
    let ret = NewProductionReturn {
        returned_at: None,
        notes: Some(format!("Huỷ mẻ: {}", input.reason)),
        lines,
        user_id: input.user_id,
    };
    Ok(insert_return(conn, order_id, ret)
        .await?
        .map_err(|problems| {
            problems
                .into_iter()
                .map(|p| match p {
                    OrderProblem::ReturnLine { line, problem } => OrderProblem::ReturnLine {
                        line: numbers.get(line as usize - 1).copied().unwrap_or(line),
                        problem,
                    },
                    p => p,
                })
                .collect()
        }))
}

impl WeighingRepo for PgWeighingRepo {
    async fn find(&self, order_id: Uuid) -> Result<Option<WeighingView>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        load_view(&mut conn, order_id).await
    }

    async fn weigh(
        &self,
        order_id: Uuid,
        user_id: Uuid,
        weighing: NewWeighing,
        actor: &str,
    ) -> Result<IssueWrite<WeighingOutcome>, RepoError> {
        for _ in 0..MAX_ATTEMPTS {
            let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
            let slip = open_slip(&mut tx, order_id).await?;
            if let Some(slip) = &slip
                && !lock_slip(&mut tx, slip.id).await?
            {
                continue;
            }
            let order = match open_order(&mut tx, order_id, true).await? {
                Ok(o) => o,
                Err(w) => return Ok(retype(w)),
            };
            if order.production_type != ProductionType::Compounding {
                return Ok(IssueWrite::LinesRejected(vec![(
                    0,
                    IssueLineRejection::PackagingNotWeighed,
                )]));
            }
            let issue_id = match slip {
                Some(slip) => slip.id,
                None if open_slip(&mut tx, order_id).await?.is_some() => continue,
                None => create_slip(&mut tx, order_id, user_id).await?,
            };
            let line_id = match record(&mut tx, &order, issue_id, user_id, &weighing).await? {
                Ok(id) => id,
                Err(w) => return Ok(retype(w)),
            };
            sqlx::query(
                "UPDATE stock_issues SET issued_at = GREATEST(issued_at, now()) WHERE id = $1",
            )
            .bind(issue_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

            let mut view = reload(&mut tx, order_id).await?;
            let material_id = view
                .lines
                .iter()
                .find(|l| l.line.id == line_id)
                .and_then(|l| l.line.material_id);
            let enough = view
                .materials
                .iter()
                .any(|m| Some(m.id) == material_id && m.is_enough());
            let dropped_lines = if enough {
                drop_unweighed(&mut tx, issue_id, material_id).await?
            } else {
                0
            };
            if dropped_lines > 0 {
                view.lines = load_lines(&mut tx, order_id).await?;
            }
            tx.commit().await.map_err(map_sqlx_error)?;
            return Ok(IssueWrite::Done(WeighingOutcome {
                view,
                line_id,
                dropped_lines,
            }));
        }
        Err(RepoError::Unexpected(
            format!("phiếu cân của lệnh {order_id} thay đổi liên tục").into(),
        ))
    }

    async fn undo(
        &self,
        order_id: Uuid,
        line_id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<IssueWrite<WeighingView>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let issue_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT x.issue_id FROM stock_issue_lines x JOIN stock_issues g ON g.id = x.issue_id \
             WHERE x.id = $1 AND g.production_order_id = $2",
        )
        .bind(line_id)
        .bind(order_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some(issue_id) = issue_id else {
            return Ok(IssueWrite::LineNotFound);
        };
        if let Err(w) = lock_draft(&mut tx, issue_id).await? {
            return Ok(retype(w));
        }
        if let Err(w) = open_order(&mut tx, order_id, true).await? {
            return Ok(retype(w));
        }
        type State = (Uuid, Uuid, Option<Uuid>, bool, bool);
        let line: Option<State> = sqlx::query_as(
            "SELECT lot_id, storage_bin_id, weighed_by, verified_at IS NOT NULL, \
             substitute_reason IS NOT NULL FROM stock_issue_lines WHERE id = $1",
        )
        .bind(line_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((lot_id, bin_id, weighed_by, verified, substituted)) = line else {
            return Ok(IssueWrite::LineNotFound);
        };
        let problem = match weighed_by {
            None => Some(IssueLineRejection::NotWeighed),
            Some(by) if by != user_id => Some(IssueLineRejection::WeighedByOther),
            Some(_) if verified => Some(IssueLineRejection::AlreadyVerified),
            Some(_) => None,
        };
        if let Some(p) = problem {
            return Ok(IssueWrite::LinesRejected(vec![(0, p)]));
        }
        let sql = if substituted {
            "UPDATE stock_issue_lines SET qty = planned_qty, weighed_by = NULL, \
             weighed_at = NULL WHERE id = $1"
        } else {
            "DELETE FROM stock_issue_lines WHERE id = $1"
        };
        sqlx::query(sql)
            .bind(line_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sync_weighed_holds(&mut tx, order_id, &[(lot_id, bin_id)]).await?;
        sqlx::query(
            "DELETE FROM stock_issues g WHERE g.id = $1 AND g.reason IS NULL \
             AND g.notes IS NULL \
             AND NOT EXISTS (SELECT 1 FROM stock_issue_lines x WHERE x.issue_id = g.id)",
        )
        .bind(issue_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let view = reload(&mut tx, order_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(view))
    }

    async fn close(
        &self,
        order_id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<IssueWrite<WeighingView>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(slip) = open_slip(&mut tx, order_id).await? else {
            return Ok(IssueWrite::NoOpenWeighing);
        };
        if !lock_slip(&mut tx, slip.id).await? {
            return Ok(IssueWrite::NoOpenWeighing);
        }
        let order = match open_order(&mut tx, order_id, true).await? {
            Ok(o) => o,
            Err(w) => return Ok(retype(w)),
        };
        if order.production_type != ProductionType::Compounding
            || !has_weighed_lines(&mut tx, slip.id).await?
        {
            return Ok(IssueWrite::LinesRejected(vec![(
                0,
                IssueLineRejection::NothingWeighed,
            )]));
        }
        drop_unweighed(&mut tx, slip.id, None).await?;
        sqlx::query(
            "UPDATE stock_issues SET weighing_closed_at = now(), weighing_closed_by = $2 \
             WHERE id = $1",
        )
        .bind(slip.id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let view = reload(&mut tx, order_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(IssueWrite::Done(view))
    }

    async fn abort(
        &self,
        order_id: Uuid,
        input: AbortInput,
        actor: &str,
    ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let drafts = lock_drafts(&mut tx, order_id).await?;
        if let Err(w) = order::lock_with(&mut tx, order_id, ProductionOrderStatus::is_open).await? {
            return Ok(order::retype(w));
        }
        if lock_drafts(&mut tx, order_id).await?.len() != drafts.len() {
            return Ok(OrderWrite::Rejected(vec![OrderProblem::AbortLinesChanged]));
        }
        let lines = load_lines(&mut tx, order_id).await?;
        let taken: Vec<&WeighingLine> = lines
            .iter()
            .filter(|l| l.left_qty_base > Decimal::ZERO)
            .collect();
        let matched = match match_abort_lines(&taken, &input.lines) {
            Ok(m) => m,
            Err(problems) => return Ok(OrderWrite::Rejected(problems)),
        };

        let mut cancelled = HashSet::new();
        for draft in &drafts {
            let untouched = matched
                .iter()
                .filter(|(l, _)| l.issue_id == draft.id)
                .all(|(l, a)| {
                    a.return_qty == l.left_qty()
                        && a.storage_bin_id.is_none_or(|b| b == l.line.bin.id)
                });
            if untouched {
                cancel_weighed_draft(&mut tx, draft.id, input.user_id, &input.reason).await?;
                cancelled.insert(draft.id);
                continue;
            }
            let weighed: Vec<&WeighingLine> = taken
                .iter()
                .copied()
                .filter(|l| l.issue_id == draft.id)
                .collect();
            if let Err(w) =
                post_spoiled_draft(&mut tx, order_id, draft, &weighed, input.user_id).await?
            {
                return Ok(order::retype(w));
            }
        }
        if let Err(problems) = return_rest(&mut tx, order_id, &input, &matched, &cancelled).await? {
            return Ok(OrderWrite::Rejected(problems));
        }
        for (found, l) in &matched {
            let lost = found.left_qty_base - returned_base(found, l);
            if cancelled.contains(&found.issue_id) || lost <= Decimal::ZERO {
                continue;
            }
            sqlx::query(
                "INSERT INTO production_order_losses (production_order_id, issue_line_id, \
                 item_id, lot_id, qty_base, created_by) VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(order_id)
            .bind(found.line.id)
            .bind(found.line.item.id)
            .bind(found.line.lot.id)
            .bind(lost)
            .bind(input.user_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        }
        release_all_reservations(&mut tx, order_id).await?;
        sqlx::query(
            "UPDATE production_orders SET status = 'CANCELLED', cancelled_at = now(), \
             cancelled_by = $2, cancel_reason = $3 WHERE id = $1",
        )
        .bind(order_id)
        .bind(input.user_id)
        .bind(&input.reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        notification::enqueue_recall(&mut tx, NotificationEntity::ProductionOrder, order_id)
            .await?;
        let detail = order::refetch(&mut tx, order_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OrderWrite::Done(detail))
    }
}
