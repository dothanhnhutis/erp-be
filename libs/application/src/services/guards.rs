//! Luật phân quyền theo dữ liệu dùng chung cho các thao tác của admin trên user khác.

use domain::repositories::RoleRepo;
use uuid::Uuid;

use crate::{authz::Actor, errors::AppError};

pub const TARGET_TOO_POWERFUL: &str =
    "Không thể thao tác trên người dùng có quyền vượt quá quyền của bạn";

/// Target có quyền mà actor không có → 403 (người quyền thấp không đụng được người quyền cao).
pub async fn ensure_can_manage<RR: RoleRepo>(
    role_repo: &RR,
    actor: &Actor,
    target: Uuid,
) -> Result<(), AppError> {
    let codes = role_repo.find_permission_codes_for_user(target).await?;
    if let Some(code) = codes.iter().find(|code| !actor.has(code)) {
        tracing::info!(
            actor = %actor.audit_id(),
            target = %target,
            permission = %code,
            "từ chối: thao tác trên user có quyền cao hơn"
        );
        return Err(AppError::Forbidden(TARGET_TOO_POWERFUL.into()));
    }
    Ok(())
}

/// Actor thao tác trên chính mình qua endpoint dành cho admin → 403 với `message`.
pub fn ensure_not_self(actor: &Actor, target: Uuid, message: &str) -> Result<(), AppError> {
    if actor.user_id() == Some(target) {
        return Err(AppError::Forbidden(message.into()));
    }
    Ok(())
}
