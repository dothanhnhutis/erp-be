use domain::{
    cache::PermissionCache,
    entities::role::RoleRecord,
    permissions::{self, RoleCreate, RoleDelete, RoleUpdate, RoleView},
    repositories::{NewRole, RoleAdminRepo, RoleDeletion, RolePatch},
};
use uuid::Uuid;

use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        role::{
            CreateRoleRequest, PermissionResponse, ROLE_NAME_MAX_CHARS, RoleDetailResponse,
            RoleListQuery, RoleSummaryResponse, UpdateRoleRequest,
        },
    },
    errors::{AppError, PERMISSION_NOT_FOUND, SYSTEM_ROLE_PROTECTED},
    services::user_service::NOTHING_TO_UPDATE,
};

pub const ROLE_NOT_FOUND: &str = "Không tìm thấy vai trò";
pub const ROLE_NAME_REQUIRED: &str = "Vui lòng nhập tên vai trò";
pub const PERMISSION_ESCALATION: &str = "Không thể cấp quyền vượt quá quyền của bạn";
pub const ROLE_REFERENCED: &str =
    "Vai trò đang được dữ liệu khác tham chiếu; hãy vô hiệu hoá thay vì xoá";
pub const ROLE_TOO_POWERFUL: &str =
    "Không thể thao tác trên vai trò có quyền vượt quá quyền của bạn";

/// Quản trị vai trò.
///
/// - Chống leo thang: chỉ tạo / sửa / xoá vai trò có tập quyền (cũ và mới) ⊆ quyền của actor.
/// - Vai trò hệ thống (`code` có giá trị): chỉ đổi tên + mô tả.
/// - Đổi quyền / trạng thái → `bump_version` cache quyền: mọi user có vai trò này nhận quyền mới ngay.
/// - Xoá thật (lịch sử còn trong audit_logs): chặn khi còn user (chưa xoá) đang được gán.
pub struct RoleService<RR, PC>
where
    RR: RoleAdminRepo,
    PC: PermissionCache,
{
    repo: RR,
    perm_cache: PC,
}

impl<RR, PC> RoleService<RR, PC>
where
    RR: RoleAdminRepo,
    PC: PermissionCache,
{
    pub fn new(repo: RR, perm_cache: PC) -> Self {
        Self { repo, perm_cache }
    }

    pub async fn list(
        &self,
        _granted: Granted<RoleView>,
        query: RoleListQuery,
    ) -> Result<Page<RoleSummaryResponse>, AppError> {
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
        _granted: Granted<RoleView>,
        id: Uuid,
    ) -> Result<RoleDetailResponse, AppError> {
        Ok(self.existing(id).await?.into())
    }

    pub async fn create(
        &self,
        _granted: Granted<RoleCreate>,
        actor: &Actor,
        req: CreateRoleRequest,
    ) -> Result<RoleDetailResponse, AppError> {
        let name = normalize_name(req.name)?;
        let permission_codes = normalize_codes(req.permission_codes)?;
        ensure_grantable(actor, &permission_codes)?;

        let role = self
            .repo
            .create(
                NewRole {
                    name,
                    description: req.description.map(|d| d.trim().to_owned()).unwrap_or_default(),
                    permission_codes,
                },
                &actor.audit_id(),
            )
            .await?;
        tracing::info!(actor = %actor.audit_id(), role_id = %role.id, "đã tạo vai trò");
        Ok(role.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<RoleUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateRoleRequest,
    ) -> Result<RoleDetailResponse, AppError> {
        let name = req.name.map(normalize_name).transpose()?;
        let description = req.description.map(|d| d.trim().to_owned());
        let permission_codes = req.permission_codes.map(normalize_codes).transpose()?;
        if name.is_none() && description.is_none() && req.status.is_none() && permission_codes.is_none() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }

        let current = self.existing(id).await?;
        if current.is_system() && (req.status.is_some() || permission_codes.is_some()) {
            return Err(AppError::Conflict(SYSTEM_ROLE_PROTECTED.into()));
        }
        ensure_within(actor, &current)?;
        if let Some(codes) = &permission_codes {
            ensure_grantable(actor, codes)?;
        }

        let access_changed = req.status.is_some() || permission_codes.is_some();
        let patch = RolePatch {
            name,
            description,
            status: req.status,
            permission_codes,
        };
        let role = self
            .repo
            .update(id, patch, &actor.audit_id())
            .await?
            .ok_or_else(|| AppError::NotFound(ROLE_NOT_FOUND.into()))?;

        if access_changed {
            self.refresh_permissions().await;
        }
        tracing::info!(actor = %actor.audit_id(), role_id = %id, access_changed, "đã sửa vai trò");
        Ok(role.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<RoleDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        let current = self.existing(id).await?;
        if current.is_system() {
            return Err(AppError::Conflict(SYSTEM_ROLE_PROTECTED.into()));
        }
        ensure_within(actor, &current)?;

        match self.repo.delete(id, &actor.audit_id()).await? {
            RoleDeletion::Deleted => {
                tracing::info!(actor = %actor.audit_id(), role_id = %id, "đã xoá vai trò");
                Ok(())
            }
            RoleDeletion::NotFound => Err(AppError::NotFound(ROLE_NOT_FOUND.into())),
            RoleDeletion::System => Err(AppError::Conflict(SYSTEM_ROLE_PROTECTED.into())),
            RoleDeletion::InUse { users } => Err(AppError::Conflict(format!(
                "Vai trò đang được gán cho {users} người dùng; hãy gỡ vai trò khỏi họ trước khi xoá"
            ))),
            RoleDeletion::Referenced => Err(AppError::Conflict(ROLE_REFERENCED.into())),
        }
    }

    /// Danh mục quyền để frontend dựng ô chọn.
    pub async fn permissions(
        &self,
        _granted: Granted<RoleView>,
    ) -> Result<Vec<PermissionResponse>, AppError> {
        Ok(self
            .repo
            .list_permissions()
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    async fn existing(&self, id: Uuid) -> Result<RoleRecord, AppError> {
        self.repo
            .find(id)
            .await?
            .ok_or_else(|| AppError::NotFound(ROLE_NOT_FOUND.into()))
    }

    async fn refresh_permissions(&self) {
        if let Err(e) = self.perm_cache.bump_version().await {
            tracing::warn!("bump version cache quyền lỗi: {e}");
        }
    }
}

fn normalize_name(name: String) -> Result<String, AppError> {
    let name = name.trim().to_owned();
    if name.is_empty() || name.chars().count() > ROLE_NAME_MAX_CHARS {
        return Err(AppError::Validation(ROLE_NAME_REQUIRED.into()));
    }
    Ok(name)
}

/// Trim, loại trùng, sắp xếp; mã không có trong danh mục của code → 422.
fn normalize_codes(codes: Vec<String>) -> Result<Vec<String>, AppError> {
    let mut codes: Vec<String> = codes.into_iter().map(|c| c.trim().to_owned()).collect();
    codes.sort_unstable();
    codes.dedup();
    if let Some(unknown) = codes
        .iter()
        .find(|c| !permissions::ALL.iter().any(|p| p.code == c.as_str()))
    {
        return Err(AppError::Validation(format!("{PERMISSION_NOT_FOUND}: {unknown}")));
    }
    Ok(codes)
}

fn ensure_grantable(actor: &Actor, codes: &[String]) -> Result<(), AppError> {
    if let Some(code) = codes.iter().find(|c| !actor.has(c)) {
        tracing::info!(actor = %actor.audit_id(), permission = %code, "từ chối: cấp quyền vượt quyền");
        return Err(AppError::Forbidden(PERMISSION_ESCALATION.into()));
    }
    Ok(())
}

fn ensure_within(actor: &Actor, role: &RoleRecord) -> Result<(), AppError> {
    if role.permission_codes.iter().any(|c| !actor.has(c)) {
        return Err(AppError::Forbidden(ROLE_TOO_POWERFUL.into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::Utc;
    use domain::{
        entities::role::RoleStatus,
        pagination::{PageRequest, Paged},
        permissions::{Permission, codes},
        repositories::{PermissionInfo, RepoError, RoleFilter},
    };

    use super::*;
    use crate::test_support::FakePermCache;

    /// `role`: vai trò mà `find` trả về (None = không tồn tại); `deletion`: kết quả xoá.
    #[derive(Default)]
    struct FakeRoles {
        role: Option<RoleRecord>,
        deletion: Option<RoleDeletion>,
        created: Mutex<Vec<NewRole>>,
        patches: Mutex<Vec<RolePatch>>,
    }

    fn record(code: Option<&str>, perms: &[&str]) -> RoleRecord {
        let now = Utc::now();
        RoleRecord {
            id: Uuid::now_v7(),
            code: code.map(str::to_owned),
            name: "Kế toán".into(),
            description: String::new(),
            status: RoleStatus::Active,
            permission_codes: perms.iter().map(|c| c.to_string()).collect(),
            user_count: 0,
            created_at: now,
            updated_at: now,
        }
    }

    impl RoleAdminRepo for FakeRoles {
        async fn list(&self, _: &RoleFilter, _: PageRequest) -> Result<Paged<RoleRecord>, RepoError> {
            Ok(Paged {
                items: self.role.clone().into_iter().collect(),
                total: 1,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<RoleRecord>, RepoError> {
            Ok(self.role.clone())
        }
        async fn create(&self, role: NewRole, _: &str) -> Result<RoleRecord, RepoError> {
            let rec = RoleRecord {
                name: role.name.clone(),
                permission_codes: role.permission_codes.clone(),
                ..record(None, &[])
            };
            self.created.lock().unwrap().push(role);
            Ok(rec)
        }
        async fn update(
            &self,
            _: Uuid,
            patch: RolePatch,
            _: &str,
        ) -> Result<Option<RoleRecord>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(self.role.clone())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<RoleDeletion, RepoError> {
            Ok(self.deletion.unwrap_or(RoleDeletion::Deleted))
        }
        async fn list_permissions(&self) -> Result<Vec<PermissionInfo>, RepoError> {
            Ok(vec![])
        }
    }

    fn service(roles: FakeRoles) -> RoleService<FakeRoles, FakePermCache> {
        RoleService::new(roles, FakePermCache::default())
    }

    fn with_role(role: RoleRecord) -> FakeRoles {
        FakeRoles {
            role: Some(role),
            ..Default::default()
        }
    }

    fn actor(codes: &[&str]) -> Actor {
        Actor::user(Uuid::now_v7(), codes.iter().map(|c| c.to_string()))
    }

    fn grant<P: Permission>(actor: &Actor) -> Granted<P> {
        actor.require::<P>().unwrap()
    }

    fn create_req(name: &str, codes: &[&str]) -> CreateRoleRequest {
        CreateRoleRequest {
            name: name.into(),
            description: Some("  Mô tả  ".into()),
            permission_codes: codes.iter().map(|c| c.to_string()).collect(),
        }
    }

    fn update_req(codes: Option<&[&str]>) -> UpdateRoleRequest {
        UpdateRoleRequest {
            name: None,
            description: None,
            status: None,
            permission_codes: codes.map(|c| c.iter().map(|x| x.to_string()).collect()),
        }
    }

    #[tokio::test]
    async fn create_normalizes_and_checks_codes() {
        let svc = service(FakeRoles::default());
        let actor = actor(&[codes::ROLE_CREATE, codes::USER_VIEW, codes::USER_UPDATE]);

        svc.create(
            grant(&actor),
            &actor,
            create_req("  Nhân sự  ", &[codes::USER_VIEW, " USER_UPDATE ", codes::USER_VIEW]),
        )
        .await
        .unwrap();
        {
            let created = svc.repo.created.lock().unwrap();
            assert_eq!(created[0].name, "Nhân sự");
            assert_eq!(created[0].description, "Mô tả");
            assert_eq!(created[0].permission_codes, [codes::USER_UPDATE, codes::USER_VIEW]);
        }

        let err = svc
            .create(grant(&actor), &actor, create_req("X", &["KHONG_CO"]))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m.contains("KHONG_CO")), "{err:?}");

        let err = svc
            .create(grant(&actor), &actor, create_req("   ", &[]))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == ROLE_NAME_REQUIRED), "{err:?}");
    }

    #[tokio::test]
    async fn cannot_grant_permissions_actor_lacks() {
        let svc = service(FakeRoles::default());
        let actor = actor(&[codes::ROLE_CREATE]);
        let err = svc
            .create(grant(&actor), &actor, create_req("X", &[codes::USER_DELETE]))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Forbidden(m) if m == PERMISSION_ESCALATION), "{err:?}");
        assert!(svc.repo.created.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn system_role_only_renames() {
        let svc = service(with_role(record(Some("SUPER_ADMIN"), &[])));
        let actor = Actor::System;

        let err = svc
            .update(grant(&actor), &actor, Uuid::now_v7(), update_req(Some(&[])))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m == SYSTEM_ROLE_PROTECTED), "{err:?}");

        let mut status = update_req(None);
        status.status = Some(RoleStatus::Deactivated);
        let err = svc
            .update(grant(&actor), &actor, Uuid::now_v7(), status)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Conflict(_)), "{err:?}");

        let mut rename = update_req(None);
        rename.name = Some("Quản trị viên".into());
        svc.update(grant(&actor), &actor, Uuid::now_v7(), rename)
            .await
            .unwrap();
        assert_eq!(svc.perm_cache.bumps(), 0);

        let err = svc
            .delete(grant(&actor), &actor, Uuid::now_v7())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Conflict(_)), "{err:?}");
    }

    #[tokio::test]
    async fn cannot_edit_role_more_powerful_than_actor() {
        let svc = service(with_role(record(None, &[codes::USER_DELETE])));
        let actor = actor(&[codes::ROLE_UPDATE, codes::ROLE_DELETE]);

        let mut rename = update_req(None);
        rename.name = Some("X".into());
        let err = svc
            .update(grant(&actor), &actor, Uuid::now_v7(), rename)
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Forbidden(m) if m == ROLE_TOO_POWERFUL), "{err:?}");
        let err = svc
            .delete(grant(&actor), &actor, Uuid::now_v7())
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Forbidden(m) if m == ROLE_TOO_POWERFUL), "{err:?}");
        assert!(svc.repo.patches.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn permission_change_bumps_cache_version() {
        let svc = service(with_role(record(None, &[codes::USER_VIEW])));
        let actor = actor(&[codes::ROLE_UPDATE, codes::USER_VIEW, codes::USER_UPDATE]);

        svc.update(
            grant(&actor),
            &actor,
            Uuid::now_v7(),
            update_req(Some(&[codes::USER_VIEW, codes::USER_UPDATE])),
        )
        .await
        .unwrap();
        assert_eq!(svc.perm_cache.bumps(), 1);

        let err = svc
            .update(grant(&actor), &actor, Uuid::now_v7(), update_req(None))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == NOTHING_TO_UPDATE), "{err:?}");
    }

    #[tokio::test]
    async fn delete_maps_outcomes() {
        let actor = Actor::System;
        let in_use = FakeRoles {
            deletion: Some(RoleDeletion::InUse { users: 3 }),
            ..with_role(record(None, &[]))
        };
        let err = service(in_use)
            .delete(grant(&actor), &actor, Uuid::now_v7())
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m.contains("3 người dùng")), "{err:?}");

        let referenced = FakeRoles {
            deletion: Some(RoleDeletion::Referenced),
            ..with_role(record(None, &[]))
        };
        let err = service(referenced)
            .delete(grant(&actor), &actor, Uuid::now_v7())
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m == ROLE_REFERENCED), "{err:?}");

        let err = service(FakeRoles::default())
            .delete(grant(&actor), &actor, Uuid::now_v7())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)), "{err:?}");

        service(with_role(record(None, &[])))
            .delete(grant(&actor), &actor, Uuid::now_v7())
            .await
            .unwrap();
    }
}
