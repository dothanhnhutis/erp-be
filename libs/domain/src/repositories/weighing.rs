use rust_decimal::Decimal;
use uuid::Uuid;

use crate::{
    entities::{
        production::ProductionOrderDetail,
        weighing::{WeighingOutcome, WeighingView},
    },
    repositories::{RepoError, production::OrderWrite, stock_issue::IssueWrite},
};

#[derive(Debug, Clone)]
pub struct NewWeighing {
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    pub material_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct AbortLine {
    pub issue_line_id: Uuid,
    pub return_qty: Decimal,
    pub storage_bin_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct AbortInput {
    pub user_id: Uuid,
    pub reason: String,
    pub lines: Vec<AbortLine>,
}

pub trait WeighingRepo: Send + Sync {
    fn find(
        &self,
        order_id: Uuid,
    ) -> impl Future<Output = Result<Option<WeighingView>, RepoError>> + Send;

    fn weigh(
        &self,
        order_id: Uuid,
        user_id: Uuid,
        weighing: NewWeighing,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<WeighingOutcome>, RepoError>> + Send;

    fn undo(
        &self,
        order_id: Uuid,
        line_id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<WeighingView>, RepoError>> + Send;

    fn close(
        &self,
        order_id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<WeighingView>, RepoError>> + Send;

    fn abort(
        &self,
        order_id: Uuid,
        input: AbortInput,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;
}
