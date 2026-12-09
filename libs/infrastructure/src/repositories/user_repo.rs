use crate::{
    outbox,
    persistence::error::map_sqlx_error,
    postgres::{
        query::{contains_pattern, order_by},
        tx::begin_as,
    },
    repositories::{
        avatar_repo::retire_current,
        password_token_repo::consume_all_for_user,
        session_repo::{REASON_FORCED, revoke_all_for_user},
    },
};
use domain::{
    entities::{
        purchase_order::UserRef,
        user::{NewPendingUser, User, UserStatus},
    },
    errors::DomainError,
    outbox::OutboxMessage,
    pagination::{PageRequest, Paged},
    permissions::SUPER_ADMIN,
    repositories::{
        AccountRepo, AssignedRole, AvatarRef, EmailThrottle, FK_USER_ROLES_ROLE, RepoError,
        RoleRef, UserAdminRepo, UserChange, UserEmailEnqueue, UserFilter, UserMutation, UserPatch,
        UserRepo, UserSort, UserWithRoles,
    },
};
use sqlx::{
    AssertSqlSafe, Executor, PgPool, Postgres, QueryBuilder, Transaction,
    types::{
        Json,
        chrono::{DateTime, Utc},
        uuid,
    },
};
use std::str::FromStr;

pub struct PgUserRepo {
    pool: PgPool,
}

impl PgUserRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const SELECT_USER: &str = r#"
    SELECT id, email, password_hash, username, status,
           deactivated_at, created_at, updated_at
    FROM users
"#;

const INSERT_PENDING_USER: &str = r#"
    INSERT INTO users (id, email, username, status)
    VALUES ($1, $2, $3, 'PENDING_PASSWORD')
    RETURNING id, email, password_hash, username, status,
              deactivated_at, created_at, updated_at
"#;

/// Chỉ gán role còn gán được; số dòng chèn < số role yêu cầu → có role vừa bị vô hiệu hoá/xoá.
/// `FOR SHARE OF r`: nếu role đang bị xoá/vô hiệu hoá trong transaction khác thì chờ nó commit,
/// rồi đánh giá lại điều kiện → không bao giờ gán được role vừa bị xoá. `$3` = người gán.
const ASSIGN_ROLES: &str = r#"
    INSERT INTO user_roles (user_id, role_id, granted_by)
    SELECT $1, r.id, $3
    FROM roles r
    WHERE r.id = ANY($2)
      AND r.status = 'ACTIVE'
    FOR SHARE OF r
"#;

/// User + vai trò dạng JSON, sắp theo tên vai trò. Ghép thêm WHERE / ORDER BY.
const SELECT_USER_WITH_ROLES: &str = r#"
    SELECT u.id, u.email, u.password_hash, u.username, u.status,
           u.deactivated_at, u.created_at, u.updated_at,
           COALESCE(r.roles, '[]'::json) AS roles,
           av.file_id AS avatar_file_id, av.destination AS avatar_destination
    FROM users u
    LEFT JOIN LATERAL (
        SELECT json_agg(
                   json_build_object(
                       'id', ro.id, 'name', ro.name, 'code', ro.code,
                       'granted_at', ur.created_at,
                       'granted_by', CASE WHEN gb.id IS NULL THEN NULL ELSE json_build_object(
                           'id', gb.id, 'username', gb.username, 'email', gb.email
                       ) END
                   )
                   ORDER BY ro.name, ro.id
               ) AS roles
        FROM user_roles ur
        JOIN roles ro ON ro.id = ur.role_id
        LEFT JOIN users gb ON gb.id = ur.granted_by
        WHERE ur.user_id = u.id
    ) r ON TRUE
    LEFT JOIN LATERAL (
        SELECT ua.file_id, f.destination
        FROM user_avatars ua
        JOIN files f ON f.id = ua.file_id
        WHERE ua.user_id = u.id AND ua.is_primary
          AND ua.deleted_at IS NULL AND f.deleted_at IS NULL
    ) av ON TRUE
"#;

/// Khoá dòng role SUPER_ADMIN: mọi thao tác quản trị có thể làm giảm số Super Admin chạy tuần tự.
const LOCK_SUPER_ADMIN_ROLE: &str = "SELECT id FROM roles WHERE code = $1 FOR UPDATE";

const HAS_SUPER_ADMIN_ROLE: &str = r#"
    SELECT EXISTS (
        SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id
        WHERE ur.user_id = $1 AND r.code = $2
    )
"#;

const COUNT_ACTIVE_SUPER_ADMINS: &str = r#"
    SELECT count(DISTINCT u.id)
    FROM users u
    JOIN user_roles ur ON ur.user_id = u.id
    JOIN roles r ON r.id = ur.role_id
    WHERE r.code = $1 AND u.status = 'ACTIVE' AND u.deleted_at IS NULL
"#;

/// Khoá dòng user: 2 yêu cầu xếp email cùng lúc chạy tuần tự → chỉ 1 job qua được throttle.
const LOCK_USER_STATUS: &str =
    "SELECT status FROM users WHERE id = $1 AND deleted_at IS NULL FOR UPDATE";

/// Job cùng topic của user trong 24 giờ gần nhất: (giây kể từ job gần nhất, số job,
/// giây tới khi job cũ nhất ra khỏi cửa sổ). Chưa có job → (NULL, 0, NULL).
/// Outbox chỉ dọn dòng đã publish quá 7 ngày → dòng trong 24 giờ luôn còn.
const RECENT_JOBS: &str = r#"
    SELECT EXTRACT(EPOCH FROM NOW() - max(created_at))::BIGINT,
           count(*),
           EXTRACT(EPOCH FROM min(created_at) + INTERVAL '24 hours' - NOW())::BIGINT
    FROM outbox_events
    WHERE topic = $1 AND payload->>'user_id' = $2
      AND created_at > NOW() - INTERVAL '24 hours'
"#;

/// Dòng `users` (đủ cột cho entity `User`). Dùng chung trong crate, vd `password_token_repo`.
#[derive(Debug, sqlx::FromRow)]
pub(crate) struct UserRow {
    id: uuid::Uuid,
    email: String,
    password_hash: Option<String>,
    username: Option<String>,
    status: String,
    deactivated_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct UserWithRolesRow {
    #[sqlx(flatten)]
    user: UserRow,
    roles: Json<Vec<AssignedRoleRow>>,
    avatar_file_id: Option<uuid::Uuid>,
    avatar_destination: Option<String>,
}

#[derive(serde::Deserialize)]
struct AssignedRoleRow {
    id: uuid::Uuid,
    name: String,
    code: Option<String>,
    granted_at: DateTime<Utc>,
    granted_by: Option<GrantedByRow>,
}

#[derive(serde::Deserialize)]
struct GrantedByRow {
    id: uuid::Uuid,
    username: Option<String>,
    email: String,
}

impl TryFrom<UserWithRolesRow> for UserWithRoles {
    type Error = DomainError;
    fn try_from(row: UserWithRolesRow) -> Result<Self, Self::Error> {
        Ok(UserWithRoles {
            user: User::try_from(row.user)?,
            roles: row
                .roles
                .0
                .into_iter()
                .map(|r| AssignedRole {
                    id: r.id,
                    name: r.name,
                    code: r.code,
                    granted_at: r.granted_at,
                    granted_by: r.granted_by.map(|u| UserRef {
                        id: u.id,
                        username: u.username,
                        email: u.email,
                    }),
                })
                .collect(),
            avatar: row
                .avatar_file_id
                .zip(row.avatar_destination)
                .map(|(file_id, destination)| AvatarRef {
                    file_id,
                    destination,
                }),
        })
    }
}

/// WHERE dùng chung cho câu đếm và câu lấy trang.
fn push_user_filters(qb: &mut QueryBuilder<Postgres>, f: &UserFilter) {
    qb.push(" WHERE u.deleted_at IS NULL");
    if let Some(status) = f.status {
        qb.push(" AND u.status = ").push_bind(status.as_str());
    }
    if let Some(q) = &f.q {
        let pattern = contains_pattern(q);
        qb.push(" AND (u.email ILIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR u.username ILIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\')");
    }
    if let Some(role_id) = f.role_id {
        qb.push(" AND EXISTS (SELECT 1 FROM user_roles fr WHERE fr.user_id = u.id AND fr.role_id = ")
            .push_bind(role_id)
            .push(")");
    }
}

/// Fragment SQL tĩnh theo danh sách trắng; luôn thêm `u.id` cùng chiều làm tiêu chí phụ.
fn user_order_by(f: &UserFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            UserSort::CreatedAt => ("u.created_at", ""),
            UserSort::UpdatedAt => ("u.updated_at", ""),
            UserSort::Email => ("lower(u.email)", ""),
            // Chưa kích hoạt thì chưa có tên → luôn ở cuối, bất kể hướng.
            UserSort::Username => ("lower(u.username)", " NULLS LAST"),
            UserSort::Status => (
                "CASE u.status WHEN 'ACTIVE' THEN 0 WHEN 'PENDING_PASSWORD' THEN 1 ELSE 2 END",
                "",
            ),
        },
        "u.id",
    )
}

async fn fetch_with_roles<'e, E>(executor: E, id: uuid::Uuid) -> Result<Option<UserWithRoles>, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    let sql = format!("{SELECT_USER_WITH_ROLES} WHERE u.id = $1 AND u.deleted_at IS NULL");
    let row: Option<UserWithRolesRow> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(executor)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(UserWithRoles::try_from).transpose()?)
}

/// Gán `role_ids` cho user trong `tx`; có role không còn gán được → `FK_USER_ROLES_ROLE`.
/// `actor` = `Actor::audit_id()`: uuid của người gán, hoặc "SYSTEM" → `granted_by` NULL.
async fn assign_roles(
    tx: &mut Transaction<'_, Postgres>,
    user_id: uuid::Uuid,
    role_ids: &[uuid::Uuid],
    actor: &str,
) -> Result<(), RepoError> {
    if role_ids.is_empty() {
        return Ok(());
    }
    let granted_by = uuid::Uuid::parse_str(actor).ok();
    let assigned = sqlx::query(ASSIGN_ROLES)
        .bind(user_id)
        .bind(role_ids)
        .bind(granted_by)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?
        .rows_affected();
    if assigned != role_ids.len() as u64 {
        return Err(RepoError::ForeignKeyViolation(
            FK_USER_ROLES_ROLE.to_owned(),
        ));
    }
    Ok(())
}

/// Mở đầu thao tác quản trị: khoá role SUPER_ADMIN (tuần tự hoá) rồi khoá dòng user.
/// Trả (trạng thái hiện tại, user có đang là Super Admin hoạt động không); `None` = không tồn tại.
async fn lock_for_admin(
    tx: &mut Transaction<'_, Postgres>,
    id: uuid::Uuid,
) -> Result<Option<(UserStatus, bool)>, RepoError> {
    sqlx::query(LOCK_SUPER_ADMIN_ROLE)
        .bind(SUPER_ADMIN.code)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;

    let status: Option<String> = sqlx::query_scalar(LOCK_USER_STATUS)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    let Some(status) = status else {
        return Ok(None);
    };
    let status = UserStatus::from_str(&status)?;

    let has_role: bool = sqlx::query_scalar(HAS_SUPER_ADMIN_ROLE)
        .bind(id)
        .bind(SUPER_ADMIN.code)
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Some((status, has_role && status == UserStatus::Active)))
}

/// Gọi SAU khi ghi thay đổi: user trước đó là Super Admin hoạt động mà giờ hệ thống không còn
/// Super Admin hoạt động nào → `false` (tầng gọi bỏ transaction → rollback).
async fn super_admin_remains(
    tx: &mut Transaction<'_, Postgres>,
    was_super_admin: bool,
) -> Result<bool, RepoError> {
    if !was_super_admin {
        return Ok(true);
    }
    let remaining: i64 = sqlx::query_scalar(COUNT_ACTIVE_SUPER_ADMINS)
        .bind(SUPER_ADMIN.code)
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    Ok(remaining > 0)
}

/// Mapping từ DB row → Domain entity
impl TryFrom<UserRow> for User {
    type Error = DomainError;
    fn try_from(row: UserRow) -> Result<Self, Self::Error> {
        Ok(User {
            id: row.id,
            email: row.email,
            password_hash: row.password_hash,
            username: row.username,
            status: UserStatus::from_str(&row.status)?,
            deactivated_at: row.deactivated_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

impl UserRepo for PgUserRepo {
    async fn find_by_email(
        &self,
        email: &str,
    ) -> Result<Option<domain::entities::user::User>, domain::repositories::RepoError> {
        let sql = format!(
            "{} WHERE lower(email) = lower($1) AND deleted_at IS NULL",
            SELECT_USER
        );

        let row: Option<UserRow> = sqlx::query_as(AssertSqlSafe(sql))
            .bind(email)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(row.map(User::try_from).transpose()?)
    }
    async fn find_by_id(
        &self,
        id: uuid::Uuid,
    ) -> Result<Option<User>, domain::repositories::RepoError> {
        let sql = format!("{} WHERE id = $1 AND deleted_at IS NULL", SELECT_USER);

        let row: Option<UserRow> = sqlx::query_as(AssertSqlSafe(sql))
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(row.map(User::try_from).transpose()?)
    }

    async fn create_pending(
        &self,
        user: NewPendingUser,
        actor: &str,
        outbox: OutboxMessage,
    ) -> Result<User, RepoError> {
        // Lỗi ở bất kỳ bước nào → `tx` bị drop → rollback.
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;

        let row: UserRow = sqlx::query_as(INSERT_PENDING_USER)
            .bind(user.id)
            .bind(&user.email)
            .bind(&user.username)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

        assign_roles(&mut tx, user.id, &user.role_ids, actor).await?;

        outbox::insert(&mut tx, &outbox)
            .await
            .map_err(map_sqlx_error)?;

        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(User::try_from(row)?)
    }

    async fn enqueue_user_email(
        &self,
        user_id: uuid::Uuid,
        expected: UserStatus,
        actor: &str,
        outbox: OutboxMessage,
        throttle: EmailThrottle,
    ) -> Result<UserEmailEnqueue, RepoError> {
        // Trả về trước commit → `tx` bị drop → rollback (nhả khoá).
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;

        let status: Option<String> = sqlx::query_scalar(LOCK_USER_STATUS)
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        match status.as_deref() {
            None => return Ok(UserEmailEnqueue::NotFound),
            Some(s) if s != expected.as_str() => return Ok(UserEmailEnqueue::WrongStatus),
            Some(_) => {}
        }

        let (since_last, in_window, window_frees_in): (Option<i64>, i64, Option<i64>) =
            sqlx::query_as(RECENT_JOBS)
                .bind(outbox.topic)
                .bind(user_id.to_string())
                .fetch_one(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        // Job do transaction khác commit sau khi transaction này bắt đầu có created_at > NOW()
        // của ta → elapsed âm → coi như 0.
        if let Some(elapsed) = since_last
            && elapsed < throttle.min_interval_secs
        {
            return Ok(too_soon(throttle.min_interval_secs - elapsed.max(0)));
        }
        if let Some(max) = throttle.max_per_day
            && in_window >= max
        {
            return Ok(too_soon(window_frees_in.unwrap_or(1)));
        }

        outbox::insert(&mut tx, &outbox)
            .await
            .map_err(map_sqlx_error)?;

        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(UserEmailEnqueue::Enqueued)
    }
}

impl UserAdminRepo for PgUserRepo {
    async fn list(
        &self,
        filter: &UserFilter,
        page: PageRequest,
    ) -> Result<Paged<UserWithRoles>, RepoError> {
        let mut count = QueryBuilder::<Postgres>::new("SELECT count(*) FROM users u");
        push_user_filters(&mut count, filter);
        let total: i64 = count
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_USER_WITH_ROLES);
        push_user_filters(&mut rows, filter);
        rows.push(user_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<UserWithRolesRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Paged {
            items: items
                .into_iter()
                .map(UserWithRoles::try_from)
                .collect::<Result<_, _>>()?,
            total: total.max(0) as u64,
        })
    }

    async fn find_with_roles(&self, id: uuid::Uuid) -> Result<Option<UserWithRoles>, RepoError> {
        fetch_with_roles(&self.pool, id).await
    }

    async fn update(
        &self,
        id: uuid::Uuid,
        patch: UserPatch,
        actor: &str,
    ) -> Result<UserChange<UserWithRoles>, RepoError> {
        // Trả về trước commit → `tx` bị drop → rollback.
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((_, was_super_admin)) = lock_for_admin(&mut tx, id).await? else {
            return Ok(UserChange::NotFound);
        };

        if let Some(username) = &patch.username {
            sqlx::query("UPDATE users SET username = $2 WHERE id = $1")
                .bind(id)
                .bind(username)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        if let Some(role_ids) = &patch.role_ids {
            // Chỉ xoá vai trò bị bỏ và thêm vai trò mới: vai trò giữ nguyên không đổi người gán /
            // thời điểm gán, và không cần còn "gán được" (vd đã ngưng sử dụng).
            sqlx::query("DELETE FROM user_roles WHERE user_id = $1 AND role_id <> ALL($2)")
                .bind(id)
                .bind(role_ids)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
            let held: Vec<uuid::Uuid> =
                sqlx::query_scalar("SELECT role_id FROM user_roles WHERE user_id = $1")
                    .bind(id)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(map_sqlx_error)?;
            let added: Vec<uuid::Uuid> = role_ids
                .iter()
                .filter(|r| !held.contains(r))
                .copied()
                .collect();
            assign_roles(&mut tx, id, &added, actor).await?;
        }

        if !super_admin_remains(&mut tx, was_super_admin).await? {
            return Ok(UserChange::LastSuperAdmin);
        }
        let user = fetch_with_roles(&mut *tx, id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(UserChange::Done(user))
    }

    async fn set_status(
        &self,
        id: uuid::Uuid,
        status: UserStatus,
        actor: &str,
    ) -> Result<UserChange<UserMutation>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((current, was_super_admin)) = lock_for_admin(&mut tx, id).await? else {
            return Ok(UserChange::NotFound);
        };

        let revoked_sessions = match (current, status) {
            (UserStatus::Active, UserStatus::Deactivated) => {
                sqlx::query(
                    "UPDATE users SET status = 'DEACTIVATED', deactivated_at = NOW() WHERE id = $1",
                )
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
                let revoked = revoke_all_for_user(&mut *tx, id, None, REASON_FORCED)
                    .await
                    .map_err(map_sqlx_error)?;
                consume_all_for_user(&mut tx, id)
                    .await
                    .map_err(map_sqlx_error)?;
                revoked
            }
            (UserStatus::Deactivated, UserStatus::Active) => {
                sqlx::query(
                    "UPDATE users SET status = 'ACTIVE', deactivated_at = NULL WHERE id = $1",
                )
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
                vec![]
            }
            _ => return Ok(UserChange::WrongStatus { current }),
        };

        if !super_admin_remains(&mut tx, was_super_admin).await? {
            return Ok(UserChange::LastSuperAdmin);
        }
        let user = fetch_with_roles(&mut *tx, id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(UserChange::Done(UserMutation {
            user,
            revoked_sessions,
        }))
    }

    async fn soft_delete(
        &self,
        id: uuid::Uuid,
        actor: &str,
    ) -> Result<UserChange<Vec<uuid::Uuid>>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((_, was_super_admin)) = lock_for_admin(&mut tx, id).await? else {
            return Ok(UserChange::NotFound);
        };

        sqlx::query("UPDATE users SET deleted_at = NOW() WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let revoked = revoke_all_for_user(&mut *tx, id, None, REASON_FORCED)
            .await
            .map_err(map_sqlx_error)?;
        consume_all_for_user(&mut tx, id)
            .await
            .map_err(map_sqlx_error)?;
        // Ảnh public của user đã xoá không còn ai hiển thị → xoá object ngay.
        retire_current(&mut tx, id, 0).await?;

        if !super_admin_remains(&mut tx, was_super_admin).await? {
            return Ok(UserChange::LastSuperAdmin);
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(UserChange::Done(revoked))
    }
}

/// User tự đổi tên (chỉ khi còn ACTIVE, chưa xoá).
const UPDATE_OWN_USERNAME: &str = r#"
    UPDATE users SET username = $2
    WHERE id = $1 AND status = 'ACTIVE' AND deleted_at IS NULL
    RETURNING id, email, password_hash, username, status,
              deactivated_at, created_at, updated_at
"#;

/// So sánh rồi mới ghi: chỉ đổi khi hash hiện tại vẫn là hash đã kiểm tra mật khẩu cũ
/// → 2 yêu cầu đổi song song, yêu cầu sau thấy 0 dòng và bị từ chối.
const CHANGE_PASSWORD: &str = r#"
    UPDATE users SET password_hash = $3, password_changed_at = NOW()
    WHERE id = $1 AND password_hash = $2 AND status = 'ACTIVE' AND deleted_at IS NULL
"#;

/// Role đang ACTIVE của user (role bị vô hiệu hoá không cho quyền nào).
const ACTIVE_ROLES_OF_USER: &str = r#"
    SELECT ro.id, ro.name, ro.code
    FROM user_roles ur
    JOIN roles ro ON ro.id = ur.role_id
    WHERE ur.user_id = $1 AND ro.status = 'ACTIVE'
    ORDER BY ro.name, ro.id
"#;

impl AccountRepo for PgUserRepo {
    async fn update_username(
        &self,
        user_id: uuid::Uuid,
        username: &str,
    ) -> Result<Option<User>, RepoError> {
        let mut tx = begin_as(&self.pool, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)?;
        let row: Option<UserRow> = sqlx::query_as(UPDATE_OWN_USERNAME)
            .bind(user_id)
            .bind(username)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(row.map(User::try_from).transpose()?)
    }

    async fn change_password(
        &self,
        user_id: uuid::Uuid,
        expected_hash: &str,
        new_hash: &str,
        keep_session: uuid::Uuid,
        outbox: OutboxMessage,
    ) -> Result<Option<Vec<uuid::Uuid>>, RepoError> {
        // Trả về trước commit → `tx` bị drop → rollback.
        let mut tx = begin_as(&self.pool, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)?;
        let updated = sqlx::query(CHANGE_PASSWORD)
            .bind(user_id)
            .bind(expected_hash)
            .bind(new_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
        if updated != 1 {
            return Ok(None);
        }

        consume_all_for_user(&mut tx, user_id)
            .await
            .map_err(map_sqlx_error)?;
        let revoked = revoke_all_for_user(&mut *tx, user_id, Some(keep_session), REASON_FORCED)
            .await
            .map_err(map_sqlx_error)?;
        outbox::insert(&mut tx, &outbox)
            .await
            .map_err(map_sqlx_error)?;

        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(Some(revoked))
    }

    async fn active_roles(&self, user_id: uuid::Uuid) -> Result<Vec<RoleRef>, RepoError> {
        let rows: Vec<(uuid::Uuid, String, Option<String>)> = sqlx::query_as(ACTIVE_ROLES_OF_USER)
            .bind(user_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(rows
            .into_iter()
            .map(|(id, name, code)| RoleRef { id, name, code })
            .collect())
    }
}

fn too_soon(secs: i64) -> UserEmailEnqueue {
    UserEmailEnqueue::TooSoon {
        retry_after_secs: secs.max(1) as u64,
    }
}
