use std::{collections::HashSet, fmt, marker::PhantomData, sync::Arc};

use domain::permissions::Permission;
use uuid::Uuid;

use crate::errors::AppError;

pub const FORBIDDEN_MESSAGE: &str = "Bạn không có quyền thực hiện thao tác này";

#[derive(Debug, Clone)]
pub enum Actor {
    User {
        id: Uuid,
        permissions: Arc<HashSet<String>>,
    },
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

    pub fn audit_id(&self) -> String {
        match self {
            Actor::User { id, .. } => id.to_string(),
            Actor::System => "SYSTEM".to_owned(),
        }
    }
}

/// ```compile_fail,E0603
/// use application::authz::Granted;
/// use domain::permissions::UserCreate;
/// let _forged: Granted<UserCreate> = Granted(std::marker::PhantomData);
/// ```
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
