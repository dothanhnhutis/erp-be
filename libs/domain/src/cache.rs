use uuid::Uuid;

use crate::entities::cached_session::CachedSession;

/// Kết quả tra cache phiên.
pub enum SessionLookup {
    Hit(Box<CachedSession>),
    /// Phiên đã bị thu hồi (tombstone) — chặn ngay, không cần xuống DB.
    Revoked,
    Miss,
}

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    /// (de)serialize value hỏng — bug hoặc lệch schema
    #[error("lỗi serialize cache: {0}")]
    Serialization(String),

    /// cache tạm không dùng được: timeout, mất/từ chối kết nối, đang load, cluster down
    #[error("cache tạm không khả dụng: {0}")]
    Unavailable(Box<dyn std::error::Error + Send + Sync + 'static>),

    #[error(transparent)]
    Unexpected(#[from] Box<dyn std::error::Error + Send + Sync + 'static>),
}

/// Port cache phiên (outbound). Adapter (vd Redis) hiện thực ở tầng infrastructure.
pub trait SessionCache: Send + Sync {
    fn get(
        &self,
        user_id: &str,
        session_id: &str,
    ) -> impl Future<Output = Result<SessionLookup, CacheError>> + Send;

    /// Ghi cache, KHÔNG ghi đè tombstone. Trả `false` nếu bị tombstone chặn
    /// (phiên vừa bị thu hồi trong lúc request đang chạy).
    fn put(
        &self,
        user_id: &str,
        session_id: &str,
        entry: &CachedSession,
        ttl_secs: i64,
    ) -> impl Future<Output = Result<bool, CacheError>> + Send;

    /// Đánh dấu phiên đã thu hồi (thay cho `remove`).
    fn mark_revoked(
        &self,
        user_id: &str,
        session_id: &str,
        ttl_secs: i64,
    ) -> impl Future<Output = Result<(), CacheError>> + Send;

    /// Thu hồi nhiều phiên của 1 user (khoá tài khoản / logout mọi thiết bị).
    fn mark_revoked_many(
        &self,
        user_id: &str,
        session_ids: &[Uuid],
        ttl_secs: i64,
    ) -> impl Future<Output = Result<(), CacheError>> + Send;

    /// Xoá bản cache (KHÔNG thu hồi): request sau đọc lại phiên + user từ DB.
    /// Dùng khi thông tin user đổi mà phiên vẫn hợp lệ (vd admin sửa tên hiển thị).
    /// Không ghi đè tombstone: phiên đã thu hồi vẫn bị chặn.
    fn forget_many(
        &self,
        user_id: &str,
        session_ids: &[Uuid],
    ) -> impl Future<Output = Result<(), CacheError>> + Send;
}

/// Port cache permission theo user, có version toàn cục để invalidate hàng loạt.
pub trait PermissionCache: Send + Sync {
    /// Trả về (version hiện tại, codes nếu hit).
    /// Caller phải giữ version này để `put`, không đọc lại version sau khi query DB.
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

    /// Gán/gỡ role cho 1 user → chỉ xóa key của user đó.
    fn invalidate_user(&self, user_id: Uuid)
    -> impl Future<Output = Result<(), CacheError>> + Send;

    /// Sửa role/permission → mọi key cũ bị bỏ, tự hết hạn theo TTL.
    fn bump_version(&self) -> impl Future<Output = Result<(), CacheError>> + Send;
}

/// Một bộ đếm rate limit: `key` sống `window_secs` giây kể từ lần đếm đầu tiên (fixed window).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateKey {
    pub key: String,
    pub window_secs: u64,
}

/// Giá trị bộ đếm và số giây còn lại tới khi cửa sổ hết (0 nếu key không tồn tại).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateCount {
    pub count: u64,
    pub ttl_secs: u64,
}

/// Port bộ đếm rate limit dùng chung giữa các instance API (vd Redis).
/// Chính sách (ngưỡng, khoá) nằm ở tầng gọi; port chỉ đếm.
pub trait RateLimiter: Send + Sync {
    /// Tăng mọi bộ đếm trong một round trip. Key mới → cửa sổ bắt đầu từ bây giờ.
    /// Kết quả cùng thứ tự với `keys`.
    fn hit(&self, keys: &[RateKey])
    -> impl Future<Output = Result<Vec<RateCount>, CacheError>> + Send;

    /// Đọc không tăng. Key không tồn tại → `count = 0`.
    fn peek(&self, keys: &[String])
    -> impl Future<Output = Result<Vec<RateCount>, CacheError>> + Send;

    /// Xoá bộ đếm (vd đăng nhập thành công).
    fn reset(&self, key: &str) -> impl Future<Output = Result<(), CacheError>> + Send;
}
