use std::str::FromStr;

use domain::{
    entities::{
        currency::Currency,
        inventory_period::PeriodMonth,
        notification::{
            NotificationActor, NotificationEntity, NotificationRecord, NotificationType,
        },
        production::ProductionType,
        quality::QualityDoc,
        scheduled_job::vn_date,
        stock::LotStatus,
        stock_alert::AlertSettings,
        vendor_payment::PaymentMethod,
        warehouse::BinType,
    },
    outbox::{CreateNotificationJob, NotificationEmailJob, RecallNotificationsJob},
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        notification::{
            DeliveryProblemFacts, EmailRecipient, InvoiceVarianceFacts, InvoiceVarianceLine,
            NewNotification, NotificationCreated, NotificationDispatchRepo, NotificationFacts,
            NotificationFilter, NotificationRepo, OrderSummary, PaymentPendingFacts, PendingEmails,
            PendingLot, ReceiptPendingFacts, RetestLot,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgPool, Postgres, Transaction,
    types::chrono::{DateTime, NaiveDate, Utc},
};
use uuid::Uuid;

use crate::{
    outbox,
    persistence::error::map_sqlx_error,
    postgres::tx::begin_as,
    repositories::{
        production::order::material_status, purchasing::payable, quality::review_facts,
        stock::alert,
    },
};

const SYSTEM_ACTOR: &str = "SYSTEM";
const DIGEST_LINES_PER_GROUP: u32 = 5;

pub(crate) async fn enqueue(
    tx: &mut Transaction<'_, Postgres>,
    job: &CreateNotificationJob,
) -> Result<(), RepoError> {
    let message = job
        .to_outbox()
        .map_err(|e| RepoError::Unexpected(Box::new(e)))?;
    outbox::insert(tx, &message).await.map_err(map_sqlx_error)
}

pub(crate) async fn enqueue_recall(
    tx: &mut Transaction<'_, Postgres>,
    entity_type: NotificationEntity,
    entity_id: Uuid,
) -> Result<(), RepoError> {
    let message = RecallNotificationsJob {
        entity_type,
        entity_id,
    }
    .to_outbox()
    .map_err(|e| RepoError::Unexpected(Box::new(e)))?;
    outbox::insert(tx, &message).await.map_err(map_sqlx_error)
}

#[derive(Clone)]
pub struct PgNotificationRepo {
    pool: PgPool,
    alert_settings: AlertSettings,
}

impl PgNotificationRepo {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            alert_settings: AlertSettings::default(),
        }
    }

    pub fn with_alert_settings(mut self, settings: AlertSettings) -> Self {
        self.alert_settings = settings;
        self
    }
}

#[derive(sqlx::FromRow)]
struct RecordRow {
    id: Uuid,
    kind: String,
    severity: String,
    title: String,
    body: String,
    entity_type: Option<String>,
    entity_id: Option<Uuid>,
    data: serde_json::Value,
    created_by: Option<Uuid>,
    created_by_name: Option<String>,
    created_at: DateTime<Utc>,
    read_at: Option<DateTime<Utc>>,
}

impl TryFrom<RecordRow> for NotificationRecord {
    type Error = RepoError;
    fn try_from(r: RecordRow) -> Result<Self, Self::Error> {
        let entity = match (r.entity_type, r.entity_id) {
            (Some(t), Some(id)) => Some((t.parse::<NotificationEntity>()?, id)),
            _ => None,
        };
        Ok(NotificationRecord {
            id: r.id,
            kind: r.kind.parse()?,
            severity: r.severity.parse()?,
            title: r.title,
            body: r.body,
            entity,
            data: r.data,
            created_by: r.created_by.map(|id| NotificationActor {
                id,
                username: r.created_by_name,
            }),
            created_at: r.created_at,
            read_at: r.read_at,
        })
    }
}

fn records(rows: Vec<RecordRow>) -> Result<Vec<NotificationRecord>, RepoError> {
    rows.into_iter().map(TryInto::try_into).collect()
}

const SELECT_INBOX: &str = "\
    SELECT n.id, n.type AS kind, n.severity, n.title, n.body, n.entity_type, n.entity_id, n.data, \
           n.created_by, u.username AS created_by_name, n.created_at, r.read_at \
    FROM notification_recipients r \
    JOIN notifications n ON n.id = r.notification_id \
    LEFT JOIN users u ON u.id = n.created_by \
    WHERE r.user_id = $1";

const SELECT_ONE: &str = "\
    SELECT n.id, n.type AS kind, n.severity, n.title, n.body, n.entity_type, n.entity_id, n.data, \
           n.created_by, u.username AS created_by_name, n.created_at, NULL::TIMESTAMPTZ AS read_at \
    FROM notifications n \
    LEFT JOIN users u ON u.id = n.created_by \
    WHERE n.id = $1";

const LIST: &str = "\
    SELECT n.id, n.type AS kind, n.severity, n.title, n.body, n.entity_type, n.entity_id, n.data, \
           n.created_by, u.username AS created_by_name, n.created_at, r.read_at \
    FROM notification_recipients r \
    JOIN notifications n ON n.id = r.notification_id \
    LEFT JOIN users u ON u.id = n.created_by \
    WHERE r.user_id = $1 AND ($2::BOOLEAN IS FALSE OR r.read_at IS NULL) \
      AND ($3::TEXT IS NULL OR n.type = $3) \
    ORDER BY r.notification_id DESC LIMIT $4 OFFSET $5";

const COUNT: &str = "\
    SELECT count(*) FROM notification_recipients r \
    JOIN notifications n ON n.id = r.notification_id \
    WHERE r.user_id = $1 AND ($2::BOOLEAN IS FALSE OR r.read_at IS NULL) \
      AND ($3::TEXT IS NULL OR n.type = $3)";

const INSERT_RECIPIENTS: &str = "\
    INSERT INTO notification_recipients (notification_id, user_id) \
    SELECT $1, u.id FROM users u \
    WHERE u.status = 'ACTIVE' AND u.deleted_at IS NULL AND u.id IS DISTINCT FROM $3 \
      AND EXISTS ( \
          SELECT 1 FROM user_roles ur \
          JOIN roles ro ON ro.id = ur.role_id AND ro.status = 'ACTIVE' \
          JOIN role_permissions rp ON rp.role_id = ro.id \
          JOIN permissions p ON p.id = rp.permission_id \
          WHERE ur.user_id = u.id AND p.code = ANY($2))";

const ANY_EMAIL: &str = "\
    SELECT EXISTS ( \
        SELECT 1 FROM notification_recipients r \
        LEFT JOIN notification_preferences p ON p.user_id = r.user_id AND p.type = $2 \
        WHERE r.notification_id = $1 AND COALESCE(p.email_enabled, $3))";

const PENDING_EMAILS: &str = "\
    SELECT r.user_id, u.email, u.username FROM notification_recipients r \
    JOIN users u ON u.id = r.user_id \
    LEFT JOIN notification_preferences p ON p.user_id = r.user_id AND p.type = $2 \
    WHERE r.notification_id = $1 AND r.emailed_at IS NULL \
      AND u.status = 'ACTIVE' AND u.deleted_at IS NULL AND COALESCE(p.email_enabled, $3) \
    ORDER BY r.user_id";

async fn fetch_one(pool: &PgPool, id: Uuid) -> Result<Option<NotificationRecord>, RepoError> {
    sqlx::query_as::<_, RecordRow>(SELECT_ONE)
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_error)?
        .map(TryInto::try_into)
        .transpose()
}

const GR_PENDING_LOTS: &str = "\
    SELECT l.lot_code, i.code, i.name FROM goods_receipt_lines gl \
    JOIN lots l ON l.id = gl.lot_id JOIN items i ON i.id = l.item_id \
    WHERE gl.gr_id = $1 AND l.status = 'QUARANTINE' ORDER BY gl.line_no";

const OB_PENDING_LOTS: &str = "\
    SELECT l.lot_code, i.code, i.name \
    FROM (SELECT lot_id, min(line_no) AS line_no FROM stock_opening_lines \
          WHERE opening_id = $1 AND lot_id IS NOT NULL GROUP BY lot_id) ol \
    JOIN lots l ON l.id = ol.lot_id JOIN items i ON i.id = l.item_id \
    WHERE l.status = 'QUARANTINE' ORDER BY ol.line_no";

const LOT_QC_FACTS: &str = "\
    SELECT l.lot_code, i.code, i.name, bu.code, l.qc_notes, \
        COALESCE((SELECT sum(x.qty_base) FROM stock_balances x WHERE x.lot_id = l.id), 0), \
        COALESCE(v.code || ' – ' || v.name, g.seller_name), \
        COALESCE(g.gr_number, (SELECT so.opening_number FROM stock_opening_lines sol \
                               JOIN stock_openings so ON so.id = sol.opening_id \
                               WHERE sol.lot_id = l.id \
                               ORDER BY so.status = 'CANCELLED', so.posted_at DESC LIMIT 1)) \
    FROM lots l JOIN items i ON i.id = l.item_id JOIN uoms bu ON bu.id = i.base_uom_id \
    LEFT JOIN goods_receipt_lines gl ON gl.lot_id = l.id \
    LEFT JOIN goods_receipts g ON g.id = gl.gr_id \
    LEFT JOIN vendors v ON v.id = g.vendor_id \
    WHERE l.id = $1 AND l.status = $2";

const RETEST_RUN_LOTS: &str = "\
    SELECT lot_code, item_code, item_name, due_date, expired FROM ( \
        SELECT l.lot_code, i.code AS item_code, i.name AS item_name, \
               COALESCE(x.expiry <= x.run_date, FALSE) AS expired, \
               CASE WHEN x.expiry <= x.run_date THEN x.expiry ELSE l.retest_date END AS due_date \
        FROM lot_status_events e JOIN lots l ON l.id = e.lot_id JOIN items i ON i.id = l.item_id \
        LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
        CROSS JOIN LATERAL (SELECT COALESCE(l.expiry_date, vl.expiry_date) AS expiry, \
                                   (e.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE \
                                       AS run_date) x \
        WHERE e.created_by IS NULL AND e.to_status = 'RETEST' \
          AND e.created_at = (SELECT y.created_at FROM lot_status_events y \
                              WHERE y.id = $1 AND y.created_by IS NULL) \
          AND l.status = 'RETEST' \
    ) t WHERE due_date IS NOT NULL \
    ORDER BY expired DESC, due_date, lot_code";

const STOCK_COUNT_FACTS: &str = "\
    SELECT sc.count_number, \
           lo.code || COALESCE('/' || z.code, '') || COALESCE('/' || sb.code, ''), \
           (SELECT count(*) FROM stock_count_lines x WHERE x.count_id = sc.id), \
           (SELECT count(*) FROM stock_count_lines x \
            WHERE x.count_id = sc.id AND x.diff_qty_base <> 0) \
    FROM stock_counts sc JOIN locations lo ON lo.id = sc.location_id \
    LEFT JOIN warehouse_zones z ON z.id = sc.zone_id \
    LEFT JOIN storage_bins sb ON sb.id = sc.storage_bin_id \
    WHERE sc.id = $1 AND sc.status = 'COUNTING' AND NOT EXISTS \
        (SELECT 1 FROM stock_count_lines x \
         WHERE x.count_id = sc.id AND x.counted_qty_base IS NULL)";

const PERIOD_REOPENED_FACTS: &str = "\
    SELECT e.period, e.reason, p.status = 'OPEN' \
    FROM inventory_period_events e JOIN inventory_periods p ON p.period = e.period \
    WHERE e.id = $1 AND e.action = 'REOPEN'";

const MO_PENDING_LOTS: &str = "\
    SELECT l.lot_code, i.code, i.name FROM lots l JOIN items i ON i.id = l.item_id \
    WHERE l.production_order_id = $1 AND l.status = 'QUARANTINE' ORDER BY l.lot_code";

const BOM_PENDING_FACTS: &str = "\
    SELECT i.code, i.name, b.version, b.production_type, b.effective_from, \
           (SELECT count(*) FROM bom_lines x WHERE x.bom_id = b.id) \
    FROM boms b JOIN items i ON i.id = b.item_id \
    WHERE b.id = $1 AND b.status = 'DRAFT' AND b.submitted_at IS NOT NULL";

const INVOICE_VARIANCE_FACTS: &str = "\
    SELECT inv.invoice_number, inv.series, inv.number, v.code, v.name, inv.total_amount, \
           inv.currency \
    FROM vendor_invoices inv JOIN vendors v ON v.id = inv.vendor_id \
    WHERE inv.id = $1 AND inv.status = 'PENDING_APPROVAL'";

const INVOICE_VARIANCE_LINES: &str = "\
    SELECT il.line_no, i.code, i.name, g.gr_number, il.uom_code, pol.unit_price, gl.unit_cost, \
           il.unit_price, \
           CASE WHEN p.qty_base > pol.ordered_qty_base THEN pol.ordered_qty_base END, \
           CASE WHEN p.qty_base > pol.ordered_qty_base THEN p.qty_base END \
    FROM vendor_invoice_lines il \
    JOIN goods_receipt_lines gl ON gl.id = il.gr_line_id \
    JOIN goods_receipts g ON g.id = gl.gr_id \
    JOIN items i ON i.id = il.item_id \
    LEFT JOIN purchase_order_lines pol ON pol.id = gl.po_line_id \
    LEFT JOIN LATERAL (SELECT sum(x.qty_base) AS qty_base FROM vendor_invoice_lines x \
        JOIN vendor_invoices xi ON xi.id = x.invoice_id \
        JOIN goods_receipt_lines xg ON xg.id = x.gr_line_id \
        WHERE xg.po_line_id = gl.po_line_id \
          AND xi.status IN ('PENDING_APPROVAL', 'POSTED')) p ON TRUE \
    WHERE il.invoice_id = $1 AND il.line_type = 'GOODS' \
      AND (il.unit_price <> gl.unit_cost OR il.unit_price <> pol.unit_price \
           OR p.qty_base > pol.ordered_qty_base) \
    ORDER BY il.line_no";

const PAYMENT_PENDING_FACTS: &str = "\
    SELECT p.payment_number, v.code, v.name, p.payment_date, p.method, p.currency, p.amount, \
           p.allocated_amount, \
           (SELECT count(*) FROM vendor_payment_allocations a WHERE a.payment_id = p.id), \
           COALESCE(u.username, u.email) \
    FROM vendor_payments p JOIN vendors v ON v.id = p.vendor_id \
    LEFT JOIN users u ON u.id = p.submitted_by \
    WHERE p.id = $1 AND p.status = 'PENDING_APPROVAL'";

const RECEIPT_PENDING_FACTS: &str = "\
    SELECT r.receipt_number, c.code, c.name, r.receipt_date, r.method, r.currency, r.amount, \
           r.allocated_amount, \
           (SELECT count(*) FROM customer_settlements s WHERE s.receipt_id = r.id), \
           COALESCE(u.username, u.email) \
    FROM customer_receipts r JOIN customers c ON c.id = r.customer_id \
    LEFT JOIN users u ON u.id = r.submitted_by \
    WHERE r.id = $1 AND r.status = 'PENDING_APPROVAL'";

const DELIVERY_PROBLEM_FACTS: &str = "\
    SELECT gi.issue_number, CASE WHEN c.id IS NULL THEN gi.counterparty \
               ELSE c.code || ' – ' || c.name END, \
           so.so_number, dc.receiver_name, dc.receiver_phone, dc.note, dc.confirmed_at \
    FROM delivery_confirmations dc JOIN stock_issues gi ON gi.id = dc.issue_id \
    LEFT JOIN customers c ON c.id = gi.customer_id \
    LEFT JOIN sales_orders so ON so.id = gi.sales_order_id \
    WHERE dc.issue_id = $1 AND dc.status = 'PROBLEM'";

const ORDER_SUMMARY_FACTS: &str = "\
    SELECT o.order_number, o.batch_no, o.production_type, i.code, i.name, o.planned_qty, \
           o.uom_code, o.planned_start, o.planned_end, \
           (SELECT count(*) FROM production_order_materials pm WHERE pm.order_id = o.id) \
    FROM production_orders o JOIN items i ON i.id = o.item_id \
    WHERE o.id = $1 AND o.status IN ('RELEASED', 'IN_PROGRESS')";

const LOT_QC_BINS: &str = "\
    SELECT lo.code || '/' || z.code || '/' || sb.code AS path, sb.bin_type \
    FROM stock_balances x JOIN storage_bins sb ON sb.id = x.storage_bin_id \
    JOIN warehouse_zones z ON z.id = sb.zone_id JOIN locations lo ON lo.id = z.location_id \
    WHERE x.lot_id = $1 AND x.qty_base > 0 ORDER BY path";

async fn lot_qc(
    pool: &PgPool,
    id: Uuid,
    status: LotStatus,
) -> Result<Option<NotificationFacts>, RepoError> {
    #[allow(clippy::type_complexity)]
    let row: Option<(
        String,
        String,
        String,
        String,
        Option<String>,
        Decimal,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(LOT_QC_FACTS)
        .bind(id)
        .bind(status.as_str())
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_error)?;
    let Some((lot_code, item_code, item_name, base_uom_code, notes, qty_base, vendor, source)) =
        row
    else {
        return Ok(None);
    };
    let bins: Vec<(String, String)> = sqlx::query_as(LOT_QC_BINS)
        .bind(id)
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Some(NotificationFacts::LotQc {
        lot_code,
        item_code,
        item_name,
        qty_base: qty_base.normalize(),
        base_uom_code,
        bins: bins
            .into_iter()
            .map(|(path, t)| Ok((path, BinType::from_str(&t)?)))
            .collect::<Result<_, domain::errors::DomainError>>()?,
        vendor,
        source_number: source,
        notes,
    }))
}

async fn qc_pending(
    pool: &PgPool,
    number_sql: &'static str,
    lots_sql: &'static str,
    id: Uuid,
) -> Result<Option<NotificationFacts>, RepoError> {
    let number: Option<String> = sqlx::query_scalar(number_sql)
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_error)?;
    let Some(doc_number) = number else {
        return Ok(None);
    };
    let lots: Vec<(String, String, String)> = sqlx::query_as(lots_sql)
        .bind(id)
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_error)?;
    if lots.is_empty() {
        return Ok(None);
    }
    Ok(Some(NotificationFacts::LotQcPending {
        doc_number,
        lots: lots
            .into_iter()
            .map(|(lot_code, item_code, item_name)| PendingLot {
                lot_code,
                item_code,
                item_name,
            })
            .collect(),
    }))
}

async fn order_summary(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<(OrderSummary, NaiveDate)>, RepoError> {
    type Row = (
        String,
        String,
        String,
        String,
        String,
        Decimal,
        String,
        NaiveDate,
        NaiveDate,
        i64,
    );
    let row: Option<Row> = sqlx::query_as(ORDER_SUMMARY_FACTS)
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_error)?;
    row.map(
        |(order_number, batch_no, t, item_code, item_name, qty, uom_code, start, end, n)| {
            Ok((
                OrderSummary {
                    order_number,
                    batch_no,
                    production_type: ProductionType::from_str(&t)?,
                    item_code,
                    item_name,
                    planned_qty: qty.normalize(),
                    uom_code,
                    planned_start: start,
                    planned_end: end,
                    material_count: n,
                },
                end,
            ))
        },
    )
    .transpose()
    .map_err(|e: domain::errors::DomainError| RepoError::from(e))
}

async fn invoice_variance(pool: &PgPool, id: Uuid) -> Result<Option<NotificationFacts>, RepoError> {
    type Head = (
        String,
        Option<String>,
        String,
        String,
        String,
        Decimal,
        String,
    );
    let head: Option<Head> = sqlx::query_as(INVOICE_VARIANCE_FACTS)
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_error)?;
    let Some((invoice_number, series, number, vendor_code, vendor_name, total, currency)) = head
    else {
        return Ok(None);
    };
    type Line = (
        i32,
        String,
        String,
        String,
        String,
        Option<Decimal>,
        Decimal,
        Decimal,
        Option<Decimal>,
        Option<Decimal>,
    );
    let lines: Vec<Line> = sqlx::query_as(INVOICE_VARIANCE_LINES)
        .bind(id)
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Some(NotificationFacts::VendorInvoiceVariance(Box::new(
        InvoiceVarianceFacts {
            invoice_number,
            supplier_number: match series {
                Some(series) => format!("{series}-{number}"),
                None => number,
            },
            vendor_code,
            vendor_name,
            total_amount: total,
            currency: Currency::from_str(&currency).map_err(RepoError::from)?,
            lines: lines
                .into_iter()
                .map(
                    |(
                        line_no,
                        item_code,
                        item_name,
                        gr_number,
                        uom_code,
                        po_price,
                        gr_price,
                        price,
                        o,
                        i,
                    )| {
                        InvoiceVarianceLine {
                            line_no,
                            item_code,
                            item_name,
                            gr_number,
                            uom_code,
                            po_price,
                            gr_price,
                            invoice_price: price,
                            over_ordered: o.zip(i),
                        }
                    },
                )
                .collect(),
        },
    ))))
}

async fn payment_pending(pool: &PgPool, id: Uuid) -> Result<Option<NotificationFacts>, RepoError> {
    type Row = (
        String,
        String,
        String,
        NaiveDate,
        String,
        String,
        Decimal,
        Decimal,
        i64,
        Option<String>,
    );
    let row: Option<Row> = sqlx::query_as(PAYMENT_PENDING_FACTS)
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_error)?;
    row.map(
        |(number, code, name, date, method, currency, amount, allocated, invoices, user)| {
            Ok(NotificationFacts::VendorPaymentPendingApproval(Box::new(
                PaymentPendingFacts {
                    payment_number: number,
                    vendor_code: code,
                    vendor_name: name,
                    payment_date: date,
                    method: PaymentMethod::from_str(&method)?,
                    currency: Currency::from_str(&currency)?,
                    amount,
                    allocated_amount: allocated,
                    invoice_count: invoices,
                    submitted_by: user,
                },
            )))
        },
    )
    .transpose()
    .map_err(|e: domain::errors::DomainError| RepoError::from(e))
}

async fn delivery_problem(pool: &PgPool, id: Uuid) -> Result<Option<NotificationFacts>, RepoError> {
    type Row = (
        String,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
        String,
        DateTime<Utc>,
    );
    let row: Option<Row> = sqlx::query_as(DELIVERY_PROBLEM_FACTS)
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(
        |(issue_number, customer, so_number, receiver_name, receiver_phone, note, at)| {
            NotificationFacts::DeliveryProblem(Box::new(DeliveryProblemFacts {
                issue_number,
                customer,
                so_number,
                receiver_name,
                receiver_phone,
                note,
                confirmed_at: at,
            }))
        },
    ))
}

async fn receipt_pending(pool: &PgPool, id: Uuid) -> Result<Option<NotificationFacts>, RepoError> {
    type Row = (
        String,
        String,
        String,
        NaiveDate,
        String,
        String,
        Decimal,
        Decimal,
        i64,
        Option<String>,
    );
    let row: Option<Row> = sqlx::query_as(RECEIPT_PENDING_FACTS)
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_error)?;
    row.map(
        |(number, code, name, date, method, currency, amount, allocated, invoices, user)| {
            Ok(NotificationFacts::CustomerReceiptPendingApproval(Box::new(
                ReceiptPendingFacts {
                    receipt_number: number,
                    customer_code: code,
                    customer_name: name,
                    receipt_date: date,
                    method: PaymentMethod::from_str(&method)?,
                    currency: Currency::from_str(&currency)?,
                    amount,
                    allocated_amount: allocated,
                    invoice_count: invoices,
                    submitted_by: user,
                },
            )))
        },
    )
    .transpose()
    .map_err(|e: domain::errors::DomainError| RepoError::from(e))
}

impl NotificationDispatchRepo for PgNotificationRepo {
    async fn facts(
        &self,
        kind: NotificationType,
        entity: NotificationEntity,
        entity_id: Uuid,
    ) -> Result<Option<NotificationFacts>, RepoError> {
        match (kind, entity) {
            (NotificationType::LotQcPending, NotificationEntity::GoodsReceipt) => {
                qc_pending(
                    &self.pool,
                    "SELECT gr_number FROM goods_receipts WHERE id = $1 AND status = 'POSTED'",
                    GR_PENDING_LOTS,
                    entity_id,
                )
                .await
            }
            (NotificationType::LotQcPending, NotificationEntity::StockOpening) => {
                qc_pending(
                    &self.pool,
                    "SELECT opening_number FROM stock_openings \
                     WHERE id = $1 AND status = 'POSTED'",
                    OB_PENDING_LOTS,
                    entity_id,
                )
                .await
            }
            (NotificationType::LotQcPending, NotificationEntity::Lot) => {
                lot_qc(&self.pool, entity_id, LotStatus::Quarantine).await
            }
            (NotificationType::LotReleased, NotificationEntity::Lot) => {
                lot_qc(&self.pool, entity_id, LotStatus::Released).await
            }
            (NotificationType::LotRejected, NotificationEntity::Lot) => {
                lot_qc(&self.pool, entity_id, LotStatus::Rejected).await
            }
            (NotificationType::LotRetestDue, NotificationEntity::Lot) => {
                lot_qc(&self.pool, entity_id, LotStatus::Retest).await
            }
            (NotificationType::LotRetestDue, NotificationEntity::StockAlert) => {
                let rows: Vec<(String, String, String, NaiveDate, bool)> =
                    sqlx::query_as(RETEST_RUN_LOTS)
                        .bind(entity_id)
                        .fetch_all(&self.pool)
                        .await
                        .map_err(map_sqlx_error)?;
                Ok((!rows.is_empty()).then(|| NotificationFacts::LotRetestDue {
                    lots: rows
                        .into_iter()
                        .map(
                            |(lot_code, item_code, item_name, due_date, expired)| RetestLot {
                                lot_code,
                                item_code,
                                item_name,
                                due_date,
                                expired,
                            },
                        )
                        .collect(),
                }))
            }
            (NotificationType::PoConfirmed, NotificationEntity::PurchaseOrder) => {
                let row: Option<(String, String, String, Option<NaiveDate>, i64)> = sqlx::query_as(
                    "SELECT p.po_number, v.code, v.name, p.expected_delivery_date, \
                         (SELECT count(*) FROM purchase_order_lines l WHERE l.po_id = p.id) \
                         FROM purchase_orders p JOIN vendors v ON v.id = p.vendor_id \
                         WHERE p.id = $1 AND p.status NOT IN ('DRAFT', 'CANCELLED')",
                )
                .bind(entity_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_sqlx_error)?;
                Ok(row.map(
                    |(po_number, vendor_code, vendor_name, expected_delivery_date, line_count)| {
                        NotificationFacts::PoConfirmed {
                            po_number,
                            vendor_code,
                            vendor_name,
                            expected_delivery_date,
                            line_count,
                        }
                    },
                ))
            }
            (NotificationType::StockCountCounted, NotificationEntity::StockCount) => {
                let row: Option<(String, String, i64, i64)> = sqlx::query_as(STOCK_COUNT_FACTS)
                    .bind(entity_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(map_sqlx_error)?;
                Ok(
                    row.map(|(count_number, scope, line_count, diff_line_count)| {
                        NotificationFacts::StockCountCounted {
                            count_number,
                            scope,
                            line_count,
                            diff_line_count,
                        }
                    }),
                )
            }
            (NotificationType::InventoryPeriodReopened, NotificationEntity::InventoryPeriod) => {
                let row: Option<(NaiveDate, Option<String>, bool)> =
                    sqlx::query_as(PERIOD_REOPENED_FACTS)
                        .bind(entity_id)
                        .fetch_optional(&self.pool)
                        .await
                        .map_err(map_sqlx_error)?;
                Ok(row.map(|(period, reason, still_open)| {
                    NotificationFacts::InventoryPeriodReopened {
                        period: PeriodMonth::of(period),
                        reason: reason.unwrap_or_default(),
                        still_open,
                    }
                }))
            }
            (NotificationType::StockAlertDigest, NotificationEntity::StockAlert) => Ok(
                alert::digest(&self.pool, self.alert_settings, DIGEST_LINES_PER_GROUP)
                    .await?
                    .map(|d| NotificationFacts::StockAlertDigest(Box::new(d))),
            ),
            (NotificationType::LotQcPending, NotificationEntity::ProductionOrder) => {
                qc_pending(
                    &self.pool,
                    "SELECT order_number FROM production_orders \
                     WHERE id = $1 AND status = 'COMPLETED'",
                    MO_PENDING_LOTS,
                    entity_id,
                )
                .await
            }
            (NotificationType::QualityPendingReview, entity) => {
                match QualityDoc::from_str(entity.as_str()) {
                    Ok(doc) => review_facts(&self.pool, doc, entity_id).await,
                    Err(_) => Ok(None),
                }
            }
            (NotificationType::BomPendingApproval, NotificationEntity::Bom) => {
                type Row = (String, String, i32, String, NaiveDate, i64);
                let row: Option<Row> = sqlx::query_as(BOM_PENDING_FACTS)
                    .bind(entity_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(map_sqlx_error)?;
                row.map(
                    |(item_code, item_name, version, t, effective_from, line_count)| {
                        Ok(NotificationFacts::BomPendingApproval {
                            item_code,
                            item_name,
                            version,
                            production_type: ProductionType::from_str(&t)?,
                            effective_from,
                            line_count,
                        })
                    },
                )
                .transpose()
                .map_err(|e: domain::errors::DomainError| RepoError::from(e))
            }
            (NotificationType::ProductionOrderReleased, NotificationEntity::ProductionOrder) => {
                Ok(order_summary(&self.pool, entity_id)
                    .await?
                    .map(|(o, _)| NotificationFacts::ProductionOrderReleased(Box::new(o))))
            }
            (NotificationType::ProductionShortage, NotificationEntity::ProductionOrder) => {
                let Some((order, planned_end)) = order_summary(&self.pool, entity_id).await? else {
                    return Ok(None);
                };
                let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
                let shortages: Vec<_> = material_status(&mut conn, entity_id, planned_end)
                    .await?
                    .into_iter()
                    .filter(|s| s.short_qty_base > Decimal::ZERO)
                    .collect();
                Ok(
                    (!shortages.is_empty()).then(|| NotificationFacts::ProductionShortage {
                        order: Box::new(order),
                        shortages,
                    }),
                )
            }
            (NotificationType::VendorInvoiceVariance, NotificationEntity::VendorInvoice) => {
                invoice_variance(&self.pool, entity_id).await
            }
            (NotificationType::VendorPaymentPendingApproval, NotificationEntity::VendorPayment) => {
                payment_pending(&self.pool, entity_id).await
            }
            (
                NotificationType::CustomerReceiptPendingApproval,
                NotificationEntity::CustomerReceipt,
            ) => receipt_pending(&self.pool, entity_id).await,
            (NotificationType::DeliveryProblem, NotificationEntity::StockIssue) => {
                delivery_problem(&self.pool, entity_id).await
            }
            (NotificationType::VendorInvoiceDueDigest, NotificationEntity::Payable) => Ok(
                payable::due_digest(&self.pool, vn_date(Utc::now()), DIGEST_LINES_PER_GROUP)
                    .await?
                    .map(|d| NotificationFacts::VendorInvoiceDueDigest(Box::new(d))),
            ),
            _ => Ok(None),
        }
    }

    async fn create(&self, n: &NewNotification) -> Result<NotificationCreated, RepoError> {
        let mut tx = begin_as(&self.pool, SYSTEM_ACTOR)
            .await
            .map_err(map_sqlx_error)?;
        let inserted = sqlx::query(
            "INSERT INTO notifications \
             (id, type, severity, title, body, entity_type, entity_id, data, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) ON CONFLICT (id) DO NOTHING",
        )
        .bind(n.id)
        .bind(n.kind.as_str())
        .bind(n.severity.as_str())
        .bind(&n.title)
        .bind(&n.body)
        .bind(n.entity.map(|(t, _)| t.as_str()))
        .bind(n.entity.map(|(_, id)| id))
        .bind(&n.data)
        .bind(n.actor_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?
        .rows_affected();
        if inserted == 0 {
            return Ok(NotificationCreated::AlreadyExists);
        }

        let codes: Vec<&str> = n.kind.recipient_permissions().to_vec();
        let recipients = sqlx::query(INSERT_RECIPIENTS)
            .bind(n.id)
            .bind(&codes)
            .bind(n.actor_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
        if recipients == 0 {
            return Ok(NotificationCreated::NoRecipients);
        }

        let email_queued: bool = sqlx::query_scalar(ANY_EMAIL)
            .bind(n.id)
            .bind(n.kind.as_str())
            .bind(n.kind.email_by_default())
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if email_queued {
            let message = NotificationEmailJob {
                notification_id: n.id,
            }
            .to_outbox()
            .map_err(|e| RepoError::Unexpected(Box::new(e)))?;
            outbox::insert(&mut tx, &message)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(NotificationCreated::Created {
            recipients,
            email_queued,
        })
    }

    async fn recall(
        &self,
        entity: NotificationEntity,
        entity_id: Uuid,
    ) -> Result<Vec<Uuid>, RepoError> {
        let mut tx = begin_as(&self.pool, SYSTEM_ACTOR)
            .await
            .map_err(map_sqlx_error)?;
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM notifications WHERE entity_type = $1 AND entity_id = $2 \
             ORDER BY id FOR UPDATE",
        )
        .bind(entity.as_str())
        .bind(entity_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let mut users: Vec<Uuid> = sqlx::query_scalar(
            "DELETE FROM notification_recipients \
             WHERE notification_id = ANY($1) AND read_at IS NULL RETURNING user_id",
        )
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        sqlx::query(
            "DELETE FROM notifications n WHERE n.id = ANY($1) AND NOT EXISTS \
             (SELECT 1 FROM notification_recipients r WHERE r.notification_id = n.id)",
        )
        .bind(&ids)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        users.sort_unstable();
        users.dedup();
        Ok(users)
    }

    async fn pending_emails(
        &self,
        notification_id: Uuid,
    ) -> Result<Option<PendingEmails>, RepoError> {
        let Some(notification) = fetch_one(&self.pool, notification_id).await? else {
            return Ok(None);
        };
        let rows: Vec<(Uuid, String, Option<String>)> = sqlx::query_as(PENDING_EMAILS)
            .bind(notification_id)
            .bind(notification.kind.as_str())
            .bind(notification.kind.email_by_default())
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Some(PendingEmails {
            notification,
            recipients: rows
                .into_iter()
                .map(|(user_id, email, username)| EmailRecipient {
                    user_id,
                    email,
                    username,
                })
                .collect(),
        }))
    }

    async fn mark_emailed(&self, notification_id: Uuid, user_id: Uuid) -> Result<(), RepoError> {
        sqlx::query(
            "UPDATE notification_recipients SET emailed_at = now() \
             WHERE notification_id = $1 AND user_id = $2 AND emailed_at IS NULL",
        )
        .bind(notification_id)
        .bind(user_id)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }
}

impl NotificationRepo for PgNotificationRepo {
    async fn list(
        &self,
        user_id: Uuid,
        filter: &NotificationFilter,
        page: PageRequest,
    ) -> Result<Paged<NotificationRecord>, RepoError> {
        let kind = filter.kind.map(NotificationType::as_str);
        let rows: Vec<RecordRow> = sqlx::query_as(LIST)
            .bind(user_id)
            .bind(filter.unread_only)
            .bind(kind)
            .bind(page.limit())
            .bind(page.offset())
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let total: i64 = sqlx::query_scalar(COUNT)
            .bind(user_id)
            .bind(filter.unread_only)
            .bind(kind)
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: records(rows)?,
            total: u64::try_from(total).unwrap_or(0),
        })
    }

    async fn unread_count(&self, user_id: Uuid) -> Result<u64, RepoError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM notification_recipients WHERE user_id = $1 AND read_at IS NULL",
        )
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    async fn unread_counts(&self, user_ids: &[Uuid]) -> Result<Vec<(Uuid, u64)>, RepoError> {
        let rows: Vec<(Uuid, i64)> = sqlx::query_as(
            "SELECT t.id, (SELECT count(*) FROM notification_recipients r \
                           WHERE r.user_id = t.id AND r.read_at IS NULL) \
             FROM UNNEST($1::UUID[]) AS t (id)",
        )
        .bind(user_ids)
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows
            .into_iter()
            .map(|(id, n)| (id, u64::try_from(n).unwrap_or(0)))
            .collect())
    }

    async fn mark_read(&self, user_id: Uuid, id: Uuid) -> Result<Option<bool>, RepoError> {
        let changed = sqlx::query(
            "UPDATE notification_recipients SET read_at = now() \
             WHERE notification_id = $1 AND user_id = $2 AND read_at IS NULL",
        )
        .bind(id)
        .bind(user_id)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?
        .rows_affected();
        if changed > 0 {
            return Ok(Some(true));
        }
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM notification_recipients \
             WHERE notification_id = $1 AND user_id = $2)",
        )
        .bind(id)
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        Ok(exists.then_some(false))
    }

    async fn mark_all_read(&self, user_id: Uuid) -> Result<u64, RepoError> {
        Ok(sqlx::query(
            "UPDATE notification_recipients SET read_at = now() \
             WHERE user_id = $1 AND read_at IS NULL",
        )
        .bind(user_id)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?
        .rows_affected())
    }

    async fn since(
        &self,
        user_id: Uuid,
        after: Uuid,
        limit: i64,
    ) -> Result<Vec<NotificationRecord>, RepoError> {
        static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            format!(
                "{SELECT_INBOX} AND r.notification_id > $2 \
                 ORDER BY r.notification_id ASC LIMIT $3"
            )
        });
        let rows: Vec<RecordRow> = sqlx::query_as(SQL.as_str())
            .bind(user_id)
            .bind(after)
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        records(rows)
    }

    async fn for_push(
        &self,
        id: Uuid,
        among: &[Uuid],
    ) -> Result<Option<(NotificationRecord, Vec<Uuid>)>, RepoError> {
        let users: Vec<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM notification_recipients \
             WHERE notification_id = $1 AND user_id = ANY($2) ORDER BY user_id",
        )
        .bind(id)
        .bind(among)
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        if users.is_empty() {
            return Ok(None);
        }
        Ok(fetch_one(&self.pool, id)
            .await?
            .map(|record| (record, users)))
    }

    async fn preferences(&self, user_id: Uuid) -> Result<Vec<(NotificationType, bool)>, RepoError> {
        let rows: Vec<(String, bool)> = sqlx::query_as(
            "SELECT type, email_enabled FROM notification_preferences \
             WHERE user_id = $1 ORDER BY type",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        rows.into_iter()
            .map(|(t, on)| Ok((t.parse()?, on)))
            .collect()
    }

    async fn set_preferences(
        &self,
        user_id: Uuid,
        prefs: &[(NotificationType, bool)],
        actor: &str,
    ) -> Result<(), RepoError> {
        let kinds: Vec<&str> = prefs.iter().map(|(t, _)| t.as_str()).collect();
        let enabled: Vec<bool> = prefs.iter().map(|(_, on)| *on).collect();
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        sqlx::query(
            "INSERT INTO notification_preferences (user_id, type, email_enabled) \
             SELECT $1, t.kind, t.enabled FROM UNNEST($2::TEXT[], $3::BOOLEAN[]) AS t (kind, enabled) \
             ON CONFLICT (user_id, type) DO UPDATE SET email_enabled = EXCLUDED.email_enabled \
             WHERE notification_preferences.email_enabled IS DISTINCT FROM EXCLUDED.email_enabled",
        )
        .bind(user_id)
        .bind(&kinds)
        .bind(&enabled)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(())
    }
}
