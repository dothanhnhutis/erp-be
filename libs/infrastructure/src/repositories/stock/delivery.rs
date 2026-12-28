use std::str::FromStr;

use domain::{
    entities::{
        currency::Currency,
        delivery::{
            ConfirmOutcome, DeliveryConfirmation, DeliveryCustomer, DeliveryNote, DeliveryNoteLine,
            DeliveryReceipt, DeliverySalesOrder, DeliveryStatus,
        },
        notification::{NotificationEntity, NotificationType},
        stock::StockDocStatus,
        stock_issue::IssueType,
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    repositories::{RepoError, delivery::DeliveryRepo},
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::partial_date;
use crate::{
    persistence::error::map_sqlx_error, postgres::tx::begin_as, repositories::notification,
};

const PUBLIC_ACTOR: &str = "SYSTEM";

pub struct PgDeliveryRepo {
    pool: PgPool,
}

impl PgDeliveryRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const SELECT_NOTE: &str = "SELECT gi.id, gi.issue_number, gi.issue_type, gi.status, gi.issued_at, \
     gi.counterparty, gi.ship_address, gi.notes, COALESCE(cu.username, cu.email) AS created_by, \
     c.code AS customer_code, c.name AS customer_name, c.address AS customer_address, \
     c.tax_code AS customer_tax_code, c.phone AS customer_phone, \
     c.contact_name AS customer_contact_name, \
     so.id AS so_id, so.so_number, so.customer_po_no, so.currency AS so_currency, \
     so.ship_contact, so.ship_phone, \
     dc.token, dc.status AS delivery_status, dc.receiver_name, dc.receiver_phone, \
     dc.note AS delivery_note, dc.confirmed_at, \
     ARRAY(SELECT DISTINCT lo.name FROM stock_issue_lines x \
           JOIN storage_bins sb ON sb.id = x.storage_bin_id \
           JOIN warehouse_zones z ON z.id = sb.zone_id \
           JOIN locations lo ON lo.id = z.location_id \
           WHERE x.issue_id = gi.id ORDER BY lo.name) AS warehouses \
     FROM stock_issues gi \
     JOIN users cu ON cu.id = gi.created_by \
     LEFT JOIN customers c ON c.id = gi.customer_id \
     LEFT JOIN sales_orders so ON so.id = gi.sales_order_id \
     LEFT JOIN delivery_confirmations dc ON dc.issue_id = gi.id";

const SELECT_LINES: &str = "SELECT min(sil.line_no) AS line_no, i.code AS item_code, \
     i.display_name AS item_name, l.lot_code, l.market_lot_code, \
     COALESCE(l.mfg_date, vl.mfg_date) AS mfg_date, \
     CASE WHEN l.mfg_date IS NOT NULL THEN 'DAY' ELSE vl.mfg_date_precision END \
         AS mfg_date_precision, \
     COALESCE(l.expiry_date, vl.expiry_date) AS expiry_date, \
     CASE WHEN l.expiry_date IS NOT NULL THEN 'DAY' ELSE vl.expiry_date_precision END \
         AS expiry_date_precision, \
     COALESCE(sol.uom_code, sil.uom_code) AS uom_code, \
     COALESCE(sol.uom_name, sil.uom_name) AS uom_name, \
     round(sum(sil.qty_base) / COALESCE(sol.conversion_factor, sil.conversion_factor), 3) AS qty, \
     sol.unit_price, sol.vat_rate_pct \
     FROM stock_issue_lines sil \
     JOIN items i ON i.id = sil.item_id \
     JOIN lots l ON l.id = sil.lot_id \
     LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
     LEFT JOIN sales_order_lines sol ON sol.id = sil.sales_order_line_id \
     WHERE sil.issue_id = $1 \
     GROUP BY sil.sales_order_line_id, i.code, i.display_name, l.id, l.lot_code, l.market_lot_code, \
         l.mfg_date, vl.mfg_date, vl.mfg_date_precision, l.expiry_date, vl.expiry_date, \
         vl.expiry_date_precision, sol.uom_code, sil.uom_code, sol.uom_name, sil.uom_name, \
         sol.conversion_factor, sil.conversion_factor, sol.unit_price, sol.vat_rate_pct \
     ORDER BY min(sil.line_no), l.lot_code";

#[derive(sqlx::FromRow)]
struct NoteRow {
    id: Uuid,
    issue_number: String,
    issue_type: String,
    status: String,
    issued_at: DateTime<Utc>,
    counterparty: Option<String>,
    ship_address: Option<String>,
    notes: Option<String>,
    created_by: String,
    customer_code: Option<String>,
    customer_name: Option<String>,
    customer_address: Option<String>,
    customer_tax_code: Option<String>,
    customer_phone: Option<String>,
    customer_contact_name: Option<String>,
    so_id: Option<Uuid>,
    so_number: Option<String>,
    customer_po_no: Option<String>,
    so_currency: Option<String>,
    ship_contact: Option<String>,
    ship_phone: Option<String>,
    token: Option<String>,
    delivery_status: Option<String>,
    receiver_name: Option<String>,
    receiver_phone: Option<String>,
    delivery_note: Option<String>,
    confirmed_at: Option<DateTime<Utc>>,
    warehouses: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct LineRow {
    line_no: i32,
    item_code: String,
    item_name: String,
    lot_code: String,
    market_lot_code: Option<String>,
    mfg_date: Option<NaiveDate>,
    mfg_date_precision: Option<String>,
    expiry_date: Option<NaiveDate>,
    expiry_date_precision: Option<String>,
    uom_code: String,
    uom_name: String,
    qty: Decimal,
    unit_price: Option<Decimal>,
    vat_rate_pct: Option<Decimal>,
}

impl TryFrom<LineRow> for DeliveryNoteLine {
    type Error = DomainError;
    fn try_from(r: LineRow) -> Result<Self, Self::Error> {
        Ok(DeliveryNoteLine {
            line_no: r.line_no,
            item_code: r.item_code,
            item_name: r.item_name,
            lot_code: r.lot_code,
            market_lot_code: r.market_lot_code,
            mfg_date: partial_date(r.mfg_date, r.mfg_date_precision.as_deref())?,
            expiry_date: partial_date(r.expiry_date, r.expiry_date_precision.as_deref())?,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            qty: r.qty.normalize(),
            unit_price: r.unit_price,
            vat_rate_pct: r.vat_rate_pct,
        })
    }
}

fn note(r: NoteRow, lines: Vec<DeliveryNoteLine>) -> Result<DeliveryNote, DomainError> {
    let customer = match (r.customer_code, r.customer_name) {
        (Some(code), Some(name)) => Some(DeliveryCustomer {
            code,
            name,
            address: r.customer_address,
            tax_code: r.customer_tax_code,
            phone: r.customer_phone,
            contact_name: r.customer_contact_name,
        }),
        _ => None,
    };
    let sales_order = match (r.so_id, r.so_number, r.so_currency) {
        (Some(id), Some(so_number), Some(currency)) => Some(DeliverySalesOrder {
            id,
            so_number,
            customer_po_no: r.customer_po_no,
            currency: Currency::from_str(&currency)?,
            ship_contact: r.ship_contact,
            ship_phone: r.ship_phone,
        }),
        _ => None,
    };
    let confirmation = match (r.token, r.delivery_status) {
        (Some(token), Some(status)) => Some(DeliveryConfirmation {
            token,
            status: DeliveryStatus::from_str(&status)?,
            receiver_name: r.receiver_name,
            receiver_phone: r.receiver_phone,
            note: r.delivery_note,
            confirmed_at: r.confirmed_at,
        }),
        _ => None,
    };
    Ok(DeliveryNote {
        issue_id: r.id,
        issue_number: r.issue_number,
        issue_type: IssueType::from_str(&r.issue_type)?,
        status: StockDocStatus::from_str(&r.status)?,
        issued_at: r.issued_at,
        customer,
        counterparty: r.counterparty,
        ship_address: r.ship_address,
        notes: r.notes,
        sales_order,
        warehouses: r.warehouses,
        created_by: r.created_by,
        lines,
        confirmation,
    })
}

async fn fetch(
    conn: &mut PgConnection,
    filter: &str,
    bind: impl for<'q> sqlx::Encode<'q, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send,
) -> Result<Option<DeliveryNote>, RepoError> {
    let sql = format!("{SELECT_NOTE} WHERE {filter} = $1");
    let row: Option<NoteRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(bind)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let lines: Vec<LineRow> = sqlx::query_as(SELECT_LINES)
        .bind(row.id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let lines = lines
        .into_iter()
        .map(DeliveryNoteLine::try_from)
        .collect::<Result<_, _>>()?;
    Ok(Some(note(row, lines)?))
}

impl DeliveryRepo for PgDeliveryRepo {
    async fn note(&self, issue_id: Uuid) -> Result<Option<DeliveryNote>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch(&mut conn, "gi.id", issue_id).await
    }

    async fn by_token(&self, token: &str) -> Result<Option<DeliveryNote>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch(&mut conn, "dc.token", token.to_owned()).await
    }

    async fn confirm(
        &self,
        token: &str,
        receipt: DeliveryReceipt,
    ) -> Result<ConfirmOutcome, RepoError> {
        let mut tx = begin_as(&self.pool, PUBLIC_ACTOR)
            .await
            .map_err(map_sqlx_error)?;
        let row: Option<(Uuid, String, String)> = sqlx::query_as(
            "SELECT dc.issue_id, dc.status, gi.status FROM delivery_confirmations dc \
             JOIN stock_issues gi ON gi.id = dc.issue_id \
             WHERE dc.token = $1 FOR UPDATE OF dc",
        )
        .bind(token)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((issue_id, status, issue_status)) = row else {
            return Ok(ConfirmOutcome::NotFound);
        };
        if issue_status == StockDocStatus::Cancelled.as_str() {
            return Ok(ConfirmOutcome::Cancelled);
        }
        if status != DeliveryStatus::Pending.as_str() {
            return Ok(ConfirmOutcome::AlreadyConfirmed);
        }
        sqlx::query(
            "UPDATE delivery_confirmations SET status = $2, receiver_name = $3, \
             receiver_phone = $4, note = $5, client_ip = $6, user_agent = $7, \
             confirmed_at = now() WHERE issue_id = $1",
        )
        .bind(issue_id)
        .bind(receipt.status.as_str())
        .bind(&receipt.receiver_name)
        .bind(&receipt.receiver_phone)
        .bind(&receipt.note)
        .bind(&receipt.client_ip)
        .bind(&receipt.user_agent)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if receipt.status == DeliveryStatus::Problem {
            notification::enqueue(
                &mut tx,
                &CreateNotificationJob::new(
                    NotificationType::DeliveryProblem,
                    NotificationEntity::StockIssue,
                    issue_id,
                    None,
                ),
            )
            .await?;
        }
        let note = fetch(&mut tx, "gi.id", issue_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ConfirmOutcome::Done(Box::new(note)))
    }
}
