//! Truy vấn cảnh báo kho (chỉ đọc). Ngưỡng mặc định truyền vào từng lời gọi.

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

/// `within_days` vắng → ngưỡng của từng hàng (`items.expiry_warning_days`), không có thì mặc định.
#[derive(Debug, Clone, Default)]
pub struct ExpiringFilter {
    pub within_days: Option<i32>,
    /// Chỉ tính tồn ở kho này.
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    pub item_id: Option<Uuid>,
    pub status: Option<LotStatus>,
    /// `Some(true)` = chỉ lô đã hết hạn, `Some(false)` = chỉ lô chưa hết hạn.
    pub expired: Option<bool>,
}

/// `within_days` vắng → ngưỡng mặc định.
#[derive(Debug, Clone, Default)]
pub struct RetestFilter {
    pub within_days: Option<i32>,
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    pub item_id: Option<Uuid>,
}

#[derive(Debug, Clone, Default)]
pub struct LowStockFilter {
    /// Chỉ lọc phần tồn; PO đang về tính chung mọi kho.
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
}

pub trait StockAlertRepo: Send + Sync {
    /// Hạn sớm nhất trước.
    fn expiring(
        &self,
        filter: &ExpiringFilter,
        settings: AlertSettings,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<ExpiringLot>, RepoError>> + Send;

    /// Ngày kiểm lại sớm nhất trước.
    fn retest_due(
        &self,
        filter: &RetestFilter,
        settings: AlertSettings,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<RetestDueLot>, RepoError>> + Send;

    /// Theo mã hàng.
    fn low_stock(
        &self,
        filter: &LowStockFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<LowStockItem>, RepoError>> + Send;

    /// Số đếm mọi kho theo ngưỡng mặc định.
    fn counts(
        &self,
        settings: AlertSettings,
    ) -> impl Future<Output = Result<AlertCounts, RepoError>> + Send;
}
