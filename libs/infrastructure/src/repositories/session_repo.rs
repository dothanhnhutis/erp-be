use crate::persistence::error::map_sqlx_error;
use domain::{
    entities::session::{DeviceType, Session},
    errors::DomainError,
    repositories::{SessionRepo, revoke_reason},
};
use sqlx::{
    AssertSqlSafe, PgPool, Postgres,
    types::{
        chrono::{DateTime, Utc},
        uuid,
    },
};
use std::{str::FromStr, sync::LazyLock};

pub struct PgSessionRepo {
    pool: PgPool,
}

impl PgSessionRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Struct riêng cho DB layer — tách biệt khỏi domain entity.
/// `ip_address` lấy về dạng text (`host(ip_address) AS ip_address`) vì cột là kiểu INET.
#[derive(Debug, sqlx::FromRow)]
struct SessionRow {
    id: uuid::Uuid,
    user_id: uuid::Uuid,
    refresh_token_hash: String,
    previous_token_hash: Option<String>,
    rotated_at: Option<DateTime<Utc>>,
    device_name: Option<String>,
    device_type: String,
    app_version: Option<String>,
    user_agent: Option<String>,
    ip_address: Option<String>,
    revoked_at: Option<DateTime<Utc>>,
    revoke_reason: Option<String>,
    last_seen_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    absolute_expires_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

/// Mapping từ DB row → Domain entity (1:1, không có field nào cần convert).
impl TryFrom<SessionRow> for Session {
    type Error = DomainError;
    fn try_from(row: SessionRow) -> Result<Self, Self::Error> {
        Ok(Session {
            id: row.id,
            user_id: row.user_id,
            refresh_token_hash: row.refresh_token_hash,
            previous_token_hash: row.previous_token_hash,
            rotated_at: row.rotated_at,
            device_name: row.device_name,
            device_type: DeviceType::from_str(&row.device_type)?,
            app_version: row.app_version,
            user_agent: row.user_agent,
            ip_address: row.ip_address,
            revoked_at: row.revoked_at,
            revoke_reason: row.revoke_reason,
            last_seen_at: row.last_seen_at,
            expires_at: row.expires_at,
            absolute_expires_at: row.absolute_expires_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

const INSERT_SESSION: &str = r#"
    INSERT INTO user_sessions
        (user_id, refresh_token_hash, device_name, device_type, app_version,
        user_agent, ip_address, expires_at, absolute_expires_at)
    VALUES ($1, $2, $3, $4, $5, $6, $7::inet, $8, $9)
    RETURNING
        id, user_id, refresh_token_hash, previous_token_hash, rotated_at, device_name, device_type,
        app_version, user_agent, host(ip_address) AS ip_address,
        revoked_at, revoke_reason, last_seen_at, expires_at, absolute_expires_at, created_at, updated_at
"#;

const SELECT_SESSION_BY_ID: &str = r#"
    SELECT
        id, user_id, refresh_token_hash, previous_token_hash, rotated_at,
        device_name, device_type, app_version, user_agent,
        host(ip_address) AS ip_address,
        revoked_at, revoke_reason, last_seen_at, expires_at, absolute_expires_at,
        created_at, updated_at
    FROM user_sessions
    WHERE id = $1
"#;

const TOUCH_LAST_SEEN: &str = r#"
    UPDATE user_sessions
    SET last_seen_at = $2
    WHERE id = $1 AND revoked_at IS NULL
"#;

const REVOKE_SESSION: &str = r#"
    UPDATE user_sessions
    SET revoked_at = NOW(), revoke_reason = $2
    WHERE id = $1 AND revoked_at IS NULL
"#;

const ROTATE_SESSION: &str = r#"
    UPDATE user_sessions
    SET previous_token_hash = refresh_token_hash,
        refresh_token_hash  = $3,
        rotated_at          = NOW(),
        last_seen_at        = NOW(),
        expires_at          = $4
    WHERE id = $1
      AND refresh_token_hash = $2
      AND revoked_at IS NULL
      AND absolute_expires_at > NOW()
    RETURNING
        id, user_id, refresh_token_hash, previous_token_hash, rotated_at,
        device_name, device_type, app_version, user_agent,
        host(ip_address) AS ip_address,
        revoked_at, revoke_reason, last_seen_at, expires_at, absolute_expires_at,
        created_at, updated_at
"#;

/// Điều kiện "phiên còn sống" dùng chung (khớp kiểm tra trong `AuthService::refresh`):
/// phiên hết hạn không dùng lại được nên không cần thu hồi, không hiện trong danh sách.
const ALIVE: &str = "revoked_at IS NULL AND expires_at > NOW() AND absolute_expires_at > NOW()";

/// Đăng xuất mọi thiết bị (trừ `$2` nếu có): ai đang giữ phiên (kể cả kẻ gian) đều phải
/// đăng nhập lại.
static REVOKE_ALL_FOR_USER: LazyLock<String> = LazyLock::new(|| {
    format!(
        "UPDATE user_sessions SET revoked_at = NOW(), revoke_reason = $3 \
         WHERE user_id = $1 AND {ALIVE} AND ($2::UUID IS NULL OR id <> $2) RETURNING id"
    )
});

static REVOKE_FOR_USER: LazyLock<String> = LazyLock::new(|| {
    format!(
        "UPDATE user_sessions SET revoked_at = NOW(), revoke_reason = $3 \
         WHERE id = $2 AND user_id = $1 AND {ALIVE}"
    )
});

static ACTIVE_IDS_FOR_USER: LazyLock<String> = LazyLock::new(|| {
    format!("SELECT id FROM user_sessions WHERE user_id = $1 AND {ALIVE}")
});

static LIST_ACTIVE_FOR_USER: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT id, user_id, refresh_token_hash, previous_token_hash, rotated_at, \
                device_name, device_type, app_version, user_agent, \
                host(ip_address) AS ip_address, \
                revoked_at, revoke_reason, last_seen_at, expires_at, absolute_expires_at, \
                created_at, updated_at \
         FROM user_sessions WHERE user_id = $1 AND {ALIVE} \
         ORDER BY last_seen_at DESC, id DESC"
    )
});

/// Lý do thu hồi khi user bị buộc đăng xuất (đổi / đặt lại mật khẩu, khoá, xoá, admin thu hồi).
pub(crate) const REASON_FORCED: &str = revoke_reason::FORCED;

/// Thu hồi mọi phiên chưa thu hồi của user trong transaction `tx`, trừ `except`.
/// Trả id các phiên vừa thu hồi để tầng gọi ghi tombstone cache sau khi commit.
pub(crate) async fn revoke_all_for_user<'c, E>(
    executor: E,
    user_id: uuid::Uuid,
    except: Option<uuid::Uuid>,
    reason: &str,
) -> Result<Vec<uuid::Uuid>, sqlx::Error>
where
    E: sqlx::Executor<'c, Database = Postgres>,
{
    sqlx::query_scalar(AssertSqlSafe(REVOKE_ALL_FOR_USER.as_str()))
        .bind(user_id)
        .bind(except)
        .bind(reason)
        .fetch_all(executor)
        .await
}

impl SessionRepo for PgSessionRepo {
    async fn create(
        &self,
        payload: domain::entities::session::NewSession,
    ) -> Result<Session, domain::repositories::RepoError> {
        let row: SessionRow = sqlx::query_as(INSERT_SESSION)
            .bind(payload.user_id)
            .bind(payload.refresh_token_hash)
            .bind(payload.device_name)
            .bind(payload.device_type.as_str())
            .bind(payload.app_version)
            .bind(payload.user_agent)
            .bind(payload.ip_address)
            .bind(payload.expires_at)
            .bind(payload.absolute_expires_at)
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        // Ok(row.try_into())
        Ok(Session::try_from(row)?)
    }

    async fn find_by_id(
        &self,
        id: uuid::Uuid,
    ) -> Result<Option<Session>, domain::repositories::RepoError> {
        let row: Option<SessionRow> = sqlx::query_as(SELECT_SESSION_BY_ID)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(row.map(Session::try_from).transpose()?)
    }

    async fn revoke(
        &self,
        id: uuid::Uuid,
        reason: &str,
    ) -> Result<(), domain::repositories::RepoError> {
        sqlx::query(REVOKE_SESSION)
            .bind(id)
            .bind(reason)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(())
    }

    async fn touch_last_seen(
        &self,
        id: uuid::Uuid,
        last_seen_at: DateTime<Utc>,
    ) -> Result<bool, domain::repositories::RepoError> {
        let res = sqlx::query(TOUCH_LAST_SEEN)
            .bind(id)
            .bind(last_seen_at)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(res.rows_affected() == 1)
    }

    async fn active_ids_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> Result<Vec<uuid::Uuid>, domain::repositories::RepoError> {
        sqlx::query_scalar(AssertSqlSafe(ACTIVE_IDS_FOR_USER.as_str()))
            .bind(user_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)
    }

    async fn list_active_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> Result<Vec<Session>, domain::repositories::RepoError> {
        let rows: Vec<SessionRow> = sqlx::query_as(AssertSqlSafe(LIST_ACTIVE_FOR_USER.as_str()))
            .bind(user_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(rows
            .into_iter()
            .map(Session::try_from)
            .collect::<Result<_, _>>()?)
    }

    async fn revoke_for_user(
        &self,
        user_id: uuid::Uuid,
        session_id: uuid::Uuid,
        reason: &str,
    ) -> Result<bool, domain::repositories::RepoError> {
        let res = sqlx::query(AssertSqlSafe(REVOKE_FOR_USER.as_str()))
            .bind(user_id)
            .bind(session_id)
            .bind(reason)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(res.rows_affected() == 1)
    }

    async fn revoke_all_for_user(
        &self,
        user_id: uuid::Uuid,
        except: Option<uuid::Uuid>,
        reason: &str,
    ) -> Result<Vec<uuid::Uuid>, domain::repositories::RepoError> {
        revoke_all_for_user(&self.pool, user_id, except, reason)
            .await
            .map_err(map_sqlx_error)
    }

    async fn rotate(
        &self,
        id: uuid::Uuid,
        old_hash: &str,
        new_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<Option<Session>, domain::repositories::RepoError> {
        let row: Option<SessionRow> = sqlx::query_as(ROTATE_SESSION)
            .bind(id)
            .bind(old_hash)
            .bind(new_hash)
            .bind(expires_at)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(row.map(Session::try_from).transpose()?)
    }
}
