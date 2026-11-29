use domain::{
    permissions::{WarehouseCreate, WarehouseDelete, WarehouseUpdate, WarehouseView},
    repositories::warehouse::{NewZone, ZonePatch, ZoneRepo},
};
use uuid::Uuid;

use super::{
    ChildMessages, DeletionMessages, child_result, deletion_result, normalize_code, normalize_name,
};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        warehouse::{CreateZoneRequest, UpdateZoneRequest, ZoneListQuery, ZoneResponse},
    },
    errors::AppError,
    services::user_service::NOTHING_TO_UPDATE,
};

pub const ZONE_NOT_FOUND: &str = "Không tìm thấy khu vực";
pub const ZONE_NAME_REQUIRED: &str = "Vui lòng nhập tên khu vực (tối đa 150 ký tự)";
pub const LOCATION_INACTIVE: &str = "Kho đang ngưng hoạt động; hãy bật kho trước";

const WRITE: ChildMessages = ChildMessages {
    not_found: ZONE_NOT_FOUND,
    parent_not_found: "Kho không tồn tại",
    parent_inactive: LOCATION_INACTIVE,
};

const DELETION: DeletionMessages = DeletionMessages {
    not_found: ZONE_NOT_FOUND,
    has_children: |n| format!("Khu vực còn {n} vị trí; hãy xoá các vị trí trước hoặc tắt khu vực"),
    referenced: "Khu vực đang được sử dụng; hãy tắt khu vực thay vì xoá",
};

/// Khu vực trong kho. Không chuyển sang kho khác; tạo / bật lại khi kho đang tắt → 409.
pub struct ZoneService<R: ZoneRepo> {
    repo: R,
}

impl<R: ZoneRepo> ZoneService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<WarehouseView>,
        query: ZoneListQuery,
    ) -> Result<Page<ZoneResponse>, AppError> {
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
    ) -> Result<ZoneResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(ZONE_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<WarehouseCreate>,
        actor: &Actor,
        req: CreateZoneRequest,
    ) -> Result<ZoneResponse, AppError> {
        let zone = NewZone {
            location_id: req.location_id,
            code: normalize_code(&req.code)?,
            name: normalize_name(&req.name, ZONE_NAME_REQUIRED)?,
            zone_type: req.zone_type,
        };
        let written = self.repo.create(zone, &actor.audit_id()).await?;
        let zone: ZoneResponse = child_result(written, &WRITE)?;
        tracing::info!(actor = %actor.audit_id(), zone_id = %zone.id, "đã tạo khu vực");
        Ok(zone)
    }

    pub async fn update(
        &self,
        _granted: Granted<WarehouseUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateZoneRequest,
    ) -> Result<ZoneResponse, AppError> {
        let patch = ZonePatch {
            code: req.code.as_deref().map(normalize_code).transpose()?,
            name: req
                .name
                .as_deref()
                .map(|n| normalize_name(n, ZONE_NAME_REQUIRED))
                .transpose()?,
            zone_type: req.zone_type,
            is_active: req.is_active,
        };
        if patch.code.is_none()
            && patch.name.is_none()
            && patch.zone_type.is_none()
            && patch.is_active.is_none()
        {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }

        let written = self.repo.update(id, patch, &actor.audit_id()).await?;
        let zone = child_result(written, &WRITE)?;
        tracing::info!(actor = %actor.audit_id(), zone_id = %id, "đã sửa khu vực");
        Ok(zone)
    }

    pub async fn delete(
        &self,
        _granted: Granted<WarehouseDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        deletion_result(self.repo.delete(id, &actor.audit_id()).await?, &DELETION)?;
        tracing::info!(actor = %actor.audit_id(), zone_id = %id, "đã xoá khu vực");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::warehouse::{ZoneRecord, ZoneType},
        pagination::{PageRequest, Paged},
        repositories::{
            RepoError,
            warehouse::{ChildWrite, WarehouseDeletion, ZoneFilter},
        },
    };

    use super::*;

    /// Ghi lại input; `create` → kho không tồn tại, `update` → kho đang tắt, `delete` → bị tham chiếu.
    #[derive(Default)]
    struct FakeZones {
        created: Mutex<Vec<NewZone>>,
        patches: Mutex<Vec<ZonePatch>>,
    }

    impl ZoneRepo for FakeZones {
        async fn list(
            &self,
            _: &ZoneFilter,
            _: PageRequest,
        ) -> Result<Paged<ZoneRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<ZoneRecord>, RepoError> {
            Ok(None)
        }
        async fn create(
            &self,
            zone: NewZone,
            _: &str,
        ) -> Result<ChildWrite<ZoneRecord>, RepoError> {
            self.created.lock().unwrap().push(zone);
            Ok(ChildWrite::ParentNotFound)
        }
        async fn update(
            &self,
            _: Uuid,
            patch: ZonePatch,
            _: &str,
        ) -> Result<ChildWrite<ZoneRecord>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(ChildWrite::ParentInactive)
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<WarehouseDeletion, RepoError> {
            Ok(WarehouseDeletion::Referenced)
        }
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require::<P>().unwrap()
    }

    #[tokio::test]
    async fn create_normalizes_and_maps_missing_location() {
        let svc = ZoneService::new(FakeZones::default());
        let err = svc
            .create(
                grant(),
                &Actor::System,
                CreateZoneRequest {
                    location_id: Uuid::now_v7(),
                    code: " a1 ".into(),
                    name: " Nguyên liệu ".into(),
                    zone_type: ZoneType::RawMaterial,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Validation(m) if m == "Kho không tồn tại"),
            "{err:?}"
        );
        let created = svc.repo.created.lock().unwrap();
        assert_eq!(
            (created[0].code.as_str(), created[0].name.as_str()),
            ("A1", "Nguyên liệu")
        );
    }

    #[tokio::test]
    async fn reactivating_under_inactive_location_is_conflict() {
        let svc = ZoneService::new(FakeZones::default());
        let req = |is_active| UpdateZoneRequest {
            code: None,
            name: None,
            zone_type: None,
            is_active,
        };
        let err = svc
            .update(grant(), &Actor::System, Uuid::now_v7(), req(Some(true)))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m) if m == LOCATION_INACTIVE),
            "{err:?}"
        );

        let err = svc
            .update(grant(), &Actor::System, Uuid::now_v7(), req(None))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Validation(m) if m == NOTHING_TO_UPDATE),
            "{err:?}"
        );
        assert_eq!(
            svc.repo.patches.lock().unwrap().len(),
            1,
            "patch rỗng không xuống repo"
        );

        let err = svc
            .delete(grant(), &Actor::System, Uuid::now_v7())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Conflict(_)), "{err:?}");
    }
}
