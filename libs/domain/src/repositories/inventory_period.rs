//! Khoá sổ kho theo tháng.
//!
//! - Khoá / mở lại lấy advisory lock EXCLUSIVE (trigger sổ kho lấy dạng SHARED): chứng từ đang
//!   ghi sổ xong trước khi chụp tồn; chứng từ ghi sau thấy kỳ đã khoá và bị từ chối
//!   ([`CHK_INVENTORY_MOVEMENTS_PERIOD_CLOSED`]).
//! - Luật khoá / mở lại xét lại dưới khoá bằng [`PeriodState`](crate::entities::inventory_period::PeriodState).

use uuid::Uuid;

use crate::{
    entities::inventory_period::{
        CloseBlocker, InventoryPeriodDetail, InventoryPeriodList, PeriodMonth, ReopenBlocker,
    },
    repositories::RepoError,
};

/// Trigger sổ kho: bút toán có ngày trong kỳ đã khoá.
pub const CHK_INVENTORY_MOVEMENTS_PERIOD_CLOSED: &str = "chk_inventory_movements_period_closed";

#[derive(Debug, Clone, PartialEq)]
pub enum CloseWrite {
    /// Đã khoá; chi tiết kèm phiếu nháp còn nằm trong kỳ (cảnh báo).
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

    /// Mọi tháng hợp lệ đều có chi tiết (kỳ chưa từng khoá: `record = None`).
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

    /// Xoá tồn cuối kỳ đã chụp, ghi lịch sử, xếp thông báo `INVENTORY_PERIOD_REOPENED`.
    fn reopen(
        &self,
        period: PeriodMonth,
        reason: &str,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<ReopenWrite, RepoError>> + Send;
}
