use domain::{
    permissions::{VendorCreate, VendorDelete, VendorUpdate, VendorView},
    repositories::purchasing::{
        NewVendor, VendorDeletion, VendorItemNames, VendorItemWrite, VendorPatch, VendorRepo,
    },
};
use uuid::Uuid;
use validator::ValidateEmail;

use super::{VENDOR_CODE_MAX_CHARS, VENDOR_NAME_MAX_CHARS};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        purchasing::{
            CreateVendorRequest, PutVendorItemRequest, UpdateVendorRequest, VendorItemListQuery,
            VendorItemResponse, VendorListQuery, VendorResponse,
        },
    },
    errors::AppError,
    services::{
        catalog::item::ITEM_NOT_FOUND,
        master_data::{normalize_code, normalize_name, normalize_optional_text},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const VENDOR_NOT_FOUND: &str = "Không tìm thấy nhà cung cấp";
pub const VENDOR_NAME_REQUIRED: &str = "Vui lòng nhập tên nhà cung cấp (tối đa 255 ký tự)";
pub const INVALID_EMAIL: &str = "Email không hợp lệ";
pub const VENDOR_REFERENCED: &str = "Nhà cung cấp đã được sử dụng; hãy tắt thay vì xoá";
pub const VENDOR_ITEM_NOT_FOUND: &str = "Hàng hoá không có trong danh sách của nhà cung cấp";
pub const ITEM_INACTIVE: &str = "Hàng hoá đang tắt; hãy bật lại trước khi thêm vào danh sách";
pub const ITEM_NOT_STOCK_TRACKED: &str = "Hàng không quản lý tồn kho (vd nước RO tự sản xuất) \
     không mua được nên không thêm vào danh sách nhà cung cấp";

/// Trim + chữ thường; rỗng → không có email; sai định dạng → 422.
fn normalize_email(email: &str) -> Result<Option<String>, AppError> {
    let Some(email) = normalize_optional_text(email) else {
        return Ok(None);
    };
    let email = email.to_lowercase();
    if !email.validate_email() {
        return Err(AppError::Validation(INVALID_EMAIL.into()));
    }
    Ok(Some(email))
}

/// Nhà cung cấp và danh sách hàng được cung cấp.
pub struct VendorService<R: VendorRepo> {
    repo: R,
}

impl<R: VendorRepo> VendorService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<VendorView>,
        query: VendorListQuery,
    ) -> Result<Page<VendorResponse>, AppError> {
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
        _granted: Granted<VendorView>,
        id: Uuid,
    ) -> Result<VendorResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(VENDOR_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<VendorCreate>,
        actor: &Actor,
        req: CreateVendorRequest,
    ) -> Result<VendorResponse, AppError> {
        let text = |t: &Option<String>| t.as_deref().and_then(normalize_optional_text);
        let vendor = NewVendor {
            code: normalize_code(&req.code, VENDOR_CODE_MAX_CHARS)?,
            name: normalize_name(&req.name, VENDOR_NAME_MAX_CHARS, VENDOR_NAME_REQUIRED)?,
            alias: text(&req.alias),
            tax_code: text(&req.tax_code),
            address: text(&req.address),
            phone: text(&req.phone),
            email: req
                .email
                .as_deref()
                .map(normalize_email)
                .transpose()?
                .flatten(),
            notes: text(&req.notes),
        };
        let record = self.repo.create(vendor, &actor.audit_id()).await?;
        tracing::info!(actor = %actor.audit_id(), vendor_id = %record.id, "đã tạo nhà cung cấp");
        Ok(record.into())
    }

    /// Văn bản `""` = xoá giá trị.
    pub async fn update(
        &self,
        _granted: Granted<VendorUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateVendorRequest,
    ) -> Result<VendorResponse, AppError> {
        let text = |t: &Option<String>| t.as_deref().map(normalize_optional_text);
        let patch = VendorPatch {
            code: req
                .code
                .as_deref()
                .map(|c| normalize_code(c, VENDOR_CODE_MAX_CHARS))
                .transpose()?,
            name: req
                .name
                .as_deref()
                .map(|n| normalize_name(n, VENDOR_NAME_MAX_CHARS, VENDOR_NAME_REQUIRED))
                .transpose()?,
            alias: text(&req.alias),
            tax_code: text(&req.tax_code),
            address: text(&req.address),
            phone: text(&req.phone),
            email: req.email.as_deref().map(normalize_email).transpose()?,
            notes: text(&req.notes),
            is_active: req.is_active,
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }

        let record = self
            .repo
            .update(id, patch, &actor.audit_id())
            .await?
            .ok_or_else(|| AppError::NotFound(VENDOR_NOT_FOUND.into()))?;
        tracing::info!(actor = %actor.audit_id(), vendor_id = %id, "đã sửa nhà cung cấp");
        Ok(record.into())
    }

    /// Xoá kèm danh sách hàng; đã có phiếu mua hàng → 409.
    pub async fn delete(
        &self,
        _granted: Granted<VendorDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        match self.repo.delete(id, &actor.audit_id()).await? {
            VendorDeletion::Deleted => {}
            VendorDeletion::NotFound => return Err(AppError::NotFound(VENDOR_NOT_FOUND.into())),
            VendorDeletion::InUse(n) => {
                return Err(AppError::Conflict(format!(
                    "Nhà cung cấp đã có {n} phiếu mua hàng; hãy tắt thay vì xoá"
                )));
            }
            VendorDeletion::HasDocuments(n) => {
                return Err(AppError::Conflict(format!(
                    "Nhà cung cấp là nguồn của {n} tài liệu hàng hoá (MSDS, TDS...); hãy tắt thay vì xoá"
                )));
            }
            VendorDeletion::Referenced => {
                return Err(AppError::Conflict(VENDOR_REFERENCED.into()));
            }
        }
        tracing::info!(actor = %actor.audit_id(), vendor_id = %id, "đã xoá nhà cung cấp");
        Ok(())
    }

    pub async fn list_items(
        &self,
        _granted: Granted<VendorView>,
        vendor_id: Uuid,
        query: VendorItemListQuery,
    ) -> Result<Page<VendorItemResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let paged = self
            .repo
            .list_items(vendor_id, &filter, page)
            .await?
            .ok_or_else(|| AppError::NotFound(VENDOR_NOT_FOUND.into()))?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    /// Thêm hàng vào danh sách. Trả về `(dòng, có_thêm_mới)`.
    pub async fn put_item(
        &self,
        _granted: Granted<VendorUpdate>,
        actor: &Actor,
        vendor_id: Uuid,
        item_id: Uuid,
        req: PutVendorItemRequest,
    ) -> Result<(VendorItemResponse, bool), AppError> {
        let text = |t: &Option<String>| t.as_deref().and_then(normalize_optional_text);
        let names = VendorItemNames {
            vendor_item_code: text(&req.vendor_item_code),
            vendor_item_name: text(&req.vendor_item_name),
        };
        let (record, created) = match self
            .repo
            .put_item(vendor_id, item_id, &names, &actor.audit_id())
            .await?
        {
            VendorItemWrite::Done { record, created } => (record, created),
            VendorItemWrite::VendorNotFound => {
                return Err(AppError::NotFound(VENDOR_NOT_FOUND.into()));
            }
            VendorItemWrite::ItemNotFound => return Err(AppError::NotFound(ITEM_NOT_FOUND.into())),
            VendorItemWrite::ItemInactive => return Err(AppError::Conflict(ITEM_INACTIVE.into())),
            VendorItemWrite::ItemNotStockTracked => {
                return Err(AppError::Validation(ITEM_NOT_STOCK_TRACKED.into()));
            }
        };
        tracing::info!(
            actor = %actor.audit_id(), vendor_id = %vendor_id, item_id = %item_id, created,
            "đã thêm / sửa hàng trong danh sách nhà cung cấp"
        );
        Ok((record.into(), created))
    }

    pub async fn delete_item(
        &self,
        _granted: Granted<VendorUpdate>,
        actor: &Actor,
        vendor_id: Uuid,
        item_id: Uuid,
    ) -> Result<(), AppError> {
        if !self
            .repo
            .delete_item(vendor_id, item_id, &actor.audit_id())
            .await?
        {
            return Err(AppError::NotFound(VENDOR_ITEM_NOT_FOUND.into()));
        }
        tracing::info!(
            actor = %actor.audit_id(), vendor_id = %vendor_id, item_id = %item_id,
            "đã bỏ hàng khỏi danh sách nhà cung cấp"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::vendor::{VendorItemRecord, VendorRecord},
        pagination::{PageRequest, Paged},
        repositories::{
            RepoError,
            purchasing::{VendorFilter, VendorItemFilter},
        },
    };

    use super::*;

    #[derive(Default)]
    struct FakeVendors {
        created: Mutex<Vec<NewVendor>>,
        patches: Mutex<Vec<VendorPatch>>,
        deletion: Option<VendorDeletion>,
    }

    fn record(v: &NewVendor) -> VendorRecord {
        let now = chrono::Utc::now();
        VendorRecord {
            id: Uuid::now_v7(),
            code: v.code.clone(),
            name: v.name.clone(),
            alias: v.alias.clone(),
            tax_code: v.tax_code.clone(),
            address: v.address.clone(),
            phone: v.phone.clone(),
            email: v.email.clone(),
            notes: v.notes.clone(),
            is_active: true,
            created_at: now,
            updated_at: now,
        }
    }

    impl VendorRepo for FakeVendors {
        async fn list(
            &self,
            _: &VendorFilter,
            _: PageRequest,
        ) -> Result<Paged<VendorRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<VendorRecord>, RepoError> {
            Ok(None)
        }
        async fn create(&self, vendor: NewVendor, _: &str) -> Result<VendorRecord, RepoError> {
            let r = record(&vendor);
            self.created.lock().unwrap().push(vendor);
            Ok(r)
        }
        async fn update(
            &self,
            _: Uuid,
            patch: VendorPatch,
            _: &str,
        ) -> Result<Option<VendorRecord>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(Some(record(&NewVendor {
                code: "NCC01".into(),
                name: "x".into(),
                ..Default::default()
            })))
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<VendorDeletion, RepoError> {
            Ok(self.deletion.unwrap_or(VendorDeletion::Deleted))
        }
        async fn list_items(
            &self,
            _: Uuid,
            _: &VendorItemFilter,
            _: PageRequest,
        ) -> Result<Option<Paged<VendorItemRecord>>, RepoError> {
            Ok(None)
        }
        async fn put_item(
            &self,
            _: Uuid,
            _: Uuid,
            _: &VendorItemNames,
            _: &str,
        ) -> Result<VendorItemWrite, RepoError> {
            Ok(VendorItemWrite::ItemInactive)
        }
        async fn delete_item(&self, _: Uuid, _: Uuid, _: &str) -> Result<bool, RepoError> {
            Ok(false)
        }
    }

    fn create_req(email: Option<&str>) -> CreateVendorRequest {
        CreateVendorRequest {
            code: "  ncc-01 ".into(),
            name: "  Công ty Hoá chất A ".into(),
            alias: Some("   ".into()),
            tax_code: Some(" 0312345678 ".into()),
            address: None,
            phone: Some("".into()),
            email: email.map(Into::into),
            notes: None,
        }
    }

    #[tokio::test]
    async fn create_normalizes_code_text_and_email() {
        let svc = VendorService::new(FakeVendors::default());
        svc.create(
            Actor::System.require().unwrap(),
            &Actor::System,
            create_req(Some("  Sales@Hoachat.VN ")),
        )
        .await
        .unwrap();
        let created = svc.repo.created.lock().unwrap();
        let v = &created[0];
        assert_eq!(v.code, "NCC-01");
        assert_eq!(v.name, "Công ty Hoá chất A");
        assert_eq!(v.alias, None);
        assert_eq!(v.tax_code.as_deref(), Some("0312345678"));
        assert_eq!(v.phone, None);
        assert_eq!(v.email.as_deref(), Some("sales@hoachat.vn"));
    }

    #[tokio::test]
    async fn bad_email_and_empty_patch_are_rejected() {
        let svc = VendorService::new(FakeVendors::default());
        let err = svc
            .create(
                Actor::System.require().unwrap(),
                &Actor::System,
                create_req(Some("khong-phai-email")),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Validation(m) if m == INVALID_EMAIL),
            "{err:?}"
        );

        let empty = UpdateVendorRequest {
            code: None,
            name: None,
            alias: None,
            tax_code: None,
            address: None,
            phone: None,
            email: None,
            notes: None,
            is_active: None,
        };
        let err = svc
            .update(
                Actor::System.require().unwrap(),
                &Actor::System,
                Uuid::now_v7(),
                empty,
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == NOTHING_TO_UPDATE));
    }

    #[tokio::test]
    async fn patch_blank_text_clears_value() {
        let svc = VendorService::new(FakeVendors::default());
        let req = UpdateVendorRequest {
            code: None,
            name: None,
            alias: None,
            tax_code: None,
            address: Some("".into()),
            phone: None,
            email: Some(" ".into()),
            notes: None,
            is_active: None,
        };
        svc.update(
            Actor::System.require().unwrap(),
            &Actor::System,
            Uuid::now_v7(),
            req,
        )
        .await
        .unwrap();
        let patches = svc.repo.patches.lock().unwrap();
        assert_eq!(patches[0].address, Some(None));
        assert_eq!(patches[0].email, Some(None));
        assert_eq!(patches[0].alias, None);
    }

    #[tokio::test]
    async fn delete_in_use_and_item_errors_map_to_http_codes() {
        let svc = VendorService::new(FakeVendors {
            deletion: Some(VendorDeletion::InUse(3)),
            ..Default::default()
        });
        let err = svc
            .delete(
                Actor::System.require().unwrap(),
                &Actor::System,
                Uuid::now_v7(),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m.contains("3 phiếu mua hàng")));

        let err = svc
            .put_item(
                Actor::System.require().unwrap(),
                &Actor::System,
                Uuid::now_v7(),
                Uuid::now_v7(),
                PutVendorItemRequest::default(),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m == ITEM_INACTIVE));

        let err = svc
            .delete_item(
                Actor::System.require().unwrap(),
                &Actor::System,
                Uuid::now_v7(),
                Uuid::now_v7(),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == VENDOR_ITEM_NOT_FOUND));
    }
}
