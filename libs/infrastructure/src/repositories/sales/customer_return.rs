use std::{collections::HashMap, str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        customer_return::{
            CustomerReturnDetail, CustomerReturnLineRecord, CustomerReturnRecord, IssueRef,
            ReturnDecision, ReturnableLine,
        },
        item::ItemType,
        purchase_order::UserRef,
        stock::{LotStatus, MovementType, StockDocStatus},
        stock_issue::IssueType,
        warehouse::BinType,
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        customer_return::{
            CustomerReturnFilter, CustomerReturnLinePatch, CustomerReturnPatch, CustomerReturnRepo,
            CustomerReturnSort, LineDecision, NewCustomerReturn, NewCustomerReturnLine,
            ReturnLineRejection, ReturnWrite, Returnable,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{
    CUSTOMER_COLUMNS, CustomerCols,
    sales_order::{add_returned, lock_order},
    sales_order_ref,
};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, order_by, push_contains_any, push_set},
        tx::begin_as,
    },
    repositories::line_order::{LineTable, apply_order},
    repositories::{
        catalog::{
            count,
            item::{ResolvedUnit, UnitRejection, resolve_unit},
        },
        stock::{
            BIN_COLUMNS, BinCols, ITEM_COLUMNS, ItemCols, LOT_SUMMARY_COLUMNS, LotSummaryCols,
            ledger::{
                LockedBin, NewMovement, Reversal, Source, check_shortfalls, lock_balances,
                lock_bins, post_movements, reverse_source,
            },
            user_ref,
        },
    },
};

const DOC_TYPE: &str = "CR";
const SOURCE: Source = Source::CustomerReturnLine;

#[derive(Clone)]
pub struct PgCustomerReturnRepo {
    pool: PgPool,
}

impl PgCustomerReturnRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

static SELECT_RETURN: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT r.id, r.return_number, r.returned_at, r.reason, r.notes, r.status, r.revision, \
         r.posted_at, r.cancelled_at, r.cancel_reason, r.created_at, r.updated_at, \
         (SELECT count(*) FROM customer_return_lines x WHERE x.return_id = r.id) AS line_count, \
         (SELECT count(*) FROM customer_return_lines x \
          WHERE x.return_id = r.id AND x.decision = 'PENDING') AS qc_pending_count, \
         gi.id AS issue_id, gi.issue_number, so.id AS so_id, so.so_number, {CUSTOMER_COLUMNS}, \
         cu.id AS created_by_id, cu.username AS created_by_username, \
         cu.email AS created_by_email, \
         pu.id AS posted_by_id, pu.username AS posted_by_username, pu.email AS posted_by_email, \
         xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
         xu.email AS cancelled_by_email {RETURN_FROM}"
    )
});

const RETURN_FROM: &str = "FROM customer_returns r \
     JOIN customers c ON c.id = r.customer_id \
     JOIN stock_issues gi ON gi.id = r.issue_id \
     JOIN users cu ON cu.id = r.created_by \
     LEFT JOIN sales_orders so ON so.id = r.sales_order_id \
     LEFT JOIN users pu ON pu.id = r.posted_by \
     LEFT JOIN users xu ON xu.id = r.cancelled_by";

static SELECT_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT rl.id, rl.line_no, rl.issue_line_id, rl.uom_id, rl.uom_code, rl.uom_name, \
         rl.conversion_factor, rl.qty, rl.qty_base, rl.notes, rl.decision, rl.decided_at, \
         rl.decision_notes, du.id AS decided_by_id, du.username AS decided_by_username, \
         du.email AS decided_by_email, {LOT_SUMMARY_COLUMNS}, {ITEM_COLUMNS}, {BIN_COLUMNS} \
         FROM customer_return_lines rl \
         LEFT JOIN users du ON du.id = rl.decided_by \
         JOIN lots l ON l.id = rl.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN items i ON i.id = rl.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         JOIN storage_bins sb ON sb.id = rl.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         WHERE rl.return_id = $1 \
         ORDER BY rl.line_no"
    )
});

const RETURNED: &str = "COALESCE((SELECT sum(x.qty_base) FROM customer_return_lines x \
     JOIN customer_returns xr ON xr.id = x.return_id \
     WHERE x.issue_line_id = gil.id AND xr.status = 'POSTED'), 0) AS returned_qty_base";

static SELECT_RETURNABLE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT gil.id, gil.line_no, gil.uom_id, gil.uom_code, gil.uom_name, \
         gil.conversion_factor, gil.qty, gil.qty_base, {RETURNED}, {LOT_SUMMARY_COLUMNS}, \
         {ITEM_COLUMNS} \
         FROM stock_issue_lines gil \
         JOIN lots l ON l.id = gil.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN items i ON i.id = gil.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         WHERE gil.issue_id = $1 \
         ORDER BY gil.line_no"
    )
});

static SELECT_ISSUE_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT gil.id, gil.item_id, gil.lot_id, gil.uom_id, gil.uom_code, gil.uom_name, \
         gil.conversion_factor, gil.qty_base, gil.sales_order_line_id, i.item_type, {RETURNED} \
         FROM stock_issue_lines gil JOIN items i ON i.id = gil.item_id \
         WHERE gil.issue_id = $1"
    )
});

const INSERT_LINE: &str = r#"
    INSERT INTO customer_return_lines
        (return_id, line_no, issue_line_id, item_id, lot_id, storage_bin_id, uom_id, uom_code,
         uom_name, conversion_factor, qty, notes)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
"#;

const HOLD_RETURNED: &str = r#"
    INSERT INTO stock_reservations
        (customer_return_line_id, item_id, lot_id, storage_bin_id, qty_base, created_by)
    SELECT id, item_id, lot_id, storage_bin_id, qty_base, $2
    FROM customer_return_lines WHERE return_id = $1
    ORDER BY lot_id, storage_bin_id, line_no
"#;

#[derive(sqlx::FromRow)]
struct ReturnRow {
    id: Uuid,
    return_number: String,
    returned_at: DateTime<Utc>,
    reason: String,
    notes: Option<String>,
    status: String,
    revision: i32,
    posted_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    line_count: i64,
    qc_pending_count: i64,
    issue_id: Uuid,
    issue_number: String,
    so_id: Option<Uuid>,
    so_number: Option<String>,
    #[sqlx(flatten)]
    customer: CustomerCols,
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

impl TryFrom<ReturnRow> for CustomerReturnRecord {
    type Error = RepoError;
    fn try_from(r: ReturnRow) -> Result<Self, Self::Error> {
        Ok(CustomerReturnRecord {
            customer: r.customer.into_ref().ok_or(RepoError::NotFound)?,
            id: r.id,
            return_number: r.return_number,
            issue: IssueRef {
                id: r.issue_id,
                issue_number: r.issue_number,
            },
            sales_order: sales_order_ref(r.so_id, r.so_number),
            returned_at: r.returned_at,
            reason: r.reason,
            notes: r.notes,
            status: StockDocStatus::from_str(&r.status)?,
            revision: r.revision,
            qc_pending_count: count(r.qc_pending_count),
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
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct LineRow {
    id: Uuid,
    line_no: i32,
    issue_line_id: Uuid,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    qty: Decimal,
    qty_base: Decimal,
    notes: Option<String>,
    decision: Option<String>,
    decided_at: Option<DateTime<Utc>>,
    decision_notes: Option<String>,
    decided_by_id: Option<Uuid>,
    decided_by_username: Option<String>,
    decided_by_email: Option<String>,
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    item: ItemCols,
    #[sqlx(flatten)]
    bin: BinCols,
}

impl TryFrom<LineRow> for CustomerReturnLineRecord {
    type Error = DomainError;
    fn try_from(r: LineRow) -> Result<Self, Self::Error> {
        Ok(CustomerReturnLineRecord {
            id: r.id,
            line_no: r.line_no,
            issue_line_id: r.issue_line_id,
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
            decision: r
                .decision
                .as_deref()
                .map(ReturnDecision::from_str)
                .transpose()?,
            decided_by: user_ref(r.decided_by_id, r.decided_by_username, r.decided_by_email),
            decided_at: r.decided_at,
            decision_notes: r.decision_notes,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ReturnableRow {
    id: Uuid,
    line_no: i32,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    qty: Decimal,
    qty_base: Decimal,
    returned_qty_base: Decimal,
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<ReturnableRow> for ReturnableLine {
    type Error = DomainError;
    fn try_from(r: ReturnableRow) -> Result<Self, Self::Error> {
        Ok(ReturnableLine {
            issue_line_id: r.id,
            line_no: r.line_no,
            item: r.item.try_into()?,
            lot: r.lot.try_into()?,
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor,
            qty: r.qty,
            qty_base: r.qty_base,
            returned_qty_base: r.returned_qty_base,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &CustomerReturnFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &[
                "r.return_number",
                "c.code",
                "c.name",
                "gi.issue_number",
                "so.so_number",
                "r.reason",
            ],
            q,
        );
    }
    if let Some(status) = f.status {
        cond.next(qb).push("r.status = ").push_bind(status.as_str());
    }
    for (column, value) in [
        ("r.customer_id = ", f.customer_id),
        ("r.sales_order_id = ", f.sales_order_id),
        ("r.issue_id = ", f.issue_id),
    ] {
        if let Some(value) = value {
            cond.next(qb).push(column).push_bind(value);
        }
    }
    if let Some(lot_id) = f.lot_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM customer_return_lines x WHERE x.return_id = r.id \
                 AND x.lot_id = ",
            )
            .push_bind(lot_id)
            .push(")");
    }
    if let Some(pending) = f.qc_pending {
        cond.next(qb).push(if pending { "" } else { "NOT " }).push(
            "EXISTS (SELECT 1 FROM customer_return_lines x WHERE x.return_id = r.id \
             AND x.decision = 'PENDING')",
        );
    }
    if let Some(from) = f.date_from {
        cond.next(qb)
            .push("(r.returned_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE >= ")
            .push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb)
            .push("(r.returned_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE <= ")
            .push_bind(to);
    }
}

fn return_order_by(f: &CustomerReturnFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            CustomerReturnSort::ReturnNumber => ("r.return_number", ""),
            CustomerReturnSort::ReturnedAt => ("r.returned_at", ""),
            CustomerReturnSort::Status => (
                "CASE r.status WHEN 'DRAFT' THEN 0 WHEN 'POSTED' THEN 1 ELSE 2 END",
                "",
            ),
            CustomerReturnSort::CreatedAt => ("r.created_at", ""),
        },
        "r.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<CustomerReturnDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_RETURN.as_str());
    qb.push(" WHERE r.id = ").push_bind(id);
    let row: Option<ReturnRow> = qb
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
    Ok(Some(CustomerReturnDetail {
        header: row.try_into()?,
        lines: lines
            .into_iter()
            .map(CustomerReturnLineRecord::try_from)
            .collect::<Result<_, _>>()?,
    }))
}

async fn refetch(conn: &mut PgConnection, id: Uuid) -> Result<CustomerReturnDetail, RepoError> {
    fetch_detail(conn, id).await?.ok_or(RepoError::NotFound)
}

struct LockedReturn {
    number: String,
    issue_id: Uuid,
    sales_order_id: Option<Uuid>,
    returned_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct LockedReturnRow {
    status: String,
    revision: i32,
    return_number: String,
    issue_id: Uuid,
    sales_order_id: Option<Uuid>,
    returned_at: DateTime<Utc>,
}

async fn lock_return<T>(
    conn: &mut PgConnection,
    id: Uuid,
    revision: Option<i32>,
    expected: StockDocStatus,
) -> Result<Result<LockedReturn, ReturnWrite<T>>, RepoError> {
    let row: Option<LockedReturnRow> = sqlx::query_as(
        "SELECT status, revision, return_number, issue_id, sales_order_id, returned_at \
         FROM customer_returns WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let Some(r) = row else {
        return Ok(Err(ReturnWrite::NotFound));
    };
    if revision.is_some_and(|rev| rev != r.revision) {
        return Ok(Err(ReturnWrite::Stale));
    }
    let status = StockDocStatus::from_str(&r.status)?;
    if status != expected {
        return Ok(Err(ReturnWrite::WrongStatus(status)));
    }
    Ok(Ok(LockedReturn {
        number: r.return_number,
        issue_id: r.issue_id,
        sales_order_id: r.sales_order_id,
        returned_at: r.returned_at,
    }))
}

struct IssueCtx {
    customer_id: Uuid,
    sales_order_id: Option<Uuid>,
    issued_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct IssueRow {
    status: String,
    issue_type: String,
    customer_id: Option<Uuid>,
    sales_order_id: Option<Uuid>,
    issued_at: DateTime<Utc>,
}

enum IssueLock {
    None,
    Share,
    Update,
}

async fn returnable_issue(
    conn: &mut PgConnection,
    id: Uuid,
    lock: IssueLock,
) -> Result<Result<IssueCtx, Returnable>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT status, issue_type, customer_id, sales_order_id, issued_at \
         FROM stock_issues WHERE id = ",
    );
    qb.push_bind(id).push(match lock {
        IssueLock::None => "",
        IssueLock::Share => " FOR SHARE",
        IssueLock::Update => " FOR UPDATE",
    });
    let row: Option<IssueRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(r) = row else {
        return Ok(Err(Returnable::IssueNotFound));
    };
    let posted_sale = StockDocStatus::from_str(&r.status)? == StockDocStatus::Posted
        && IssueType::from_str(&r.issue_type)? == IssueType::Sale;
    Ok(match r.customer_id {
        Some(customer_id) if posted_sale => Ok(IssueCtx {
            customer_id,
            sales_order_id: r.sales_order_id,
            issued_at: r.issued_at,
        }),
        _ => Err(Returnable::IssueNotReturnable),
    })
}

fn refuse_issue<T>(r: Returnable) -> ReturnWrite<T> {
    match r {
        Returnable::IssueNotFound => ReturnWrite::IssueNotFound,
        Returnable::IssueNotReturnable | Returnable::Lines(_) => ReturnWrite::IssueNotReturnable,
    }
}

#[derive(sqlx::FromRow)]
struct IssueLineRow {
    id: Uuid,
    item_id: Uuid,
    lot_id: Uuid,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    qty_base: Decimal,
    sales_order_line_id: Option<Uuid>,
    item_type: String,
    returned_qty_base: Decimal,
}

struct IssueLine {
    item_id: Uuid,
    item_type: ItemType,
    lot_id: Uuid,
    uom_id: Uuid,
    unit: ResolvedUnit,
    so_line_id: Option<Uuid>,
    returnable: Decimal,
}

type IssueLines = HashMap<Uuid, IssueLine>;

async fn load_issue_lines(
    conn: &mut PgConnection,
    issue_id: Uuid,
) -> Result<IssueLines, RepoError> {
    let rows: Vec<IssueLineRow> = sqlx::query_as(SELECT_ISSUE_LINES.as_str())
        .bind(issue_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    rows.into_iter()
        .map(|r| {
            Ok((
                r.id,
                IssueLine {
                    item_id: r.item_id,
                    item_type: ItemType::from_str(&r.item_type)?,
                    lot_id: r.lot_id,
                    uom_id: r.uom_id,
                    unit: ResolvedUnit {
                        uom_code: r.uom_code,
                        uom_name: r.uom_name,
                        factor: r.conversion_factor,
                    },
                    so_line_id: r.sales_order_line_id,
                    returnable: r.qty_base - r.returned_qty_base,
                },
            ))
        })
        .collect::<Result<_, DomainError>>()
        .map_err(RepoError::from)
}

fn bin_problem(
    bin: Option<&LockedBin>,
    item_type: ItemType,
    posting: bool,
) -> Option<ReturnLineRejection> {
    use ReturnLineRejection as R;
    match bin {
        None => Some(R::BinNotFound),
        Some(b) if !b.usable => Some(R::BinNotUsable),
        Some(b) if b.bin_type != BinType::Returns => Some(R::BinTypeNotAllowed),
        Some(b) if b.zone_type != item_type.zone_type() => Some(R::BinZoneMismatch),
        Some(b) if posting && b.counting => Some(R::BinCounting),
        Some(_) => None,
    }
}

fn take_returnable(line: &mut IssueLine, qty_base: Decimal) -> Option<ReturnLineRejection> {
    if qty_base > line.returnable {
        return Some(ReturnLineRejection::ExceedsIssued {
            returnable: line.returnable.max(Decimal::ZERO).normalize(),
        });
    }
    line.returnable -= qty_base;
    None
}

struct Planned {
    issue_line_id: Uuid,
    item_id: Uuid,
    lot_id: Uuid,
    bin_id: Uuid,
    uom_id: Uuid,
    unit: ResolvedUnit,
    qty: Decimal,
    notes: Option<String>,
}

async fn plan_line(
    conn: &mut PgConnection,
    issue_lines: &mut IssueLines,
    bins: &HashMap<Uuid, LockedBin>,
    line: &NewCustomerReturnLine,
) -> Result<Result<Planned, ReturnLineRejection>, RepoError> {
    let Some(issued) = issue_lines.get_mut(&line.issue_line_id) else {
        return Ok(Err(ReturnLineRejection::IssueLineNotFound));
    };
    if let Some(p) = bin_problem(bins.get(&line.storage_bin_id), issued.item_type, false) {
        return Ok(Err(p));
    }
    let uom_id = line.uom_id.unwrap_or(issued.uom_id);
    let unit = if uom_id == issued.uom_id {
        issued.unit.clone()
    } else {
        match resolve_unit(conn, issued.item_id, uom_id).await? {
            Ok(unit) => unit,
            Err(UnitRejection::NotUsable) => return Ok(Err(ReturnLineRejection::UomNotUsable)),
            Err(UnitRejection::FactorTooPrecise) => {
                return Ok(Err(ReturnLineRejection::FactorTooPrecise));
            }
        }
    };
    let qty_base = (line.qty * unit.factor).round_dp(6);
    if let Some(p) = take_returnable(issued, qty_base) {
        return Ok(Err(p));
    }
    Ok(Ok(Planned {
        issue_line_id: line.issue_line_id,
        item_id: issued.item_id,
        lot_id: issued.lot_id,
        bin_id: line.storage_bin_id,
        uom_id,
        unit,
        qty: line.qty,
        notes: line.notes.clone(),
    }))
}

async fn insert_line(
    conn: &mut PgConnection,
    return_id: Uuid,
    line_no: i32,
    line: &Planned,
) -> Result<(), RepoError> {
    sqlx::query(INSERT_LINE)
        .bind(return_id)
        .bind(line_no)
        .bind(line.issue_line_id)
        .bind(line.item_id)
        .bind(line.lot_id)
        .bind(line.bin_id)
        .bind(line.uom_id)
        .bind(&line.unit.uom_code)
        .bind(&line.unit.uom_name)
        .bind(line.unit.factor)
        .bind(line.qty)
        .bind(line.notes.as_deref())
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

async fn draft_issue_lines(
    conn: &mut PgConnection,
    return_id: Uuid,
    issue_id: Uuid,
    except_line: Option<Uuid>,
) -> Result<IssueLines, RepoError> {
    let mut issue_lines = load_issue_lines(conn, issue_id).await?;
    let others: Vec<(Uuid, Decimal)> = sqlx::query_as(
        "SELECT issue_line_id, sum(qty_base) FROM customer_return_lines \
         WHERE return_id = $1 AND id IS DISTINCT FROM $2 GROUP BY issue_line_id",
    )
    .bind(return_id)
    .bind(except_line)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    for (id, qty) in others {
        if let Some(line) = issue_lines.get_mut(&id) {
            line.returnable -= qty;
        }
    }
    Ok(issue_lines)
}

#[derive(sqlx::FromRow)]
struct PostLine {
    id: Uuid,
    line_no: i32,
    issue_line_id: Uuid,
    lot_id: Uuid,
    storage_bin_id: Uuid,
    qty_base: Decimal,
}

async fn post_lines(conn: &mut PgConnection, return_id: Uuid) -> Result<Vec<PostLine>, RepoError> {
    sqlx::query_as(
        "SELECT id, line_no, issue_line_id, lot_id, storage_bin_id, qty_base \
         FROM customer_return_lines WHERE return_id = $1 ORDER BY line_no",
    )
    .bind(return_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

async fn db_now(conn: &mut PgConnection) -> Result<DateTime<Utc>, RepoError> {
    sqlx::query_scalar("SELECT now()")
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_error)
}

impl CustomerReturnRepo for PgCustomerReturnRepo {
    async fn list(
        &self,
        filter: &CustomerReturnFilter,
        page: PageRequest,
    ) -> Result<Paged<CustomerReturnRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(format!("SELECT count(*) {RETURN_FROM}"));
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_RETURN.as_str());
        push_filters(&mut rows, filter);
        rows.push(return_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<ReturnRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Paged {
            items: items
                .into_iter()
                .map(CustomerReturnRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<CustomerReturnDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn returnable(&self, issue_id: Uuid) -> Result<Returnable, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        if let Err(refused) = returnable_issue(&mut conn, issue_id, IssueLock::None).await? {
            return Ok(refused);
        }
        let rows: Vec<ReturnableRow> = sqlx::query_as(SELECT_RETURNABLE.as_str())
            .bind(issue_id)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Returnable::Lines(
            rows.into_iter()
                .map(ReturnableLine::try_from)
                .collect::<Result<_, _>>()?,
        ))
    }

    async fn create(
        &self,
        ret: NewCustomerReturn,
        actor: &str,
    ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let issue = match returnable_issue(&mut tx, ret.issue_id, IssueLock::Share).await? {
            Ok(issue) => issue,
            Err(refused) => return Ok(refuse_issue(refused)),
        };
        let returned_at = match ret.returned_at {
            Some(at) => at,
            None => db_now(&mut tx).await?,
        };
        if returned_at < issue.issued_at {
            return Ok(ReturnWrite::BeforeIssued);
        }
        let mut issue_lines = load_issue_lines(&mut tx, ret.issue_id).await?;
        let bin_ids: Vec<Uuid> = ret.lines.iter().map(|l| l.storage_bin_id).collect();
        let bins = lock_bins(&mut tx, &bin_ids).await?;
        let mut planned = Vec::with_capacity(ret.lines.len());
        let mut rejected = Vec::new();
        for (line_no, line) in (1..).zip(&ret.lines) {
            match plan_line(&mut tx, &mut issue_lines, &bins, line).await? {
                Ok(p) => planned.push(p),
                Err(r) => rejected.push((line_no, r)),
            }
        }
        if !rejected.is_empty() {
            return Ok(ReturnWrite::LinesRejected(rejected));
        }

        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO customer_returns (return_number, customer_id, issue_id, sales_order_id, \
             returned_at, reason, notes, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id",
        )
        .bind(&number)
        .bind(issue.customer_id)
        .bind(ret.issue_id)
        .bind(issue.sales_order_id)
        .bind(returned_at)
        .bind(&ret.reason)
        .bind(ret.notes.as_deref())
        .bind(ret.created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        for (line_no, line) in (1..).zip(&planned) {
            insert_line(&mut tx, id, line_no, line).await?;
        }

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ReturnWrite::Done(detail))
    }

    async fn update(
        &self,
        id: Uuid,
        revision: i32,
        patch: CustomerReturnPatch,
        actor: &str,
    ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_return(&mut tx, id, Some(revision), StockDocStatus::Draft).await? {
            Ok(locked) => locked,
            Err(refused) => return Ok(refused),
        };
        if let Some(at) = patch.returned_at {
            let issued_at: DateTime<Utc> =
                sqlx::query_scalar("SELECT issued_at FROM stock_issues WHERE id = $1")
                    .bind(locked.issue_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if at < issued_at {
                return Ok(ReturnWrite::BeforeIssued);
            }
        }
        let mut qb = QueryBuilder::<Postgres>::new("UPDATE customer_returns SET ");
        let mut set = qb.separated(", ");
        push_set(&mut set, "returned_at", &patch.returned_at);
        push_set(&mut set, "reason", &patch.reason);
        push_set(&mut set, "notes", &patch.notes);
        qb.push(" WHERE id = ").push_bind(id);
        qb.build().execute(&mut *tx).await.map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ReturnWrite::Done(detail))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<ReturnWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_return(&mut tx, id, None, StockDocStatus::Draft).await? {
            return Ok(refused);
        }
        for sql in [
            "DELETE FROM customer_return_lines WHERE return_id = $1",
            "DELETE FROM customer_returns WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ReturnWrite::Done(()))
    }

    async fn add_line(
        &self,
        id: Uuid,
        line: NewCustomerReturnLine,
        actor: &str,
    ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_return(&mut tx, id, None, StockDocStatus::Draft).await? {
            Ok(locked) => locked,
            Err(refused) => return Ok(refused),
        };
        let line_no: i32 = sqlx::query_scalar(
            "SELECT COALESCE(max(line_no), 0) + 1 FROM customer_return_lines WHERE return_id = $1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let mut issue_lines = draft_issue_lines(&mut tx, id, locked.issue_id, None).await?;
        let bins = lock_bins(&mut tx, &[line.storage_bin_id]).await?;
        let planned = match plan_line(&mut tx, &mut issue_lines, &bins, &line).await? {
            Ok(planned) => planned,
            Err(r) => return Ok(ReturnWrite::LinesRejected(vec![(line_no, r)])),
        };
        insert_line(&mut tx, id, line_no, &planned).await?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ReturnWrite::Done(detail))
    }

    async fn update_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        patch: CustomerReturnLinePatch,
        actor: &str,
    ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_return(&mut tx, id, None, StockDocStatus::Draft).await? {
            Ok(locked) => locked,
            Err(refused) => return Ok(refused),
        };
        let current: Option<(i32, Uuid, Uuid, Uuid, Decimal, Option<String>)> = sqlx::query_as(
            "SELECT line_no, issue_line_id, storage_bin_id, uom_id, qty, notes \
             FROM customer_return_lines WHERE id = $1 AND return_id = $2",
        )
        .bind(line_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((line_no, issue_line_id, bin_id, uom_id, qty, notes)) = current else {
            return Ok(ReturnWrite::LineNotFound);
        };
        let merged = NewCustomerReturnLine {
            issue_line_id,
            storage_bin_id: patch.storage_bin_id.unwrap_or(bin_id),
            uom_id: Some(patch.uom_id.unwrap_or(uom_id)),
            qty: patch.qty.unwrap_or(qty),
            notes: patch.notes.unwrap_or(notes),
        };
        let mut issue_lines =
            draft_issue_lines(&mut tx, id, locked.issue_id, Some(line_id)).await?;
        let bins = lock_bins(&mut tx, &[merged.storage_bin_id]).await?;
        let planned = match plan_line(&mut tx, &mut issue_lines, &bins, &merged).await? {
            Ok(planned) => planned,
            Err(r) => return Ok(ReturnWrite::LinesRejected(vec![(line_no, r)])),
        };
        sqlx::query(
            "UPDATE customer_return_lines SET storage_bin_id = $2, uom_id = $3, uom_code = $4, \
             uom_name = $5, conversion_factor = $6, qty = $7, notes = $8 WHERE id = $1",
        )
        .bind(line_id)
        .bind(planned.bin_id)
        .bind(planned.uom_id)
        .bind(&planned.unit.uom_code)
        .bind(&planned.unit.uom_name)
        .bind(planned.unit.factor)
        .bind(planned.qty)
        .bind(planned.notes.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ReturnWrite::Done(detail))
    }

    async fn delete_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> Result<ReturnWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_return(&mut tx, id, None, StockDocStatus::Draft).await? {
            return Ok(refused);
        }
        let deleted =
            sqlx::query("DELETE FROM customer_return_lines WHERE id = $1 AND return_id = $2")
                .bind(line_id)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
        if deleted == 0 {
            return Ok(ReturnWrite::LineNotFound);
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ReturnWrite::Done(()))
    }

    async fn reorder_lines(
        &self,
        id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_return(&mut tx, id, None, StockDocStatus::Draft).await? {
            return Ok(refused);
        }
        let table = LineTable {
            table: "customer_return_lines",
            parent: "return_id",
        };
        if !apply_order(&mut tx, table, id, &line_ids).await? {
            return Ok(ReturnWrite::LinesChanged);
        }

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ReturnWrite::Done(detail))
    }

    async fn post(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_return(&mut tx, id, Some(revision), StockDocStatus::Draft).await? {
            Ok(locked) => locked,
            Err(refused) => return Ok(refused),
        };
        let issue = match returnable_issue(&mut tx, locked.issue_id, IssueLock::Update).await? {
            Ok(issue) => issue,
            Err(refused) => return Ok(refuse_issue(refused)),
        };
        if locked.returned_at < issue.issued_at {
            return Ok(ReturnWrite::BeforeIssued);
        }
        let lines = post_lines(&mut tx, id).await?;
        if lines.is_empty() {
            return Ok(ReturnWrite::NoLines);
        }
        if let Some(order_id) = locked.sales_order_id {
            lock_order(&mut tx, order_id)
                .await?
                .ok_or(RepoError::NotFound)?;
        }
        let mut issue_lines = load_issue_lines(&mut tx, locked.issue_id).await?;
        let bin_ids: Vec<Uuid> = lines.iter().map(|l| l.storage_bin_id).collect();
        let bins = lock_bins(&mut tx, &bin_ids).await?;
        let mut rejected = Vec::new();
        let mut returned: HashMap<Uuid, Decimal> = HashMap::new();
        for l in &lines {
            let Some(issued) = issue_lines.get_mut(&l.issue_line_id) else {
                rejected.push((l.line_no, ReturnLineRejection::IssueLineNotFound));
                continue;
            };
            let problem = bin_problem(bins.get(&l.storage_bin_id), issued.item_type, true)
                .or_else(|| take_returnable(issued, l.qty_base));
            match problem {
                Some(p) => rejected.push((l.line_no, p)),
                None => {
                    if let Some(so_line) = issued.so_line_id {
                        *returned.entry(so_line).or_default() += l.qty_base;
                    }
                }
            }
        }
        if !rejected.is_empty() {
            return Ok(ReturnWrite::LinesRejected(rejected));
        }

        let mut moves: Vec<NewMovement> = lines
            .iter()
            .map(|l| NewMovement {
                movement_type: MovementType::CustomerReturn,
                lot_id: l.lot_id,
                bin_id: l.storage_bin_id,
                qty_base: l.qty_base,
                source_line_id: l.id,
            })
            .collect();
        moves.sort_unstable_by_key(|m| (m.lot_id, m.bin_id));
        post_movements(&mut tx, SOURCE, locked.returned_at, user_id, &moves).await?;
        sqlx::query(HOLD_RETURNED)
            .bind(id)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query("UPDATE customer_return_lines SET decision = 'PENDING' WHERE return_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if let Some(order_id) = locked.sales_order_id {
            let deltas: Vec<(Uuid, Decimal)> = returned.into_iter().collect();
            add_returned(&mut tx, order_id, &deltas).await?;
        }
        sqlx::query(
            "UPDATE customer_returns SET status = 'POSTED', posted_by = $2, posted_at = now() \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ReturnWrite::Done(detail))
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_return(&mut tx, id, None, StockDocStatus::Posted).await? {
            Ok(locked) => locked,
            Err(refused) => return Ok(refused),
        };
        let credit_notes: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT ci.invoice_number FROM customer_invoice_lines cl \
             JOIN customer_invoices ci ON ci.id = cl.invoice_id \
             JOIN customer_return_lines rl ON rl.id = cl.return_line_id \
             WHERE rl.return_id = $1 AND ci.status <> 'CANCELLED' ORDER BY ci.invoice_number",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if !credit_notes.is_empty() {
            return Ok(ReturnWrite::HasCreditNotes(credit_notes));
        }
        let decided: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM customer_return_lines \
             WHERE return_id = $1 AND decision IS DISTINCT FROM 'PENDING')",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if decided {
            return Ok(ReturnWrite::HasDecisions);
        }
        if let Some(order_id) = locked.sales_order_id {
            lock_order(&mut tx, order_id)
                .await?
                .ok_or(RepoError::NotFound)?;
        }
        let lines = post_lines(&mut tx, id).await?;
        lock_balances(&mut tx, lines.iter().map(|l| (l.lot_id, l.storage_bin_id))).await?;
        sqlx::query(
            "UPDATE stock_reservations SET status = 'RELEASED' \
             WHERE status = 'ACTIVE' AND customer_return_line_id IN \
                 (SELECT id FROM customer_return_lines WHERE return_id = $1)",
        )
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let notes = format!("Huỷ phiếu {}", locked.number);
        match reverse_source(&mut tx, SOURCE, id, user_id, &notes).await? {
            Reversal::Done(_) => {}
            Reversal::BinsCounting(bins) => return Ok(ReturnWrite::BinsCounting(bins)),
            Reversal::Shortfall(short) => return Ok(ReturnWrite::Shortfall(short)),
        }
        if let Some(order_id) = locked.sales_order_id {
            let deltas: Vec<(Uuid, Decimal)> = sqlx::query_as(
                "SELECT gil.sales_order_line_id, -sum(rl.qty_base) FROM customer_return_lines rl \
                 JOIN stock_issue_lines gil ON gil.id = rl.issue_line_id \
                 WHERE rl.return_id = $1 AND gil.sales_order_line_id IS NOT NULL \
                 GROUP BY gil.sales_order_line_id",
            )
            .bind(id)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
            add_returned(&mut tx, order_id, &deltas).await?;
        }
        sqlx::query("UPDATE customer_return_lines SET decision = NULL WHERE return_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query(
            "UPDATE customer_returns SET status = 'CANCELLED', cancelled_by = $2, \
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
        Ok(ReturnWrite::Done(detail))
    }

    async fn decide(
        &self,
        id: Uuid,
        line_id: Uuid,
        decision: LineDecision,
        user_id: Uuid,
        actor: &str,
    ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_return(&mut tx, id, None, StockDocStatus::Posted).await? {
            return Ok(refused);
        }
        let line: Option<(Uuid, Uuid, Decimal, Option<String>)> = sqlx::query_as(
            "SELECT lot_id, storage_bin_id, qty_base, decision \
             FROM customer_return_lines WHERE id = $1 AND return_id = $2",
        )
        .bind(line_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((lot_id, bin_id, qty_base, current)) = line else {
            return Ok(ReturnWrite::LineNotFound);
        };
        if current.as_deref() != Some(ReturnDecision::Pending.as_str()) {
            return Ok(ReturnWrite::AlreadyDecided);
        }
        let lot_status: String =
            sqlx::query_scalar("SELECT status FROM lots WHERE id = $1 FOR SHARE")
                .bind(lot_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        let (outcome, notes, hold_status) = match &decision {
            LineDecision::Accept { notes } => {
                let status = LotStatus::from_str(&lot_status)?;
                if status != LotStatus::Released {
                    return Ok(ReturnWrite::LotNotReleased(status));
                }
                (ReturnDecision::Accepted, notes.as_deref(), "RELEASED")
            }
            LineDecision::Reject { notes } => {
                (ReturnDecision::Rejected, Some(notes.as_str()), "CONSUMED")
            }
        };
        let rejected = outcome == ReturnDecision::Rejected;
        if rejected {
            let bins = lock_bins(&mut tx, &[bin_id]).await?;
            let counting: Vec<String> = bins
                .into_values()
                .filter(|b| b.counting)
                .map(|b| b.path)
                .collect();
            if !counting.is_empty() {
                return Ok(ReturnWrite::BinsCounting(counting));
            }
        }
        lock_balances(&mut tx, [(lot_id, bin_id)]).await?;
        sqlx::query(
            "UPDATE stock_reservations SET status = $2 \
             WHERE customer_return_line_id = $1 AND status = 'ACTIVE'",
        )
        .bind(line_id)
        .bind(hold_status)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if rejected {
            let delta = HashMap::from([((lot_id, bin_id), -qty_base)]);
            let short = check_shortfalls(&mut tx, &delta).await?;
            if !short.is_empty() {
                return Ok(ReturnWrite::Shortfall(short));
            }
            let at = db_now(&mut tx).await?;
            let scrap = NewMovement {
                movement_type: MovementType::Scrap,
                lot_id,
                bin_id,
                qty_base: -qty_base,
                source_line_id: line_id,
            };
            post_movements(&mut tx, SOURCE, at, user_id, &[scrap]).await?;
        }
        sqlx::query(
            "UPDATE customer_return_lines SET decision = $2, decided_by = $3, \
             decided_at = now(), decision_notes = $4 WHERE id = $1",
        )
        .bind(line_id)
        .bind(outcome.as_str())
        .bind(user_id)
        .bind(notes)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ReturnWrite::Done(detail))
    }
}
