use domain::{
    entities::payable::totals_by_currency, permissions::VendorPaymentView,
    repositories::payable::PayableRepo,
};

use super::export::{payable_invoice_columns, payable_summary_sheets};
use crate::{
    authz::Granted,
    dto::{
        pagination::{Page, normalize_search},
        vendor_payment::{
            PayableInvoiceQuery, PayableInvoiceResponse, PayableSummaryQuery,
            PayableSummaryResponse, PayableTotalResponse,
        },
    },
    errors::AppError,
    excel::{Export, ExportFile, check_row_limit, export_list},
    services::stock::today_vn,
};

pub struct PayableService<R: PayableRepo> {
    repo: R,
}

impl<R: PayableRepo> PayableService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn summary(
        &self,
        _granted: Granted<VendorPaymentView>,
        query: PayableSummaryQuery,
    ) -> Result<PayableSummaryResponse, AppError> {
        let as_of = query.as_of.unwrap_or_else(today_vn);
        let q = normalize_search(query.q);
        let rows = self.repo.summary(as_of, q.as_deref()).await?;
        let totals = totals_by_currency(&rows)
            .into_iter()
            .map(|(currency, amounts)| PayableTotalResponse {
                currency,
                amounts: amounts.into(),
            })
            .collect();
        Ok(PayableSummaryResponse {
            as_of,
            items: rows.into_iter().map(Into::into).collect(),
            totals,
        })
    }

    pub async fn invoices(
        &self,
        _granted: Granted<VendorPaymentView>,
        query: PayableInvoiceQuery,
    ) -> Result<Page<PayableInvoiceResponse>, AppError> {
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
        granted: Granted<VendorPaymentView>,
        query: PayableSummaryQuery,
    ) -> Result<ExportFile, AppError> {
        let export = Export::begin("cong-no-ncc").await?;
        let summary = self.summary(granted, query).await?;
        check_row_limit(summary.items.len() as u64)?;
        export.finish(payable_summary_sheets(summary)).await
    }

    pub async fn export_invoices(
        &self,
        _granted: Granted<VendorPaymentView>,
        query: PayableInvoiceQuery,
    ) -> Result<ExportFile, AppError> {
        let (filter, _) = query.into_filter(today_vn());
        export_list(
            "hoa-don-con-no",
            "Hoá đơn còn nợ",
            payable_invoice_columns(),
            |page| self.repo.invoices(&filter, page),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::NaiveDate;
    use domain::{
        entities::{
            currency::Currency,
            payable::{PayableAmounts, PayableInvoice, VendorPayable},
            vendor::VendorRef,
        },
        pagination::{PageRequest, Paged, SortKey, SortOrder},
        repositories::{
            RepoError,
            payable::{PayableInvoiceFilter, PayableInvoiceSort},
        },
    };
    use rust_decimal::Decimal;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::authz::Actor;

    #[derive(Default)]
    struct FakePayables {
        rows: Vec<VendorPayable>,
        asked: Mutex<Vec<(NaiveDate, Option<String>)>>,
        filters: Mutex<Vec<PayableInvoiceFilter>>,
    }

    impl PayableRepo for FakePayables {
        async fn summary(
            &self,
            as_of: NaiveDate,
            q: Option<&str>,
        ) -> Result<Vec<VendorPayable>, RepoError> {
            self.asked
                .lock()
                .unwrap()
                .push((as_of, q.map(str::to_owned)));
            Ok(self.rows.clone())
        }

        async fn invoices(
            &self,
            filter: &PayableInvoiceFilter,
            _: PageRequest,
        ) -> Result<Paged<PayableInvoice>, RepoError> {
            self.filters.lock().unwrap().push(filter.clone());
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
    }

    fn grant() -> Granted<VendorPaymentView> {
        Actor::System.require().unwrap()
    }

    fn row(currency: Currency, outstanding: i64, advance: i64) -> VendorPayable {
        VendorPayable {
            vendor: VendorRef {
                id: Uuid::nil(),
                code: "V1".into(),
                name: "NCC 1".into(),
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

    #[tokio::test]
    async fn summary_defaults_to_today_and_keeps_currencies_apart() {
        let svc = PayableService::new(FakePayables {
            rows: vec![
                row(Currency::Vnd, 1000, 300),
                row(Currency::Usd, 50, 0),
                row(Currency::Vnd, 200, 0),
            ],
            ..Default::default()
        });
        let res = svc
            .summary(
                grant(),
                serde_json::from_value(json!({"q": "  ncc "})).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.as_of, today_vn());
        assert_eq!(
            *svc.repo.asked.lock().unwrap(),
            [(today_vn(), Some("ncc".to_owned()))]
        );
        let body = serde_json::to_value(&res).unwrap();
        assert_eq!(body["items"][0]["net"], "700");
        assert_eq!(body["items"][0]["vendor"]["code"], "V1");
        assert_eq!(body["totals"].as_array().unwrap().len(), 2);
        assert_eq!(body["totals"][0]["currency"], "VND");
        assert_eq!(body["totals"][0]["outstanding"], "1200");
        assert_eq!(body["totals"][0]["overdue_1_30"], "1200");
        assert_eq!(body["totals"][0]["net"], "900");
        assert_eq!(body["totals"][1]["currency"], "USD");
        assert_eq!(body["totals"][1]["net"], "50");
    }

    #[tokio::test]
    async fn invoice_filter_uses_given_date_or_today() {
        let svc = PayableService::new(FakePayables::default());
        let day = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        for body in [
            json!({}),
            json!({"as_of": "2026-11-30", "overdue": true, "sort": "outstanding_amount"}),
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
                SortKey::new(PayableInvoiceSort::DueDate, SortOrder::Asc),
                SortKey::new(PayableInvoiceSort::InvoiceDate, SortOrder::Asc),
            ]
        );
        assert_eq!(filters[1].as_of, day);
        assert_eq!(filters[1].overdue, Some(true));
        assert_eq!(
            filters[1].sort,
            [SortKey::new(
                PayableInvoiceSort::OutstandingAmount,
                SortOrder::Desc
            )]
        );
    }
}
