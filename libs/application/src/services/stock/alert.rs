//! Cảnh báo kho (quyền `STOCK_VIEW`): lô sắp / đã hết hạn, lô đến ngày kiểm lại, hàng dưới tồn
//! tối thiểu, số đếm cho huy hiệu. Ngưỡng mặc định lấy từ cấu hình.

use domain::{
    entities::stock_alert::AlertSettings, permissions::StockView,
    repositories::stock_alert::StockAlertRepo,
};
use shared::config::StockAlertConfig;

use crate::{
    authz::Granted,
    dto::{
        pagination::Page,
        stock_alert::{
            AlertSummaryResponse, ExpiringAlertQuery, ExpiringLotResponse, LowStockAlertQuery,
            LowStockItemResponse, RetestAlertQuery, RetestDueLotResponse,
        },
    },
    errors::AppError,
};

/// Ngưỡng từ cấu hình (đã kiểm 1–3650 ngày lúc đọc env).
pub fn alert_settings(config: &StockAlertConfig) -> AlertSettings {
    let days = |d: u32| i32::try_from(d).unwrap_or(i32::MAX);
    AlertSettings {
        expiry_warning_days: days(config.expiry_warning_days),
        retest_warning_days: days(config.retest_warning_days),
    }
}

pub struct StockAlertService<R: StockAlertRepo> {
    repo: R,
    settings: AlertSettings,
}

impl<R: StockAlertRepo> StockAlertService<R> {
    pub fn new(repo: R, settings: AlertSettings) -> Self {
        Self { repo, settings }
    }

    /// `GET /stock/alerts/expiring`
    pub async fn expiring(
        &self,
        _granted: Granted<StockView>,
        query: ExpiringAlertQuery,
    ) -> Result<Page<ExpiringLotResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let result = self.repo.expiring(&filter, self.settings, page).await?;
        Ok(Page::new(
            result.items.into_iter().map(Into::into).collect(),
            page,
            result.total,
        ))
    }

    /// `GET /stock/alerts/retest-due`
    pub async fn retest_due(
        &self,
        _granted: Granted<StockView>,
        query: RetestAlertQuery,
    ) -> Result<Page<RetestDueLotResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let result = self.repo.retest_due(&filter, self.settings, page).await?;
        Ok(Page::new(
            result.items.into_iter().map(Into::into).collect(),
            page,
            result.total,
        ))
    }

    /// `GET /stock/alerts/low-stock`
    pub async fn low_stock(
        &self,
        _granted: Granted<StockView>,
        query: LowStockAlertQuery,
    ) -> Result<Page<LowStockItemResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let result = self.repo.low_stock(&filter, page).await?;
        Ok(Page::new(
            result.items.into_iter().map(Into::into).collect(),
            page,
            result.total,
        ))
    }

    /// `GET /stock/alerts/summary`
    pub async fn summary(
        &self,
        _granted: Granted<StockView>,
    ) -> Result<AlertSummaryResponse, AppError> {
        let counts = self.repo.counts(self.settings).await?;
        Ok(AlertSummaryResponse::new(counts, self.settings))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::stock_alert::{AlertCounts, ExpiringLot, LowStockItem, RetestDueLot},
        pagination::{PageRequest, Paged},
        repositories::{
            RepoError,
            stock_alert::{ExpiringFilter, LowStockFilter, RetestFilter},
        },
    };

    use super::*;
    use crate::authz::Actor;

    #[derive(Default)]
    struct FakeAlerts {
        expiring: Mutex<Vec<(ExpiringFilter, AlertSettings, PageRequest)>>,
        retest: Mutex<Vec<(RetestFilter, AlertSettings)>>,
    }

    impl StockAlertRepo for FakeAlerts {
        async fn expiring(
            &self,
            filter: &ExpiringFilter,
            settings: AlertSettings,
            page: PageRequest,
        ) -> Result<Paged<ExpiringLot>, RepoError> {
            self.expiring
                .lock()
                .unwrap()
                .push((filter.clone(), settings, page));
            Ok(Paged {
                items: Vec::new(),
                total: 0,
            })
        }

        async fn retest_due(
            &self,
            filter: &RetestFilter,
            settings: AlertSettings,
            _: PageRequest,
        ) -> Result<Paged<RetestDueLot>, RepoError> {
            self.retest.lock().unwrap().push((filter.clone(), settings));
            Ok(Paged {
                items: Vec::new(),
                total: 0,
            })
        }

        async fn low_stock(
            &self,
            _: &LowStockFilter,
            _: PageRequest,
        ) -> Result<Paged<LowStockItem>, RepoError> {
            unreachable!()
        }

        async fn counts(&self, _: AlertSettings) -> Result<AlertCounts, RepoError> {
            Ok(AlertCounts {
                expired: 1,
                expiring: 2,
                retest_due: 3,
                low_stock: 4,
            })
        }
    }

    fn grant() -> Granted<StockView> {
        Actor::System.require().unwrap()
    }

    #[tokio::test]
    async fn queries_carry_filters_and_configured_defaults() {
        let settings = AlertSettings {
            expiry_warning_days: 120,
            retest_warning_days: 14,
        };
        let svc = StockAlertService::new(FakeAlerts::default(), settings);
        let query: ExpiringAlertQuery = serde_json::from_value(serde_json::json!({
            "within_days": 30, "status": "QUARANTINE", "expired": false, "page_size": 20
        }))
        .unwrap();
        svc.expiring(grant(), query).await.unwrap();
        let (filter, used, page) = svc.repo.expiring.lock().unwrap()[0].clone();
        assert_eq!(filter.within_days, Some(30));
        assert_eq!(filter.expired, Some(false));
        assert_eq!(
            filter.status,
            Some(domain::entities::stock::LotStatus::Quarantine)
        );
        assert_eq!(used, settings);
        assert_eq!((page.page, page.page_size), (1, 20));

        let query: RetestAlertQuery = serde_json::from_value(serde_json::json!({})).unwrap();
        svc.retest_due(grant(), query).await.unwrap();
        assert_eq!(svc.repo.retest.lock().unwrap()[0].1, settings);

        assert_eq!(
            svc.summary(grant()).await.unwrap(),
            AlertSummaryResponse {
                expired: 1,
                expiring: 2,
                retest_due: 3,
                low_stock: 4,
                expiry_warning_days: 120,
                retest_warning_days: 14,
            }
        );
    }
}
