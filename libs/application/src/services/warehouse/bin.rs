use domain::{
    permissions::{WarehouseCreate, WarehouseDelete, WarehouseUpdate, WarehouseView},
    repositories::warehouse::{BinPatch, BinRepo, NewBin},
};
use uuid::Uuid;

use super::{
    ChildMessages, DeletionMessages, child_result, deletion_result, normalize_code, normalize_name,
};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        warehouse::{BinListQuery, BinResponse, CreateBinRequest, UpdateBinRequest},
    },
    errors::AppError,
    services::user_service::NOTHING_TO_UPDATE,
};

pub const BIN_NOT_FOUND: &str = "Không tìm thấy vị trí";
pub const BIN_NAME_REQUIRED: &str = "Vui lòng nhập tên vị trí (tối đa 150 ký tự)";
pub const ZONE_OR_LOCATION_INACTIVE: &str =
    "Khu vực hoặc kho chứa vị trí đang ngưng hoạt động; hãy bật chúng trước";

const WRITE: ChildMessages = ChildMessages {
    not_found: BIN_NOT_FOUND,
    parent_not_found: "Khu vực không tồn tại",
    parent_inactive: ZONE_OR_LOCATION_INACTIVE,
};

const DELETION: DeletionMessages = DeletionMessages {
    not_found: BIN_NOT_FOUND,
    // Vị trí là cấp thấp nhất, không có con.
    has_children: |n| format!("Vị trí còn {n} dữ liệu phụ thuộc"),
    referenced: "Vị trí đang được sử dụng; hãy tắt vị trí thay vì xoá",
};

/// Vị trí trong khu vực. Không chuyển sang khu vực khác; tạo / bật lại khi khu vực hoặc kho
/// đang tắt → 409.
pub struct BinService<R: BinRepo> {
    repo: R,
}

impl<R: BinRepo> BinService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<WarehouseView>,
        query: BinListQuery,
    ) -> Result<Page<BinResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn get(
        &self,
        _granted: Granted<WarehouseView>,
        id: Uuid,
    ) -> Result<BinResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(BIN_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<WarehouseCreate>,
        actor: &Actor,
        req: CreateBinRequest,
    ) -> Result<BinResponse, AppError> {
        let bin = NewBin {
            zone_id: req.zone_id,
            code: normalize_code(&req.code)?,
            name: normalize_name(&req.name, BIN_NAME_REQUIRED)?,
            bin_type: req.bin_type,
        };
        let written = self.repo.create(bin, &actor.audit_id()).await?;
        let bin: BinResponse = child_result(written, &WRITE)?;
        tracing::info!(actor = %actor.audit_id(), bin_id = %bin.id, "đã tạo vị trí");
        Ok(bin)
    }

    pub async fn update(
        &self,
        _granted: Granted<WarehouseUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateBinRequest,
    ) -> Result<BinResponse, AppError> {
        let patch = BinPatch {
            code: req.code.as_deref().map(normalize_code).transpose()?,
            name: req
                .name
                .as_deref()
                .map(|n| normalize_name(n, BIN_NAME_REQUIRED))
                .transpose()?,
            bin_type: req.bin_type,
            is_active: req.is_active,
        };
        if patch.code.is_none()
            && patch.name.is_none()
            && patch.bin_type.is_none()
            && patch.is_active.is_none()
        {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }

        let written = self.repo.update(id, patch, &actor.audit_id()).await?;
        let bin = child_result(written, &WRITE)?;
        tracing::info!(actor = %actor.audit_id(), bin_id = %id, "đã sửa vị trí");
        Ok(bin)
    }

    pub async fn delete(
        &self,
        _granted: Granted<WarehouseDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        deletion_result(self.repo.delete(id, &actor.audit_id()).await?, &DELETION)?;
        tracing::info!(actor = %actor.audit_id(), bin_id = %id, "đã xoá vị trí");
        Ok(())
    }
}
