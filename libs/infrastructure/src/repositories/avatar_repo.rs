//! Avatar của user (bucket public): bảng `files` (visibility PUBLIC) + `user_avatars`.
//! Object trên storage do application upload trước; repo chỉ ghi DB và xếp job xoá object cũ
//! trong cùng transaction (không bao giờ mất dấu file cần xoá).

use domain::{
    outbox::{DeletePublicObjectsJob, OutboxMessage, STORAGE_DELETE_PUBLIC},
    repositories::{AVATAR_MAIN_FILE, AVATAR_THUMB_FILE, AvatarRef, AvatarRepo, NewAvatar, RepoError},
};
use sqlx::{PgPool, Postgres, Transaction, types::uuid::Uuid};

use crate::{outbox, persistence::error::map_sqlx_error, postgres::tx::begin_as};

pub struct PgAvatarRepo {
    pool: PgPool,
}

impl PgAvatarRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const SELECT_CURRENT: &str = r#"
    SELECT ua.file_id, f.destination
    FROM user_avatars ua
    JOIN files f ON f.id = ua.file_id
    WHERE ua.user_id = $1 AND ua.is_primary AND ua.deleted_at IS NULL AND f.deleted_at IS NULL
"#;

/// Xoá mềm avatar đang dùng; trả thư mục object của file vừa xoá.
const RETIRE_CURRENT: &str = r#"
    WITH old AS (
        UPDATE user_avatars SET is_primary = FALSE, deleted_at = NOW()
        WHERE user_id = $1 AND is_primary AND deleted_at IS NULL
        RETURNING file_id
    )
    UPDATE files f SET deleted_at = NOW()
    FROM old
    WHERE f.id = old.file_id
    RETURNING f.destination
"#;

const LOCK_USER_STATUS: &str =
    "SELECT status FROM users WHERE id = $1 AND deleted_at IS NULL FOR UPDATE";

const INSERT_FILE: &str = r#"
    INSERT INTO files
        (id, original_name, mime_type, destination, file_name, path, size, uploaded_by, visibility)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'PUBLIC')
"#;

const INSERT_AVATAR: &str = r#"
    INSERT INTO user_avatars (file_id, user_id, width, height, is_primary)
    VALUES ($1, $2, $3, $3, TRUE)
"#;

/// Xoá mềm avatar đang dùng của user (nếu có) và xếp job xoá object sau `delay_secs` — trong
/// transaction `tx` của tầng gọi (thay ảnh, xoá ảnh, xoá user). `false` nếu không có avatar.
pub(crate) async fn retire_current(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    delay_secs: u32,
) -> Result<bool, RepoError> {
    let destinations: Vec<String> = sqlx::query_scalar(RETIRE_CURRENT)
        .bind(user_id)
        .fetch_all(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    if destinations.is_empty() {
        return Ok(false);
    }
    let job = DeletePublicObjectsJob {
        keys: destinations
            .iter()
            .flat_map(|d| [format!("{d}/{AVATAR_MAIN_FILE}"), format!("{d}/{AVATAR_THUMB_FILE}")])
            .collect(),
    };
    let message = OutboxMessage {
        topic: STORAGE_DELETE_PUBLIC,
        payload: serde_json::to_string(&job).map_err(|e| RepoError::Unexpected(Box::new(e)))?,
    };
    outbox::insert_at(tx, &message, delay_secs)
        .await
        .map_err(map_sqlx_error)?;
    Ok(true)
}

impl AvatarRepo for PgAvatarRepo {
    async fn current(&self, user_id: Uuid) -> Result<Option<AvatarRef>, RepoError> {
        let row: Option<(Uuid, String)> = sqlx::query_as(SELECT_CURRENT)
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(row.map(|(file_id, destination)| AvatarRef {
            file_id,
            destination,
        }))
    }

    async fn replace(
        &self,
        user_id: Uuid,
        avatar: NewAvatar,
        cleanup_delay_secs: u32,
    ) -> Result<bool, RepoError> {
        // Trả về trước commit → `tx` bị drop → rollback.
        let mut tx = begin_as(&self.pool, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)?;
        // Khoá dòng user: 2 lần upload cùng lúc chạy tuần tự, lần sau thay ảnh của lần trước.
        let status: Option<String> = sqlx::query_scalar(LOCK_USER_STATUS)
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if status.as_deref() != Some("ACTIVE") {
            return Ok(false);
        }

        retire_current(&mut tx, user_id, cleanup_delay_secs).await?;

        let path = format!("{}/{AVATAR_MAIN_FILE}", avatar.destination);
        sqlx::query(INSERT_FILE)
            .bind(avatar.file_id)
            .bind(&avatar.original_name)
            .bind(avatar.mime_type)
            .bind(&avatar.destination)
            .bind(AVATAR_MAIN_FILE)
            .bind(&path)
            .bind(avatar.size)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query(INSERT_AVATAR)
            .bind(avatar.file_id)
            .bind(user_id)
            .bind(avatar.side)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(true)
    }

    async fn remove(&self, user_id: Uuid, cleanup_delay_secs: u32) -> Result<bool, RepoError> {
        let mut tx = begin_as(&self.pool, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query(LOCK_USER_STATUS)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let removed = retire_current(&mut tx, user_id, cleanup_delay_secs).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(removed)
    }
}
