use uuid::Uuid;

use crate::{
    entities::delivery::{ConfirmOutcome, DeliveryNote, DeliveryReceipt},
    repositories::RepoError,
};

pub trait DeliveryRepo: Send + Sync {
    fn note(
        &self,
        issue_id: Uuid,
    ) -> impl Future<Output = Result<Option<DeliveryNote>, RepoError>> + Send;

    fn by_token(
        &self,
        token: &str,
    ) -> impl Future<Output = Result<Option<DeliveryNote>, RepoError>> + Send;

    fn confirm(
        &self,
        token: &str,
        receipt: DeliveryReceipt,
    ) -> impl Future<Output = Result<ConfirmOutcome, RepoError>> + Send;
}
