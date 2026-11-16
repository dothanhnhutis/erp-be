use domain::{
    entities::{password_token::PasswordTokenKind, user::User},
    outbox::OutboxMessage,
    repositories::{PasswordTokenRepo, RepoError},
};
use sqlx::{
    PgPool, Postgres, Transaction,
    types::{
        chrono::{DateTime, Utc},
        uuid,
    },
};

use crate::{
    outbox,
    persistence::error::map_sqlx_error,
    postgres::tx::set_actor,
    repositories::{session_repo::{REASON_FORCED, revoke_all_for_user}, user_repo::UserRow},
};

#[derive(Clone)]
pub struct PgPasswordTokenRepo {
    pool: PgPool,
}

impl PgPasswordTokenRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Chỉ tạo token khi user đúng trạng thái của loại token (kiểm tra và ghi trong cùng một câu lệnh).
/// $3 = type, $5 = trạng thái user bắt buộc.
const ISSUE: &str = r#"
    INSERT INTO password_tokens (user_id, token_hash, type, expires_at)
    SELECT u.id, $2, $3, $4
    FROM users u
    WHERE u.id = $1
      AND u.status = $5
      AND u.deleted_at IS NULL
"#;

const USER_BY_TOKEN: &str = r#"
    SELECT u.id, u.email, u.password_hash, u.username, u.status,
           u.deactivated_at, u.created_at, u.updated_at
    FROM password_tokens t
    JOIN users u ON u.id = t.user_id
    WHERE t.token_hash = $1
      AND t.type = $2
      AND t.used_at IS NULL
      AND t.expires_at > NOW()
      AND u.status = $3
      AND u.deleted_at IS NULL
"#;

/// Khoá dòng token: request song song thứ hai chờ, rồi thấy `used_at` đã có → không trả dòng nào.
const LOCK_INIT_TOKEN: &str = r#"
    SELECT user_id FROM password_tokens
    WHERE token_hash = $1 AND type = 'INIT' AND used_at IS NULL AND expires_at > NOW()
    FOR UPDATE
"#;

const ACTIVATE_USER: &str = r#"
    UPDATE users
    SET password_hash = $2, username = $3, status = 'ACTIVE', password_changed_at = NOW()
    WHERE id = $1 AND status = 'PENDING_PASSWORD' AND deleted_at IS NULL
"#;

/// Dùng token hiện tại + vô hiệu mọi token cùng loại khác của user (link cũ, bản gửi lại).
const CONSUME_TOKENS: &str = r#"
    UPDATE password_tokens
    SET used_at = NOW()
    WHERE user_id = $1 AND type = $2 AND used_at IS NULL
"#;

/// Như `LOCK_INIT_TOKEN`, thêm điều kiện token phải thuộc đúng user mà service đã tra trước đó.
const LOCK_RESET_TOKEN: &str = r#"
    SELECT 1 FROM password_tokens
    WHERE token_hash = $1 AND user_id = $2 AND type = 'RESET_PASSWORD'
      AND used_at IS NULL AND expires_at > NOW()
    FOR UPDATE
"#;

const RESET_PASSWORD: &str = r#"
    UPDATE users
    SET password_hash = $2, password_changed_at = NOW()
    WHERE id = $1 AND status = 'ACTIVE' AND deleted_at IS NULL
"#;

/// Vô hiệu MỌI token (kích hoạt, đặt lại) còn dùng được của user — khi bị vô hiệu hoá / xoá.
const CONSUME_ALL_TOKENS: &str = r#"
    UPDATE password_tokens
    SET used_at = NOW()
    WHERE user_id = $1 AND used_at IS NULL
"#;

/// Link kích hoạt / đặt lại mật khẩu đã gửi mất hiệu lực ngay (trong transaction `tx`).
pub(crate) async fn consume_all_for_user(
    tx: &mut Transaction<'_, Postgres>,
    user_id: uuid::Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(CONSUME_ALL_TOKENS)
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

impl PasswordTokenRepo for PgPasswordTokenRepo {
    async fn issue(
        &self,
        kind: PasswordTokenKind,
        user_id: uuid::Uuid,
        token_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<bool, RepoError> {
        let inserted = sqlx::query(ISSUE)
            .bind(user_id)
            .bind(token_hash)
            .bind(kind.as_str())
            .bind(expires_at)
            .bind(kind.required_user_status().as_str())
            .execute(&self.pool)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
        Ok(inserted == 1)
    }

    async fn find_user_by_token(
        &self,
        kind: PasswordTokenKind,
        token_hash: &str,
    ) -> Result<Option<User>, RepoError> {
        let row: Option<UserRow> = sqlx::query_as(USER_BY_TOKEN)
            .bind(token_hash)
            .bind(kind.as_str())
            .bind(kind.required_user_status().as_str())
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(row.map(User::try_from).transpose()?)
    }

    async fn activate_with_init_token(
        &self,
        token_hash: &str,
        password_hash: &str,
        username: &str,
    ) -> Result<bool, RepoError> {
        // `return Ok(false)` trước commit → `tx` bị drop → rollback.
        let mut tx = self.pool.begin().await.map_err(map_sqlx_error)?;

        let user_id: Option<uuid::Uuid> = sqlx::query_scalar(LOCK_INIT_TOKEN)
            .bind(token_hash)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let Some(user_id) = user_id else {
            return Ok(false);
        };

        // Audit: chính user tự kích hoạt tài khoản.
        set_actor(&mut tx, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)?;

        let activated = sqlx::query(ACTIVATE_USER)
            .bind(user_id)
            .bind(password_hash)
            .bind(username)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
        if activated != 1 {
            return Ok(false);
        }

        sqlx::query(CONSUME_TOKENS)
            .bind(user_id)
            .bind(PasswordTokenKind::Init.as_str())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(true)
    }

    async fn reset_password_with_token(
        &self,
        token_hash: &str,
        user_id: uuid::Uuid,
        password_hash: &str,
        outbox: OutboxMessage,
    ) -> Result<Option<Vec<uuid::Uuid>>, RepoError> {
        // `return Ok(None)` trước commit → `tx` bị drop → rollback.
        let mut tx = self.pool.begin().await.map_err(map_sqlx_error)?;

        let locked: Option<i32> = sqlx::query_scalar(LOCK_RESET_TOKEN)
            .bind(token_hash)
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if locked.is_none() {
            return Ok(None);
        }

        // Audit: chính user tự đặt lại mật khẩu.
        set_actor(&mut tx, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)?;

        let updated = sqlx::query(RESET_PASSWORD)
            .bind(user_id)
            .bind(password_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
        if updated != 1 {
            return Ok(None);
        }

        sqlx::query(CONSUME_TOKENS)
            .bind(user_id)
            .bind(PasswordTokenKind::ResetPassword.as_str())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

        let revoked = revoke_all_for_user(&mut *tx, user_id, None, REASON_FORCED)
            .await
            .map_err(map_sqlx_error)?;

        outbox::insert(&mut tx, &outbox)
            .await
            .map_err(map_sqlx_error)?;

        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(Some(revoked))
    }
}
