use std::collections::HashSet;

use domain::repositories::RoleRepo;
use uuid::Uuid;

use crate::{authz::Actor, errors::AppError};

pub const TARGET_TOO_POWERFUL: &str =
    "Không thể thao tác trên người dùng có vai trò mà bạn không được gán";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantScope {
    All,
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

    pub fn first_unbindable<'a>(
        &self,
        role_ids: impl IntoIterator<Item = &'a Uuid>,
    ) -> Option<Uuid> {
        role_ids.into_iter().copied().find(|id| !self.can_bind(*id))
    }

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

pub fn ensure_not_self(actor: &Actor, target: Uuid, message: &str) -> Result<(), AppError> {
    if actor.user_id() == Some(target) {
        return Err(AppError::Forbidden(message.into()));
    }
    Ok(())
}
