use uuid::Uuid;

use super::Refusable;
use crate::{
    entities::quality::{QualityDoc, QualityFile},
    repositories::{RepoError, stock::NewCoaFile},
};

pub trait QualityFileRepo: Send + Sync {
    fn list(
        &self,
        doc: QualityDoc,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<Vec<QualityFile>>, RepoError>> + Send;

    fn attach(
        &self,
        doc: QualityDoc,
        id: Uuid,
        file: NewCoaFile,
        notes: Option<String>,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<Vec<QualityFile>>, RepoError>> + Send;

    fn find(
        &self,
        doc: QualityDoc,
        id: Uuid,
        file_id: Uuid,
    ) -> impl Future<Output = Result<Option<QualityFile>, RepoError>> + Send;
}
