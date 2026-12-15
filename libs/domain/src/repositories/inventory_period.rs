use uuid::Uuid;

use crate::{
    entities::inventory_period::{
        CloseBlocker, InventoryPeriodDetail, InventoryPeriodList, PeriodMonth, ReopenBlocker,
    },
    repositories::RepoError,
};

pub const CHK_INVENTORY_MOVEMENTS_PERIOD_CLOSED: &str = "chk_inventory_movements_period_closed";

#[derive(Debug, Clone, PartialEq)]
pub enum CloseWrite {
    Done(Box<InventoryPeriodDetail>),
    Blocked(CloseBlocker),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ReopenWrite {
    Done(Box<InventoryPeriodDetail>),
    Blocked(ReopenBlocker),
}

pub trait InventoryPeriodRepo: Send + Sync {
    fn list(&self) -> impl Future<Output = Result<InventoryPeriodList, RepoError>> + Send;

    fn find(
        &self,
        period: PeriodMonth,
    ) -> impl Future<Output = Result<InventoryPeriodDetail, RepoError>> + Send;

    fn close(
        &self,
        period: PeriodMonth,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CloseWrite, RepoError>> + Send;

    fn reopen(
        &self,
        period: PeriodMonth,
        reason: &str,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<ReopenWrite, RepoError>> + Send;
}
