use std::sync::Arc;

use application::media::PublicUrls;
use application::services::{
    account_service::AccountService,
    avatar_service::AvatarService,
    activation_service::ActivationService,
    auth_service::{AuthService, AuthServiceInit},
    password_reset_service::PasswordResetService,
    role_service::RoleService,
    session_service::SessionService,
    user_service::UserService,
};
use axum::extract::FromRef;

use infrastructure::{
    cache::{
        connect::init_redis, permission::RedisPermissionCache, rate_limit::RedisRateLimiter,
        session::RedisSessionCache,
    },
    postgres::pool::create_db_pool,
    repositories::{
        avatar_repo::PgAvatarRepo, password_token_repo::PgPasswordTokenRepo,
        role_repo::PgRoleRepo, session_repo::PgSessionRepo, user_repo::PgUserRepo,
    },
    storage::s3::S3Storage,
};
use shared::config::{AppConfig, SessionConfig, TokenConfig};

#[derive(Clone, FromRef)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub auth_service: Arc<
        AuthService<
            PgUserRepo,
            PgSessionRepo,
            PgRoleRepo,
            RedisSessionCache,
            RedisPermissionCache,
            RedisRateLimiter,
        >,
    >,
    pub user_service: Arc<UserService<PgUserRepo, PgRoleRepo, RedisPermissionCache>>,
    pub account_service: Arc<AccountService<PgUserRepo, RedisRateLimiter>>,
    pub session_service: Arc<SessionService<PgSessionRepo, PgUserRepo, PgRoleRepo>>,
    pub avatar_service: Arc<AvatarService<PgAvatarRepo, S3Storage>>,
    pub role_service: Arc<RoleService<PgRoleRepo, RedisPermissionCache>>,
    pub activation_service: Arc<ActivationService<PgUserRepo, PgPasswordTokenRepo>>,
    pub password_reset_service: Arc<PasswordResetService<PgUserRepo, PgPasswordTokenRepo>>,
    /// Bộ đếm cho middleware rate limit (bọc `ConnectionManager` → clone rẻ).
    pub rate_limiter: RedisRateLimiter,
}

impl AppState {
    pub async fn new(config: &AppConfig) -> Self {
        let pg_pool = create_db_pool(&config.db_url)
            .await
            .expect("không kết nối được database");

        let redis_conn = init_redis(&config.redis_url)
            .await
            .expect("Failed to connect to Redis");

        let user_repo = PgUserRepo::new(pg_pool.clone());
        let session_repo = PgSessionRepo::new(pg_pool.clone());
        let role_repo = PgRoleRepo::new(pg_pool.clone());

        let session_cache = RedisSessionCache::new(redis_conn.clone());
        let perm_cache = RedisPermissionCache::new(redis_conn.clone());
        let admin_perm_cache = perm_cache.clone();
        let rate_limiter = RedisRateLimiter::new(redis_conn.clone());

        let auth_service = Arc::new(AuthService::new(AuthServiceInit {
            user_repo,
            session_repo,
            role_repo,
            session_cache,
            perm_cache,
            rate_limiter: rate_limiter.clone(),
            token: TokenConfig::from(config),
            session: SessionConfig::from(config),
        }));

        // Repo chỉ bọc PgPool (rẻ để clone) → mỗi service một instance.
        let public_urls = PublicUrls::new(&config.storage.public_base_url);
        let user_service = Arc::new(UserService::new(
            PgUserRepo::new(pg_pool.clone()),
            PgRoleRepo::new(pg_pool.clone()),
            admin_perm_cache.clone(),
            public_urls.clone(),
        ));
        let avatar_service = Arc::new(AvatarService::new(
            PgAvatarRepo::new(pg_pool.clone()),
            S3Storage::new(&config.storage),
            public_urls,
            config.avatar_delete_delay_secs,
        ));
        let account_service = Arc::new(AccountService::new(
            PgUserRepo::new(pg_pool.clone()),
            rate_limiter.clone(),
        ));
        let session_service = Arc::new(SessionService::new(
            PgSessionRepo::new(pg_pool.clone()),
            PgUserRepo::new(pg_pool.clone()),
            PgRoleRepo::new(pg_pool.clone()),
        ));
        let role_service = Arc::new(RoleService::new(
            PgRoleRepo::new(pg_pool.clone()),
            admin_perm_cache,
        ));
        let activation_service = Arc::new(ActivationService::new(
            PgUserRepo::new(pg_pool.clone()),
            PgPasswordTokenRepo::new(pg_pool.clone()),
        ));
        let password_reset_service = Arc::new(PasswordResetService::new(
            PgUserRepo::new(pg_pool.clone()),
            PgPasswordTokenRepo::new(pg_pool.clone()),
        ));

        Self {
            config: Arc::new(config.to_owned()),
            auth_service,
            user_service,
            account_service,
            session_service,
            avatar_service,
            role_service,
            activation_service,
            password_reset_service,
            rate_limiter,
        }
    }
}
