//! Tra cứu điều chỉnh giá vốn lô (ghi bởi hoá đơn NCC).

use chrono::NaiveDate;
use uuid::Uuid;

use crate::{
    entities::lot_cost::{LotCostAdjustmentDetail, LotCostAdjustmentRecord},
    pagination::{PageRequest, Paged},
    repositories::RepoError,
};

/// Ngày theo `adjusted_at`, giờ Việt Nam, cả 2 đầu.
#[derive(Debug, Clone, Default)]
pub struct LotCostFilter {
    pub lot_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub invoice_id: Option<Uuid>,
    pub vendor_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
}

pub trait LotCostRepo: Send + Sync {
    /// Mới nhất trước.
    fn list(
        &self,
        filter: &LotCostFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<LotCostAdjustmentRecord>, RepoError>> + Send;

    /// Kèm các chứng từ đã lấy hàng ra khỏi lô trước lần điều chỉnh.
    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<LotCostAdjustmentDetail>, RepoError>> + Send;
}
