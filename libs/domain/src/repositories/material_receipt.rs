use uuid::Uuid;

use crate::{
    entities::{
        inventory_period::PeriodMonth,
        material_receipt::{MaterialReceiptRow, ReportSigners, SignerNames},
    },
    repositories::RepoError,
};

pub trait MaterialReceiptRepo: Send + Sync {
    fn rows(
        &self,
        month: PeriodMonth,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<MaterialReceiptRow>, RepoError>> + Send;

    fn signers(&self) -> impl Future<Output = Result<ReportSigners, RepoError>> + Send;

    fn save_signers(
        &self,
        names: &SignerNames,
        user_id: Option<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<ReportSigners, RepoError>> + Send;
}
