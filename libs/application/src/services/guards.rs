//! Luật phân quyền theo dữ liệu dùng chung cho các thao tác của admin trên user khác.
//!
//! Quyền "gán vai trò" tách khỏi quyền "dùng" vai trò (ý tưởng `bind` của Kubernetes): actor gán
//! được vai trò R khi là Super Admin, hoặc R nằm trong danh sách "vai trò được gán" (bắc cầu) của
//! các vai trò ACTIVE actor đang giữ — không suy ra từ việc actor có các quyền của R.

use std::collections::HashSet;

use domain::repositories::RoleRepo;
use uuid::Uuid;

use crate::{authz::Actor, errors::AppError};

pub const TARGET_TOO_POWERFUL: &str =
    "Không thể thao tác trên người dùng có vai trò mà bạn không được gán";

/// Phạm vi vai trò actor gán được. Tính một lần cho mỗi thao tác.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantScope {
    /// Super Admin / hệ thống: mọi vai trò, không cần khai báo.
    All,
    /// Bao đóng bắc cầu của danh sách được gán từ các vai trò ACTIVE của actor.
    Roles(HashSet<Uuid>),
}

impl GrantScope {
    pub async fn of<RR: RoleRepo>(role_repo: &RR, actor: &Actor) -> Result<Self, AppError> {
        let Some(id) = actor.user_id() else {
            return Ok(GrantScope::All);
        };
        if role_repo.is_super_admin(id).await? {
            return Ok(GrantScope::All);
        }
        Ok(GrantScope::Roles(
            role_repo
                .find_grantable_role_ids(id)
                .await?
                .into_iter()
                .collect(),
        ))
    }

    pub fn can_bind(&self, role_id: Uuid) -> bool {
        match self {
            GrantScope::All => true,
            GrantScope::Roles(ids) => ids.contains(&role_id),
        }
    }

    /// Vai trò đầu tiên trong `role_ids` mà actor không gán được.
    pub fn first_unbindable<'a>(
        &self,
        role_ids: impl IntoIterator<Item = &'a Uuid>,
    ) -> Option<Uuid> {
        role_ids.into_iter().copied().find(|id| !self.can_bind(*id))
    }

    /// Quản lý được user `target` khi gán được MỌI vai trò họ đang giữ (kể cả vai trò đã ngưng).
    /// Vai trò hệ thống không bao giờ nằm trong danh sách → chỉ Super Admin đụng được Super Admin;
    /// danh sách không có vòng / không trỏ chính nó → người cùng vai trò không quản lý được nhau.
    pub async fn ensure_can_manage<RR: RoleRepo>(
        &self,
        role_repo: &RR,
        actor: &Actor,
        target: Uuid,
    ) -> Result<(), AppError> {
        if *self == GrantScope::All {
            return Ok(());
        }
        let held = role_repo.find_role_ids_for_user(target).await?;
        if let Some(role) = self.first_unbindable(&held) {
            tracing::info!(
                actor = %actor.audit_id(),
                target = %target,
                role = %role,
                "từ chối: user giữ vai trò mà actor không được gán"
            );
            return Err(AppError::Forbidden(TARGET_TOO_POWERFUL.into()));
        }
        Ok(())
    }
}

/// [`GrantScope::ensure_can_manage`] khi chưa tính sẵn phạm vi.
pub async fn ensure_can_manage<RR: RoleRepo>(
    role_repo: &RR,
    actor: &Actor,
    target: Uuid,
) -> Result<(), AppError> {
    GrantScope::of(role_repo, actor)
        .await?
        .ensure_can_manage(role_repo, actor, target)
        .await
}

/// Actor thao tác trên chính mình qua endpoint dành cho admin → 403 với `message`.
pub fn ensure_not_self(actor: &Actor, target: Uuid, message: &str) -> Result<(), AppError> {
    if actor.user_id() == Some(target) {
        return Err(AppError::Forbidden(message.into()));
    }
    Ok(())
}
