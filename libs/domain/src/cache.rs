use uuid::Uuid;

use crate::entities::cached_session::CachedSession;

pub enum SessionLookup {
    Hit(Box<CachedSession>),
    Revoked,
    Miss,
}

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("lỗi serialize cache: {0}")]
    Serialization(String),

    #[error("cache tạm không khả dụng: {0}")]
    Unavailable(Box<dyn std::error::Error + Send + Sync + 'static>),

    #[error(transparent)]
    Unexpected(#[from] Box<dyn std::error::Error + Send + Sync + 'static>),
}

pub trait SessionCache: Send + Sync {
    fn get(
        &self,
        user_id: &str,
        session_id: &str,
    ) -> impl Future<Output = Result<SessionLookup, CacheError>> + Send;

    fn put(
        &self,
        user_id: &str,
        session_id: &str,
        entry: &CachedSession,
        ttl_secs: i64,
    ) -> impl Future<Output = Result<bool, CacheError>> + Send;

    fn mark_revoked(
        &self,
        user_id: &str,
        session_id: &str,
        ttl_secs: i64,
    ) -> impl Future<Output = Result<(), CacheError>> + Send;

    fn mark_revoked_many(
        &self,
        user_id: &str,
        session_ids: &[Uuid],
        ttl_secs: i64,
    ) -> impl Future<Output = Result<(), CacheError>> + Send;

    fn forget_many(
        &self,
        user_id: &str,
        session_ids: &[Uuid],
    ) -> impl Future<Output = Result<(), CacheError>> + Send;
}

pub trait PermissionCache: Send + Sync {
    fn get(
        &self,
        user_id: Uuid,
    ) -> impl Future<Output = Result<(u64, Option<Vec<String>>), CacheError>> + Send;

    fn put(
        &self,
        version: u64,
        user_id: Uuid,
        codes: &[String],
        ttl_secs: u64,
    ) -> impl Future<Output = Result<(), CacheError>> + Send;

    fn invalidate_user(&self, user_id: Uuid)
    -> impl Future<Output = Result<(), CacheError>> + Send;

    fn bump_version(&self) -> impl Future<Output = Result<(), CacheError>> + Send;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateKey {
    pub key: String,
    pub window_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateCount {
    pub count: u64,
    pub ttl_secs: u64,
}

pub trait RateLimiter: Send + Sync {
    fn hit(
        &self,
        keys: &[RateKey],
    ) -> impl Future<Output = Result<Vec<RateCount>, CacheError>> + Send;

    fn peek(
        &self,
        keys: &[String],
    ) -> impl Future<Output = Result<Vec<RateCount>, CacheError>> + Send;

    fn reset(&self, key: &str) -> impl Future<Output = Result<(), CacheError>> + Send;
}
