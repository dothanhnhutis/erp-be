//! Phân quyền ở tầng application.
//!
//! - Tầng HTTP (extractor `Require<P>`) kiểm tra quyền THÔ: actor có được gọi hành động này không,
//!   rồi trao cho handler một bằng chứng [`Granted<P>`].
//! - Service nhận `Granted<P>` trong chữ ký → quên kiểm tra quyền là KHÔNG compile.
//!   Service tự kiểm các luật theo dữ liệu (chống leo thang quyền, không tự khoá mình...) dựa trên [`Actor`].

use std::{collections::HashSet, fmt, marker::PhantomData, sync::Arc};

use domain::permissions::Permission;
use uuid::Uuid;

use crate::errors::AppError;

/// Message chung khi thiếu quyền — không lộ mã permission cho client.
pub const FORBIDDEN_MESSAGE: &str = "Bạn không có quyền thực hiện thao tác này";

/// Ai đang thực hiện thao tác.
#[derive(Debug, Clone)]
pub enum Actor {
    /// Người dùng đã đăng nhập, kèm tập mã permission (đã gộp từ mọi role đang ACTIVE).
    User {
        id: Uuid,
        permissions: Arc<HashSet<String>>,
    },
    /// Tiến trình tin cậy (seeder, job nền, consumer): luôn có quyền.
    System,
}

impl Actor {
    pub fn user(id: Uuid, codes: impl IntoIterator<Item = String>) -> Self {
        Actor::User {
            id,
            permissions: Arc::new(codes.into_iter().collect()),
        }
    }

    pub fn has(&self, code: &str) -> bool {
        match self {
            Actor::User { permissions, .. } => permissions.contains(code),
            Actor::System => true,
        }
    }

    /// Kiểm tra quyền; thành công trả bằng chứng [`Granted<P>`], thiếu quyền → `AppError::Forbidden`.
    pub fn require<P: Permission>(&self) -> Result<Granted<P>, AppError> {
        if self.has(P::CODE) {
            Ok(Granted(PhantomData))
        } else {
            tracing::info!(
                actor = %self.audit_id(),
                permission = P::CODE,
                "từ chối: thiếu quyền"
            );
            Err(AppError::Forbidden(FORBIDDEN_MESSAGE.into()))
        }
    }

    /// Mã quyền đang có (sắp theo chữ cái), cho `GET /users/me`. `System` không có danh sách.
    pub fn permission_codes(&self) -> Vec<String> {
        match self {
            Actor::User { permissions, .. } => {
                let mut codes: Vec<String> = permissions.iter().cloned().collect();
                codes.sort_unstable();
                codes
            }
            Actor::System => Vec::new(),
        }
    }

    pub fn user_id(&self) -> Option<Uuid> {
        match self {
            Actor::User { id, .. } => Some(*id),
            Actor::System => None,
        }
    }

    /// Giá trị cho `set_config('ich_app.current_user_id', ...)` của trigger audit.
    pub fn audit_id(&self) -> String {
        match self {
            Actor::User { id, .. } => id.to_string(),
            Actor::System => "SYSTEM".to_owned(),
        }
    }
}

/// Bằng chứng actor đã được kiểm tra có permission `P`.
///
/// Field private → ngoài crate `application` chỉ tạo được qua [`Actor::require`]:
///
/// ```compile_fail,E0603
/// use application::authz::Granted;
/// use domain::permissions::UserCreate;
/// let _forged: Granted<UserCreate> = Granted(std::marker::PhantomData);
/// ```
// `fn() -> P`: không sở hữu P → Granted luôn Send + Sync, không phụ thuộc marker type.
pub struct Granted<P>(PhantomData<fn() -> P>);

impl<P> Clone for Granted<P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Copy for Granted<P> {}

impl<P: Permission> fmt::Debug for Granted<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Granted({})", P::CODE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::permissions::{UserCreate, UserView, codes};

    fn user_with(codes: &[&str]) -> Actor {
        Actor::user(Uuid::nil(), codes.iter().map(|c| c.to_string()))
    }

    #[test]
    fn user_without_permission_is_forbidden() {
        let actor = user_with(&[codes::USER_VIEW]);
        assert!(matches!(
            actor.require::<UserCreate>(),
            Err(AppError::Forbidden(_))
        ));
    }

    #[test]
    fn user_with_permission_is_granted() {
        let actor = user_with(&[codes::USER_VIEW, codes::USER_CREATE]);
        assert!(actor.require::<UserCreate>().is_ok());
        assert!(actor.require::<UserView>().is_ok());
    }

    #[test]
    fn permission_codes_are_sorted_and_system_has_none() {
        let actor = user_with(&[codes::USER_VIEW, codes::STOCK_VIEW, codes::LOT_QC]);
        assert_eq!(
            actor.permission_codes(),
            vec![codes::LOT_QC, codes::STOCK_VIEW, codes::USER_VIEW]
        );
        assert!(Actor::System.permission_codes().is_empty());
    }

    #[test]
    fn system_is_always_granted() {
        assert!(Actor::System.require::<UserCreate>().is_ok());
        assert_eq!(Actor::System.audit_id(), "SYSTEM");
        assert_eq!(Actor::System.user_id(), None);
    }
}
