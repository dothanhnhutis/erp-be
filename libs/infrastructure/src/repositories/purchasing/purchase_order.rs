use std::str::FromStr;

use domain::{
    entities::{
        document_event::{DocumentAction, DocumentType},
        notification::{NotificationEntity, NotificationType},
        purchase_order::{
            Currency, PoReceiptRef, PoStatus, PurchaseOrderDetail, PurchaseOrderLineRecord,
            PurchaseOrderRecord, UserRef,
        },
        stock::StockDocStatus,
        vendor::VendorRef,
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        purchasing::{
            LineRejection, NewPoLine, NewPurchaseOrder, PoLinePatch, PoWrite, PurchaseOrderFilter,
            PurchaseOrderPatch, PurchaseOrderRepo, PurchaseOrderSort,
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

use super::{count, item_ref};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::line_order::{LineTable, apply_order},
    repositories::{
        catalog::item::{self as unit, ResolvedUnit, UnitRejection},
        document_event::{fetch_events, record_event},
        notification,
    },
};

const DOC_TYPE: &str = "PO";

#[derive(Clone)]
pub struct PgPurchaseOrderRepo {
    pool: PgPool,
}

impl PgPurchaseOrderRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const SELECT_PO: &str = "SELECT p.id, p.po_number, p.status, p.order_date, \
     p.expected_delivery_date, p.currency, p.exchange_rate, p.subtotal, p.shipping_fee, \
     p.tax_amount, p.discount_amount, p.total_amount, p.total_amount_vnd, p.notes, \
     p.confirmed_at, p.cancelled_at, p.cancel_reason, p.closed_at, p.close_reason, \
     p.created_at, p.updated_at, \
     v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name, \
     v.is_active AS vendor_is_active, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     fu.id AS confirmed_by_id, fu.username AS confirmed_by_username, \
     fu.email AS confirmed_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email, \
     du.id AS closed_by_id, du.username AS closed_by_username, du.email AS closed_by_email \
     FROM purchase_orders p \
     JOIN vendors v ON v.id = p.vendor_id \
     JOIN users cu ON cu.id = p.created_by \
     LEFT JOIN users fu ON fu.id = p.confirmed_by \
     LEFT JOIN users xu ON xu.id = p.cancelled_by \
     LEFT JOIN users du ON du.id = p.closed_by";

const SELECT_LINES: &str = r#"
    SELECT l.id, l.po_id, l.line_no, l.uom_id, l.uom_code, l.uom_name, l.conversion_factor,
           l.ordered_qty, l.ordered_qty_base, l.unit_price, l.unit_price_base, l.vat_rate_pct,
           l.line_amount, l.line_vat_amount, l.line_amount_with_vat, l.received_qty, l.notes,
           l.created_at, l.updated_at,
           i.id AS item_id, i.code AS item_code, i.display_name AS item_name, i.item_type,
           i.is_active AS item_is_active, b.code AS base_uom_code,
           vi.vendor_item_code, vi.vendor_item_name
    FROM purchase_order_lines l
    JOIN purchase_orders p ON p.id = l.po_id
    JOIN items i ON i.id = l.item_id
    JOIN uoms b ON b.id = i.base_uom_id
    LEFT JOIN vendor_items vi ON vi.vendor_id = p.vendor_id AND vi.item_id = l.item_id
    WHERE l.po_id = $1
    ORDER BY l.line_no
"#;

const SELECT_RECEIPTS: &str = r#"
    SELECT gr.id, gr.gr_number, gr.status, gr.received_at, gr.posted_at
    FROM goods_receipts gr
    WHERE EXISTS (SELECT 1 FROM goods_receipt_lines grl
                  JOIN purchase_order_lines pol ON pol.id = grl.po_line_id
                  WHERE grl.gr_id = gr.id AND pol.po_id = $1)
    ORDER BY gr.received_at, gr.gr_number
"#;

type ReceiptRow = (Uuid, String, String, DateTime<Utc>, Option<DateTime<Utc>>);

const INSERT_LINE: &str = r#"
    INSERT INTO purchase_order_lines
        (po_id, line_no, item_id, uom_id, uom_code, uom_name, conversion_factor, ordered_qty,
         unit_price, vat_rate_pct, notes)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
"#;

const UPDATE_PO: &str = r#"
    UPDATE purchase_orders
    SET vendor_id = COALESCE($2::UUID, vendor_id),
        order_date = COALESCE($3::DATE, order_date),
        expected_delivery_date = CASE WHEN $4::BOOLEAN THEN $5::DATE ELSE expected_delivery_date END,
        currency = COALESCE($6::VARCHAR, currency),
        exchange_rate = CASE
            WHEN COALESCE($6::VARCHAR, currency) = 'VND' THEN COALESCE($7::NUMERIC, 1)
            ELSE COALESCE($7::NUMERIC, exchange_rate)
        END,
        shipping_fee = COALESCE($8::NUMERIC, shipping_fee),
        discount_amount = COALESCE($9::NUMERIC, discount_amount),
        notes = CASE WHEN $10::BOOLEAN THEN $11::TEXT ELSE notes END
    WHERE id = $1
"#;

const UPDATE_LINE: &str = r#"
    UPDATE purchase_order_lines
    SET uom_id = COALESCE($3::UUID, uom_id),
        uom_code = COALESCE($4::VARCHAR, uom_code),
        uom_name = COALESCE($5::VARCHAR, uom_name),
        conversion_factor = COALESCE($6::NUMERIC, conversion_factor),
        ordered_qty = COALESCE($7::NUMERIC, ordered_qty),
        unit_price = COALESCE($8::NUMERIC, unit_price),
        vat_rate_pct = COALESCE($9::NUMERIC, vat_rate_pct),
        notes = CASE WHEN $10::BOOLEAN THEN $11::TEXT ELSE notes END
    WHERE id = $2 AND po_id = $1
"#;

const REOPEN: &str = r#"
    UPDATE purchase_orders po
    SET status = CASE WHEN t.received THEN 'PARTIALLY_RECEIVED' ELSE 'CONFIRMED' END,
        closed_by = NULL, closed_at = NULL, close_reason = NULL
    FROM (SELECT bool_or(received_qty > 0) AS received
          FROM purchase_order_lines WHERE po_id = $1) t
    WHERE po.id = $1
"#;

#[derive(sqlx::FromRow)]
struct PoRow {
    id: Uuid,
    po_number: String,
    status: String,
    order_date: NaiveDate,
    expected_delivery_date: Option<NaiveDate>,
    currency: String,
    exchange_rate: Decimal,
    subtotal: Decimal,
    shipping_fee: Decimal,
    tax_amount: Decimal,
    discount_amount: Decimal,
    total_amount: Decimal,
    total_amount_vnd: Decimal,
    notes: Option<String>,
    confirmed_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    closed_at: Option<DateTime<Utc>>,
    close_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    vendor_id: Uuid,
    vendor_code: String,
    vendor_name: String,
    vendor_is_active: bool,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    confirmed_by_id: Option<Uuid>,
    confirmed_by_username: Option<String>,
    confirmed_by_email: Option<String>,
    cancelled_by_id: Option<Uuid>,
    cancelled_by_username: Option<String>,
    cancelled_by_email: Option<String>,
    closed_by_id: Option<Uuid>,
    closed_by_username: Option<String>,
    closed_by_email: Option<String>,
}

fn user_ref(id: Option<Uuid>, username: Option<String>, email: Option<String>) -> Option<UserRef> {
    Some(UserRef {
        id: id?,
        username,
        email: email?,
    })
}

impl TryFrom<PoRow> for PurchaseOrderRecord {
    type Error = DomainError;
    fn try_from(r: PoRow) -> Result<Self, Self::Error> {
        Ok(PurchaseOrderRecord {
            id: r.id,
            po_number: r.po_number,
            vendor: VendorRef {
                id: r.vendor_id,
                code: r.vendor_code,
                name: r.vendor_name,
                is_active: r.vendor_is_active,
            },
            status: PoStatus::from_str(&r.status)?,
            order_date: r.order_date,
            expected_delivery_date: r.expected_delivery_date,
            currency: Currency::from_str(&r.currency)?,
            exchange_rate: r.exchange_rate,
            subtotal: r.subtotal,
            shipping_fee: r.shipping_fee,
            tax_amount: r.tax_amount,
            discount_amount: r.discount_amount,
            total_amount: r.total_amount,
            total_amount_vnd: r.total_amount_vnd,
            notes: r.notes,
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
            cancel_reason: r.cancel_reason,
            closed_by: user_ref(r.closed_by_id, r.closed_by_username, r.closed_by_email),
            closed_at: r.closed_at,
            close_reason: r.close_reason,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct LineRow {
    id: Uuid,
    po_id: Uuid,
    line_no: i32,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    ordered_qty: Decimal,
    ordered_qty_base: Decimal,
    unit_price: Decimal,
    unit_price_base: Decimal,
    vat_rate_pct: Decimal,
    line_amount: Decimal,
    line_vat_amount: Decimal,
    line_amount_with_vat: Decimal,
    received_qty: Decimal,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    vendor_item_code: Option<String>,
    vendor_item_name: Option<String>,
    item_id: Uuid,
    item_code: String,
    item_name: String,
    item_type: String,
    item_is_active: bool,
    base_uom_code: String,
}

impl TryFrom<LineRow> for PurchaseOrderLineRecord {
    type Error = DomainError;
    fn try_from(r: LineRow) -> Result<Self, Self::Error> {
        Ok(PurchaseOrderLineRecord {
            id: r.id,
            po_id: r.po_id,
            line_no: r.line_no,
            item: item_ref(
                r.item_id,
                r.item_code,
                r.item_name,
                &r.item_type,
                r.base_uom_code,
                r.item_is_active,
            )?,
            vendor_item_code: r.vendor_item_code,
            vendor_item_name: r.vendor_item_name,
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor,
            ordered_qty: r.ordered_qty,
            ordered_qty_base: r.ordered_qty_base,
            unit_price: r.unit_price,
            unit_price_base: r.unit_price_base,
            vat_rate_pct: r.vat_rate_pct,
            line_amount: r.line_amount,
            line_vat_amount: r.line_vat_amount,
            line_amount_with_vat: r.line_amount_with_vat,
            received_qty: r.received_qty,
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &PurchaseOrderFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(&mut cond, qb, &["p.po_number", "v.code", "v.name"], q);
    }
    if let Some(vendor_id) = f.vendor_id {
        cond.next(qb).push("p.vendor_id = ").push_bind(vendor_id);
    }
    if let Some(status) = f.status {
        cond.next(qb).push("p.status = ").push_bind(status.as_str());
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb)
            .push("EXISTS (SELECT 1 FROM purchase_order_lines l WHERE l.po_id = p.id AND l.item_id = ")
            .push_bind(item_id)
            .push(")");
    }
    if let Some(from) = f.order_date_from {
        cond.next(qb).push("p.order_date >= ").push_bind(from);
    }
    if let Some(to) = f.order_date_to {
        cond.next(qb).push("p.order_date <= ").push_bind(to);
    }
}

fn po_order_by(f: &PurchaseOrderFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            PurchaseOrderSort::PoNumber => ("p.po_number", ""),
            PurchaseOrderSort::OrderDate => ("p.order_date", ""),
            PurchaseOrderSort::ExpectedDeliveryDate => ("p.expected_delivery_date", " NULLS LAST"),
            PurchaseOrderSort::Status => (
                "CASE p.status WHEN 'DRAFT' THEN 0 WHEN 'CONFIRMED' THEN 1 \
                 WHEN 'PARTIALLY_RECEIVED' THEN 2 WHEN 'RECEIVED' THEN 3 \
                 WHEN 'CLOSED' THEN 4 ELSE 5 END",
                "",
            ),
            PurchaseOrderSort::VendorCode => ("v.code", ""),
            PurchaseOrderSort::TotalAmountVnd => ("p.total_amount_vnd", ""),
            PurchaseOrderSort::CreatedAt => ("p.created_at", ""),
            PurchaseOrderSort::UpdatedAt => ("p.updated_at", ""),
        },
        "p.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<PurchaseOrderDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_PO);
    qb.push(" WHERE p.id = ").push_bind(id);
    let row: Option<PoRow> = qb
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
    let receipts: Vec<ReceiptRow> = sqlx::query_as(SELECT_RECEIPTS)
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let events = fetch_events(conn, DocumentType::PurchaseOrder, id).await?;
    Ok(Some(PurchaseOrderDetail {
        order: row.try_into()?,
        lines: lines
            .into_iter()
            .map(PurchaseOrderLineRecord::try_from)
            .collect::<Result<_, _>>()?,
        receipts: receipts
            .into_iter()
            .map(|(id, gr_number, status, received_at, posted_at)| {
                Ok(PoReceiptRef {
                    id,
                    gr_number,
                    status: StockDocStatus::from_str(&status)?,
                    received_at,
                    posted_at,
                })
            })
            .collect::<Result<_, DomainError>>()?,
        events,
    }))
}

async fn refetch(conn: &mut PgConnection, id: Uuid) -> Result<PurchaseOrderDetail, RepoError> {
    fetch_detail(conn, id).await?.ok_or(RepoError::NotFound)
}

async fn lock_order(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<(PoStatus, Uuid)>, RepoError> {
    let row: Option<(String, Uuid)> =
        sqlx::query_as("SELECT status, vendor_id FROM purchase_orders WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    row.map(|(status, vendor_id)| Ok((PoStatus::from_str(&status)?, vendor_id)))
        .transpose()
}

async fn vendor_active(conn: &mut PgConnection, id: Uuid) -> Result<Option<bool>, RepoError> {
    sqlx::query_scalar("SELECT is_active FROM vendors WHERE id = $1 FOR SHARE")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)
}

async fn check_item(
    conn: &mut PgConnection,
    vendor_id: Uuid,
    item_id: Uuid,
) -> Result<Result<(), LineRejection>, RepoError> {
    let item: Option<(bool, bool)> = sqlx::query_as(
        "SELECT i.is_active, EXISTS (SELECT 1 FROM vendor_items vi \
         WHERE vi.vendor_id = $2 AND vi.item_id = i.id) \
         FROM items i WHERE i.id = $1 FOR SHARE OF i",
    )
    .bind(item_id)
    .bind(vendor_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(match item {
        None => Err(LineRejection::ItemNotFound),
        Some((false, _)) => Err(LineRejection::ItemInactive),
        Some((true, false)) => Err(LineRejection::ItemNotSupplied),
        Some((true, true)) => Ok(()),
    })
}

async fn resolve_unit(
    conn: &mut PgConnection,
    item_id: Uuid,
    uom_id: Uuid,
) -> Result<Result<ResolvedUnit, LineRejection>, RepoError> {
    Ok(unit::resolve_unit(conn, item_id, uom_id)
        .await?
        .map_err(|r| match r {
            UnitRejection::NotUsable => LineRejection::UomNotUsable,
            UnitRejection::FactorTooPrecise => LineRejection::FactorTooPrecise,
        }))
}

async fn resolve_line(
    conn: &mut PgConnection,
    vendor_id: Uuid,
    item_id: Uuid,
    uom_id: Uuid,
) -> Result<Result<ResolvedUnit, LineRejection>, RepoError> {
    if let Err(rejection) = check_item(conn, vendor_id, item_id).await? {
        return Ok(Err(rejection));
    }
    resolve_unit(conn, item_id, uom_id).await
}

async fn insert_line(
    conn: &mut PgConnection,
    po_id: Uuid,
    line_no: i32,
    line: &NewPoLine,
    unit: &ResolvedUnit,
) -> Result<(), RepoError> {
    sqlx::query(INSERT_LINE)
        .bind(po_id)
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

pub(crate) async fn insert_purchase_order<T>(
    tx: &mut Transaction<'_, Postgres>,
    order: &NewPurchaseOrder,
) -> Result<Result<Uuid, PoWrite<T>>, RepoError> {
    match vendor_active(tx, order.vendor_id).await? {
        None => return Ok(Err(PoWrite::VendorNotFound)),
        Some(false) => return Ok(Err(PoWrite::VendorInactive)),
        Some(true) => {}
    }

    let mut units = Vec::with_capacity(order.lines.len());
    let mut rejected = Vec::new();
    for (line_no, line) in (1..).zip(&order.lines) {
        match resolve_line(tx, order.vendor_id, line.item_id, line.uom_id).await? {
            Ok(unit) => units.push(unit),
            Err(rejection) => rejected.push((line_no, rejection)),
        }
    }
    if !rejected.is_empty() {
        return Ok(Err(PoWrite::LinesRejected(rejected)));
    }

    let po_number = next_document_number(tx, DOC_TYPE)
        .await
        .map_err(map_sqlx_error)?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO purchase_orders \
         (po_number, vendor_id, order_date, expected_delivery_date, currency, exchange_rate, \
          shipping_fee, discount_amount, notes, created_by) \
         VALUES ($1, $2, COALESCE($3, (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE), \
                 $4, $5, $6, $7, $8, $9, $10) \
         RETURNING id",
    )
    .bind(&po_number)
    .bind(order.vendor_id)
    .bind(order.order_date)
    .bind(order.expected_delivery_date)
    .bind(order.currency.as_str())
    .bind(order.exchange_rate)
    .bind(order.shipping_fee)
    .bind(order.discount_amount)
    .bind(order.notes.as_deref())
    .bind(order.created_by)
    .fetch_one(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;

    for ((line_no, line), unit) in (1..).zip(&order.lines).zip(&units) {
        insert_line(tx, id, line_no, line, unit).await?;
    }
    Ok(Ok(id))
}

impl PurchaseOrderRepo for PgPurchaseOrderRepo {
    async fn list(
        &self,
        filter: &PurchaseOrderFilter,
        page: PageRequest,
    ) -> Result<Paged<PurchaseOrderRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM purchase_orders p JOIN vendors v ON v.id = p.vendor_id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_PO);
        push_filters(&mut rows, filter);
        rows.push(po_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<PoRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Paged {
            items: items
                .into_iter()
                .map(PurchaseOrderRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<PurchaseOrderDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        order: NewPurchaseOrder,
        actor: &str,
    ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let id = match insert_purchase_order(&mut tx, &order).await? {
            Ok(id) => id,
            Err(w) => return Ok(w),
        };
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PoWrite::Done(detail))
    }

    async fn update(
        &self,
        id: Uuid,
        patch: PurchaseOrderPatch,
        actor: &str,
    ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((status, _)) = lock_order(&mut tx, id).await? else {
            return Ok(PoWrite::NotFound);
        };
        let allowed = match status {
            PoStatus::Draft => true,
            s if s.is_open() => !patch.touches_draft_only_fields(),
            _ => false,
        };
        if !allowed {
            return Ok(PoWrite::WrongStatus(status));
        }
        if let Some(vendor_id) = patch.vendor_id {
            match vendor_active(&mut tx, vendor_id).await? {
                None => return Ok(PoWrite::VendorNotFound),
                Some(false) => return Ok(PoWrite::VendorInactive),
                Some(true) => {}
            }
        }

        sqlx::query(UPDATE_PO)
            .bind(id)
            .bind(patch.vendor_id)
            .bind(patch.order_date)
            .bind(patch.expected_delivery_date.is_some())
            .bind(patch.expected_delivery_date.flatten())
            .bind(patch.currency.map(Currency::as_str))
            .bind(patch.exchange_rate)
            .bind(patch.shipping_fee)
            .bind(patch.discount_amount)
            .bind(patch.notes.is_some())
            .bind(patch.notes.as_ref().and_then(|n| n.as_deref()))
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PoWrite::Done(detail))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<PoWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((status, _)) = lock_order(&mut tx, id).await? else {
            return Ok(PoWrite::NotFound);
        };
        if status != PoStatus::Draft {
            return Ok(PoWrite::WrongStatus(status));
        }
        for sql in [
            "DELETE FROM purchase_order_lines WHERE po_id = $1",
            "DELETE FROM purchase_orders WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PoWrite::Done(()))
    }

    async fn add_line(
        &self,
        po_id: Uuid,
        line: NewPoLine,
        actor: &str,
    ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((status, vendor_id)) = lock_order(&mut tx, po_id).await? else {
            return Ok(PoWrite::NotFound);
        };
        if status != PoStatus::Draft {
            return Ok(PoWrite::WrongStatus(status));
        }

        let line_no: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(line_no), 0) + 1 FROM purchase_order_lines WHERE po_id = $1",
        )
        .bind(po_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let unit = match resolve_line(&mut tx, vendor_id, line.item_id, line.uom_id).await? {
            Ok(unit) => unit,
            Err(rejection) => return Ok(PoWrite::LinesRejected(vec![(line_no, rejection)])),
        };
        insert_line(&mut tx, po_id, line_no, &line, &unit).await?;

        let detail = refetch(&mut tx, po_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PoWrite::Done(detail))
    }

    async fn update_line(
        &self,
        po_id: Uuid,
        line_id: Uuid,
        patch: PoLinePatch,
        actor: &str,
    ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((status, vendor_id)) = lock_order(&mut tx, po_id).await? else {
            return Ok(PoWrite::NotFound);
        };
        if status != PoStatus::Draft {
            return Ok(PoWrite::WrongStatus(status));
        }
        let line: Option<(Uuid, i32)> = sqlx::query_as(
            "SELECT item_id, line_no FROM purchase_order_lines WHERE id = $2 AND po_id = $1",
        )
        .bind(po_id)
        .bind(line_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((item_id, line_no)) = line else {
            return Ok(PoWrite::LineNotFound);
        };

        let unit = match patch.uom_id {
            None => None,
            Some(uom_id) => match resolve_line(&mut tx, vendor_id, item_id, uom_id).await? {
                Ok(unit) => Some(unit),
                Err(rejection) => return Ok(PoWrite::LinesRejected(vec![(line_no, rejection)])),
            },
        };

        sqlx::query(UPDATE_LINE)
            .bind(po_id)
            .bind(line_id)
            .bind(patch.uom_id)
            .bind(unit.as_ref().map(|u| u.uom_code.as_str()))
            .bind(unit.as_ref().map(|u| u.uom_name.as_str()))
            .bind(unit.as_ref().map(|u| u.factor))
            .bind(patch.ordered_qty)
            .bind(patch.unit_price)
            .bind(patch.vat_rate_pct)
            .bind(patch.notes.is_some())
            .bind(patch.notes.as_ref().and_then(|n| n.as_deref()))
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, po_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PoWrite::Done(detail))
    }

    async fn delete_line(
        &self,
        po_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> Result<PoWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((status, _)) = lock_order(&mut tx, po_id).await? else {
            return Ok(PoWrite::NotFound);
        };
        if status != PoStatus::Draft {
            return Ok(PoWrite::WrongStatus(status));
        }
        let deleted = sqlx::query("DELETE FROM purchase_order_lines WHERE id = $2 AND po_id = $1")
            .bind(po_id)
            .bind(line_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
        if deleted == 0 {
            return Ok(PoWrite::LineNotFound);
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PoWrite::Done(()))
    }

    async fn reorder_lines(
        &self,
        po_id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((status, _)) = lock_order(&mut tx, po_id).await? else {
            return Ok(PoWrite::NotFound);
        };
        if status != PoStatus::Draft {
            return Ok(PoWrite::WrongStatus(status));
        }
        let table = LineTable {
            table: "purchase_order_lines",
            parent: "po_id",
        };
        if !apply_order(&mut tx, table, po_id, &line_ids).await? {
            return Ok(PoWrite::LinesChanged);
        }
        let detail = refetch(&mut tx, po_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PoWrite::Done(detail))
    }

    async fn confirm(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((status, vendor_id)) = lock_order(&mut tx, id).await? else {
            return Ok(PoWrite::NotFound);
        };
        if status != PoStatus::Draft {
            return Ok(PoWrite::WrongStatus(status));
        }

        let lines: Vec<(i32, bool, bool)> = sqlx::query_as(
            "SELECT l.line_no, i.is_active, EXISTS (SELECT 1 FROM vendor_items vi \
             WHERE vi.vendor_id = $2 AND vi.item_id = l.item_id) \
             FROM purchase_order_lines l JOIN items i ON i.id = l.item_id \
             WHERE l.po_id = $1 ORDER BY l.line_no FOR SHARE OF i",
        )
        .bind(id)
        .bind(vendor_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if lines.is_empty() {
            return Ok(PoWrite::NoLines);
        }
        if vendor_active(&mut tx, vendor_id).await? != Some(true) {
            return Ok(PoWrite::VendorInactive);
        }
        let rejected: Vec<(i32, LineRejection)> = lines
            .into_iter()
            .filter_map(|(line_no, active, supplied)| match (active, supplied) {
                (false, _) => Some((line_no, LineRejection::ItemInactive)),
                (true, false) => Some((line_no, LineRejection::ItemNotSupplied)),
                (true, true) => None,
            })
            .collect();
        if !rejected.is_empty() {
            return Ok(PoWrite::LinesRejected(rejected));
        }
        let total: Decimal =
            sqlx::query_scalar("SELECT total_amount FROM purchase_orders WHERE id = $1")
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if total < Decimal::ZERO {
            return Ok(PoWrite::NegativeTotal);
        }

        sqlx::query(
            "UPDATE purchase_orders \
             SET status = 'CONFIRMED', confirmed_by = $2, confirmed_at = now() WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::PurchaseOrder,
            id,
            DocumentAction::Confirm,
            None,
            user_id,
        )
        .await?;
        notification::enqueue(
            &mut tx,
            &CreateNotificationJob::new(
                NotificationType::PoConfirmed,
                NotificationEntity::PurchaseOrder,
                id,
                Some(user_id),
            ),
        )
        .await?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PoWrite::Done(detail))
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((status, _)) = lock_order(&mut tx, id).await? else {
            return Ok(PoWrite::NotFound);
        };
        if !matches!(status, PoStatus::Draft | PoStatus::Confirmed) {
            return Ok(PoWrite::WrongStatus(status));
        }
        let received: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM purchase_order_lines WHERE po_id = $1 AND received_qty > 0)",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if received {
            return Ok(PoWrite::HasReceipts);
        }

        sqlx::query(
            "UPDATE purchase_orders SET status = 'CANCELLED', cancelled_by = $2, \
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
            DocumentType::PurchaseOrder,
            id,
            DocumentAction::Cancel,
            Some(&reason),
            user_id,
        )
        .await?;
        notification::enqueue_recall(&mut tx, NotificationEntity::PurchaseOrder, id).await?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PoWrite::Done(detail))
    }

    async fn close(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((status, _)) = lock_order(&mut tx, id).await? else {
            return Ok(PoWrite::NotFound);
        };
        if status != PoStatus::PartiallyReceived {
            return Ok(PoWrite::WrongStatus(status));
        }
        sqlx::query("SELECT id FROM purchase_order_lines WHERE po_id = $1 ORDER BY id FOR UPDATE")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let drafts: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT gr.gr_number FROM goods_receipts gr \
             JOIN goods_receipt_lines grl ON grl.gr_id = gr.id \
             JOIN purchase_order_lines pol ON pol.id = grl.po_line_id \
             WHERE pol.po_id = $1 AND gr.status = 'DRAFT' ORDER BY gr.gr_number",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if !drafts.is_empty() {
            return Ok(PoWrite::DraftReceipts(drafts));
        }

        sqlx::query(
            "UPDATE purchase_orders SET status = 'CLOSED', closed_by = $2, closed_at = now(), \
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
            DocumentType::PurchaseOrder,
            id,
            DocumentAction::Close,
            Some(&reason),
            user_id,
        )
        .await?;
        notification::enqueue_recall(&mut tx, NotificationEntity::PurchaseOrder, id).await?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PoWrite::Done(detail))
    }

    async fn reopen(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((status, _)) = lock_order(&mut tx, id).await? else {
            return Ok(PoWrite::NotFound);
        };
        if status != PoStatus::Closed {
            return Ok(PoWrite::WrongStatus(status));
        }
        sqlx::query(REOPEN)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::PurchaseOrder,
            id,
            DocumentAction::Reopen,
            None,
            user_id,
        )
        .await?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PoWrite::Done(detail))
    }
}
