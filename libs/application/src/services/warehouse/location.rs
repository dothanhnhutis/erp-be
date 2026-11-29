use domain::{
    permissions::{WarehouseCreate, WarehouseDelete, WarehouseUpdate, WarehouseView},
    repositories::warehouse::{LocationPatch, LocationRepo, NewLocation},
};
use uuid::Uuid;

use super::{DeletionMessages, deletion_result, normalize_code, normalize_name};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        warehouse::{
            CreateLocationRequest, LocationListQuery, LocationResponse, UpdateLocationRequest,
        },
    },
    errors::AppError,
    services::{master_data::normalize_optional_text, user_service::NOTHING_TO_UPDATE},
};

pub const LOCATION_NOT_FOUND: &str = "Không tìm thấy kho";
pub const LOCATION_NAME_REQUIRED: &str = "Vui lòng nhập tên kho (tối đa 150 ký tự)";

const DELETION: DeletionMessages = DeletionMessages {
    not_found: LOCATION_NOT_FOUND,
    has_children: |n| format!("Kho còn {n} khu vực; hãy xoá các khu vực trước hoặc tắt kho"),
    referenced: "Kho đang được sử dụng; hãy tắt kho thay vì xoá",
};

/// Kho (cấp cao nhất). Tắt kho không sửa cờ của khu vực / vị trí bên trong, nhưng chúng
/// thành "không dùng được" cho tới khi bật lại kho.
pub struct LocationService<R: LocationRepo> {
    repo: R,
}

impl<R: LocationRepo> LocationService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<WarehouseView>,
        query: LocationListQuery,
    ) -> Result<Page<LocationResponse>, AppError> {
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
    ) -> Result<LocationResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(LOCATION_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<WarehouseCreate>,
        actor: &Actor,
        req: CreateLocationRequest,
    ) -> Result<LocationResponse, AppError> {
        let location = NewLocation {
            code: normalize_code(&req.code)?,
            name: normalize_name(&req.name, LOCATION_NAME_REQUIRED)?,
            address: req.address.as_deref().and_then(normalize_optional_text),
        };
        let record = self.repo.create(location, &actor.audit_id()).await?;
        tracing::info!(actor = %actor.audit_id(), location_id = %record.id, "đã tạo kho");
        Ok(record.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<WarehouseUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateLocationRequest,
    ) -> Result<LocationResponse, AppError> {
        let patch = LocationPatch {
            code: req.code.as_deref().map(normalize_code).transpose()?,
            name: req
                .name
                .as_deref()
                .map(|n| normalize_name(n, LOCATION_NAME_REQUIRED))
                .transpose()?,
            // "" → xoá địa chỉ.
            address: req.address.as_deref().map(normalize_optional_text),
            is_active: req.is_active,
        };
        if patch.code.is_none()
            && patch.name.is_none()
            && patch.address.is_none()
            && patch.is_active.is_none()
        {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }

        let record = self
            .repo
            .update(id, patch, &actor.audit_id())
            .await?
            .ok_or_else(|| AppError::NotFound(LOCATION_NOT_FOUND.into()))?;
        tracing::info!(actor = %actor.audit_id(), location_id = %id, "đã sửa kho");
        Ok(record.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<WarehouseDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        deletion_result(self.repo.delete(id, &actor.audit_id()).await?, &DELETION)?;
        tracing::info!(actor = %actor.audit_id(), location_id = %id, "đã xoá kho");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::Utc;
    use domain::{
        entities::warehouse::LocationRecord,
        pagination::{PageRequest, Paged},
        repositories::{
            RepoError,
            warehouse::{LocationFilter, WarehouseDeletion},
        },
    };

    use super::*;

    #[derive(Default)]
    struct FakeLocations {
        created: Mutex<Vec<NewLocation>>,
        patches: Mutex<Vec<LocationPatch>>,
        deletion: Option<WarehouseDeletion>,
    }

    fn record() -> LocationRecord {
        let now = Utc::now();
        LocationRecord {
            id: Uuid::now_v7(),
            code: "KHO01".into(),
            name: "Kho chính".into(),
            address: None,
            is_active: true,
            is_usable: true,
            zone_count: 0,
            bin_count: 0,
            created_at: now,
            updated_at: now,
        }
    }

    impl LocationRepo for FakeLocations {
        async fn list(
            &self,
            _: &LocationFilter,
            _: PageRequest,
        ) -> Result<Paged<LocationRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<LocationRecord>, RepoError> {
            Ok(None)
        }
        async fn create(
            &self,
            location: NewLocation,
            _: &str,
        ) -> Result<LocationRecord, RepoError> {
            self.created.lock().unwrap().push(location);
            Ok(record())
        }
        async fn update(
            &self,
            _: Uuid,
            patch: LocationPatch,
            _: &str,
        ) -> Result<Option<LocationRecord>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(Some(record()))
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<WarehouseDeletion, RepoError> {
            Ok(self.deletion.unwrap_or(WarehouseDeletion::Deleted))
        }
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require::<P>().unwrap()
    }

    #[tokio::test]
    async fn create_normalizes_input() {
        let svc = LocationService::new(FakeLocations::default());
        svc.create(
            grant(),
            &Actor::System,
            CreateLocationRequest {
                code: " kho-01 ".into(),
                name: "  Kho chính ".into(),
                address: Some("   ".into()),
            },
        )
        .await
        .unwrap();
        let created = svc.repo.created.lock().unwrap();
        assert_eq!(
            (
                created[0].code.as_str(),
                created[0].name.as_str(),
                created[0].address.as_deref()
            ),
            ("KHO-01", "Kho chính", None)
        );
    }

    #[tokio::test]
    async fn update_clears_address_and_rejects_empty_patch() {
        let svc = LocationService::new(FakeLocations::default());
        let req = |address: Option<&str>| UpdateLocationRequest {
            code: None,
            name: None,
            address: address.map(str::to_owned),
            is_active: None,
        };
        svc.update(grant(), &Actor::System, Uuid::now_v7(), req(Some(" ")))
            .await
            .unwrap();
        assert_eq!(svc.repo.patches.lock().unwrap()[0].address, Some(None));

        let err = svc
            .update(grant(), &Actor::System, Uuid::now_v7(), req(None))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Validation(m) if m == NOTHING_TO_UPDATE),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn delete_with_zones_is_conflict() {
        let svc = LocationService::new(FakeLocations {
            deletion: Some(WarehouseDeletion::HasChildren(2)),
            ..Default::default()
        });
        let err = svc
            .delete(grant(), &Actor::System, Uuid::now_v7())
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m) if m.starts_with("Kho còn 2 khu vực")),
            "{err:?}"
        );
    }
}
