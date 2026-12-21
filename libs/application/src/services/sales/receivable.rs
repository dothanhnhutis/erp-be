use chrono::{Datelike, NaiveDate};
use domain::{
    entities::receivable::receivable_totals,
    permissions::CustomerReceiptView,
    repositories::receivable::{ReceivableRepo, StatementQuery},
};
use shared::config::CompanyConfig;
use uuid::Uuid;

use super::{
    customer::CUSTOMER_NOT_FOUND,
    export::{receivable_invoice_columns, receivable_summary_sheets, statement_sheets},
};
use crate::{
    authz::Granted,
    dto::{
        customer_receipt::{
            CustomerStatementQuery, CustomerStatementResponse, ReceivableInvoiceQuery,
            ReceivableInvoiceResponse, ReceivableSummaryQuery, ReceivableSummaryResponse,
        },
        pagination::{Page, normalize_search},
        vendor_payment::PayableTotalResponse,
    },
    errors::AppError,
    excel::{Export, ExportFile, check_row_limit, export_list},
    services::stock::today_vn,
};

pub const STATEMENT_RANGE_INVALID: &str = "Từ ngày phải trước hoặc bằng đến ngày";

pub struct ReceivableService<R: ReceivableRepo> {
    repo: R,
    company: CompanyConfig,
}

fn statement_period(
    query: &CustomerStatementQuery,
    today: NaiveDate,
) -> Result<(NaiveDate, NaiveDate), AppError> {
    let to = query.to.unwrap_or(today);
    let from = query.from.unwrap_or_else(|| {
        let base = query.to.unwrap_or(today);
        base.with_day(1).unwrap_or(base)
    });
    if from > to {
        return Err(AppError::Validation(STATEMENT_RANGE_INVALID.into()));
    }
    Ok((from, to))
}

impl<R: ReceivableRepo> ReceivableService<R> {
    pub fn new(repo: R, company: CompanyConfig) -> Self {
        Self { repo, company }
    }

    pub async fn summary(
        &self,
        _granted: Granted<CustomerReceiptView>,
        query: ReceivableSummaryQuery,
    ) -> Result<ReceivableSummaryResponse, AppError> {
        let as_of = query.as_of.unwrap_or_else(today_vn);
        let q = normalize_search(query.q);
        let rows = self
            .repo
            .summary(as_of, q.as_deref(), query.customer_id)
            .await?;
        let totals = receivable_totals(&rows)
            .into_iter()
            .map(|(currency, amounts)| PayableTotalResponse {
                currency,
                amounts: amounts.into(),
            })
            .collect();
        Ok(ReceivableSummaryResponse {
            as_of,
            items: rows.into_iter().map(Into::into).collect(),
            totals,
        })
    }

    pub async fn invoices(
        &self,
        _granted: Granted<CustomerReceiptView>,
        query: ReceivableInvoiceQuery,
    ) -> Result<Page<ReceivableInvoiceResponse>, AppError> {
        let (filter, page) = query.into_filter(today_vn());
        let paged = self.repo.invoices(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn export_summary(
        &self,
        granted: Granted<CustomerReceiptView>,
        query: ReceivableSummaryQuery,
    ) -> Result<ExportFile, AppError> {
        let export = Export::begin("cong-no-khach-hang").await?;
        let summary = self.summary(granted, query).await?;
        check_row_limit(summary.items.len() as u64)?;
        export.finish(receivable_summary_sheets(summary)).await
    }

    pub async fn export_invoices(
        &self,
        _granted: Granted<CustomerReceiptView>,
        query: ReceivableInvoiceQuery,
    ) -> Result<ExportFile, AppError> {
        let (filter, _) = query.into_filter(today_vn());
        export_list(
            "hoa-don-ban-con-no",
            "Hoá đơn còn nợ",
            receivable_invoice_columns(),
            |page| self.repo.invoices(&filter, page),
        )
        .await
    }

    pub async fn statement(
        &self,
        _granted: Granted<CustomerReceiptView>,
        customer_id: Uuid,
        query: CustomerStatementQuery,
    ) -> Result<CustomerStatementResponse, AppError> {
        let (from, to) = statement_period(&query, today_vn())?;
        let statement = self
            .repo
            .statement(StatementQuery {
                customer_id,
                from,
                to,
                currency: query.currency,
            })
            .await?
            .ok_or_else(|| AppError::NotFound(CUSTOMER_NOT_FOUND.into()))?;
        Ok(CustomerStatementResponse::new(
            (&self.company).into(),
            statement,
        ))
    }

    pub async fn export_statement(
        &self,
        granted: Granted<CustomerReceiptView>,
        customer_id: Uuid,
        query: CustomerStatementQuery,
    ) -> Result<ExportFile, AppError> {
        let export = Export::begin("doi-chieu-cong-no").await?;
        let statement = self.statement(granted, customer_id, query).await?;
        check_row_limit(statement.entries.len() as u64)?;
        export.finish(statement_sheets(statement)).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::NaiveDate;
    use domain::{
        entities::{
            currency::Currency,
            customer::CustomerRef,
            payable::PayableAmounts,
            receivable::{
                CustomerReceivable, CustomerStatement, ReceivableInvoice, StatementCustomer,
                StatementDocKind, StatementPeriod, StatementSource,
            },
            vendor_payment::PaymentMethod,
        },
        pagination::{PageRequest, Paged, SortKey, SortOrder},
        repositories::{
            RepoError,
            receivable::{ReceivableInvoiceFilter, ReceivableInvoiceSort},
        },
    };
    use rust_decimal::Decimal;
    use serde_json::json;

    use super::*;
    use crate::authz::Actor;

    type Asked = (NaiveDate, Option<String>, Option<Uuid>);

    #[derive(Default)]
    struct FakeReceivables {
        rows: Vec<CustomerReceivable>,
        asked: Mutex<Vec<Asked>>,
        filters: Mutex<Vec<ReceivableInvoiceFilter>>,
        statements: Mutex<Vec<StatementQuery>>,
    }

    impl ReceivableRepo for FakeReceivables {
        async fn summary(
            &self,
            as_of: NaiveDate,
            q: Option<&str>,
            customer_id: Option<Uuid>,
        ) -> Result<Vec<CustomerReceivable>, RepoError> {
            self.asked
                .lock()
                .unwrap()
                .push((as_of, q.map(str::to_owned), customer_id));
            Ok(self.rows.clone())
        }

        async fn invoices(
            &self,
            filter: &ReceivableInvoiceFilter,
            _: PageRequest,
        ) -> Result<Paged<ReceivableInvoice>, RepoError> {
            self.filters.lock().unwrap().push(filter.clone());
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }

        async fn statement(
            &self,
            query: StatementQuery,
        ) -> Result<Option<CustomerStatement>, RepoError> {
            self.statements.lock().unwrap().push(query);
            if query.customer_id.is_nil() {
                return Ok(None);
            }
            Ok(Some(CustomerStatement::build(
                StatementCustomer {
                    id: query.customer_id,
                    code: "K1".into(),
                    name: "Khách 1".into(),
                    address: Some("Q1".into()),
                    tax_code: None,
                    phone: None,
                    contact_name: None,
                },
                StatementPeriod {
                    currency: Currency::Vnd,
                    currencies: vec![Currency::Vnd],
                    from: query.from,
                    to: query.to,
                },
                Decimal::from(100),
                vec![StatementSource {
                    date: query.from,
                    doc_kind: StatementDocKind::Receipt,
                    doc_id: Uuid::nil(),
                    doc_number: "RC2612-0001".into(),
                    series: None,
                    number: None,
                    reference_no: None,
                    method: Some(PaymentMethod::Cash),
                    original_number: None,
                    amount: Decimal::from(250),
                }],
            )))
        }
    }

    fn grant() -> Granted<CustomerReceiptView> {
        Actor::System.require().unwrap()
    }

    fn row(currency: Currency, outstanding: i64, advance: i64) -> CustomerReceivable {
        CustomerReceivable {
            customer: CustomerRef {
                id: Uuid::nil(),
                code: "K1".into(),
                name: "Khách 1".into(),
                is_active: true,
            },
            currency,
            amounts: PayableAmounts {
                outstanding: Decimal::from(outstanding),
                overdue_1_30: Decimal::from(outstanding),
                advance: Decimal::from(advance),
                ..PayableAmounts::default()
            },
        }
    }

    fn day(m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, m, d).unwrap()
    }

    fn service(repo: FakeReceivables) -> ReceivableService<FakeReceivables> {
        ReceivableService::new(
            repo,
            CompanyConfig {
                name: "Công ty A".into(),
                ..CompanyConfig::default()
            },
        )
    }

    #[tokio::test]
    async fn summary_defaults_to_today_and_keeps_currencies_apart() {
        let svc = service(FakeReceivables {
            rows: vec![
                row(Currency::Vnd, 1000, 300),
                row(Currency::Usd, 50, 0),
                row(Currency::Vnd, 200, 0),
            ],
            ..Default::default()
        });
        let customer = Uuid::now_v7();
        let res = svc
            .summary(
                grant(),
                serde_json::from_value(json!({"q": "  khach ", "customer_id": customer})).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.as_of, today_vn());
        assert_eq!(
            *svc.repo.asked.lock().unwrap(),
            [(today_vn(), Some("khach".to_owned()), Some(customer))]
        );
        let body = serde_json::to_value(&res).unwrap();
        assert_eq!(body["items"][0]["net"], "700");
        assert_eq!(body["items"][0]["customer"]["code"], "K1");
        assert_eq!(body["totals"][0]["currency"], "VND");
        assert_eq!(body["totals"][0]["net"], "900");
        assert_eq!(body["totals"][1]["currency"], "USD");
    }

    #[tokio::test]
    async fn invoice_filter_uses_given_date_or_today() {
        let svc = service(FakeReceivables::default());
        for body in [
            json!({}),
            json!({"as_of": "2026-11-30", "kind": "OPENING", "sort": "outstanding_amount"}),
        ] {
            svc.invoices(grant(), serde_json::from_value(body).unwrap())
                .await
                .unwrap();
        }
        let filters = svc.repo.filters.lock().unwrap();
        assert_eq!(filters[0].as_of, today_vn());
        assert_eq!(
            filters[0].sort,
            [
                SortKey::new(ReceivableInvoiceSort::DueDate, SortOrder::Asc),
                SortKey::new(ReceivableInvoiceSort::InvoiceDate, SortOrder::Asc),
            ]
        );
        assert_eq!(filters[1].as_of, day(11, 30));
        assert_eq!(
            filters[1].kind,
            Some(domain::entities::customer_receipt::CustomerInvoiceKind::Opening)
        );
    }

    #[test]
    fn statement_period_defaults_to_this_month() {
        let today = day(12, 21);
        let q = |v| serde_json::from_value::<CustomerStatementQuery>(v).unwrap();
        assert_eq!(
            statement_period(&q(json!({})), today).unwrap(),
            (day(12, 1), today)
        );
        assert_eq!(
            statement_period(&q(json!({"to": "2026-11-15"})), today).unwrap(),
            (day(11, 1), day(11, 15))
        );
        assert_eq!(
            statement_period(&q(json!({"from": "2026-10-02", "to": "2026-10-02"})), today).unwrap(),
            (day(10, 2), day(10, 2))
        );
        let err = statement_period(&q(json!({"from": "2026-12-02", "to": "2026-12-01"})), today)
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == STATEMENT_RANGE_INVALID));
    }

    #[tokio::test]
    async fn statement_carries_company_and_rejects_unknown_customer() {
        let svc = service(FakeReceivables::default());
        let id = Uuid::now_v7();
        let query = || {
            serde_json::from_value::<CustomerStatementQuery>(
                json!({"from": "2026-12-01", "to": "2026-12-31", "currency": "VND"}),
            )
            .unwrap()
        };
        let res = svc.statement(grant(), id, query()).await.unwrap();
        let body = serde_json::to_value(&res).unwrap();
        assert_eq!(body["company"]["name"], "Công ty A");
        assert_eq!(body["company"]["tax_code"], "");
        assert_eq!(body["customer"]["address"], "Q1");
        assert_eq!(body["opening_balance"], "100");
        assert_eq!(body["entries"][0]["doc_kind"], "RECEIPT");
        assert_eq!(body["entries"][0]["description"], "Thu tiền (tiền mặt)");
        assert_eq!(body["entries"][0]["credit"], "250");
        assert_eq!(body["closing_balance"], "-150");
        assert_eq!(
            svc.repo.statements.lock().unwrap()[0].currency,
            Some(Currency::Vnd)
        );
        let err = svc
            .statement(grant(), Uuid::nil(), query())
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == CUSTOMER_NOT_FOUND));
        let file = svc.export_statement(grant(), id, query()).await.unwrap();
        assert!(file.file_name.starts_with("doi-chieu-cong-no_"));
        assert!(!file.bytes.is_empty());
    }
}
