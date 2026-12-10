//! Đánh giá lại lô (quyền `LOT_QC`): lô chờ kiểm nghiệm lại (tới ngày kiểm lại / tới hạn dùng)
//! hoặc lô chờ QC đã hết hạn. QC chốt kết quả kèm file bằng chứng:
//! - Đạt → duyệt lại, kèm HSD mới (bắt buộc khi lô đã hết hạn) và / hoặc ngày kiểm lại mới.
//! - Không đạt → loại lô.
//!
//! Nguyên liệu mua về: COA mới / thư gia hạn của NCC, hoặc tự kiểm / gửi kiểm nghiệm (SOP của
//! nhà máy quyết định). Hàng tự sản xuất: tự kiểm / gửi kiểm nghiệm. Upload file trước rồi ghi
//! DB; ghi DB thất bại → xoá ngay object vừa upload.

use chrono::NaiveDate;
use domain::{
    entities::stock::{ReevaluationMethod, ReevaluationResult},
    permissions::{LotQc, StockView},
    repositories::stock::{LotReevaluationRepo, NewCoaFile, NewReevaluation, ReevaluationWrite},
    storage::ObjectStorage,
};
use uuid::Uuid;

use super::{LOT_NOT_FOUND, lot::lot_status_label, today_vn};
use crate::{
    authz::{Actor, Granted},
    dto::{
        item_file::DocumentDownloadResponse,
        stock::{LotDetailResponse, ReevaluateLotRequest},
    },
    errors::AppError,
    media::{
        clean_file_name,
        coa::{self, CoaError, MAX_COA_BYTES},
        content_disposition, document_file_name,
    },
    services::{catalog::item_file::DOWNLOAD_TTL, master_data::normalize_optional_text},
};

pub const REEVALUATION_FILE_TOO_LARGE: &str = "File bằng chứng tối đa 20 MB";
pub const REEVALUATION_USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới đánh giá lại lô";
pub const LAB_NAME_REQUIRED: &str = "Vui lòng nhập nơi kiểm nghiệm (tối đa 255 ký tự)";
pub const FAIL_NOTES_REQUIRED: &str =
    "Không đạt: vui lòng ghi lý do / chỉ tiêu không đạt (tối đa 1000 ký tự)";
pub const TESTED_ON_IN_FUTURE: &str = "Ngày kiểm không được sau hôm nay";
pub const FAIL_NO_NEW_DATES: &str = "Không đạt thì không đặt hạn dùng / ngày kiểm lại mới";
pub const NEW_EXPIRY_NOT_FUTURE: &str = "Hạn dùng mới phải sau hôm nay";
pub const NEW_RETEST_NOT_FUTURE: &str = "Ngày kiểm lại phải sau hôm nay";
pub const RETEST_NOT_BEFORE_NEW_EXPIRY: &str = "Ngày kiểm lại phải trước hạn dùng mới";
pub const REEVALUATION_NOT_FOUND: &str = "Không tìm thấy lần đánh giá lại của lô";
const STORAGE_FAILED: &str = "Không lưu được file, vui lòng thử lại sau";

/// Kiểm dữ liệu không cần DB + chuẩn hoá văn bản. Lô chính đứng đầu `lot_ids`, các lô áp chung
/// bỏ trùng (và bỏ chính lô chính).
pub(crate) fn check_request(
    lot_id: Uuid,
    req: ReevaluateLotRequest,
    today: NaiveDate,
) -> Result<NewReevaluation, AppError> {
    let lab_name = req.lab_name.as_deref().and_then(normalize_optional_text);
    let report_no = req.report_no.as_deref().and_then(normalize_optional_text);
    let notes = req.notes.as_deref().and_then(normalize_optional_text);
    if req.method == ReevaluationMethod::ExternalLab && lab_name.is_none() {
        return Err(AppError::Validation(LAB_NAME_REQUIRED.into()));
    }
    if req.tested_on > today {
        return Err(AppError::Validation(TESTED_ON_IN_FUTURE.into()));
    }
    match req.result {
        ReevaluationResult::Fail => {
            if notes.is_none() {
                return Err(AppError::Validation(FAIL_NOTES_REQUIRED.into()));
            }
            if req.new_expiry_date.is_some() || req.new_retest_date.is_some() {
                return Err(AppError::Validation(FAIL_NO_NEW_DATES.into()));
            }
        }
        ReevaluationResult::Pass => {
            if req.new_expiry_date.is_some_and(|e| e <= today) {
                return Err(AppError::Validation(NEW_EXPIRY_NOT_FUTURE.into()));
            }
            if req.new_retest_date.is_some_and(|r| r <= today) {
                return Err(AppError::Validation(NEW_RETEST_NOT_FUTURE.into()));
            }
            if let (Some(r), Some(e)) = (req.new_retest_date, req.new_expiry_date)
                && r >= e
            {
                return Err(AppError::Validation(RETEST_NOT_BEFORE_NEW_EXPIRY.into()));
            }
        }
    }
    let mut lot_ids = vec![lot_id];
    for id in req.also_lot_ids {
        if !lot_ids.contains(&id) {
            lot_ids.push(id);
        }
    }
    Ok(NewReevaluation {
        lot_ids,
        method: req.method,
        lab_name,
        report_no,
        tested_on: req.tested_on,
        result: req.result,
        new_expiry_date: req.new_expiry_date,
        new_retest_date: req.new_retest_date,
        notes,
    })
}

fn write_error<T>(w: ReevaluationWrite<T>) -> Result<T, AppError> {
    Err(match w {
        ReevaluationWrite::Done(v) => return Ok(v),
        ReevaluationWrite::NotFound => AppError::NotFound(LOT_NOT_FOUND.into()),
        ReevaluationWrite::OtherLotNotFound(id) => {
            AppError::Validation(format!("Không tìm thấy lô {id} trong danh sách áp chung"))
        }
        ReevaluationWrite::WrongStatus { lot_code, status } => AppError::Conflict(format!(
            "Lô {lot_code} đang {}; chỉ đánh giá lại lô chờ kiểm nghiệm lại hoặc lô chờ QC đã \
             hết hạn",
            lot_status_label(status)
        )),
        ReevaluationWrite::NoVendorLot { lot_code } => AppError::Validation(format!(
            "Lô {lot_code} không gắn lô NCC; COA của NCC chỉ dùng cho lô mua về — chọn tự kiểm \
             nghiệm hoặc gửi kiểm nghiệm"
        )),
        ReevaluationWrite::NotSameVendorLot { lot_code } => AppError::Validation(format!(
            "Lô {lot_code} không cùng hàng / lô NCC với lô đang đánh giá; chỉ áp chung cho các lô \
             cùng lô NCC"
        )),
        ReevaluationWrite::ExpiryRequired { lot_code, expiry } => AppError::Validation(format!(
            "Lô {lot_code} đã hết hạn ({expiry}); kết quả đạt phải kèm hạn dùng mới"
        )),
        ReevaluationWrite::ExpiryNotExtended { lot_code, expiry } => AppError::Validation(format!(
            "Hạn dùng mới phải sau hạn dùng hiện tại của lô {lot_code} ({expiry})"
        )),
        ReevaluationWrite::RetestNotBeforeExpiry { lot_code, expiry } => AppError::Validation(
            format!("Ngày kiểm lại phải trước hạn dùng của lô {lot_code} ({expiry})"),
        ),
        ReevaluationWrite::VendorLotMissing { lot_code } => AppError::Conflict(format!(
            "Lô {lot_code} chưa gắn lô NCC (kèm COA); gắn trước khi đánh giá lại"
        )),
        ReevaluationWrite::CoaMissing { lot_code } => AppError::Conflict(format!(
            "Lô NCC của lô {lot_code} chưa có COA gốc; upload COA trước khi đánh giá lại"
        )),
    })
}

fn file_error(e: CoaError) -> AppError {
    match e {
        CoaError::Image(crate::media::upload_image::UploadImageError::Encode(m)) => {
            AppError::Internal(format!("mã hoá ảnh bằng chứng: {m}"))
        }
        other => AppError::Validation(other.to_string()),
    }
}

pub struct LotReevaluationService<R, ST>
where
    R: LotReevaluationRepo,
    ST: ObjectStorage,
{
    repo: R,
    storage: ST,
}

impl<R, ST> LotReevaluationService<R, ST>
where
    R: LotReevaluationRepo,
    ST: ObjectStorage,
{
    pub fn new(repo: R, storage: ST) -> Self {
        Self { repo, storage }
    }

    /// `POST /lots/{id}/reevaluations` → chi tiết lô sau khi chốt.
    pub async fn reevaluate(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        lot_id: Uuid,
        original_name: Option<String>,
        bytes: Vec<u8>,
        req: ReevaluateLotRequest,
    ) -> Result<LotDetailResponse, AppError> {
        let user_id = actor
            .user_id()
            .ok_or_else(|| AppError::Forbidden(REEVALUATION_USER_REQUIRED.into()))?;
        let input = check_request(lot_id, req, today_vn())?;
        if bytes.len() > MAX_COA_BYTES {
            return Err(AppError::Validation(REEVALUATION_FILE_TOO_LARGE.into()));
        }
        let (kind, bytes) = tokio::task::spawn_blocking(move || coa::process(bytes))
            .await
            .map_err(|e| AppError::Internal(format!("tác vụ xử lý file bằng chứng lỗi: {e}")))?
            .map_err(file_error)?;

        let file_id = Uuid::now_v7();
        let destination = format!("lots/{lot_id}/reevaluations");
        let file_name = format!("{file_id}.{}", kind.extension());
        let key = format!("{destination}/{file_name}");
        let file = NewCoaFile {
            file_id,
            destination,
            file_name,
            original_name: document_file_name(
                &clean_file_name(original_name, "danh-gia-lai"),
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
            tracing::error!(%lot_id, "upload file đánh giá lại lên storage lỗi: {e}");
            self.discard(&key).await;
            return Err(AppError::Internal(STORAGE_FAILED.into()));
        }
        let (lot_count, result) = (input.lot_ids.len(), input.result);
        let outcome = match self.repo.reevaluate(input, file, user_id).await {
            Ok(w) => write_error(w),
            Err(e) => Err(e.into()),
        };
        match outcome {
            Ok(detail) => {
                tracing::info!(
                    %user_id, %lot_id, lot_count, result = result.as_str(),
                    "QC đã chốt đánh giá lại lô"
                );
                Ok(detail.into())
            }
            Err(e) => {
                self.discard(&key).await;
                Err(e)
            }
        }
    }

    /// `GET /lots/{lot_id}/reevaluations/{id}/file`: URL ký sống [`DOWNLOAD_TTL`].
    pub async fn download_file(
        &self,
        _granted: Granted<StockView>,
        actor: &Actor,
        lot_id: Uuid,
        id: Uuid,
    ) -> Result<DocumentDownloadResponse, AppError> {
        let file = self
            .repo
            .find_reevaluation(lot_id, id)
            .await?
            .ok_or_else(|| AppError::NotFound(REEVALUATION_NOT_FOUND.into()))?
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
            .map_err(|e| AppError::Internal(format!("ký URL tải file đánh giá lại: {e}")))?;
        tracing::info!(actor = %actor.audit_id(), %lot_id, reevaluation_id = %id, "cấp URL tải file đánh giá lại");
        Ok(url.into())
    }

    /// Xoá object vừa upload nhưng không dùng được (best-effort; lỗi chỉ ghi log).
    async fn discard(&self, key: &str) {
        if let Err(e) = self.storage.delete_private(&[key.to_owned()]).await {
            tracing::warn!(%key, "không xoá được file đánh giá lại mồ côi: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    const TODAY: (i32, u32, u32) = (2026, 12, 10);

    fn today() -> NaiveDate {
        day(TODAY.0, TODAY.1, TODAY.2)
    }

    fn req(result: ReevaluationResult) -> ReevaluateLotRequest {
        ReevaluateLotRequest {
            method: ReevaluationMethod::InHouse,
            lab_name: None,
            report_no: Some("  KN-01 ".into()),
            tested_on: day(2026, 12, 9),
            result,
            new_expiry_date: Some(day(2027, 6, 1)),
            new_retest_date: None,
            notes: Some("  ".into()),
            also_lot_ids: vec![],
        }
    }

    fn validation(r: Result<NewReevaluation, AppError>) -> String {
        match r {
            Err(AppError::Validation(m)) => m,
            other => panic!("cần lỗi 422, được {other:?}"),
        }
    }

    #[test]
    fn pass_is_normalised_and_lists_the_main_lot_first() {
        let main = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        let mut r = req(ReevaluationResult::Pass);
        r.also_lot_ids = vec![other, main, other];
        let input = check_request(main, r, today()).unwrap();
        assert_eq!(input.lot_ids, vec![main, other]);
        assert_eq!(input.report_no.as_deref(), Some("KN-01"));
        assert_eq!(input.notes, None);
    }

    #[test]
    fn external_lab_needs_a_lab_name() {
        let mut r = req(ReevaluationResult::Pass);
        r.method = ReevaluationMethod::ExternalLab;
        r.lab_name = Some(" ".into());
        assert_eq!(
            validation(check_request(Uuid::nil(), r, today())),
            LAB_NAME_REQUIRED
        );
    }

    #[test]
    fn dates_must_be_sensible() {
        let mut r = req(ReevaluationResult::Pass);
        r.tested_on = day(2026, 12, 11);
        assert_eq!(
            validation(check_request(Uuid::nil(), r, today())),
            TESTED_ON_IN_FUTURE
        );

        let mut r = req(ReevaluationResult::Pass);
        r.new_expiry_date = Some(today());
        assert_eq!(
            validation(check_request(Uuid::nil(), r, today())),
            NEW_EXPIRY_NOT_FUTURE
        );

        let mut r = req(ReevaluationResult::Pass);
        r.new_retest_date = Some(today());
        assert_eq!(
            validation(check_request(Uuid::nil(), r, today())),
            NEW_RETEST_NOT_FUTURE
        );

        let mut r = req(ReevaluationResult::Pass);
        r.new_retest_date = Some(day(2027, 6, 1));
        assert_eq!(
            validation(check_request(Uuid::nil(), r, today())),
            RETEST_NOT_BEFORE_NEW_EXPIRY
        );
    }

    #[test]
    fn fail_needs_a_reason_and_no_new_dates() {
        let mut r = req(ReevaluationResult::Fail);
        r.new_expiry_date = None;
        assert_eq!(
            validation(check_request(Uuid::nil(), r, today())),
            FAIL_NOTES_REQUIRED
        );

        let mut r = req(ReevaluationResult::Fail);
        r.notes = Some("Vi sinh vượt giới hạn".into());
        assert_eq!(
            validation(check_request(Uuid::nil(), r, today())),
            FAIL_NO_NEW_DATES
        );

        let mut r = req(ReevaluationResult::Fail);
        r.notes = Some("Vi sinh vượt giới hạn".into());
        r.new_expiry_date = None;
        assert!(check_request(Uuid::nil(), r, today()).is_ok());
    }

    #[test]
    fn repo_outcomes_name_the_lot() {
        let m = match write_error::<()>(ReevaluationWrite::NoVendorLot {
            lot_code: "BTP-01".into(),
        }) {
            Err(AppError::Validation(m)) => m,
            other => panic!("{other:?}"),
        };
        assert!(m.starts_with("Lô BTP-01 không gắn lô NCC"), "{m}");
        assert!(matches!(
            write_error::<()>(ReevaluationWrite::NotFound),
            Err(AppError::NotFound(_))
        ));
    }
}
