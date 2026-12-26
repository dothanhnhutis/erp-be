use std::{collections::HashMap, str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        currency::Currency,
        customer::CustomerRef,
        customer_invoice::{CustomerInvoiceKind, CustomerInvoiceStatus},
        customer_receipt::{
            CustomerReceiptDetail, CustomerReceiptRecord, ReceiptAllocation, ReceiptInvoiceRef,
        },
        document_event::{DocumentAction, DocumentType},
        notification::{NotificationEntity, NotificationType},
        purchase_order::UserRef,
        vendor_payment::{PaymentMethod, PaymentStatus},
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        customer_receipt::{
            CustomerReceiptFilter, CustomerReceiptPatch, CustomerReceiptRepo, CustomerReceiptSort,
            NewCustomerReceipt, ReceiptAllocationRejection, ReceiptWrite,
        },
        vendor_payment::NewAllocation,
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

const DOC_TYPE: &str = "RC";

pub(crate) const INVOICE_RECEIVED: &str = "COALESCE((SELECT sum(xs.amount) \
     FROM customer_settlements xs \
     LEFT JOIN customer_receipts xr ON xr.id = xs.receipt_id \
     LEFT JOIN customer_invoices xn ON xn.id = xs.credit_note_id \
     WHERE xs.invoice_id = inv.id AND COALESCE(xr.status, xn.status) = 'POSTED'), 0)";

#[derive(Clone)]
pub struct PgCustomerReceiptRepo {
    pool: PgPool,
}

impl PgCustomerReceiptRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const SELECT_RECEIPT: &str = "SELECT p.id, p.receipt_number, p.receipt_date, p.method, \
     p.reference_no, p.currency, p.exchange_rate, p.amount, p.allocated_amount, p.amount_vnd, \
     p.notes, p.status, p.revision, p.submitted_at, p.approved_at, p.rejected_at, \
     p.reject_reason, p.cancelled_at, p.cancel_reason, p.created_at, p.updated_at, \
     c.id AS customer_id, c.code AS customer_code, c.name AS customer_name, \
     c.is_active AS customer_is_active, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     su.id AS submitted_by_id, su.username AS submitted_by_username, \
     su.email AS submitted_by_email, \
     au.id AS approved_by_id, au.username AS approved_by_username, au.email AS approved_by_email, \
     ru.id AS rejected_by_id, ru.username AS rejected_by_username, ru.email AS rejected_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email \
     FROM customer_receipts p \
     JOIN customers c ON c.id = p.customer_id \
     JOIN users cu ON cu.id = p.created_by \
     LEFT JOIN users su ON su.id = p.submitted_by \
     LEFT JOIN users au ON au.id = p.approved_by \
     LEFT JOIN users ru ON ru.id = p.rejected_by \
     LEFT JOIN users xu ON xu.id = p.cancelled_by";

static SELECT_ALLOCATIONS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT a.id, a.amount, inv.id AS invoice_id, inv.invoice_number, inv.kind, \
         inv.series, inv.number, inv.invoice_date, inv.due_date, \
         inv.total_amount AS invoice_total, \
         inv.total_amount - {INVOICE_RECEIVED} AS invoice_outstanding \
         FROM customer_settlements a JOIN customer_invoices inv ON inv.id = a.invoice_id \
         WHERE a.receipt_id = $1 ORDER BY inv.invoice_date, inv.invoice_number"
    )
});

static SELECT_INVOICE_FACTS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT inv.id, inv.invoice_number, inv.kind, inv.customer_id, inv.currency, \
         inv.status, inv.total_amount - {INVOICE_RECEIVED} AS outstanding \
         FROM customer_invoices inv WHERE inv.id = ANY($1)"
    )
});

#[derive(sqlx::FromRow)]
struct ReceiptRow {
    id: Uuid,
    receipt_number: String,
    receipt_date: NaiveDate,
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
    customer_id: Uuid,
    customer_code: String,
    customer_name: String,
    customer_is_active: bool,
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

impl TryFrom<ReceiptRow> for CustomerReceiptRecord {
    type Error = DomainError;
    fn try_from(r: ReceiptRow) -> Result<Self, Self::Error> {
        Ok(CustomerReceiptRecord {
            id: r.id,
            receipt_number: r.receipt_number,
            customer: CustomerRef {
                id: r.customer_id,
                code: r.customer_code,
                name: r.customer_name,
                is_active: r.customer_is_active,
            },
            receipt_date: r.receipt_date,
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
    kind: String,
    series: Option<String>,
    number: Option<String>,
    invoice_date: NaiveDate,
    due_date: Option<NaiveDate>,
    invoice_total: Decimal,
    invoice_outstanding: Decimal,
}

impl TryFrom<AllocationRow> for ReceiptAllocation {
    type Error = DomainError;
    fn try_from(r: AllocationRow) -> Result<Self, Self::Error> {
        Ok(ReceiptAllocation {
            id: r.id,
            invoice: ReceiptInvoiceRef {
                id: r.invoice_id,
                invoice_number: r.invoice_number,
                kind: CustomerInvoiceKind::from_str(&r.kind)?,
                series: r.series,
                number: r.number,
                invoice_date: r.invoice_date,
                due_date: r.due_date,
            },
            amount: r.amount,
            invoice_total: r.invoice_total,
            invoice_outstanding: r.invoice_outstanding,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &CustomerReceiptFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &["p.receipt_number", "p.reference_no", "c.code", "c.name"],
            q,
        );
    }
    if let Some(status) = f.status {
        cond.next(qb).push("p.status = ").push_bind(status.as_str());
    }
    if let Some(customer_id) = f.customer_id {
        cond.next(qb)
            .push("p.customer_id = ")
            .push_bind(customer_id);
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
        cond.next(qb).push("p.receipt_date >= ").push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb).push("p.receipt_date <= ").push_bind(to);
    }
}

fn receipt_order_by(f: &CustomerReceiptFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            CustomerReceiptSort::ReceiptNumber => ("p.receipt_number", ""),
            CustomerReceiptSort::ReceiptDate => ("p.receipt_date", ""),
            CustomerReceiptSort::Amount => ("p.amount", ""),
            CustomerReceiptSort::AmountVnd => ("p.amount_vnd", ""),
            CustomerReceiptSort::Status => (
                "CASE p.status WHEN 'DRAFT' THEN 0 WHEN 'PENDING_APPROVAL' THEN 1 \
                 WHEN 'POSTED' THEN 2 ELSE 3 END",
                "",
            ),
            CustomerReceiptSort::CustomerCode => ("c.code", ""),
            CustomerReceiptSort::CreatedAt => ("p.created_at", ""),
            CustomerReceiptSort::UpdatedAt => ("p.updated_at", ""),
        },
        "p.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<CustomerReceiptDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_RECEIPT);
    qb.push(" WHERE p.id = ").push_bind(id);
    let row: Option<ReceiptRow> = qb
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
    let events = fetch_events(conn, DocumentType::CustomerReceipt, id).await?;
    Ok(Some(CustomerReceiptDetail {
        receipt: row.try_into()?,
        allocations: allocations
            .into_iter()
            .map(ReceiptAllocation::try_from)
            .collect::<Result<_, _>>()?,
        events,
    }))
}

async fn commit_detail(
    mut tx: Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<ReceiptWrite<CustomerReceiptDetail>, RepoError> {
    let detail = fetch_detail(&mut tx, id)
        .await?
        .ok_or(RepoError::NotFound)?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(ReceiptWrite::Done(detail))
}

#[derive(sqlx::FromRow)]
struct LockedRow {
    status: String,
    revision: i32,
    customer_id: Uuid,
    currency: String,
    amount: Decimal,
    allocated_amount: Decimal,
    created_by: Uuid,
    submitted_by: Option<Uuid>,
}

struct Locked {
    customer_id: Uuid,
    currency: Currency,
    amount: Decimal,
    allocated_amount: Decimal,
    created_by: Uuid,
    submitted_by: Option<Uuid>,
}

async fn lock_receipt<T>(
    conn: &mut PgConnection,
    id: Uuid,
    expected: PaymentStatus,
    revision: Option<i32>,
) -> Result<Result<Locked, ReceiptWrite<T>>, RepoError> {
    let row: Option<LockedRow> = sqlx::query_as(
        "SELECT status, revision, customer_id, currency, amount, allocated_amount, created_by, \
         submitted_by FROM customer_receipts WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let Some(r) = row else {
        return Ok(Err(ReceiptWrite::NotFound));
    };
    let status = PaymentStatus::from_str(&r.status)?;
    if status != expected {
        return Ok(Err(ReceiptWrite::WrongStatus(status)));
    }
    if revision.is_some_and(|seen| seen != r.revision) {
        return Ok(Err(ReceiptWrite::Stale));
    }
    Ok(Ok(Locked {
        customer_id: r.customer_id,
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
    kind: String,
    customer_id: Uuid,
    currency: String,
    status: String,
    outstanding: Decimal,
}

async fn lock_and_check(
    conn: &mut PgConnection,
    customer_id: Uuid,
    currency: Currency,
    lines: &[(i32, NewAllocation)],
) -> Result<Vec<(i32, ReceiptAllocationRejection)>, RepoError> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = lines.iter().map(|(_, a)| a.invoice_id).collect();
    sqlx::query("SELECT id FROM customer_invoices WHERE id = ANY($1) ORDER BY id FOR UPDATE")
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
            rejected.push((*no, ReceiptAllocationRejection::InvoiceNotFound));
            continue;
        };
        let duplicate = seen.contains(&line.invoice_id);
        seen.push(line.invoice_id);
        if let Some(r) = rejection(f, customer_id, currency, line.amount, duplicate)? {
            rejected.push((*no, r));
        }
    }
    Ok(rejected)
}

fn rejection(
    f: &InvoiceFacts,
    customer_id: Uuid,
    currency: Currency,
    amount: Decimal,
    duplicate: bool,
) -> Result<Option<ReceiptAllocationRejection>, DomainError> {
    let invoice_number = f.invoice_number.clone();
    if duplicate {
        return Ok(Some(ReceiptAllocationRejection::Duplicate {
            invoice_number,
        }));
    }
    if f.customer_id != customer_id {
        return Ok(Some(ReceiptAllocationRejection::OtherCustomer {
            invoice_number,
        }));
    }
    let kind = CustomerInvoiceKind::from_str(&f.kind)?;
    if !kind.is_debt() {
        return Ok(Some(ReceiptAllocationRejection::NotDebt {
            invoice_number,
            kind,
        }));
    }
    let status = CustomerInvoiceStatus::from_str(&f.status)?;
    if status != CustomerInvoiceStatus::Posted {
        return Ok(Some(ReceiptAllocationRejection::NotPosted {
            invoice_number,
            status,
        }));
    }
    let invoice_currency = Currency::from_str(&f.currency)?;
    if invoice_currency != currency {
        return Ok(Some(ReceiptAllocationRejection::CurrencyMismatch {
            invoice_number,
            currency: invoice_currency,
        }));
    }
    if amount > f.outstanding {
        return Ok(Some(ReceiptAllocationRejection::OverOutstanding {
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
    receipt_id: Uuid,
) -> Result<Vec<(i32, NewAllocation)>, RepoError> {
    let rows: Vec<(Uuid, Decimal)> = sqlx::query_as(
        "SELECT invoice_id, amount FROM customer_settlements WHERE receipt_id = $1 \
         ORDER BY invoice_id",
    )
    .bind(receipt_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(|(invoice_id, amount)| (0, NewAllocation { invoice_id, amount }))
        .collect())
}

fn exceeds<T>(lines: &[(i32, NewAllocation)], available: Decimal) -> Option<ReceiptWrite<T>> {
    let requested: Decimal = lines.iter().map(|(_, a)| a.amount).sum();
    (requested > available).then(|| ReceiptWrite::AllocationsExceedAmount {
        requested: requested.normalize(),
        available: available.normalize(),
    })
}

async fn insert_allocations(
    conn: &mut PgConnection,
    receipt_id: Uuid,
    lines: &[(i32, NewAllocation)],
) -> Result<(), RepoError> {
    if lines.is_empty() {
        return Ok(());
    }
    let ids: Vec<Uuid> = lines.iter().map(|(_, a)| a.invoice_id).collect();
    let amounts: Vec<Decimal> = lines.iter().map(|(_, a)| a.amount).collect();
    sqlx::query(
        "INSERT INTO customer_settlements (receipt_id, invoice_id, amount) \
         SELECT $1, t.invoice_id, t.amount \
         FROM UNNEST($2::UUID[], $3::NUMERIC[]) AS t (invoice_id, amount) \
         ON CONFLICT (receipt_id, invoice_id) \
         DO UPDATE SET amount = customer_settlements.amount + EXCLUDED.amount",
    )
    .bind(receipt_id)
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

impl CustomerReceiptRepo for PgCustomerReceiptRepo {
    async fn list(
        &self,
        filter: &CustomerReceiptFilter,
        page: PageRequest,
    ) -> Result<Paged<CustomerReceiptRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM customer_receipts p JOIN customers c ON c.id = p.customer_id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_RECEIPT);
        push_filters(&mut rows, filter);
        rows.push(receipt_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<ReceiptRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(CustomerReceiptRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<CustomerReceiptDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        receipt: NewCustomerReceipt,
        actor: &str,
    ) -> Result<ReceiptWrite<CustomerReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let customer: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM customers WHERE id = $1 FOR SHARE")
                .bind(receipt.customer_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if customer.is_none() {
            return Ok(ReceiptWrite::CustomerNotFound);
        }
        let lines = numbered(receipt.allocations);
        if let Some(outcome) = exceeds(&lines, receipt.amount) {
            return Ok(outcome);
        }
        let rejected =
            lock_and_check(&mut tx, receipt.customer_id, receipt.currency, &lines).await?;
        if !rejected.is_empty() {
            return Ok(ReceiptWrite::AllocationsRejected(rejected));
        }
        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO customer_receipts (receipt_number, customer_id, receipt_date, method, \
             reference_no, currency, exchange_rate, amount, notes, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id",
        )
        .bind(&number)
        .bind(receipt.customer_id)
        .bind(receipt.receipt_date)
        .bind(receipt.method.as_str())
        .bind(receipt.reference_no.as_deref())
        .bind(receipt.currency.as_str())
        .bind(receipt.exchange_rate)
        .bind(receipt.amount)
        .bind(receipt.notes.as_deref())
        .bind(receipt.created_by)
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
        patch: CustomerReceiptPatch,
        actor: &str,
    ) -> Result<ReceiptWrite<CustomerReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_receipt(&mut tx, id, PaymentStatus::Draft, Some(revision)).await? {
            Ok(locked) => locked,
            Err(outcome) => return Ok(outcome),
        };
        let currency = patch.currency.unwrap_or(locked.currency);
        if currency != locked.currency && !locked.allocated_amount.is_zero() {
            return Ok(ReceiptWrite::CurrencyLocked);
        }
        let rate = match (patch.exchange_rate, currency) {
            (Some(rate), _) => Some(rate),
            (None, Currency::Vnd) if patch.currency.is_some() => Some(Decimal::ONE),
            (None, Currency::Usd) if locked.currency == Currency::Vnd => {
                return Ok(ReceiptWrite::ExchangeRateRequired);
            }
            _ => None,
        };
        if patch.amount.is_some_and(|a| a < locked.allocated_amount) {
            return Ok(ReceiptWrite::AmountBelowAllocated {
                allocated: locked.allocated_amount.normalize(),
            });
        }
        let (reference_set, reference) = change(&patch.reference_no);
        let (notes_set, notes) = change(&patch.notes);
        sqlx::query(
            "UPDATE customer_receipts SET \
             receipt_date = COALESCE($2, receipt_date), method = COALESCE($3, method), \
             reference_no = CASE WHEN $4 THEN $5 ELSE reference_no END, \
             currency = $6, exchange_rate = COALESCE($7, exchange_rate), \
             amount = COALESCE($8, amount), \
             notes = CASE WHEN $9 THEN $10 ELSE notes END \
             WHERE id = $1",
        )
        .bind(id)
        .bind(patch.receipt_date)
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

    async fn delete(&self, id: Uuid, actor: &str) -> Result<ReceiptWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(outcome) = lock_receipt(&mut tx, id, PaymentStatus::Draft, None).await? {
            return Ok(outcome);
        }
        for sql in [
            "DELETE FROM customer_settlements WHERE receipt_id = $1",
            "DELETE FROM customer_receipts WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ReceiptWrite::Done(()))
    }

    async fn replace_allocations(
        &self,
        id: Uuid,
        revision: i32,
        allocations: Vec<NewAllocation>,
        actor: &str,
    ) -> Result<ReceiptWrite<CustomerReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_receipt(&mut tx, id, PaymentStatus::Draft, Some(revision)).await? {
            Ok(locked) => locked,
            Err(outcome) => return Ok(outcome),
        };
        let lines = numbered(allocations);
        if let Some(outcome) = exceeds(&lines, locked.amount) {
            return Ok(outcome);
        }
        let rejected = lock_and_check(&mut tx, locked.customer_id, locked.currency, &lines).await?;
        if !rejected.is_empty() {
            return Ok(ReceiptWrite::AllocationsRejected(rejected));
        }
        sqlx::query("DELETE FROM customer_settlements WHERE receipt_id = $1")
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
    ) -> Result<ReceiptWrite<CustomerReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_receipt(&mut tx, id, PaymentStatus::Posted, Some(revision)).await? {
            Ok(locked) => locked,
            Err(outcome) => return Ok(outcome),
        };
        let lines = numbered(allocations);
        if let Some(outcome) = exceeds(&lines, locked.amount - locked.allocated_amount) {
            return Ok(outcome);
        }
        let rejected = lock_and_check(&mut tx, locked.customer_id, locked.currency, &lines).await?;
        if !rejected.is_empty() {
            return Ok(ReceiptWrite::AllocationsRejected(rejected));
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
    ) -> Result<ReceiptWrite<CustomerReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_receipt(&mut tx, id, PaymentStatus::Draft, Some(revision)).await? {
            Ok(locked) => locked,
            Err(outcome) => return Ok(outcome),
        };
        let lines = saved_allocations(&mut tx, id).await?;
        let rejected = lock_and_check(&mut tx, locked.customer_id, locked.currency, &lines).await?;
        if !rejected.is_empty() {
            return Ok(ReceiptWrite::AllocationsRejected(rejected));
        }
        sqlx::query(
            "UPDATE customer_receipts SET status = 'PENDING_APPROVAL', submitted_by = $2, \
             submitted_at = now() WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::CustomerReceipt,
            id,
            DocumentAction::Submit,
            None,
            user_id,
        )
        .await?;
        notification::enqueue(
            &mut tx,
            &CreateNotificationJob::new(
                NotificationType::CustomerReceiptPendingApproval,
                NotificationEntity::CustomerReceipt,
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
    ) -> Result<ReceiptWrite<CustomerReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_receipt(&mut tx, id, PaymentStatus::PendingApproval, Some(revision))
            .await?
        {
            Ok(locked) => locked,
            Err(outcome) => return Ok(outcome),
        };
        if locked.created_by == user_id || locked.submitted_by == Some(user_id) {
            return Ok(ReceiptWrite::SelfApproval);
        }
        let lines = saved_allocations(&mut tx, id).await?;
        let rejected = lock_and_check(&mut tx, locked.customer_id, locked.currency, &lines).await?;
        if !rejected.is_empty() {
            return Ok(ReceiptWrite::AllocationsRejected(rejected));
        }
        sqlx::query(
            "UPDATE customer_receipts SET status = 'POSTED', approved_by = $2, approved_at = now() \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::CustomerReceipt,
            id,
            DocumentAction::Approve,
            None,
            user_id,
        )
        .await?;
        notification::enqueue_recall(&mut tx, NotificationEntity::CustomerReceipt, id).await?;
        commit_detail(tx, id).await
    }

    async fn reject(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<ReceiptWrite<CustomerReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(outcome) =
            lock_receipt(&mut tx, id, PaymentStatus::PendingApproval, None).await?
        {
            return Ok(outcome);
        }
        sqlx::query(
            "UPDATE customer_receipts SET status = 'DRAFT', rejected_by = $2, rejected_at = now(), \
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
            DocumentType::CustomerReceipt,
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
    ) -> Result<ReceiptWrite<CustomerReceiptDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(outcome) = lock_receipt(&mut tx, id, PaymentStatus::Posted, None).await? {
            return Ok(outcome);
        }
        sqlx::query(
            "UPDATE customer_receipts SET status = 'CANCELLED', cancelled_by = $2, \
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
            DocumentType::CustomerReceipt,
            id,
            DocumentAction::Cancel,
            Some(&reason),
            user_id,
        )
        .await?;
        notification::enqueue_recall(&mut tx, NotificationEntity::CustomerReceipt, id).await?;
        commit_detail(tx, id).await
    }
}
