use domain::{
    permissions::{LotUpdate, StockView},
    repositories::{
        RepoError,
        stock::{NewCoaFile, NewVendorLot, VendorLotPatch, VendorLotRepo, VendorLotWrite},
    },
    storage::ObjectStorage,
};
use uuid::Uuid;

use super::{VENDOR_LOT_NOT_FOUND, listed};
use crate::{
    authz::{Actor, Granted},
    dto::{
        item_file::DocumentDownloadResponse,
        pagination::Page,
        stock::{
            CoaNameSuggestionQuery, CoaNameSuggestionResponse, CreateVendorLotRequest,
            UpdateVendorLotRequest, VENDOR_LOT_CODE_MAX_CHARS, VendorLotListQuery,
            VendorLotResponse,
        },
    },
    errors::AppError,
    media::{
        clean_file_name,
        coa::{self, CoaError, MAX_COA_BYTES},
        content_disposition, document_file_name,
    },
    services::{
        catalog::{item::ITEM_NOT_FOUND, item_file::DOWNLOAD_TTL},
        master_data::{normalize_name, normalize_optional_text},
        purchasing::{
            purchase_order::{VENDOR_INACTIVE, VENDOR_NOT_FOUND},
            vendor::{ITEM_NOT_STOCK_TRACKED, VENDOR_ITEM_NOT_FOUND},
        },
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const VENDOR_LOT_CODE_REQUIRED: &str = "Vui lòng nhập số lô NCC (tối đa 100 ký tự)";
pub const EXPIRY_NOT_AFTER_MFG: &str = "Hạn dùng phải sau ngày sản xuất";
pub const ITEM_INACTIVE: &str = "Hàng hoá đang tắt; hãy bật lại trước khi khai báo lô NCC";
pub const VENDOR_LOT_IN_USE: &str = "Lô NCC đã được dùng cho lô hàng / phiếu kho, không xoá được";
pub const NO_COA: &str = "Lô NCC chưa có COA";
pub const COA_TOO_LARGE: &str = "File COA tối đa 20 MB";
pub const USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới upload được COA";
const STORAGE_FAILED: &str = "Không lưu được file, vui lòng thử lại sau";

pub struct VendorLotService<R, ST>
where
    R: VendorLotRepo,
    ST: ObjectStorage,
{
    repo: R,
    storage: ST,
}

impl<R, ST> VendorLotService<R, ST>
where
    R: VendorLotRepo,
    ST: ObjectStorage,
{
    pub fn new(repo: R, storage: ST) -> Self {
        Self { repo, storage }
    }

    pub async fn list(
        &self,
        _granted: Granted<StockView>,
        query: VendorLotListQuery,
    ) -> Result<Page<VendorLotResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let result = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            result.items.into_iter().map(Into::into).collect(),
            page,
            result.total,
        ))
    }

    pub async fn get(
        &self,
        _granted: Granted<StockView>,
        id: Uuid,
    ) -> Result<VendorLotResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(VENDOR_LOT_NOT_FOUND.into()))
    }

    pub async fn suggest_coa_name(
        &self,
        _granted: Granted<StockView>,
        query: CoaNameSuggestionQuery,
    ) -> Result<CoaNameSuggestionResponse, AppError> {
        Ok(CoaNameSuggestionResponse {
            coa_name: self
                .repo
                .suggest_coa_name(query.item_id, query.vendor_id)
                .await?,
        })
    }

    pub async fn create(
        &self,
        _granted: Granted<LotUpdate>,
        actor: &Actor,
        req: CreateVendorLotRequest,
    ) -> Result<VendorLotResponse, AppError> {
        if let (Some(mfg), Some(expiry)) = (req.mfg_date, req.expiry_date)
            && expiry.date() <= mfg.date()
        {
            return Err(AppError::Validation(EXPIRY_NOT_AFTER_MFG.into()));
        }
        let lot = NewVendorLot {
            item_id: req.item_id,
            vendor_id: req.vendor_id,
            vendor_lot_code: normalize_name(
                &req.vendor_lot_code,
                VENDOR_LOT_CODE_MAX_CHARS,
                VENDOR_LOT_CODE_REQUIRED,
            )?,
            coa_name: req.coa_name.as_deref().and_then(normalize_optional_text),
            manufacturer: req
                .manufacturer
                .as_deref()
                .and_then(normalize_optional_text),
            origin: req.origin.as_deref().and_then(normalize_optional_text),
            mfg: req.mfg_date,
            expiry: req.expiry_date,
            notes: req.notes.as_deref().and_then(normalize_optional_text),
        };
        let record: VendorLotResponse =
            write(self.repo.create(lot, &actor.audit_id()).await)?.into();
        tracing::info!(actor = %actor.audit_id(), vendor_lot_id = %record.id, "đã tạo lô NCC");
        Ok(record)
    }

    pub async fn update(
        &self,
        _granted: Granted<LotUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateVendorLotRequest,
    ) -> Result<VendorLotResponse, AppError> {
        let patch = VendorLotPatch {
            vendor_lot_code: req
                .vendor_lot_code
                .as_deref()
                .map(|c| normalize_name(c, VENDOR_LOT_CODE_MAX_CHARS, VENDOR_LOT_CODE_REQUIRED))
                .transpose()?,
            coa_name: req.coa_name.as_deref().map(normalize_optional_text),
            manufacturer: req.manufacturer.as_deref().map(normalize_optional_text),
            origin: req.origin.as_deref().map(normalize_optional_text),
            mfg: req.mfg_date,
            expiry: req.expiry_date,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let record: VendorLotResponse =
            write(self.repo.update(id, patch, &actor.audit_id()).await)?.into();
        tracing::info!(actor = %actor.audit_id(), vendor_lot_id = %id, "đã sửa lô NCC");
        Ok(record)
    }

    pub async fn delete(
        &self,
        _granted: Granted<LotUpdate>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        write(self.repo.delete(id, &actor.audit_id()).await)?;
        tracing::info!(actor = %actor.audit_id(), vendor_lot_id = %id, "đã xoá lô NCC");
        Ok(())
    }

    pub async fn upload_coa(
        &self,
        _granted: Granted<LotUpdate>,
        actor: &Actor,
        id: Uuid,
        original_name: Option<String>,
        bytes: Vec<u8>,
    ) -> Result<VendorLotResponse, AppError> {
        let user_id = actor
            .user_id()
            .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))?;
        if bytes.len() > MAX_COA_BYTES {
            return Err(AppError::Validation(COA_TOO_LARGE.into()));
        }
        let (kind, bytes) = tokio::task::spawn_blocking(move || coa::process(bytes))
            .await
            .map_err(|e| AppError::Internal(format!("tác vụ xử lý COA lỗi: {e}")))?
            .map_err(coa_error)?;

        let file_id = Uuid::now_v7();
        let destination = format!("vendor-lots/{id}/coa");
        let file_name = format!("{file_id}.{}", kind.extension());
        let key = format!("{destination}/{file_name}");
        let new = NewCoaFile {
            file_id,
            destination,
            file_name,
            original_name: document_file_name(
                &clean_file_name(original_name, "coa"),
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
            tracing::error!(vendor_lot_id = %id, "upload COA lên storage lỗi: {e}");
            self.discard(&key).await;
            return Err(AppError::Internal(STORAGE_FAILED.into()));
        }
        match write(self.repo.attach_coa(id, new, user_id).await) {
            Ok(record) => {
                tracing::info!(%user_id, vendor_lot_id = %id, %file_id, "đã gắn COA");
                Ok(record.into())
            }
            Err(e) => {
                self.discard(&key).await;
                Err(e)
            }
        }
    }

    pub async fn remove_coa(
        &self,
        _granted: Granted<LotUpdate>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<VendorLotResponse, AppError> {
        let record: VendorLotResponse =
            write(self.repo.remove_coa(id, &actor.audit_id()).await)?.into();
        tracing::info!(actor = %actor.audit_id(), vendor_lot_id = %id, "đã gỡ COA");
        Ok(record)
    }

    pub async fn download_coa(
        &self,
        _granted: Granted<StockView>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<DocumentDownloadResponse, AppError> {
        let coa = self
            .repo
            .find(id)
            .await?
            .ok_or_else(|| AppError::NotFound(VENDOR_LOT_NOT_FOUND.into()))?
            .coa
            .ok_or_else(|| AppError::NotFound(NO_COA.into()))?;
        let url = self
            .storage
            .presign_private_get(
                &coa.key,
                DOWNLOAD_TTL,
                &coa.mime_type,
                &content_disposition(true, &coa.original_name),
            )
            .await
            .map_err(|e| AppError::Internal(format!("ký URL tải COA: {e}")))?;
        tracing::info!(actor = %actor.audit_id(), vendor_lot_id = %id, "cấp URL tải COA");
        Ok(url.into())
    }

    async fn discard(&self, key: &str) {
        if let Err(e) = self.storage.delete_private(&[key.to_owned()]).await {
            tracing::warn!(%key, "không xoá được COA mồ côi: {e}");
        }
    }
}

fn coa_error(e: CoaError) -> AppError {
    match e {
        CoaError::Image(crate::media::upload_image::UploadImageError::Encode(m)) => {
            AppError::Internal(format!("mã hoá ảnh COA: {m}"))
        }
        other => AppError::Validation(other.to_string()),
    }
}

fn qc_done_message(lots: Vec<String>) -> String {
    format!(
        "QC đã duyệt lô theo hạn dùng / COA này: {}. Hãy giữ lại (hold) các lô đó kèm lý do, \
         sửa xong rồi duyệt lại",
        listed(lots)
    )
}

fn coa_name_locked_message(lots: Vec<String>) -> String {
    format!(
        "Tên trên COA đã khoá vì QC đã duyệt lô: {}. Hãy giữ lại (hold) các lô đó kèm lý do, \
         sửa xong rồi duyệt lại",
        listed(lots)
    )
}

fn write<T>(outcome: Result<VendorLotWrite<T>, RepoError>) -> Result<T, AppError> {
    match outcome? {
        VendorLotWrite::Done(v) => Ok(v),
        VendorLotWrite::NotFound => Err(AppError::NotFound(VENDOR_LOT_NOT_FOUND.into())),
        VendorLotWrite::ItemNotFound => Err(AppError::Validation(ITEM_NOT_FOUND.into())),
        VendorLotWrite::ItemInactive => Err(AppError::Conflict(ITEM_INACTIVE.into())),
        VendorLotWrite::ItemUntracked => Err(AppError::Validation(ITEM_NOT_STOCK_TRACKED.into())),
        VendorLotWrite::VendorNotFound => Err(AppError::Validation(VENDOR_NOT_FOUND.into())),
        VendorLotWrite::VendorInactive => Err(AppError::Conflict(VENDOR_INACTIVE.into())),
        VendorLotWrite::ItemNotSupplied => Err(AppError::Validation(VENDOR_ITEM_NOT_FOUND.into())),
        VendorLotWrite::InUse => Err(AppError::Conflict(VENDOR_LOT_IN_USE.into())),
        VendorLotWrite::NoCoa => Err(AppError::NotFound(NO_COA.into())),
        VendorLotWrite::QcDone(lots) => Err(AppError::Conflict(qc_done_message(lots))),
        VendorLotWrite::CoaNameLocked(lots) => {
            Err(AppError::Conflict(coa_name_locked_message(lots)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_maps_every_rejection() {
        let qc_done = qc_done_message(vec!["L1".into()]);
        assert!(qc_done.contains("L1"));
        let locked = coa_name_locked_message(vec!["L2".into()]);
        assert!(locked.contains("L2"));
        let cases: [(VendorLotWrite<()>, &str); 11] = [
            (VendorLotWrite::NotFound, VENDOR_LOT_NOT_FOUND),
            (VendorLotWrite::ItemNotFound, ITEM_NOT_FOUND),
            (VendorLotWrite::ItemInactive, ITEM_INACTIVE),
            (VendorLotWrite::ItemUntracked, ITEM_NOT_STOCK_TRACKED),
            (VendorLotWrite::VendorNotFound, VENDOR_NOT_FOUND),
            (VendorLotWrite::VendorInactive, VENDOR_INACTIVE),
            (VendorLotWrite::ItemNotSupplied, VENDOR_ITEM_NOT_FOUND),
            (VendorLotWrite::InUse, VENDOR_LOT_IN_USE),
            (VendorLotWrite::NoCoa, NO_COA),
            (VendorLotWrite::QcDone(vec!["L1".into()]), &qc_done),
            (VendorLotWrite::CoaNameLocked(vec!["L2".into()]), &locked),
        ];
        for (outcome, message) in cases {
            let err = write::<()>(Ok(outcome)).unwrap_err();
            let actual = match &err {
                AppError::NotFound(m) | AppError::Validation(m) | AppError::Conflict(m) => m,
                other => panic!("{other:?}"),
            };
            assert_eq!(actual, message);
        }
        assert!(write::<()>(Ok(VendorLotWrite::Done(()))).is_ok());
        assert!(matches!(
            coa_error(CoaError::Unsupported),
            AppError::Validation(_)
        ));
    }
}
