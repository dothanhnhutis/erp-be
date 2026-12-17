use std::str::FromStr;

use domain::{
    entities::{
        currency::Currency,
        payable::{
            DueDigest, DueGroup, PayableAmounts, PayableInvoice, VendorPayable, due_soon_until,
        },
        vendor::VendorRef,
    },
    errors::DomainError,
    pagination::{PageRequest, Paged, SortKey, SortOrder},
    repositories::{
        RepoError,
        payable::{PayableInvoiceFilter, PayableInvoiceSort, PayableRepo},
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
    WITH debts AS ( \
        SELECT inv.vendor_id, inv.currency, $1::DATE - inv.due_date AS late, \
               inv.due_date IS NULL AS undated, \
               inv.total_amount - COALESCE((SELECT sum(a.amount) \
                   FROM vendor_payment_allocations a \
                   JOIN vendor_payments p ON p.id = a.payment_id \
                   WHERE a.invoice_id = inv.id AND p.status = 'POSTED' \
                     AND p.payment_date <= $1), 0) AS open_amount \
        FROM vendor_invoices inv WHERE inv.status = 'POSTED' AND inv.invoice_date <= $1 \
    ), \
    advances AS ( \
        SELECT p.vendor_id, p.currency, \
               p.amount - COALESCE((SELECT sum(a.amount) \
                   FROM vendor_payment_allocations a \
                   JOIN vendor_invoices inv ON inv.id = a.invoice_id \
                   WHERE a.payment_id = p.id AND inv.invoice_date <= $1), 0) AS open_amount \
        FROM vendor_payments p WHERE p.status = 'POSTED' AND p.payment_date <= $1 \
    ), \
    parts AS ( \
        SELECT vendor_id, currency, late, undated, open_amount AS debt, 0::NUMERIC AS advance \
        FROM debts WHERE open_amount <> 0 \
        UNION ALL \
        SELECT vendor_id, currency, NULL, FALSE, 0, open_amount \
        FROM advances WHERE open_amount <> 0 \
    ) \
    SELECT v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name, \
           v.is_active AS vendor_is_active, x.currency, sum(x.debt) AS outstanding, \
           COALESCE(sum(x.debt) FILTER (WHERE x.late <= 0), 0) AS not_due, \
           COALESCE(sum(x.debt) FILTER (WHERE x.late BETWEEN 1 AND 30), 0) AS overdue_1_30, \
           COALESCE(sum(x.debt) FILTER (WHERE x.late BETWEEN 31 AND 60), 0) AS overdue_31_60, \
           COALESCE(sum(x.debt) FILTER (WHERE x.late BETWEEN 61 AND 90), 0) AS overdue_61_90, \
           COALESCE(sum(x.debt) FILTER (WHERE x.late > 90), 0) AS overdue_over_90, \
           COALESCE(sum(x.debt) FILTER (WHERE x.undated), 0) AS no_due_date, \
           sum(x.advance) AS advance \
    FROM parts x JOIN vendors v ON v.id = x.vendor_id \
    WHERE $2::TEXT IS NULL OR v.code ILIKE $2 ESCAPE '\\' OR v.name ILIKE $2 ESCAPE '\\' \
    GROUP BY v.id, v.code, v.name, v.is_active, x.currency \
    ORDER BY v.code, x.currency DESC";

#[derive(sqlx::FromRow)]
struct SummaryRow {
    vendor_id: Uuid,
    vendor_code: String,
    vendor_name: String,
    vendor_is_active: bool,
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

impl TryFrom<SummaryRow> for VendorPayable {
    type Error = DomainError;
    fn try_from(r: SummaryRow) -> Result<Self, Self::Error> {
        Ok(VendorPayable {
            vendor: VendorRef {
                id: r.vendor_id,
                code: r.vendor_code,
                name: r.vendor_name,
                is_active: r.vendor_is_active,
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

const INVOICE_COLUMNS: &str = "SELECT inv.id, inv.invoice_number, inv.series, inv.number, \
     inv.invoice_date, inv.due_date, inv.currency, inv.exchange_rate, inv.total_amount, \
     pm.paid AS paid_amount, v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name, \
     v.is_active AS vendor_is_active";

#[derive(sqlx::FromRow)]
struct InvoiceRow {
    id: Uuid,
    invoice_number: String,
    series: Option<String>,
    number: String,
    invoice_date: NaiveDate,
    due_date: Option<NaiveDate>,
    currency: String,
    exchange_rate: Decimal,
    total_amount: Decimal,
    paid_amount: Decimal,
    vendor_id: Uuid,
    vendor_code: String,
    vendor_name: String,
    vendor_is_active: bool,
}

impl InvoiceRow {
    fn into_invoice(self, as_of: NaiveDate) -> Result<PayableInvoice, DomainError> {
        Ok(PayableInvoice {
            id: self.id,
            invoice_number: self.invoice_number,
            series: self.series,
            number: self.number,
            vendor: VendorRef {
                id: self.vendor_id,
                code: self.vendor_code,
                name: self.vendor_name,
                is_active: self.vendor_is_active,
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

fn push_source(qb: &mut QueryBuilder<Postgres>, f: &PayableInvoiceFilter) {
    qb.push(
        " FROM vendor_invoices inv JOIN vendors v ON v.id = inv.vendor_id \
         CROSS JOIN LATERAL (SELECT COALESCE(sum(a.amount), 0) AS paid \
             FROM vendor_payment_allocations a JOIN vendor_payments p ON p.id = a.payment_id \
             WHERE a.invoice_id = inv.id AND p.status = 'POSTED' AND p.payment_date <= ",
    )
    .push_bind(f.as_of)
    .push(
        ") pm WHERE inv.status = 'POSTED' AND inv.total_amount > pm.paid \
         AND inv.invoice_date <= ",
    )
    .push_bind(f.as_of);
    if let Some(vendor_id) = f.vendor_id {
        qb.push(" AND inv.vendor_id = ").push_bind(vendor_id);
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
                "v.code",
                "v.name",
            ],
            q,
        );
    }
}

async fn open_invoices(
    pool: &PgPool,
    f: &PayableInvoiceFilter,
    page: PageRequest,
) -> Result<Paged<PayableInvoice>, RepoError> {
    let mut total = QueryBuilder::<Postgres>::new("SELECT count(*)");
    push_source(&mut total, f);
    let total: i64 = total
        .build_query_scalar()
        .fetch_one(pool)
        .await
        .map_err(map_sqlx_error)?;
    let mut rows = QueryBuilder::<Postgres>::new(INVOICE_COLUMNS);
    push_source(&mut rows, f);
    rows.push(order_by(
        &f.sort,
        |sort| match sort {
            PayableInvoiceSort::InvoiceNumber => ("inv.invoice_number", ""),
            PayableInvoiceSort::InvoiceDate => ("inv.invoice_date", ""),
            PayableInvoiceSort::DueDate => ("inv.due_date", " NULLS LAST"),
            PayableInvoiceSort::VendorCode => ("v.code", ""),
            PayableInvoiceSort::OutstandingAmount => ("(inv.total_amount - pm.paid)", ""),
        },
        "inv.id",
    ))
    .push(" LIMIT ")
    .push_bind(page.limit())
    .push(" OFFSET ")
    .push_bind(page.offset());
    let items: Vec<InvoiceRow> = rows
        .build_query_as()
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Paged {
        items: items
            .into_iter()
            .map(|r| r.into_invoice(f.as_of))
            .collect::<Result<_, _>>()?,
        total: count(total),
    })
}

async fn due_group(
    pool: &PgPool,
    filter: &PayableInvoiceFilter,
    limit: u32,
) -> Result<DueGroup, RepoError> {
    let page = PageRequest {
        page: 1,
        page_size: limit,
    };
    let listed = open_invoices(pool, filter, page).await?;
    let mut totals =
        QueryBuilder::<Postgres>::new("SELECT inv.currency, sum(inv.total_amount - pm.paid)");
    push_source(&mut totals, filter);
    totals.push(" GROUP BY inv.currency ORDER BY inv.currency DESC");
    let totals: Vec<(String, Decimal)> = totals
        .build_query_as()
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_error)?;
    Ok(DueGroup {
        count: listed.total,
        totals: totals
            .into_iter()
            .map(|(currency, sum)| Ok((Currency::from_str(&currency)?, sum)))
            .collect::<Result<_, DomainError>>()?,
        invoices: listed.items,
    })
}

pub async fn due_digest(
    pool: &PgPool,
    today: NaiveDate,
    per_group: u32,
) -> Result<Option<DueDigest>, RepoError> {
    let overdue = PayableInvoiceFilter {
        as_of: today,
        q: None,
        vendor_id: None,
        currency: None,
        overdue: Some(true),
        due_to: None,
        sort: vec![SortKey::new(PayableInvoiceSort::DueDate, SortOrder::Asc)],
    };
    let due_soon = PayableInvoiceFilter {
        overdue: Some(false),
        due_to: Some(due_soon_until(today)),
        ..overdue.clone()
    };
    let digest = DueDigest {
        date: today,
        overdue: due_group(pool, &overdue, per_group).await?,
        due_soon: due_group(pool, &due_soon, per_group).await?,
    };
    Ok((!digest.is_empty()).then_some(digest))
}

#[derive(Clone)]
pub struct PgPayableRepo {
    pool: PgPool,
}

impl PgPayableRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl PayableRepo for PgPayableRepo {
    async fn summary(
        &self,
        as_of: NaiveDate,
        q: Option<&str>,
    ) -> Result<Vec<VendorPayable>, RepoError> {
        let rows: Vec<SummaryRow> = sqlx::query_as(SUMMARY)
            .bind(as_of)
            .bind(q.map(contains_pattern))
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        rows.into_iter()
            .map(VendorPayable::try_from)
            .collect::<Result<_, _>>()
            .map_err(RepoError::from)
    }

    async fn invoices(
        &self,
        filter: &PayableInvoiceFilter,
        page: PageRequest,
    ) -> Result<Paged<PayableInvoice>, RepoError> {
        open_invoices(&self.pool, filter, page).await
    }
}
