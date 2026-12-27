use chrono::NaiveDate;
use domain::{
    entities::stock::ReevaluationResult,
    permissions::{LotQc, StockView},
    repositories::stock::{LotTestRepo, LotTestWrite, NewCoaFile, NewLotTest},
    storage::ObjectStorage,
};
use uuid::Uuid;

use super::{
    LOT_NOT_FOUND,
    lot_reevaluation::{FAIL_NOTES_REQUIRED, TESTED_ON_IN_FUTURE},
    today_vn,
};
use crate::{
    authz::{Actor, Granted},
    dto::{
        item_file::DocumentDownloadResponse,
        stock::{LotDetailResponse, RecordLotTestRequest},
    },
    errors::AppError,
    media::{
        clean_file_name,
        coa::{self, CoaError, MAX_COA_BYTES},
        content_disposition, document_file_name,
        upload_image::UploadImageError,
    },
    services::{catalog::item_file::DOWNLOAD_TTL, master_data::normalize_optional_text},
};

pub const TEST_FILE_TOO_LARGE: &str = "File kết quả kiểm nghiệm tối đa 20 MB";
pub const TEST_USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới nhập kết quả kiểm nghiệm";
pub const TEST_NOT_FOUND: &str = "Không tìm thấy kết quả kiểm nghiệm của lô";
pub const LOT_NOT_PRODUCED: &str =
    "Chỉ nhập kết quả kiểm nghiệm cho lô sản xuất ra; nguyên liệu dùng COA hoặc đánh giá lại";
pub const LOT_ALREADY_REJECTED: &str = "Lô đang bị khoá (không đạt), không nhập thêm kết quả";
const STORAGE_FAILED: &str = "Không lưu được file, vui lòng thử lại sau";

fn check_request(
    lot_id: Uuid,
    req: RecordLotTestRequest,
    today: NaiveDate,
) -> Result<NewLotTest, AppError> {
    let notes = req.notes.as_deref().and_then(normalize_optional_text);
    if req.tested_on > today {
        return Err(AppError::Validation(TESTED_ON_IN_FUTURE.into()));
    }
    if req.result == ReevaluationResult::Fail && notes.is_none() {
        return Err(AppError::Validation(FAIL_NOTES_REQUIRED.into()));
    }
    Ok(NewLotTest {
        lot_id,
        result: req.result,
        lab_name: req.lab_name.as_deref().and_then(normalize_optional_text),
        report_no: req.report_no.as_deref().and_then(normalize_optional_text),
        tested_on: req.tested_on,
        notes,
    })
}

fn write_error<T>(w: LotTestWrite<T>) -> Result<T, AppError> {
    Err(match w {
        LotTestWrite::Done(v) => return Ok(v),
        LotTestWrite::NotFound => AppError::NotFound(LOT_NOT_FOUND.into()),
        LotTestWrite::NotProduced => AppError::Validation(LOT_NOT_PRODUCED.into()),
        LotTestWrite::Rejected => AppError::Conflict(LOT_ALREADY_REJECTED.into()),
    })
}

fn file_error(e: CoaError) -> AppError {
    match e {
        CoaError::Image(UploadImageError::Encode(m)) => {
            AppError::Internal(format!("mã hoá ảnh kết quả kiểm nghiệm: {m}"))
        }
        other => AppError::Validation(other.to_string()),
    }
}

pub struct LotTestService<R, ST>
where
    R: LotTestRepo,
    ST: ObjectStorage,
{
    repo: R,
    storage: ST,
}

impl<R, ST> LotTestService<R, ST>
where
    R: LotTestRepo,
    ST: ObjectStorage,
{
    pub fn new(repo: R, storage: ST) -> Self {
        Self { repo, storage }
    }

    pub async fn record(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        lot_id: Uuid,
        original_name: Option<String>,
        bytes: Vec<u8>,
        req: RecordLotTestRequest,
    ) -> Result<LotDetailResponse, AppError> {
        let user_id = actor
            .user_id()
            .ok_or_else(|| AppError::Forbidden(TEST_USER_REQUIRED.into()))?;
        let input = check_request(lot_id, req, today_vn())?;
        if bytes.len() > MAX_COA_BYTES {
            return Err(AppError::Validation(TEST_FILE_TOO_LARGE.into()));
        }
        let (kind, bytes) = tokio::task::spawn_blocking(move || coa::process(bytes))
            .await
            .map_err(|e| AppError::Internal(format!("tác vụ xử lý file kiểm nghiệm lỗi: {e}")))?
            .map_err(file_error)?;

        let file_id = Uuid::now_v7();
        let destination = format!("lots/{lot_id}/tests");
        let file_name = format!("{file_id}.{}", kind.extension());
        let key = format!("{destination}/{file_name}");
        let file = NewCoaFile {
            file_id,
            destination,
            file_name,
            original_name: document_file_name(
                &clean_file_name(original_name, "kiem-nghiem"),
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
            tracing::error!(%lot_id, "upload file kiểm nghiệm lên storage lỗi: {e}");
            self.discard(&key).await;
            return Err(AppError::Internal(STORAGE_FAILED.into()));
        }
        let result = input.result;
        let outcome = match self.repo.record_test(input, file, user_id).await {
            Ok(w) => write_error(w),
            Err(e) => Err(e.into()),
        };
        match outcome {
            Ok(detail) => {
                tracing::info!(%user_id, %lot_id, result = result.as_str(), "đã nhập kết quả kiểm nghiệm lô");
                Ok(detail.into())
            }
            Err(e) => {
                self.discard(&key).await;
                Err(e)
            }
        }
    }

    pub async fn download_file(
        &self,
        _granted: Granted<StockView>,
        actor: &Actor,
        lot_id: Uuid,
        id: Uuid,
    ) -> Result<DocumentDownloadResponse, AppError> {
        let file = self
            .repo
            .find_test(lot_id, id)
            .await?
            .ok_or_else(|| AppError::NotFound(TEST_NOT_FOUND.into()))?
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
            .map_err(|e| AppError::Internal(format!("ký URL tải file kiểm nghiệm: {e}")))?;
        tracing::info!(actor = %actor.audit_id(), %lot_id, test_id = %id, "cấp URL tải file kiểm nghiệm");
        Ok(url.into())
    }

    async fn discard(&self, key: &str) {
        if let Err(e) = self.storage.delete_private(&[key.to_owned()]).await {
            tracing::warn!(%key, "không xoá được file kiểm nghiệm mồ côi: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
    }

    fn req(result: ReevaluationResult, notes: Option<&str>) -> RecordLotTestRequest {
        RecordLotTestRequest {
            result,
            lab_name: Some("  Viện KN  ".into()),
            report_no: Some(" ".into()),
            tested_on: day(20),
            notes: notes.map(Into::into),
        }
    }

    #[test]
    fn requests_are_cleaned_and_failures_need_a_reason() {
        let ok = check_request(Uuid::nil(), req(ReevaluationResult::Pass, None), day(27)).unwrap();
        assert_eq!(ok.lab_name.as_deref(), Some("Viện KN"));
        assert_eq!(ok.report_no, None);
        let err = |r, today| match check_request(Uuid::nil(), r, today) {
            Err(AppError::Validation(m)) => m,
            other => panic!("chờ lỗi Validation, nhận {other:?}"),
        };
        assert_eq!(
            err(req(ReevaluationResult::Fail, Some("  ")), day(27)),
            FAIL_NOTES_REQUIRED
        );
        assert_eq!(
            err(req(ReevaluationResult::Pass, None), day(19)),
            TESTED_ON_IN_FUTURE
        );
    }

    #[test]
    fn refusals_map_to_http_errors() {
        assert!(matches!(
            write_error::<()>(LotTestWrite::NotFound),
            Err(AppError::NotFound(_))
        ));
        assert!(matches!(
            write_error::<()>(LotTestWrite::NotProduced),
            Err(AppError::Validation(_))
        ));
        assert!(matches!(
            write_error::<()>(LotTestWrite::Rejected),
            Err(AppError::Conflict(_))
        ));
    }
}
