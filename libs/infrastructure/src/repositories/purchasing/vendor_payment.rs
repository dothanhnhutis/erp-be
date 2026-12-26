use std::{collections::HashMap, str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        currency::Currency,
        document_event::{DocumentAction, DocumentType},
        notification::{NotificationEntity, NotificationType},
        purchase_order::UserRef,
        vendor::VendorRef,
        vendor_invoice::InvoiceStatus,
        vendor_payment::{
            InvoicePayment, PaymentAllocation, PaymentInvoiceRef, PaymentMethod, PaymentStatus,
            VendorPaymentDetail, VendorPaymentRecord,
        },
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        vendor_payment::{
            AllocationRejection, NewAllocation, NewVendorPayment, PaymentWrite,
            VendorPaymentFilter, VendorPaymentPatch, VendorPaymentRepo, VendorPaymentSort,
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
        catalog::count,
        document_event::{fetch_events, record_event},
        notification,
        stock::user_ref,
    },
};

const DOC_TYPE: &str = "VP";

pub(crate) const INVOICE_PAID: &str = "COALESCE((SELECT sum(xa.amount) \
     FROM vendor_payment_allocations xa JOIN vendor_payments xp ON xp.id = xa.payment_id \
     WHERE xa.invoice_id = inv.id AND xp.status = 'POSTED'), 0)";

#[derive(Clone)]
pub struct PgVendorPaymentRepo {
    pool: PgPool,
}

impl PgVendorPaymentRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const SELECT_PAYMENT: &str = "SELECT p.id, p.payment_number, p.payment_date, p.method, \
     p.reference_no, p.currency, p.exchange_rate, p.amount, p.allocated_amount, p.amount_vnd, \
     p.notes, p.status, p.revision, p.submitted_at, p.approved_at, p.rejected_at, \
     p.reject_reason, p.cancelled_at, p.cancel_reason, p.created_at, p.updated_at, \
     v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name, \
     v.is_active AS vendor_is_active, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     su.id AS submitted_by_id, su.username AS submitted_by_username, \
     su.email AS submitted_by_email, \
     au.id AS approved_by_id, au.username AS approved_by_username, au.email AS approved_by_email, \
     ru.id AS rejected_by_id, ru.username AS rejected_by_username, ru.email AS rejected_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email \
     FROM vendor_payments p \
     JOIN vendors v ON v.id = p.vendor_id \
     JOIN users cu ON cu.id = p.created_by \
     LEFT JOIN users su ON su.id = p.submitted_by \
     LEFT JOIN users au ON au.id = p.approved_by \
     LEFT JOIN users ru ON ru.id = p.rejected_by \
     LEFT JOIN users xu ON xu.id = p.cancelled_by";

static SELECT_ALLOCATIONS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT a.id, a.amount, inv.id AS invoice_id, inv.invoice_number, inv.number, \
         inv.invoice_date, inv.due_date, inv.total_amount AS invoice_total, \
         inv.total_amount - {INVOICE_PAID} AS invoice_outstanding \
         FROM vendor_payment_allocations a JOIN vendor_invoices inv ON inv.id = a.invoice_id \
         WHERE a.payment_id = $1 ORDER BY inv.invoice_date, inv.invoice_number"
    )
});

static SELECT_INVOICE_FACTS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT inv.id, inv.invoice_number, inv.vendor_id, inv.currency, inv.status, \
         inv.total_amount - {INVOICE_PAID} AS outstanding \
         FROM vendor_invoices inv WHERE inv.id = ANY($1)"
    )
});

#[derive(sqlx::FromRow)]
struct PaymentRow {
    id: Uuid,
    payment_number: String,
    payment_date: NaiveDate,
    method: String,
    reference_no: Option<String>,
    currency: String,
    exchange_rate: Decimal,
    amount: Decimal,
    allocated_amount: Decimal,
    amount_vnd: Decimal,
    notes: Option<String>,
    status: String,
    revision: i32,
    submitted_at: Option<DateTime<Utc>>,
    approved_at: Option<DateTime<Utc>>,
    rejected_at: Option<DateTime<Utc>>,
    reject_reason: Option<String>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    vendor_id: Uuid,
    vendor_code: String,
    vendor_name: String,
    vendor_is_active: bool,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    submitted_by_id: Option<Uuid>,
    submitted_by_username: Option<String>,
    submitted_by_email: Option<String>,
    approved_by_id: Option<Uuid>,
    approved_by_username: Option<String>,
    approved_by_email: Option<String>,
    rejected_by_id: Option<Uuid>,
    rejected_by_username: Option<String>,
    rejected_by_email: Option<String>,
    cancelled_by_id: Option<Uuid>,
    cancelled_by_username: Option<String>,
    cancelled_by_email: Option<String>,
}

impl TryFrom<PaymentRow> for VendorPaymentRecord {
    type Error = DomainError;
    fn try_from(r: PaymentRow) -> Result<Self, Self::Error> {
        Ok(VendorPaymentRecord {
            id: r.id,
            payment_number: r.payment_number,
            vendor: VendorRef {
                id: r.vendor_id,
                code: r.vendor_code,
                name: r.vendor_name,
                is_active: r.vendor_is_active,
            },
            payment_date: r.payment_date,
            method: PaymentMethod::from_str(&r.method)?,
            reference_no: r.reference_no,
            currency: Currency::from_str(&r.currency)?,
            exchange_rate: r.exchange_rate,
            amount: r.amount,
            allocated_amount: r.allocated_amount,
            amount_vnd: r.amount_vnd,
            notes: r.notes,
            status: PaymentStatus::from_str(&r.status)?,
            revision: r.revision,
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
            submitted_by: user_ref(
                r.submitted_by_id,
                r.submitted_by_username,
                r.submitted_by_email,
            ),
            submitted_at: r.submitted_at,
            approved_by: user_ref(
                r.approved_by_id,
                r.approved_by_username,
                r.approved_by_email,
            ),
            approved_at: r.approved_at,
            rejected_by: user_ref(
                r.rejected_by_id,
                r.rejected_by_username,
                r.rejected_by_email,
            ),
            rejected_at: r.rejected_at,
            reject_reason: r.reject_reason,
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
struct AllocationRow {
    id: Uuid,
    amount: Decimal,
    invoice_id: Uuid,
    invoice_number: String,
    number: String,
    invoice_date: NaiveDate,
    due_date: Option<NaiveDate>,
    invoice_total: Decimal,
    invoice_outstanding: Decimal,
}

impl From<AllocationRow> for PaymentAllocation {
    fn from(r: AllocationRow) -> Self {
        PaymentAllocation {
            id: r.id,
            invoice: PaymentInvoiceRef {
                id: r.invoice_id,
                invoice_number: r.invoice_number,
                number: r.number,
                invoice_date: r.invoice_date,
                due_date: r.due_date,
            },
            amount: r.amount,
            invoice_total: r.invoice_total,
            invoice_outstanding: r.invoice_outstanding,
        }
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &VendorPaymentFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &["p.payment_number", "p.reference_no", "v.code", "v.name"],
            q,
        );
    }
    if let Some(status) = f.status {
        cond.next(qb).push("p.status = ").push_bind(status.as_str());
    }
    if let Some(vendor_id) = f.vendor_id {
        cond.next(qb).push("p.vendor_id = ").push_bind(vendor_id);
    }
    if let Some(method) = f.method {
        cond.next(qb).push("p.method = ").push_bind(method.as_str());
    }
    match f.has_unallocated {
        Some(true) => {
            cond.next(qb)
                .push("(p.status <> 'CANCELLED' AND p.allocated_amount < p.amount)");
        }
        Some(false) => {
            cond.next(qb).push("p.allocated_amount = p.amount");
        }
        None => {}
    }
    if let Some(from) = f.date_from {
        cond.next(qb).push("p.payment_date >= ").push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb).push("p.payment_date <= ").push_bind(to);
    }
}

fn payment_order_by(f: &VendorPaymentFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            VendorPaymentSort::PaymentNumber => ("p.payment_number", ""),
            VendorPaymentSort::PaymentDate => ("p.payment_date", ""),
            VendorPaymentSort::Amount => ("p.amount", ""),
            VendorPaymentSort::AmountVnd => ("p.amount_vnd", ""),
            VendorPaymentSort::Status => (
                "CASE p.status WHEN 'DRAFT' THEN 0 WHEN 'PENDING_APPROVAL' THEN 1 \
                 WHEN 'POSTED' THEN 2 ELSE 3 END",
                "",
            ),
            VendorPaymentSort::VendorCode => ("v.code", ""),
            VendorPaymentSort::CreatedAt => ("p.created_at", ""),
            VendorPaymentSort::UpdatedAt => ("p.updated_at", ""),
        },
        "p.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<VendorPaymentDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_PAYMENT);
    qb.push(" WHERE p.id = ").push_bind(id);
    let row: Option<PaymentRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let allocations: Vec<AllocationRow> = sqlx::query_as(SELECT_ALLOCATIONS.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let events = fetch_events(conn, DocumentType::VendorPayment, id).await?;
    Ok(Some(VendorPaymentDetail {
        payment: row.try_into()?,
        allocations: allocations.into_iter().map(Into::into).collect(),
        events,
    }))
}

async fn commit_detail(
    mut tx: Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<PaymentWrite<VendorPaymentDetail>, RepoError> {
    let detail = fetch_detail(&mut tx, id)
        .await?
        .ok_or(RepoError::NotFound)?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(PaymentWrite::Done(detail))
}

#[derive(sqlx::FromRow)]
struct LockedRow {
    status: String,
    revision: i32,
    vendor_id: Uuid,
    currency: String,
    amount: Decimal,
    allocated_amount: Decimal,
    created_by: Uuid,
    submitted_by: Option<Uuid>,
}

struct Locked {
    vendor_id: Uuid,
    currency: Currency,
    amount: Decimal,
    allocated_amount: Decimal,
    created_by: Uuid,
    submitted_by: Option<Uuid>,
}

async fn lock_payment<T>(
    conn: &mut PgConnection,
    id: Uuid,
    expected: PaymentStatus,
    revision: Option<i32>,
) -> Result<Result<Locked, PaymentWrite<T>>, RepoError> {
    let row: Option<LockedRow> = sqlx::query_as(
        "SELECT status, revision, vendor_id, currency, amount, allocated_amount, created_by, \
         submitted_by FROM vendor_payments WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let Some(r) = row else {
        return Ok(Err(PaymentWrite::NotFound));
    };
    let status = PaymentStatus::from_str(&r.status)?;
    if status != expected {
        return Ok(Err(PaymentWrite::WrongStatus(status)));
    }
    if revision.is_some_and(|seen| seen != r.revision) {
        return Ok(Err(PaymentWrite::Stale));
    }
    Ok(Ok(Locked {
        vendor_id: r.vendor_id,
        currency: Currency::from_str(&r.currency)?,
        amount: r.amount,
        allocated_amount: r.allocated_amount,
        created_by: r.created_by,
        submitted_by: r.submitted_by,
    }))
}

#[derive(sqlx::FromRow)]
struct InvoiceFacts {
    id: Uuid,
    invoice_number: String,
    vendor_id: Uuid,
    currency: String,
    status: String,
    outstanding: Decimal,
}

async fn lock_and_check(
    conn: &mut PgConnection,
    vendor_id: Uuid,
    currency: Currency,
    lines: &[(i32, NewAllocation)],
) -> Result<Vec<(i32, AllocationRejection)>, RepoError> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = lines.iter().map(|(_, a)| a.invoice_id).collect();
    sqlx::query("SELECT id FROM vendor_invoices WHERE id = ANY($1) ORDER BY id FOR UPDATE")
        .bind(&ids)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let facts: Vec<InvoiceFacts> = sqlx::query_as(SELECT_INVOICE_FACTS.as_str())
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let facts: HashMap<Uuid, InvoiceFacts> = facts.into_iter().map(|f| (f.id, f)).collect();
    let mut seen = Vec::with_capacity(lines.len());
    let mut rejected = Vec::new();
    for (no, line) in lines {
        let Some(f) = facts.get(&line.invoice_id) else {
            rejected.push((*no, AllocationRejection::InvoiceNotFound));
            continue;
        };
        let duplicate = seen.contains(&line.invoice_id);
        seen.push(line.invoice_id);
        if let Some(r) = rejection(f, vendor_id, currency, line.amount, duplicate)? {
            rejected.push((*no, r));
        }
    }
    Ok(rejected)
}

fn rejection(
    f: &InvoiceFacts,
    vendor_id: Uuid,
    currency: Currency,
    amount: Decimal,
    duplicate: bool,
) -> Result<Option<AllocationRejection>, DomainError> {
    let invoice_number = f.invoice_number.clone();
    if duplicate {
        return Ok(Some(AllocationRejection::Duplicate { invoice_number }));
    }
    if f.vendor_id != vendor_id {
        return Ok(Some(AllocationRejection::OtherVendor { invoice_number }));
    }
    let status = InvoiceStatus::from_str(&f.status)?;
    if status != InvoiceStatus::Posted {
        return Ok(Some(AllocationRejection::NotPosted {
            invoice_number,
            status,
        }));
    }
    let invoice_currency = Currency::from_str(&f.currency)?;
    if invoice_currency != currency {
        return Ok(Some(AllocationRejection::CurrencyMismatch {
            invoice_number,
            currency: invoice_currency,
        }));
    }
    if amount > f.outstanding {
        return Ok(Some(AllocationRejection::OverOutstanding {
            invoice_number,
            outstanding: f.outstanding.max(Decimal::ZERO).normalize(),
        }));
    }
    Ok(None)
}

fn numbered(allocations: Vec<NewAllocation>) -> Vec<(i32, NewAllocation)> {
    (1..).zip(allocations).collect()
}

async fn saved_allocations(
    conn: &mut PgConnection,
    payment_id: Uuid,
) -> Result<Vec<(i32, NewAllocation)>, RepoError> {
    let rows: Vec<(Uuid, Decimal)> = sqlx::query_as(
        "SELECT invoice_id, amount FROM vendor_payment_allocations WHERE payment_id = $1 \
         ORDER BY invoice_id",
    )
    .bind(payment_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(|(invoice_id, amount)| (0, NewAllocation { invoice_id, amount }))
        .collect())
}

fn exceeds<T>(lines: &[(i32, NewAllocation)], available: Decimal) -> Option<PaymentWrite<T>> {
    let requested: Decimal = lines.iter().map(|(_, a)| a.amount).sum();
    (requested > available).then(|| PaymentWrite::AllocationsExceedAmount {
        requested: requested.normalize(),
        available: available.normalize(),
    })
}

async fn insert_allocations(
    conn: &mut PgConnection,
    payment_id: Uuid,
    lines: &[(i32, NewAllocation)],
) -> Result<(), RepoError> {
    if lines.is_empty() {
        return Ok(());
    }
    let ids: Vec<Uuid> = lines.iter().map(|(_, a)| a.invoice_id).collect();
    let amounts: Vec<Decimal> = lines.iter().map(|(_, a)| a.amount).collect();
    sqlx::query(
        "INSERT INTO vendor_payment_allocations (payment_id, invoice_id, amount) \
         SELECT $1, t.invoice_id, t.amount \
         FROM UNNEST($2::UUID[], $3::NUMERIC[]) AS t (invoice_id, amount) \
         ON CONFLICT (payment_id, invoice_id) \
         DO UPDATE SET amount = vendor_payment_allocations.amount + EXCLUDED.amount",
    )
    .bind(payment_id)
    .bind(&ids)
    .bind(&amounts)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

fn change<T>(value: &Option<Option<T>>) -> (bool, Option<&T>) {
    match value {
        None => (false, None),
        Some(v) => (true, v.as_ref()),
    }
}

impl VendorPaymentRepo for PgVendorPaymentRepo {
    async fn list(
        &self,
        filter: &VendorPaymentFilter,
        page: PageRequest,
    ) -> Result<Paged<VendorPaymentRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM vendor_payments p JOIN vendors v ON v.id = p.vendor_id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_PAYMENT);
        push_filters(&mut rows, filter);
        rows.push(payment_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<PaymentRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(VendorPaymentRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<VendorPaymentDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn for_invoice(
        &self,
        invoice_id: Uuid,
    ) -> Result<Option<Vec<InvoicePayment>>, RepoError> {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM vendor_invoices WHERE id = $1)")
                .bind(invoice_id)
                .fetch_one(&self.pool)
                .await
                .map_err(map_sqlx_error)?;
        if !exists {
            return Ok(None);
        }
        type Row = (Uuid, String, NaiveDate, String, String, Decimal);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT p.id, p.payment_number, p.payment_date, p.method, p.status, a.amount \
             FROM vendor_payment_allocations a JOIN vendor_payments p ON p.id = a.payment_id \
             WHERE a.invoice_id = $1 ORDER BY p.payment_date DESC, p.payment_number DESC",
        )
        .bind(invoice_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        rows.into_iter()
            .map(
                |(payment_id, payment_number, payment_date, method, status, amount)| {
                    Ok(InvoicePayment {
                        payment_id,
                        payment_number,
                        payment_date,
                        method: PaymentMethod::from_str(&method)?,
                        status: PaymentStatus::from_str(&status)?,
                        amount,
                    })
                },
            )
            .collect::<Result<_, DomainError>>()
            .map(Some)
            .map_err(RepoError::from)
    }

    async fn create(
        &self,
        payment: NewVendorPayment,
        actor: &str,
    ) -> Result<PaymentWrite<VendorPaymentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let vendor: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM vendors WHERE id = $1 FOR SHARE")
                .bind(payment.vendor_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if vendor.is_none() {
            return Ok(PaymentWrite::VendorNotFound);
        }
        let lines = numbered(payment.allocations);
        if let Some(outcome) = exceeds(&lines, payment.amount) {
            return Ok(outcome);
        }
        let rejected = lock_and_check(&mut tx, payment.vendor_id, payment.currency, &lines).await?;
        if !rejected.is_empty() {
            return Ok(PaymentWrite::AllocationsRejected(rejected));
        }
        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO vendor_payments (payment_number, vendor_id, payment_date, method, \
             reference_no, currency, exchange_rate, amount, notes, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id",
        )
        .bind(&number)
        .bind(payment.vendor_id)
        .bind(payment.payment_date)
        .bind(payment.method.as_str())
        .bind(payment.reference_no.as_deref())
        .bind(payment.currency.as_str())
        .bind(payment.exchange_rate)
        .bind(payment.amount)
        .bind(payment.notes.as_deref())
        .bind(payment.created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        insert_allocations(&mut tx, id, &lines).await?;
        commit_detail(tx, id).await
    }

    async fn update(
        &self,
        id: Uuid,
        revision: i32,
        patch: VendorPaymentPatch,
        actor: &str,
    ) -> Result<PaymentWrite<VendorPaymentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_payment(&mut tx, id, PaymentStatus::Draft, Some(revision)).await? {
            Ok(locked) => locked,
            Err(outcome) => return Ok(outcome),
        };
        let currency = patch.currency.unwrap_or(locked.currency);
        if currency != locked.currency && !locked.allocated_amount.is_zero() {
            return Ok(PaymentWrite::CurrencyLocked);
        }
        let rate = match (patch.exchange_rate, currency) {
            (Some(rate), _) => Some(rate),
            (None, Currency::Vnd) if patch.currency.is_some() => Some(Decimal::ONE),
            (None, Currency::Usd) if locked.currency == Currency::Vnd => {
                return Ok(PaymentWrite::ExchangeRateRequired);
            }
            _ => None,
        };
        if patch.amount.is_some_and(|a| a < locked.allocated_amount) {
            return Ok(PaymentWrite::AmountBelowAllocated {
                allocated: locked.allocated_amount.normalize(),
            });
        }
        let (reference_set, reference) = change(&patch.reference_no);
        let (notes_set, notes) = change(&patch.notes);
        sqlx::query(
            "UPDATE vendor_payments SET \
             payment_date = COALESCE($2, payment_date), method = COALESCE($3, method), \
             reference_no = CASE WHEN $4 THEN $5 ELSE reference_no END, \
             currency = $6, exchange_rate = COALESCE($7, exchange_rate), \
             amount = COALESCE($8, amount), \
             notes = CASE WHEN $9 THEN $10 ELSE notes END \
             WHERE id = $1",
        )
        .bind(id)
        .bind(patch.payment_date)
        .bind(patch.method.map(PaymentMethod::as_str))
        .bind(reference_set)
        .bind(reference.map(String::as_str))
        .bind(currency.as_str())
        .bind(rate)
        .bind(patch.amount)
        .bind(notes_set)
        .bind(notes.map(String::as_str))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        commit_detail(tx, id).await
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<PaymentWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(outcome) = lock_payment(&mut tx, id, PaymentStatus::Draft, None).await? {
            return Ok(outcome);
        }
        for sql in [
            "DELETE FROM vendor_payment_allocations WHERE payment_id = $1",
            "DELETE FROM vendor_payments WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PaymentWrite::Done(()))
    }

    async fn replace_allocations(
        &self,
        id: Uuid,
        revision: i32,
        allocations: Vec<NewAllocation>,
        actor: &str,
    ) -> Result<PaymentWrite<VendorPaymentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_payment(&mut tx, id, PaymentStatus::Draft, Some(revision)).await? {
            Ok(locked) => locked,
            Err(outcome) => return Ok(outcome),
        };
        let lines = numbered(allocations);
        if let Some(outcome) = exceeds(&lines, locked.amount) {
            return Ok(outcome);
        }
        let rejected = lock_and_check(&mut tx, locked.vendor_id, locked.currency, &lines).await?;
        if !rejected.is_empty() {
            return Ok(PaymentWrite::AllocationsRejected(rejected));
        }
        sqlx::query("DELETE FROM vendor_payment_allocations WHERE payment_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        insert_allocations(&mut tx, id, &lines).await?;
        commit_detail(tx, id).await
    }

    async fn add_allocations(
        &self,
        id: Uuid,
        revision: i32,
        allocations: Vec<NewAllocation>,
        actor: &str,
    ) -> Result<PaymentWrite<VendorPaymentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_payment(&mut tx, id, PaymentStatus::Posted, Some(revision)).await? {
            Ok(locked) => locked,
            Err(outcome) => return Ok(outcome),
        };
        let lines = numbered(allocations);
        if let Some(outcome) = exceeds(&lines, locked.amount - locked.allocated_amount) {
            return Ok(outcome);
        }
        let rejected = lock_and_check(&mut tx, locked.vendor_id, locked.currency, &lines).await?;
        if !rejected.is_empty() {
            return Ok(PaymentWrite::AllocationsRejected(rejected));
        }
        insert_allocations(&mut tx, id, &lines).await?;
        commit_detail(tx, id).await
    }

    async fn submit(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> Result<PaymentWrite<VendorPaymentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_payment(&mut tx, id, PaymentStatus::Draft, Some(revision)).await? {
            Ok(locked) => locked,
            Err(outcome) => return Ok(outcome),
        };
        let lines = saved_allocations(&mut tx, id).await?;
        let rejected = lock_and_check(&mut tx, locked.vendor_id, locked.currency, &lines).await?;
        if !rejected.is_empty() {
            return Ok(PaymentWrite::AllocationsRejected(rejected));
        }
        sqlx::query(
            "UPDATE vendor_payments SET status = 'PENDING_APPROVAL', submitted_by = $2, \
             submitted_at = now() WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::VendorPayment,
            id,
            DocumentAction::Submit,
            None,
            user_id,
        )
        .await?;
        notification::enqueue(
            &mut tx,
            &CreateNotificationJob::new(
                NotificationType::VendorPaymentPendingApproval,
                NotificationEntity::VendorPayment,
                id,
                Some(user_id),
            ),
        )
        .await?;
        commit_detail(tx, id).await
    }

    async fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> Result<PaymentWrite<VendorPaymentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_payment(&mut tx, id, PaymentStatus::PendingApproval, Some(revision))
            .await?
        {
            Ok(locked) => locked,
            Err(outcome) => return Ok(outcome),
        };
        if locked.created_by == user_id || locked.submitted_by == Some(user_id) {
            return Ok(PaymentWrite::SelfApproval);
        }
        let lines = saved_allocations(&mut tx, id).await?;
        let rejected = lock_and_check(&mut tx, locked.vendor_id, locked.currency, &lines).await?;
        if !rejected.is_empty() {
            return Ok(PaymentWrite::AllocationsRejected(rejected));
        }
        sqlx::query(
            "UPDATE vendor_payments SET status = 'POSTED', approved_by = $2, approved_at = now() \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::VendorPayment,
            id,
            DocumentAction::Approve,
            None,
            user_id,
        )
        .await?;
        notification::enqueue_recall(&mut tx, NotificationEntity::VendorPayment, id).await?;
        commit_detail(tx, id).await
    }

    async fn reject(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<PaymentWrite<VendorPaymentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(outcome) =
            lock_payment(&mut tx, id, PaymentStatus::PendingApproval, None).await?
        {
            return Ok(outcome);
        }
        sqlx::query(
            "UPDATE vendor_payments SET status = 'DRAFT', rejected_by = $2, rejected_at = now(), \
             reject_reason = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::VendorPayment,
            id,
            DocumentAction::Reject,
            Some(&reason),
            user_id,
        )
        .await?;
        commit_detail(tx, id).await
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<PaymentWrite<VendorPaymentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(outcome) = lock_payment(&mut tx, id, PaymentStatus::Posted, None).await? {
            return Ok(outcome);
        }
        sqlx::query(
            "UPDATE vendor_payments SET status = 'CANCELLED', cancelled_by = $2, \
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
            DocumentType::VendorPayment,
            id,
            DocumentAction::Cancel,
            Some(&reason),
            user_id,
        )
        .await?;
        notification::enqueue_recall(&mut tx, NotificationEntity::VendorPayment, id).await?;
        commit_detail(tx, id).await
    }
}
