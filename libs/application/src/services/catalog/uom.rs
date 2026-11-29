use domain::{
    permissions::{ItemCreate, ItemDelete, ItemUpdate, ItemView},
    repositories::item::{NewUom, UomDeletion, UomPatch, UomRepo},
};
use uuid::Uuid;

use super::{UOM_CODE_MAX_CHARS, UOM_NAME_MAX_CHARS, check_positive_decimal};
use crate::{
    authz::{Actor, Granted},
    dto::{
        item::{CreateUomRequest, UomListQuery, UomResponse, UpdateUomRequest},
        pagination::Page,
    },
    errors::{AppError, SYSTEM_UOM_PROTECTED, UOM_NOT_FOUND},
    services::{
        master_data::{normalize_code, normalize_name},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const UOM_NAME_REQUIRED: &str = "Vui lòng nhập tên đơn vị tính (tối đa 100 ký tự)";
pub const RATIO_REQUIRED: &str = "Vui lòng nhập ratio_to_anchor: số đơn vị mốc (g / mL / mm / cái) \
     trong 1 đơn vị này";
pub const PACK_HAS_NO_RATIO: &str = "Đơn vị bao bì (PACK) không có tỉ lệ chung; \
     hãy khai báo hệ số quy đổi theo từng hàng hoá";
pub const INVALID_RATIO: &str =
    "Tỉ lệ phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 6 chữ số thập phân";
pub const UOM_REFERENCED: &str = "Đơn vị tính đã được sử dụng; hãy tắt thay vì xoá";

/// Đơn vị tính. Đơn vị chuẩn (`is_system`) do `erp-seeder system` tạo, chỉ đổi được tên và
/// bật/tắt. Không đổi nhóm / tỉ lệ của bất kỳ đơn vị nào sau khi tạo.
pub struct UomService<R: UomRepo> {
    repo: R,
}

impl<R: UomRepo> UomService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<ItemView>,
        query: UomListQuery,
    ) -> Result<Page<UomResponse>, AppError> {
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
        _granted: Granted<ItemView>,
        id: Uuid,
    ) -> Result<UomResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(UOM_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<ItemCreate>,
        actor: &Actor,
        req: CreateUomRequest,
    ) -> Result<UomResponse, AppError> {
        let ratio_to_anchor = match (req.dimension.has_ratio(), req.ratio_to_anchor) {
            (true, Some(ratio)) => Some(check_positive_decimal(ratio, INVALID_RATIO)?),
            (true, None) => return Err(AppError::Validation(RATIO_REQUIRED.into())),
            (false, Some(_)) => return Err(AppError::Validation(PACK_HAS_NO_RATIO.into())),
            (false, None) => None,
        };
        let uom = NewUom {
            code: normalize_code(&req.code, UOM_CODE_MAX_CHARS)?,
            name: normalize_name(&req.name, UOM_NAME_MAX_CHARS, UOM_NAME_REQUIRED)?,
            dimension: req.dimension,
            ratio_to_anchor,
        };
        let record = self.repo.create(uom, &actor.audit_id()).await?;
        tracing::info!(actor = %actor.audit_id(), uom_id = %record.id, "đã tạo đơn vị tính");
        Ok(record.into())
    }

    /// Đổi mã đơn vị chuẩn → 409 (trigger DB chặn).
    pub async fn update(
        &self,
        _granted: Granted<ItemUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateUomRequest,
    ) -> Result<UomResponse, AppError> {
        let patch = UomPatch {
            code: req
                .code
                .as_deref()
                .map(|c| normalize_code(c, UOM_CODE_MAX_CHARS))
                .transpose()?,
            name: req
                .name
                .as_deref()
                .map(|n| normalize_name(n, UOM_NAME_MAX_CHARS, UOM_NAME_REQUIRED))
                .transpose()?,
            is_active: req.is_active,
        };
        if patch.code.is_none() && patch.name.is_none() && patch.is_active.is_none() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }

        let record = self
            .repo
            .update(id, patch, &actor.audit_id())
            .await?
            .ok_or_else(|| AppError::NotFound(UOM_NOT_FOUND.into()))?;
        tracing::info!(actor = %actor.audit_id(), uom_id = %id, "đã sửa đơn vị tính");
        Ok(record.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<ItemDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        match self.repo.delete(id, &actor.audit_id()).await? {
            UomDeletion::Deleted => {}
            UomDeletion::NotFound => return Err(AppError::NotFound(UOM_NOT_FOUND.into())),
            UomDeletion::System => return Err(AppError::Conflict(SYSTEM_UOM_PROTECTED.into())),
            UomDeletion::InUse(n) => {
                return Err(AppError::Conflict(format!(
                    "Đơn vị tính đang được {n} hàng hoá sử dụng; hãy tắt thay vì xoá"
                )));
            }
            UomDeletion::Referenced => return Err(AppError::Conflict(UOM_REFERENCED.into())),
        }
        tracing::info!(actor = %actor.audit_id(), uom_id = %id, "đã xoá đơn vị tính");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{str::FromStr, sync::Mutex};

    use chrono::Utc;
    use domain::{
        entities::item::{UomDimension, UomRecord},
        pagination::{PageRequest, Paged},
        repositories::{RepoError, item::UomFilter},
    };
    use rust_decimal::Decimal;

    use super::*;

    #[derive(Default)]
    struct FakeUoms {
        created: Mutex<Vec<NewUom>>,
        deletion: Option<UomDeletion>,
    }

    fn record() -> UomRecord {
        let now = Utc::now();
        UomRecord {
            id: Uuid::now_v7(),
            code: "THUNG".into(),
            name: "Thùng".into(),
            dimension: UomDimension::Pack,
            ratio_to_anchor: None,
            is_system: false,
            is_active: true,
            created_at: now,
            updated_at: now,
        }
    }

    impl UomRepo for FakeUoms {
        async fn list(&self, _: &UomFilter, _: PageRequest) -> Result<Paged<UomRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<UomRecord>, RepoError> {
            Ok(None)
        }
        async fn create(&self, uom: NewUom, _: &str) -> Result<UomRecord, RepoError> {
            self.created.lock().unwrap().push(uom);
            Ok(record())
        }
        async fn update(
            &self,
            _: Uuid,
            _: UomPatch,
            _: &str,
        ) -> Result<Option<UomRecord>, RepoError> {
            Ok(Some(record()))
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<UomDeletion, RepoError> {
            Ok(self.deletion.unwrap_or(UomDeletion::Deleted))
        }
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require::<P>().unwrap()
    }

    fn req(dimension: UomDimension, ratio: Option<&str>) -> CreateUomRequest {
        CreateUomRequest {
            code: " lang ".into(),
            name: " Lạng ".into(),
            dimension,
            ratio_to_anchor: ratio.map(|r| Decimal::from_str(r).unwrap()),
        }
    }

    async fn create_err(svc: &UomService<FakeUoms>, r: CreateUomRequest) -> String {
        match svc.create(grant(), &Actor::System, r).await {
            Err(AppError::Validation(m)) => m,
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn ratio_is_required_except_for_pack() {
        let svc = UomService::new(FakeUoms::default());
        svc.create(
            grant(),
            &Actor::System,
            req(UomDimension::Mass, Some("100.000")),
        )
        .await
        .unwrap();
        svc.create(grant(), &Actor::System, req(UomDimension::Pack, None))
            .await
            .unwrap();
        {
            let created = svc.repo.created.lock().unwrap();
            assert_eq!(
                (created[0].code.as_str(), created[0].name.as_str()),
                ("LANG", "Lạng")
            );
            assert_eq!(created[0].ratio_to_anchor.unwrap().to_string(), "100");
            assert_eq!(created[1].ratio_to_anchor, None);
        }

        assert_eq!(
            create_err(&svc, req(UomDimension::Mass, None)).await,
            RATIO_REQUIRED
        );
        assert_eq!(
            create_err(&svc, req(UomDimension::Pack, Some("24"))).await,
            PACK_HAS_NO_RATIO
        );
        assert_eq!(
            create_err(&svc, req(UomDimension::Volume, Some("0"))).await,
            INVALID_RATIO
        );
    }

    #[tokio::test]
    async fn empty_patch_and_deletion_results() {
        let svc = UomService::new(FakeUoms::default());
        let empty = UpdateUomRequest {
            code: None,
            name: None,
            is_active: None,
        };
        assert!(matches!(
            svc.update(grant(), &Actor::System, Uuid::now_v7(), empty).await,
            Err(AppError::Validation(m)) if m == NOTHING_TO_UPDATE
        ));

        for (deletion, expected) in [
            (UomDeletion::System, SYSTEM_UOM_PROTECTED.to_owned()),
            (
                UomDeletion::InUse(3),
                "Đơn vị tính đang được 3 hàng hoá sử dụng; hãy tắt thay vì xoá".to_owned(),
            ),
            (UomDeletion::Referenced, UOM_REFERENCED.to_owned()),
        ] {
            let svc = UomService::new(FakeUoms {
                deletion: Some(deletion),
                ..Default::default()
            });
            assert!(matches!(
                svc.delete(grant(), &Actor::System, Uuid::now_v7()).await,
                Err(AppError::Conflict(m)) if m == expected
            ));
        }
    }
}
