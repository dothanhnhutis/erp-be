use uuid::Uuid;

use crate::{
    entities::{
        item::ItemType,
        stock::LotStatus,
        stock_alert::{AlertCounts, AlertSettings, ExpiringLot, LowStockItem, RetestDueLot},
    },
    pagination::{PageRequest, Paged},
    repositories::RepoError,
};

#[derive(Debug, Clone, Default)]
pub struct ExpiringFilter {
    pub within_days: Option<i32>,
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    pub item_id: Option<Uuid>,
    pub status: Option<LotStatus>,
    pub expired: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct RetestFilter {
    pub within_days: Option<i32>,
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    pub item_id: Option<Uuid>,
}

#[derive(Debug, Clone, Default)]
pub struct LowStockFilter {
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
}

pub trait StockAlertRepo: Send + Sync {
    fn expiring(
        &self,
        filter: &ExpiringFilter,
        settings: AlertSettings,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<ExpiringLot>, RepoError>> + Send;

    fn retest_due(
        &self,
        filter: &RetestFilter,
        settings: AlertSettings,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<RetestDueLot>, RepoError>> + Send;

    fn low_stock(
        &self,
        filter: &LowStockFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<LowStockItem>, RepoError>> + Send;

    fn counts(
        &self,
        settings: AlertSettings,
    ) -> impl Future<Output = Result<AlertCounts, RepoError>> + Send;
}
