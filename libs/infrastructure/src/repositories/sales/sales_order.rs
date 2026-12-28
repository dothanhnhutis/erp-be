use std::str::FromStr;

use domain::{
    entities::{
        currency::Currency,
        customer::CustomerRef,
        document_event::{DocumentAction, DocumentType},
        purchase_order::UserRef,
        sales_order::{
            SalesOrderDetail, SalesOrderLineRecord, SalesOrderRecord, SoIssueRef,
            SoLineAvailability, SoLineDemand, SoStatus, allocate_availability,
        },
        stock::StockDocStatus,
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        sales::{
            NewSalesOrder, NewSoLine, SalesOrderFilter, SalesOrderPatch, SalesOrderRepo,
            SalesOrderSort, SoLinePatch, SoLineRejection, SoWrite,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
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
            item::{self as unit, ResolvedUnit, UnitRejection},
        },
        document_event::{fetch_events, record_event},
        purchasing::item_ref,
        stock::user_ref,
    },
};

const DOC_TYPE: &str = "SO";

#[derive(Clone)]
pub struct PgSalesOrderRepo {
    pool: PgPool,
}

impl PgSalesOrderRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const SELECT_SO: &str = "SELECT s.id, s.so_number, s.customer_po_no, s.status, s.order_date, \
     s.expected_delivery_date, s.ship_address, s.ship_contact, s.ship_phone, s.currency, \
     s.exchange_rate, s.subtotal, s.shipping_fee, s.tax_amount, s.discount_amount, \
     s.total_amount, s.total_amount_vnd, s.notes, s.revision, s.confirmed_at, s.closed_at, \
     s.close_reason, s.cancelled_at, s.cancel_reason, s.created_at, s.updated_at, \
     (SELECT count(*) FROM sales_order_lines l WHERE l.so_id = s.id) AS line_count, \
     c.id AS customer_id, c.code AS customer_code, c.name AS customer_name, \
     c.is_active AS customer_is_active, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     fu.id AS confirmed_by_id, fu.username AS confirmed_by_username, \
     fu.email AS confirmed_by_email, \
     du.id AS closed_by_id, du.username AS closed_by_username, du.email AS closed_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email \
     FROM sales_orders s \
     JOIN customers c ON c.id = s.customer_id \
     JOIN users cu ON cu.id = s.created_by \
     LEFT JOIN users fu ON fu.id = s.confirmed_by \
     LEFT JOIN users du ON du.id = s.closed_by \
     LEFT JOIN users xu ON xu.id = s.cancelled_by";

const SELECT_LINES: &str = r#"
    SELECT l.id, l.line_no, l.uom_id, l.uom_code, l.uom_name, l.conversion_factor,
           l.ordered_qty, l.ordered_qty_base, l.unit_price, l.vat_rate_pct, l.line_amount,
           l.line_vat_amount, l.line_amount_with_vat, l.delivered_qty_base, l.returned_qty_base,
           l.notes,
           i.id AS item_id, i.code AS item_code, i.display_name AS item_name, i.item_type,
           i.is_active AS item_is_active, b.code AS base_uom_code
    FROM sales_order_lines l
    JOIN items i ON i.id = l.item_id
    JOIN uoms b ON b.id = i.base_uom_id
    WHERE l.so_id = $1
    ORDER BY l.line_no
"#;

const SELECT_ISSUES: &str = "SELECT id, issue_number, status, issued_at, posted_at \
     FROM stock_issues WHERE sales_order_id = $1 ORDER BY issued_at, issue_number";

type IssueRow = (Uuid, String, String, DateTime<Utc>, Option<DateTime<Utc>>);

const SELECT_DEMAND: &str = r#"
    SELECT ol.id, ol.item_id, GREATEST(ol.ordered_qty_base - ol.delivered_qty_base, 0),
           COALESCE((
               SELECT sum(sbal.qty_base - sbal.reserved_qty_base)
               FROM stock_balances sbal
               JOIN lots l ON l.id = sbal.lot_id
               LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id
               JOIN storage_bins sb ON sb.id = sbal.storage_bin_id
               WHERE sbal.item_id = ol.item_id
                 AND sb.bin_type = 'PRESERVATION'
                 AND l.status = 'RELEASED'
                 AND COALESCE(COALESCE(l.expiry_date, vl.expiry_date) > t.today, TRUE)
                 AND COALESCE(l.retest_date > t.today, TRUE)
                 AND NOT lot_sale_blocked(l.id)
           ), 0)
    FROM sales_order_lines ol
    CROSS JOIN (SELECT (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE AS today) t
    WHERE ol.so_id = $1
    ORDER BY ol.line_no
"#;

const INSERT_LINE: &str = r#"
    INSERT INTO sales_order_lines
        (so_id, line_no, item_id, uom_id, uom_code, uom_name, conversion_factor, ordered_qty,
         unit_price, vat_rate_pct, notes)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
"#;

const SYNC_DELIVERY_STATUS: &str = r#"
    UPDATE sales_orders s
    SET status = t.status, closed_by = NULL, closed_at = NULL, close_reason = NULL
    FROM (SELECT CASE
                     WHEN bool_and(delivered_qty_base >= ordered_qty_base) THEN 'DELIVERED'
                     WHEN bool_or(delivered_qty_base > 0) THEN 'PARTIALLY_DELIVERED'
                     ELSE 'CONFIRMED'
                 END AS status
          FROM sales_order_lines WHERE so_id = $1) t
    WHERE s.id = $1 AND s.status <> t.status
"#;

#[derive(sqlx::FromRow)]
struct SoRow {
    id: Uuid,
    so_number: String,
    customer_po_no: Option<String>,
    status: String,
    order_date: NaiveDate,
    expected_delivery_date: Option<NaiveDate>,
    ship_address: Option<String>,
    ship_contact: Option<String>,
    ship_phone: Option<String>,
    currency: String,
    exchange_rate: Decimal,
    subtotal: Decimal,
    shipping_fee: Decimal,
    tax_amount: Decimal,
    discount_amount: Decimal,
    total_amount: Decimal,
    total_amount_vnd: Decimal,
    notes: Option<String>,
    revision: i32,
    confirmed_at: Option<DateTime<Utc>>,
    closed_at: Option<DateTime<Utc>>,
    close_reason: Option<String>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    line_count: i64,
    customer_id: Uuid,
    customer_code: String,
    customer_name: String,
    customer_is_active: bool,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    confirmed_by_id: Option<Uuid>,
    confirmed_by_username: Option<String>,
    confirmed_by_email: Option<String>,
    closed_by_id: Option<Uuid>,
    closed_by_username: Option<String>,
    closed_by_email: Option<String>,
    cancelled_by_id: Option<Uuid>,
    cancelled_by_username: Option<String>,
    cancelled_by_email: Option<String>,
}

impl TryFrom<SoRow> for SalesOrderRecord {
    type Error = DomainError;
    fn try_from(r: SoRow) -> Result<Self, Self::Error> {
        Ok(SalesOrderRecord {
            id: r.id,
            so_number: r.so_number,
            customer: CustomerRef {
                id: r.customer_id,
                code: r.customer_code,
                name: r.customer_name,
                is_active: r.customer_is_active,
            },
            customer_po_no: r.customer_po_no,
            status: SoStatus::from_str(&r.status)?,
            order_date: r.order_date,
            expected_delivery_date: r.expected_delivery_date,
            ship_address: r.ship_address,
            ship_contact: r.ship_contact,
            ship_phone: r.ship_phone,
            currency: Currency::from_str(&r.currency)?,
            exchange_rate: r.exchange_rate,
            subtotal: r.subtotal,
            shipping_fee: r.shipping_fee,
            tax_amount: r.tax_amount,
            discount_amount: r.discount_amount,
            total_amount: r.total_amount,
            total_amount_vnd: r.total_amount_vnd,
            notes: r.notes,
            revision: r.revision,
            line_count: count(r.line_count),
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
            closed_by: user_ref(r.closed_by_id, r.closed_by_username, r.closed_by_email),
            closed_at: r.closed_at,
            close_reason: r.close_reason,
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
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    ordered_qty: Decimal,
    ordered_qty_base: Decimal,
    unit_price: Decimal,
    vat_rate_pct: Decimal,
    line_amount: Decimal,
    line_vat_amount: Decimal,
    line_amount_with_vat: Decimal,
    delivered_qty_base: Decimal,
    returned_qty_base: Decimal,
    notes: Option<String>,
    item_id: Uuid,
    item_code: String,
    item_name: String,
    item_type: String,
    item_is_active: bool,
    base_uom_code: String,
}

impl TryFrom<LineRow> for SalesOrderLineRecord {
    type Error = DomainError;
    fn try_from(r: LineRow) -> Result<Self, Self::Error> {
        Ok(SalesOrderLineRecord {
            id: r.id,
            line_no: r.line_no,
            item: item_ref(
                r.item_id,
                r.item_code,
                r.item_name,
                &r.item_type,
                r.base_uom_code,
                r.item_is_active,
            )?,
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor,
            ordered_qty: r.ordered_qty,
            ordered_qty_base: r.ordered_qty_base,
            unit_price: r.unit_price,
            vat_rate_pct: r.vat_rate_pct,
            line_amount: r.line_amount,
            line_vat_amount: r.line_vat_amount,
            line_amount_with_vat: r.line_amount_with_vat,
            delivered_qty_base: r.delivered_qty_base,
            returned_qty_base: r.returned_qty_base,
            notes: r.notes,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &SalesOrderFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &["s.so_number", "s.customer_po_no", "c.code", "c.name"],
            q,
        );
    }
    if let Some(customer_id) = f.customer_id {
        cond.next(qb)
            .push("s.customer_id = ")
            .push_bind(customer_id);
    }
    if let Some(status) = f.status {
        cond.next(qb).push("s.status = ").push_bind(status.as_str());
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb)
            .push("EXISTS (SELECT 1 FROM sales_order_lines l WHERE l.so_id = s.id AND l.item_id = ")
            .push_bind(item_id)
            .push(")");
    }
    if let Some(from) = f.date_from {
        cond.next(qb).push("s.order_date >= ").push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb).push("s.order_date <= ").push_bind(to);
    }
}

fn so_order_by(f: &SalesOrderFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            SalesOrderSort::SoNumber => ("s.so_number", ""),
            SalesOrderSort::OrderDate => ("s.order_date", ""),
            SalesOrderSort::ExpectedDeliveryDate => ("s.expected_delivery_date", " NULLS LAST"),
            SalesOrderSort::Status => (
                "CASE s.status WHEN 'DRAFT' THEN 0 WHEN 'CONFIRMED' THEN 1 \
                 WHEN 'PARTIALLY_DELIVERED' THEN 2 WHEN 'DELIVERED' THEN 3 \
                 WHEN 'CLOSED' THEN 4 ELSE 5 END",
                "",
            ),
            SalesOrderSort::TotalAmountVnd => ("s.total_amount_vnd", ""),
            SalesOrderSort::CreatedAt => ("s.created_at", ""),
        },
        "s.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<SalesOrderDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_SO);
    qb.push(" WHERE s.id = ").push_bind(id);
    let row: Option<SoRow> = qb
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
    let issues: Vec<IssueRow> = sqlx::query_as(SELECT_ISSUES)
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let events = fetch_events(conn, DocumentType::SalesOrder, id).await?;
    Ok(Some(SalesOrderDetail {
        order: row.try_into()?,
        lines: lines
            .into_iter()
            .map(SalesOrderLineRecord::try_from)
            .collect::<Result<_, _>>()?,
        issues: issues
            .into_iter()
            .map(|(id, issue_number, status, issued_at, posted_at)| {
                Ok(SoIssueRef {
                    id,
                    issue_number,
                    status: StockDocStatus::from_str(&status)?,
                    issued_at,
                    posted_at,
                })
            })
            .collect::<Result<_, DomainError>>()?,
        events,
    }))
}

async fn refetch(conn: &mut PgConnection, id: Uuid) -> Result<SalesOrderDetail, RepoError> {
    fetch_detail(conn, id).await?.ok_or(RepoError::NotFound)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct LockedOrder {
    pub status: SoStatus,
    pub customer_id: Uuid,
    revision: i32,
}

async fn read_locked(
    conn: &mut PgConnection,
    id: Uuid,
    sql: &'static str,
) -> Result<Option<LockedOrder>, RepoError> {
    let row: Option<(String, Uuid, i32)> = sqlx::query_as(sql)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    row.map(|(status, customer_id, revision)| {
        Ok(LockedOrder {
            status: SoStatus::from_str(&status)?,
            customer_id,
            revision,
        })
    })
    .transpose()
}

pub(crate) async fn lock_order(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<LockedOrder>, RepoError> {
    let sql = "SELECT status, customer_id, revision FROM sales_orders WHERE id = $1 FOR UPDATE";
    read_locked(conn, id, sql).await
}

pub(crate) async fn share_order(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<LockedOrder>, RepoError> {
    let sql = "SELECT status, customer_id, revision FROM sales_orders WHERE id = $1 FOR SHARE";
    read_locked(conn, id, sql).await
}

async fn lock_status<T>(
    conn: &mut PgConnection,
    id: Uuid,
    revision: Option<i32>,
    allowed: &[SoStatus],
) -> Result<Result<LockedOrder, SoWrite<T>>, RepoError> {
    Ok(match lock_order(conn, id).await? {
        None => Err(SoWrite::NotFound),
        Some(o) if revision.is_some_and(|r| r != o.revision) => Err(SoWrite::Stale),
        Some(o) if !allowed.contains(&o.status) => Err(SoWrite::WrongStatus(o.status)),
        Some(o) => Ok(o),
    })
}

pub(crate) async fn customer_active(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<bool>, RepoError> {
    sqlx::query_scalar("SELECT is_active FROM customers WHERE id = $1 FOR SHARE")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)
}

async fn check_customer<T>(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<SoWrite<T>>, RepoError> {
    Ok(match customer_active(conn, id).await? {
        None => Some(SoWrite::CustomerNotFound),
        Some(false) => Some(SoWrite::CustomerInactive),
        Some(true) => None,
    })
}

async fn add_to_lines(
    conn: &mut PgConnection,
    order_id: Uuid,
    sql: &'static str,
    deltas: &[(Uuid, Decimal)],
) -> Result<(), RepoError> {
    let (lines, qtys): (Vec<Uuid>, Vec<Decimal>) = deltas.iter().copied().unzip();
    sqlx::query(sql)
        .bind(order_id)
        .bind(&lines)
        .bind(&qtys)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

pub(crate) async fn add_delivered(
    conn: &mut PgConnection,
    order_id: Uuid,
    deltas: &[(Uuid, Decimal)],
) -> Result<(), RepoError> {
    let sql = "UPDATE sales_order_lines l SET delivered_qty_base = l.delivered_qty_base + t.qty \
               FROM UNNEST($2::UUID[], $3::NUMERIC[]) AS t (id, qty) \
               WHERE l.id = t.id AND l.so_id = $1";
    add_to_lines(conn, order_id, sql, deltas).await?;
    sync_delivery_status(conn, order_id).await
}

pub(crate) async fn add_returned(
    conn: &mut PgConnection,
    order_id: Uuid,
    deltas: &[(Uuid, Decimal)],
) -> Result<(), RepoError> {
    let sql = "UPDATE sales_order_lines l SET returned_qty_base = l.returned_qty_base + t.qty \
               FROM UNNEST($2::UUID[], $3::NUMERIC[]) AS t (id, qty) \
               WHERE l.id = t.id AND l.so_id = $1";
    add_to_lines(conn, order_id, sql, deltas).await
}

async fn sync_delivery_status(conn: &mut PgConnection, order_id: Uuid) -> Result<(), RepoError> {
    sqlx::query(SYNC_DELIVERY_STATUS)
        .bind(order_id)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

async fn draft_issues(conn: &mut PgConnection, order_id: Uuid) -> Result<Vec<String>, RepoError> {
    sqlx::query_scalar(
        "SELECT issue_number FROM stock_issues \
         WHERE sales_order_id = $1 AND status = 'DRAFT' ORDER BY issue_number",
    )
    .bind(order_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

async fn resolve_line(
    conn: &mut PgConnection,
    item_id: Uuid,
    uom_id: Uuid,
) -> Result<Result<ResolvedUnit, SoLineRejection>, RepoError> {
    let item: Option<(bool, bool)> =
        sqlx::query_as("SELECT is_active, is_stock_tracked FROM items WHERE id = $1 FOR SHARE")
            .bind(item_id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    match item {
        None => return Ok(Err(SoLineRejection::ItemNotFound)),
        Some((false, _)) => return Ok(Err(SoLineRejection::ItemInactive)),
        Some((true, false)) => return Ok(Err(SoLineRejection::ItemNotStockTracked)),
        Some((true, true)) => {}
    }
    Ok(unit::resolve_unit(conn, item_id, uom_id)
        .await?
        .map_err(|r| match r {
            UnitRejection::NotUsable => SoLineRejection::UomNotUsable,
            UnitRejection::FactorTooPrecise => SoLineRejection::FactorTooPrecise,
        }))
}

async fn insert_line(
    conn: &mut PgConnection,
    so_id: Uuid,
    line_no: i32,
    line: &NewSoLine,
    unit: &ResolvedUnit,
) -> Result<(), RepoError> {
    sqlx::query(INSERT_LINE)
        .bind(so_id)
        .bind(line_no)
        .bind(line.item_id)
        .bind(line.uom_id)
        .bind(&unit.uom_code)
        .bind(&unit.uom_name)
        .bind(unit.factor)
        .bind(line.ordered_qty)
        .bind(line.unit_price)
        .bind(line.vat_rate_pct)
        .bind(line.notes.as_deref())
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

impl SalesOrderRepo for PgSalesOrderRepo {
    async fn list(
        &self,
        filter: &SalesOrderFilter,
        page: PageRequest,
    ) -> Result<Paged<SalesOrderRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM sales_orders s JOIN customers c ON c.id = s.customer_id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_SO);
        push_filters(&mut rows, filter);
        rows.push(so_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<SoRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Paged {
            items: items
                .into_iter()
                .map(SalesOrderRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<SalesOrderDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn availability(&self, id: Uuid) -> Result<Option<Vec<SoLineAvailability>>, RepoError> {
        let exists: Option<i32> = sqlx::query_scalar("SELECT 1 FROM sales_orders WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        if exists.is_none() {
            return Ok(None);
        }
        let rows: Vec<(Uuid, Uuid, Decimal, Decimal)> = sqlx::query_as(SELECT_DEMAND)
            .bind(id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let demands: Vec<SoLineDemand> = rows
            .into_iter()
            .map(
                |(line_id, item_id, remaining_qty_base, item_available_qty_base)| SoLineDemand {
                    line_id,
                    item_id,
                    remaining_qty_base,
                    item_available_qty_base,
                },
            )
            .collect();
        Ok(Some(allocate_availability(&demands)))
    }

    async fn create(
        &self,
        order: NewSalesOrder,
        actor: &str,
    ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Some(refused) = check_customer(&mut tx, order.customer_id).await? {
            return Ok(refused);
        }

        let mut units = Vec::with_capacity(order.lines.len());
        let mut rejected = Vec::new();
        for (line_no, line) in (1..).zip(&order.lines) {
            match resolve_line(&mut tx, line.item_id, line.uom_id).await? {
                Ok(unit) => units.push(unit),
                Err(rejection) => rejected.push((line_no, rejection)),
            }
        }
        if !rejected.is_empty() {
            return Ok(SoWrite::LinesRejected(rejected));
        }

        let so_number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO sales_orders \
             (so_number, customer_id, customer_po_no, order_date, expected_delivery_date, \
              ship_address, ship_contact, ship_phone, currency, exchange_rate, shipping_fee, \
              discount_amount, notes, created_by) \
             VALUES ($1, $2, $3, COALESCE($4, (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE), \
                     $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
             RETURNING id",
        )
        .bind(&so_number)
        .bind(order.customer_id)
        .bind(order.customer_po_no.as_deref())
        .bind(order.order_date)
        .bind(order.expected_delivery_date)
        .bind(order.ship_address.as_deref())
        .bind(order.ship_contact.as_deref())
        .bind(order.ship_phone.as_deref())
        .bind(order.currency.as_str())
        .bind(order.exchange_rate)
        .bind(order.shipping_fee)
        .bind(order.discount_amount)
        .bind(order.notes.as_deref())
        .bind(order.created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        for ((line_no, line), unit) in (1..).zip(&order.lines).zip(&units) {
            insert_line(&mut tx, id, line_no, line, unit).await?;
        }

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(SoWrite::Done(detail))
    }

    async fn update(
        &self,
        id: Uuid,
        revision: i32,
        patch: SalesOrderPatch,
        actor: &str,
    ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let allowed: &[SoStatus] = if patch.touches_draft_only_fields() {
            &[SoStatus::Draft]
        } else {
            &[
                SoStatus::Draft,
                SoStatus::Confirmed,
                SoStatus::PartiallyDelivered,
            ]
        };
        if let Err(refused) = lock_status(&mut tx, id, Some(revision), allowed).await? {
            return Ok(refused);
        }
        if let Some(customer_id) = patch.customer_id
            && let Some(refused) = check_customer(&mut tx, customer_id).await?
        {
            return Ok(refused);
        }

        let exchange_rate = match (patch.currency, patch.exchange_rate) {
            (Some(Currency::Vnd), None) => Some(Decimal::ONE),
            (_, rate) => rate,
        };
        let mut qb = QueryBuilder::<Postgres>::new("UPDATE sales_orders SET ");
        let mut set = qb.separated(", ");
        push_set(&mut set, "customer_id", &patch.customer_id);
        push_set(&mut set, "customer_po_no", &patch.customer_po_no);
        push_set(&mut set, "order_date", &patch.order_date);
        push_set(
            &mut set,
            "expected_delivery_date",
            &patch.expected_delivery_date,
        );
        push_set(&mut set, "ship_address", &patch.ship_address);
        push_set(&mut set, "ship_contact", &patch.ship_contact);
        push_set(&mut set, "ship_phone", &patch.ship_phone);
        push_set(&mut set, "currency", &patch.currency.map(Currency::as_str));
        push_set(&mut set, "exchange_rate", &exchange_rate);
        push_set(&mut set, "shipping_fee", &patch.shipping_fee);
        push_set(&mut set, "discount_amount", &patch.discount_amount);
        push_set(&mut set, "notes", &patch.notes);
        qb.push(" WHERE id = ").push_bind(id);
        qb.build().execute(&mut *tx).await.map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(SoWrite::Done(detail))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<SoWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_status(&mut tx, id, None, &[SoStatus::Draft]).await? {
            return Ok(refused);
        }
        for sql in [
            "DELETE FROM sales_order_lines WHERE so_id = $1",
            "DELETE FROM sales_orders WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(SoWrite::Done(()))
    }

    async fn add_line(
        &self,
        so_id: Uuid,
        line: NewSoLine,
        actor: &str,
    ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_status(&mut tx, so_id, None, &[SoStatus::Draft]).await? {
            return Ok(refused);
        }
        let line_no: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(line_no), 0) + 1 FROM sales_order_lines WHERE so_id = $1",
        )
        .bind(so_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let unit = match resolve_line(&mut tx, line.item_id, line.uom_id).await? {
            Ok(unit) => unit,
            Err(rejection) => return Ok(SoWrite::LinesRejected(vec![(line_no, rejection)])),
        };
        insert_line(&mut tx, so_id, line_no, &line, &unit).await?;

        let detail = refetch(&mut tx, so_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(SoWrite::Done(detail))
    }

    async fn update_line(
        &self,
        so_id: Uuid,
        line_id: Uuid,
        patch: SoLinePatch,
        actor: &str,
    ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_status(&mut tx, so_id, None, &[SoStatus::Draft]).await? {
            return Ok(refused);
        }
        let line: Option<(Uuid, i32)> = sqlx::query_as(
            "SELECT item_id, line_no FROM sales_order_lines WHERE id = $2 AND so_id = $1",
        )
        .bind(so_id)
        .bind(line_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((item_id, line_no)) = line else {
            return Ok(SoWrite::LineNotFound);
        };
        let unit = match patch.uom_id {
            None => None,
            Some(uom_id) => match resolve_line(&mut tx, item_id, uom_id).await? {
                Ok(unit) => Some(unit),
                Err(rejection) => return Ok(SoWrite::LinesRejected(vec![(line_no, rejection)])),
            },
        };

        let mut qb = QueryBuilder::<Postgres>::new("UPDATE sales_order_lines SET ");
        let mut set = qb.separated(", ");
        push_set(&mut set, "uom_id", &patch.uom_id);
        if let Some(unit) = unit {
            push_set(&mut set, "uom_code", &Some(unit.uom_code));
            push_set(&mut set, "uom_name", &Some(unit.uom_name));
            push_set(&mut set, "conversion_factor", &Some(unit.factor));
        }
        push_set(&mut set, "ordered_qty", &patch.ordered_qty);
        push_set(&mut set, "unit_price", &patch.unit_price);
        push_set(&mut set, "vat_rate_pct", &patch.vat_rate_pct);
        push_set(&mut set, "notes", &patch.notes);
        qb.push(" WHERE id = ").push_bind(line_id);
        qb.build().execute(&mut *tx).await.map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, so_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(SoWrite::Done(detail))
    }

    async fn delete_line(
        &self,
        so_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> Result<SoWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_status(&mut tx, so_id, None, &[SoStatus::Draft]).await? {
            return Ok(refused);
        }
        let deleted = sqlx::query("DELETE FROM sales_order_lines WHERE id = $2 AND so_id = $1")
            .bind(so_id)
            .bind(line_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
        if deleted == 0 {
            return Ok(SoWrite::LineNotFound);
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(SoWrite::Done(()))
    }

    async fn reorder_lines(
        &self,
        so_id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_status(&mut tx, so_id, None, &[SoStatus::Draft]).await? {
            return Ok(refused);
        }
        let table = LineTable {
            table: "sales_order_lines",
            parent: "so_id",
        };
        if !apply_order(&mut tx, table, so_id, &line_ids).await? {
            return Ok(SoWrite::LinesChanged);
        }

        let detail = refetch(&mut tx, so_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(SoWrite::Done(detail))
    }

    async fn confirm(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let order = match lock_status(&mut tx, id, Some(revision), &[SoStatus::Draft]).await? {
            Ok(order) => order,
            Err(refused) => return Ok(refused),
        };
        let lines: Vec<(i32, bool, bool)> = sqlx::query_as(
            "SELECT l.line_no, i.is_active, i.is_stock_tracked \
             FROM sales_order_lines l JOIN items i ON i.id = l.item_id \
             WHERE l.so_id = $1 ORDER BY l.line_no FOR SHARE OF i",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if lines.is_empty() {
            return Ok(SoWrite::NoLines);
        }
        if let Some(refused) = check_customer(&mut tx, order.customer_id).await? {
            return Ok(refused);
        }
        let rejected: Vec<(i32, SoLineRejection)> = lines
            .into_iter()
            .filter_map(|(line_no, active, tracked)| match (active, tracked) {
                (false, _) => Some((line_no, SoLineRejection::ItemInactive)),
                (true, false) => Some((line_no, SoLineRejection::ItemNotStockTracked)),
                (true, true) => None,
            })
            .collect();
        if !rejected.is_empty() {
            return Ok(SoWrite::LinesRejected(rejected));
        }
        let total: Decimal =
            sqlx::query_scalar("SELECT total_amount FROM sales_orders WHERE id = $1")
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if total < Decimal::ZERO {
            return Ok(SoWrite::NegativeTotal);
        }

        sqlx::query(
            "UPDATE sales_orders \
             SET status = 'CONFIRMED', confirmed_by = $2, confirmed_at = now() WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::SalesOrder,
            id,
            DocumentAction::Confirm,
            None,
            user_id,
        )
        .await?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(SoWrite::Done(detail))
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let cancellable = [SoStatus::Draft, SoStatus::Confirmed];
        match lock_status(&mut tx, id, None, &cancellable).await? {
            Ok(_) => {}
            Err(SoWrite::WrongStatus(SoStatus::PartiallyDelivered | SoStatus::Delivered)) => {
                return Ok(SoWrite::HasDeliveries);
            }
            Err(refused) => return Ok(refused),
        }
        let drafts = draft_issues(&mut tx, id).await?;
        if !drafts.is_empty() {
            return Ok(SoWrite::DraftIssues(drafts));
        }
        sqlx::query(
            "UPDATE sales_orders SET status = 'CANCELLED', cancelled_by = $2, \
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
            DocumentType::SalesOrder,
            id,
            DocumentAction::Cancel,
            Some(&reason),
            user_id,
        )
        .await?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(SoWrite::Done(detail))
    }

    async fn close(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let closable = [SoStatus::PartiallyDelivered];
        if let Err(refused) = lock_status(&mut tx, id, None, &closable).await? {
            return Ok(refused);
        }
        let drafts = draft_issues(&mut tx, id).await?;
        if !drafts.is_empty() {
            return Ok(SoWrite::DraftIssues(drafts));
        }
        sqlx::query(
            "UPDATE sales_orders SET status = 'CLOSED', closed_by = $2, closed_at = now(), \
             close_reason = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::SalesOrder,
            id,
            DocumentAction::Close,
            Some(&reason),
            user_id,
        )
        .await?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(SoWrite::Done(detail))
    }

    async fn reopen(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(refused) = lock_status(&mut tx, id, None, &[SoStatus::Closed]).await? {
            return Ok(refused);
        }
        sync_delivery_status(&mut tx, id).await?;
        record_event(
            &mut tx,
            DocumentType::SalesOrder,
            id,
            DocumentAction::Reopen,
            None,
            user_id,
        )
        .await?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(SoWrite::Done(detail))
    }
}
