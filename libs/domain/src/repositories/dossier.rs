use uuid::Uuid;

use crate::{entities::dossier::Dossier, repositories::RepoError};

pub trait DossierRepo: Send + Sync {
    fn find(
        &self,
        order_id: Uuid,
    ) -> impl Future<Output = Result<Option<Dossier>, RepoError>> + Send;
}
