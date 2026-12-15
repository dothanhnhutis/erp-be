use chrono::NaiveDate;
use uuid::Uuid;

use crate::{
    entities::lot_cost::{LotCostAdjustmentDetail, LotCostAdjustmentRecord},
    pagination::{PageRequest, Paged},
    repositories::RepoError,
};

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
    fn list(
        &self,
        filter: &LotCostFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<LotCostAdjustmentRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<LotCostAdjustmentDetail>, RepoError>> + Send;
}
