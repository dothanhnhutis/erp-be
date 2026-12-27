use domain::{
    entities::quality::QualityDoc,
    permissions::{StockView, codes},
    repositories::{quality::file::QualityFileRepo, stock::NewCoaFile},
    storage::ObjectStorage,
};
use uuid::Uuid;

use super::{not_found, require_user, text};
use crate::{
    authz::{Actor, FORBIDDEN_MESSAGE, Granted},
    dto::{
        item_file::DocumentDownloadResponse,
        quality::{QualityFileRequest, QualityFileResponse},
    },
    errors::AppError,
    media::{
        clean_file_name,
        coa::{self, CoaError, MAX_COA_BYTES},
        content_disposition, document_file_name,
        upload_image::UploadImageError,
    },
    services::catalog::item_file::DOWNLOAD_TTL,
};

pub const FILE_TOO_LARGE: &str = "File đính kèm tối đa 20 MB";
pub const FILE_UNSUPPORTED: &str = "Chỉ nhận file PDF hoặc ảnh JPG, PNG, WebP";
pub const FILE_NOT_FOUND: &str = "Không tìm thấy file của hồ sơ";
const STORAGE_FAILED: &str = "Không lưu được file, vui lòng thử lại sau";

fn may_attach(actor: &Actor, doc: QualityDoc) -> bool {
    match doc {
        QualityDoc::BatchRecord => {
            actor.has(codes::LOT_QC) || actor.has(codes::PRODUCTION_ORDER_UPDATE)
        }
        _ => actor.has(codes::LOT_QC),
    }
}

fn file_error(e: CoaError) -> AppError {
    match e {
        CoaError::Image(UploadImageError::Encode(m)) => {
            AppError::Internal(format!("mã hoá ảnh đính kèm: {m}"))
        }
        CoaError::Unsupported => AppError::Validation(FILE_UNSUPPORTED.into()),
        other => AppError::Validation(other.to_string()),
    }
}

pub struct QualityFileService<R, ST>
where
    R: QualityFileRepo,
    ST: ObjectStorage,
{
    repo: R,
    storage: ST,
}

impl<R, ST> QualityFileService<R, ST>
where
    R: QualityFileRepo,
    ST: ObjectStorage,
{
    pub fn new(repo: R, storage: ST) -> Self {
        Self { repo, storage }
    }

    pub async fn list(
        &self,
        _granted: Granted<StockView>,
        doc: QualityDoc,
        id: Uuid,
    ) -> Result<Vec<QualityFileResponse>, AppError> {
        Ok(self
            .repo
            .list(doc, id)
            .await?
            .ok_or_else(|| not_found(doc))?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub async fn attach(
        &self,
        actor: &Actor,
        doc: QualityDoc,
        id: Uuid,
        original_name: Option<String>,
        bytes: Vec<u8>,
        req: QualityFileRequest,
    ) -> Result<Vec<QualityFileResponse>, AppError> {
        if !may_attach(actor, doc) {
            return Err(AppError::Forbidden(FORBIDDEN_MESSAGE.into()));
        }
        let user_id = require_user(actor)?;
        if bytes.len() > MAX_COA_BYTES {
            return Err(AppError::Validation(FILE_TOO_LARGE.into()));
        }
        if self.repo.list(doc, id).await?.is_none() {
            return Err(not_found(doc));
        }
        let (kind, bytes) = tokio::task::spawn_blocking(move || coa::process(bytes))
            .await
            .map_err(|e| AppError::Internal(format!("tác vụ xử lý file đính kèm lỗi: {e}")))?
            .map_err(file_error)?;
        let file_id = Uuid::now_v7();
        let destination = format!("quality/{}/{id}", doc.as_str().to_ascii_lowercase());
        let file_name = format!("{file_id}.{}", kind.extension());
        let key = format!("{destination}/{file_name}");
        let file = NewCoaFile {
            file_id,
            destination,
            file_name,
            original_name: document_file_name(
                &clean_file_name(original_name, "dinh-kem"),
                kind.extension(),
            ),
            mime_type: kind.mime_type(),
            size: bytes.len() as i64,
        };
        if let Err(e) = self
            .storage
            .put_private(&key, bytes, kind.mime_type())
            .await
        {
            tracing::error!(%id, "upload file hồ sơ chất lượng lên storage lỗi: {e}");
            self.discard(&key).await;
            return Err(AppError::Internal(STORAGE_FAILED.into()));
        }
        let outcome = match self
            .repo
            .attach(doc, id, file, text(req.notes), user_id)
            .await
        {
            Ok(Some(files)) => Ok(files),
            Ok(None) => Err(not_found(doc)),
            Err(e) => Err(e.into()),
        };
        match outcome {
            Ok(files) => {
                tracing::info!(%user_id, doc = doc.as_str(), %id, "đã đính kèm file hồ sơ chất lượng");
                Ok(files.into_iter().map(Into::into).collect())
            }
            Err(e) => {
                self.discard(&key).await;
                Err(e)
            }
        }
    }

    pub async fn download(
        &self,
        _granted: Granted<StockView>,
        actor: &Actor,
        doc: QualityDoc,
        id: Uuid,
        file_id: Uuid,
    ) -> Result<DocumentDownloadResponse, AppError> {
        let file = self
            .repo
            .find(doc, id, file_id)
            .await?
            .ok_or_else(|| AppError::NotFound(FILE_NOT_FOUND.into()))?
            .file;
        let url = self
            .storage
            .presign_private_get(
                &file.key,
                DOWNLOAD_TTL,
                &file.mime_type,
                &content_disposition(true, &file.original_name),
            )
            .await
            .map_err(|e| AppError::Internal(format!("ký URL tải file hồ sơ: {e}")))?;
        tracing::info!(actor = %actor.audit_id(), doc = doc.as_str(), %id, "cấp URL tải file hồ sơ");
        Ok(url.into())
    }

    async fn discard(&self, key: &str) {
        if let Err(e) = self.storage.delete_private(&[key.to_owned()]).await {
            tracing::warn!(%key, "không xoá được file hồ sơ mồ côi: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_staff_may_only_attach_to_batch_records() {
        let maker = Actor::user(Uuid::nil(), [codes::PRODUCTION_ORDER_UPDATE.to_owned()]);
        assert!(may_attach(&maker, QualityDoc::BatchRecord));
        assert!(!may_attach(&maker, QualityDoc::ItemSpec));
        let qc = Actor::user(Uuid::nil(), [codes::LOT_QC.to_owned()]);
        assert!(QualityDoc::ALL.iter().all(|d| may_attach(&qc, *d)));
    }
}
