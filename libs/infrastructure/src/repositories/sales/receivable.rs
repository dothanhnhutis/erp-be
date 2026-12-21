use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        currency::Currency,
        customer::CustomerRef,
        customer_invoice::CustomerInvoiceKind,
        payable::PayableAmounts,
        receivable::{
            CustomerReceivable, CustomerStatement, ReceivableInvoice, StatementCustomer,
            StatementDocKind, StatementPeriod, StatementSource,
        },
        vendor_payment::PaymentMethod,
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        receivable::{
            ReceivableInvoiceFilter, ReceivableInvoiceSort, ReceivableRepo, StatementQuery,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgPool, Postgres, QueryBuilder,
    types::{chrono::NaiveDate, uuid::Uuid},
};

use crate::{
    persistence::error::map_sqlx_error,
    postgres::query::{Where, contains_pattern, order_by, push_contains_any},
    repositories::catalog::count,
};

const SUMMARY: &str = "\
    WITH settled AS ( \
        SELECT s.invoice_id, s.amount, COALESCE(r.receipt_date, n.invoice_date) AS source_date \
        FROM customer_settlements s \
        LEFT JOIN customer_receipts r ON r.id = s.receipt_id \
        LEFT JOIN customer_invoices n ON n.id = s.credit_note_id \
        WHERE COALESCE(r.status, n.status) = 'POSTED' \
    ), \
    debts AS ( \
        SELECT inv.customer_id, inv.currency, $1::DATE - inv.due_date AS late, \
               inv.due_date IS NULL AS undated, \
               inv.total_amount - COALESCE((SELECT sum(x.amount) FROM settled x \
                   WHERE x.invoice_id = inv.id AND x.source_date <= $1), 0) AS open_amount \
        FROM customer_invoices inv \
        WHERE inv.kind IN ('INVOICE', 'OPENING') AND inv.status = 'POSTED' \
          AND inv.invoice_date <= $1 \
    ), \
    advances AS ( \
        SELECT r.customer_id, r.currency, \
               r.amount - COALESCE((SELECT sum(s.amount) FROM customer_settlements s \
                   JOIN customer_invoices inv ON inv.id = s.invoice_id \
                   WHERE s.receipt_id = r.id AND inv.invoice_date <= $1), 0) AS open_amount \
        FROM customer_receipts r WHERE r.status = 'POSTED' AND r.receipt_date <= $1 \
        UNION ALL \
        SELECT n.customer_id, n.currency, \
               n.total_amount - COALESCE((SELECT sum(s.amount) FROM customer_settlements s \
                   JOIN customer_invoices inv ON inv.id = s.invoice_id \
                   WHERE s.credit_note_id = n.id AND inv.invoice_date <= $1), 0) \
        FROM customer_invoices n \
        WHERE n.kind = 'CREDIT_NOTE' AND n.status = 'POSTED' AND n.invoice_date <= $1 \
    ), \
    parts AS ( \
        SELECT customer_id, currency, late, undated, open_amount AS debt, \
               0::NUMERIC AS advance \
        FROM debts WHERE open_amount <> 0 \
        UNION ALL \
        SELECT customer_id, currency, NULL, FALSE, 0, open_amount \
        FROM advances WHERE open_amount <> 0 \
    ) \
    SELECT c.id AS customer_id, c.code AS customer_code, c.name AS customer_name, \
           c.is_active AS customer_is_active, x.currency, sum(x.debt) AS outstanding, \
           COALESCE(sum(x.debt) FILTER (WHERE x.late <= 0), 0) AS not_due, \
           COALESCE(sum(x.debt) FILTER (WHERE x.late BETWEEN 1 AND 30), 0) AS overdue_1_30, \
           COALESCE(sum(x.debt) FILTER (WHERE x.late BETWEEN 31 AND 60), 0) AS overdue_31_60, \
           COALESCE(sum(x.debt) FILTER (WHERE x.late BETWEEN 61 AND 90), 0) AS overdue_61_90, \
           COALESCE(sum(x.debt) FILTER (WHERE x.late > 90), 0) AS overdue_over_90, \
           COALESCE(sum(x.debt) FILTER (WHERE x.undated), 0) AS no_due_date, \
           sum(x.advance) AS advance \
    FROM parts x JOIN customers c ON c.id = x.customer_id \
    WHERE ($2::TEXT IS NULL OR c.code ILIKE $2 ESCAPE '\\' OR c.name ILIKE $2 ESCAPE '\\') \
      AND ($3::UUID IS NULL OR c.id = $3) \
    GROUP BY c.id, c.code, c.name, c.is_active, x.currency \
    ORDER BY c.code, x.currency DESC";

#[derive(sqlx::FromRow)]
struct SummaryRow {
    customer_id: Uuid,
    customer_code: String,
    customer_name: String,
    customer_is_active: bool,
    currency: String,
    outstanding: Decimal,
    not_due: Decimal,
    overdue_1_30: Decimal,
    overdue_31_60: Decimal,
    overdue_61_90: Decimal,
    overdue_over_90: Decimal,
    no_due_date: Decimal,
    advance: Decimal,
}

impl TryFrom<SummaryRow> for CustomerReceivable {
    type Error = DomainError;
    fn try_from(r: SummaryRow) -> Result<Self, Self::Error> {
        Ok(CustomerReceivable {
            customer: CustomerRef {
                id: r.customer_id,
                code: r.customer_code,
                name: r.customer_name,
                is_active: r.customer_is_active,
            },
            currency: Currency::from_str(&r.currency)?,
            amounts: PayableAmounts {
                outstanding: r.outstanding,
                not_due: r.not_due,
                overdue_1_30: r.overdue_1_30,
                overdue_31_60: r.overdue_31_60,
                overdue_61_90: r.overdue_61_90,
                overdue_over_90: r.overdue_over_90,
                no_due_date: r.no_due_date,
                advance: r.advance,
            },
        })
    }
}

const INVOICE_COLUMNS: &str = "SELECT inv.id, inv.invoice_number, inv.kind, inv.series, \
     inv.number, inv.invoice_date, inv.due_date, inv.currency, inv.exchange_rate, \
     inv.total_amount, pm.paid AS paid_amount, c.id AS customer_id, c.code AS customer_code, \
     c.name AS customer_name, c.is_active AS customer_is_active";

#[derive(sqlx::FromRow)]
struct InvoiceRow {
    id: Uuid,
    invoice_number: String,
    kind: String,
    series: Option<String>,
    number: Option<String>,
    invoice_date: NaiveDate,
    due_date: Option<NaiveDate>,
    currency: String,
    exchange_rate: Decimal,
    total_amount: Decimal,
    paid_amount: Decimal,
    customer_id: Uuid,
    customer_code: String,
    customer_name: String,
    customer_is_active: bool,
}

impl InvoiceRow {
    fn into_invoice(self, as_of: NaiveDate) -> Result<ReceivableInvoice, DomainError> {
        Ok(ReceivableInvoice {
            id: self.id,
            invoice_number: self.invoice_number,
            kind: CustomerInvoiceKind::from_str(&self.kind)?,
            series: self.series,
            number: self.number,
            customer: CustomerRef {
                id: self.customer_id,
                code: self.customer_code,
                name: self.customer_name,
                is_active: self.customer_is_active,
            },
            invoice_date: self.invoice_date,
            due_date: self.due_date,
            currency: Currency::from_str(&self.currency)?,
            exchange_rate: self.exchange_rate,
            total_amount: self.total_amount,
            paid_amount: self.paid_amount,
            outstanding_amount: self.total_amount - self.paid_amount,
            days_overdue: self.due_date.map(|due| (as_of - due).num_days().max(0)),
        })
    }
}

fn push_source(qb: &mut QueryBuilder<Postgres>, f: &ReceivableInvoiceFilter) {
    qb.push(
        " FROM customer_invoices inv JOIN customers c ON c.id = inv.customer_id \
         CROSS JOIN LATERAL (SELECT COALESCE(sum(s.amount), 0) AS paid \
             FROM customer_settlements s \
             LEFT JOIN customer_receipts r ON r.id = s.receipt_id \
             LEFT JOIN customer_invoices n ON n.id = s.credit_note_id \
             WHERE s.invoice_id = inv.id AND COALESCE(r.status, n.status) = 'POSTED' \
               AND COALESCE(r.receipt_date, n.invoice_date) <= ",
    )
    .push_bind(f.as_of)
    .push(
        ") pm WHERE inv.kind IN ('INVOICE', 'OPENING') AND inv.status = 'POSTED' \
         AND inv.total_amount > pm.paid AND inv.invoice_date <= ",
    )
    .push_bind(f.as_of);
    if let Some(customer_id) = f.customer_id {
        qb.push(" AND inv.customer_id = ").push_bind(customer_id);
    }
    if let Some(kind) = f.kind {
        qb.push(" AND inv.kind = ").push_bind(kind.as_str());
    }
    if let Some(currency) = f.currency {
        qb.push(" AND inv.currency = ").push_bind(currency.as_str());
    }
    match f.overdue {
        Some(true) => {
            qb.push(" AND inv.due_date < ").push_bind(f.as_of);
        }
        Some(false) => {
            qb.push(" AND (inv.due_date IS NULL OR inv.due_date >= ")
                .push_bind(f.as_of)
                .push(")");
        }
        None => {}
    }
    if let Some(due_to) = f.due_to {
        qb.push(" AND inv.due_date <= ").push_bind(due_to);
    }
    if let Some(q) = &f.q {
        let mut cond = Where::default();
        cond.next(&mut QueryBuilder::<Postgres>::new(""));
        push_contains_any(
            &mut cond,
            qb,
            &[
                "inv.invoice_number",
                "inv.series",
                "inv.number",
                "c.code",
                "c.name",
            ],
            q,
        );
    }
}

const STATEMENT_DOCS: &str = "\
    WITH docs AS ( \
        SELECT inv.invoice_date AS doc_date, inv.kind AS doc_kind, inv.id AS doc_id, \
               inv.invoice_number AS doc_number, inv.series, inv.number, \
               NULL::TEXT AS reference_no, NULL::TEXT AS method, \
               o.invoice_number AS original_number, inv.total_amount AS amount \
        FROM customer_invoices inv \
        LEFT JOIN customer_invoices o ON o.id = inv.original_invoice_id \
        WHERE inv.customer_id = $1 AND inv.status = 'POSTED' AND inv.currency = $2 \
        UNION ALL \
        SELECT r.receipt_date, 'RECEIPT', r.id, r.receipt_number, NULL, NULL, \
               r.reference_no, r.method, NULL, r.amount \
        FROM customer_receipts r \
        WHERE r.customer_id = $1 AND r.status = 'POSTED' AND r.currency = $2 \
    ) ";

static STATEMENT_OPENING: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{STATEMENT_DOCS} SELECT COALESCE(sum(CASE WHEN doc_kind IN ('INVOICE', 'OPENING') \
         THEN amount ELSE -amount END), 0) FROM docs WHERE doc_date < $3"
    )
});

static STATEMENT_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{STATEMENT_DOCS} SELECT * FROM docs WHERE doc_date BETWEEN $3 AND $4 \
         ORDER BY doc_date, CASE doc_kind WHEN 'OPENING' THEN 0 WHEN 'INVOICE' THEN 1 \
         WHEN 'CREDIT_NOTE' THEN 2 ELSE 3 END, doc_number"
    )
});

#[derive(sqlx::FromRow)]
struct StatementCustomerRow {
    id: Uuid,
    code: String,
    name: String,
    address: Option<String>,
    tax_code: Option<String>,
    phone: Option<String>,
    contact_name: Option<String>,
}

#[derive(sqlx::FromRow)]
struct StatementRow {
    doc_date: NaiveDate,
    doc_kind: String,
    doc_id: Uuid,
    doc_number: String,
    series: Option<String>,
    number: Option<String>,
    reference_no: Option<String>,
    method: Option<String>,
    original_number: Option<String>,
    amount: Decimal,
}

impl TryFrom<StatementRow> for StatementSource {
    type Error = DomainError;
    fn try_from(r: StatementRow) -> Result<Self, Self::Error> {
        Ok(StatementSource {
            date: r.doc_date,
            doc_kind: StatementDocKind::from_str(&r.doc_kind)?,
            doc_id: r.doc_id,
            doc_number: r.doc_number,
            series: r.series,
            number: r.number,
            reference_no: r.reference_no,
            method: r
                .method
                .as_deref()
                .map(PaymentMethod::from_str)
                .transpose()?,
            original_number: r.original_number,
            amount: r.amount,
        })
    }
}

#[derive(Clone)]
pub struct PgReceivableRepo {
    pool: PgPool,
}

impl PgReceivableRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl ReceivableRepo for PgReceivableRepo {
    async fn summary(
        &self,
        as_of: NaiveDate,
        q: Option<&str>,
        customer_id: Option<Uuid>,
    ) -> Result<Vec<CustomerReceivable>, RepoError> {
        let rows: Vec<SummaryRow> = sqlx::query_as(SUMMARY)
            .bind(as_of)
            .bind(q.map(contains_pattern))
            .bind(customer_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        rows.into_iter()
            .map(CustomerReceivable::try_from)
            .collect::<Result<_, _>>()
            .map_err(RepoError::from)
    }

    async fn invoices(
        &self,
        filter: &ReceivableInvoiceFilter,
        page: PageRequest,
    ) -> Result<Paged<ReceivableInvoice>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*)");
        push_source(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let mut rows = QueryBuilder::<Postgres>::new(INVOICE_COLUMNS);
        push_source(&mut rows, filter);
        rows.push(order_by(
            &filter.sort,
            |sort| match sort {
                ReceivableInvoiceSort::InvoiceNumber => ("inv.invoice_number", ""),
                ReceivableInvoiceSort::InvoiceDate => ("inv.invoice_date", ""),
                ReceivableInvoiceSort::DueDate => ("inv.due_date", " NULLS LAST"),
                ReceivableInvoiceSort::CustomerCode => ("c.code", ""),
                ReceivableInvoiceSort::OutstandingAmount => ("(inv.total_amount - pm.paid)", ""),
            },
            "inv.id",
        ))
        .push(" LIMIT ")
        .push_bind(page.limit())
        .push(" OFFSET ")
        .push_bind(page.offset());
        let items: Vec<InvoiceRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(|r| r.into_invoice(filter.as_of))
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn statement(
        &self,
        query: StatementQuery,
    ) -> Result<Option<CustomerStatement>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        let customer: Option<StatementCustomerRow> = sqlx::query_as(
            "SELECT id, code, name, address, tax_code, phone, contact_name \
             FROM customers WHERE id = $1",
        )
        .bind(query.customer_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        let Some(customer) = customer else {
            return Ok(None);
        };
        let currencies: Vec<String> = sqlx::query_scalar(
            "SELECT currency FROM customer_invoices WHERE customer_id = $1 AND status = 'POSTED' \
             UNION \
             SELECT currency FROM customer_receipts WHERE customer_id = $1 AND status = 'POSTED' \
             ORDER BY 1 DESC",
        )
        .bind(query.customer_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        let currencies = currencies
            .iter()
            .map(|c| Currency::from_str(c))
            .collect::<Result<Vec<_>, _>>()?;
        let currency = query
            .currency
            .or_else(|| currencies.first().copied())
            .unwrap_or(Currency::Vnd);
        let opening: Decimal = sqlx::query_scalar(STATEMENT_OPENING.as_str())
            .bind(query.customer_id)
            .bind(currency.as_str())
            .bind(query.from)
            .fetch_one(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        let rows: Vec<StatementRow> = sqlx::query_as(STATEMENT_LINES.as_str())
            .bind(query.customer_id)
            .bind(currency.as_str())
            .bind(query.from)
            .bind(query.to)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        let sources = rows
            .into_iter()
            .map(StatementSource::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(CustomerStatement::build(
            StatementCustomer {
                id: customer.id,
                code: customer.code,
                name: customer.name,
                address: customer.address,
                tax_code: customer.tax_code,
                phone: customer.phone,
                contact_name: customer.contact_name,
            },
            StatementPeriod {
                currency,
                currencies,
                from: query.from,
                to: query.to,
            },
            opening,
            sources,
        )))
    }
}
