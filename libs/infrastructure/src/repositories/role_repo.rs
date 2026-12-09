use std::str::FromStr;

use domain::{
    entities::role::{RoleRecord, RoleStatus},
    errors::DomainError,
    pagination::{PageRequest, Paged},
    permissions::SUPER_ADMIN,
    repositories::{
        AssignableRole, FK_ROLE_PERMISSIONS_PERMISSION, NewRole, PermissionInfo, RepoError,
        RoleAdminRepo, RoleDeletion, RoleFilter, RoleOption, RolePatch, RoleRef, RoleRepo,
        RoleSort,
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

use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        query::{Where, contains_pattern, order_by},
        tx::begin_as,
    },
};

#[derive(Clone)]
pub struct PgRoleRepo {
    pool: PgPool,
}

impl PgRoleRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const PERMISSION_CODES_FOR_USER: &str = r#"
    SELECT DISTINCT p.code
    FROM user_roles ur
    JOIN role_permissions rp ON rp.role_id = ur.role_id
    JOIN permissions p ON p.id = rp.permission_id
    JOIN roles r ON r.id = ur.role_id
    WHERE ur.user_id = $1
      AND r.status = 'ACTIVE'
"#;

const IS_SUPER_ADMIN: &str = r#"
    SELECT EXISTS (
        SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id
        WHERE ur.user_id = $1 AND r.code = $2 AND r.status = 'ACTIVE'
    )
"#;

/// Vai trò user gán được: từ các vai trò ACTIVE user giữ, đi theo cạnh `role_grantable_roles`
/// bắc cầu. `UNION` loại trùng nên luôn dừng (DB cũng chặn vòng).
const GRANTABLE_ROLE_IDS: &str = r#"
    WITH RECURSIVE g (id) AS (
        SELECT e.grantable_role_id
        FROM user_roles ur
        JOIN roles r ON r.id = ur.role_id AND r.status = 'ACTIVE'
        JOIN role_grantable_roles e ON e.role_id = ur.role_id
        WHERE ur.user_id = $1
        UNION
        SELECT e.grantable_role_id
        FROM g
        JOIN role_grantable_roles e ON e.role_id = g.id
    )
    SELECT id FROM g
"#;

const ACTIVE_ROLE_OPTIONS: &str = r#"
    SELECT id, name, description, code
    FROM roles
    WHERE status = 'ACTIVE' AND ($1::UUID[] IS NULL OR id = ANY($1))
    ORDER BY name, id
"#;

/// Thay danh sách vai trò được gán: xoá cạnh bị bỏ, thêm cạnh mới (cạnh giữ nguyên không đổi
/// `created_at`). Trigger chặn vòng / vai trò hệ thống; FK chặn vai trò không tồn tại.
const DELETE_REMOVED_GRANTABLES: &str = r#"
    DELETE FROM role_grantable_roles WHERE role_id = $1 AND grantable_role_id <> ALL($2)
"#;
const INSERT_GRANTABLES: &str = r#"
    INSERT INTO role_grantable_roles (role_id, grantable_role_id)
    SELECT $1, UNNEST($2::UUID[])
    ON CONFLICT DO NOTHING
"#;

const ASSIGNABLE_ROLES: &str = r#"
    SELECT r.id,
           COALESCE(
               array_agg(p.code::TEXT) FILTER (WHERE p.code IS NOT NULL),
               '{}'::TEXT[]
           ) AS permission_codes
    FROM roles r
    LEFT JOIN role_permissions rp ON rp.role_id = r.id
    LEFT JOIN permissions p ON p.id = rp.permission_id
    WHERE r.id = ANY($1)
      AND r.status = 'ACTIVE'
    GROUP BY r.id
"#;

/// Vai trò + mã quyền (sắp theo mã) + số user chưa xoá đang dùng. Ghép thêm WHERE / ORDER BY.
const SELECT_ROLE_RECORD: &str = r#"
    SELECT r.id, r.code, r.name, r.description, r.status, r.created_at, r.updated_at,
           COALESCE(p.codes, '{}'::TEXT[]) AS permission_codes,
           COALESCE(gx.roles, '[]'::JSON) AS grantable_roles,
           c.users AS user_count
    FROM roles r
    LEFT JOIN LATERAL (
        SELECT array_agg(pe.code::TEXT ORDER BY pe.code) AS codes
        FROM role_permissions rp
        JOIN permissions pe ON pe.id = rp.permission_id
        WHERE rp.role_id = r.id
    ) p ON TRUE
    LEFT JOIN LATERAL (
        SELECT json_agg(
                   json_build_object('id', gr.id, 'name', gr.name, 'code', gr.code)
                   ORDER BY gr.name, gr.id
               ) AS roles
        FROM role_grantable_roles e
        JOIN roles gr ON gr.id = e.grantable_role_id
        WHERE e.role_id = r.id
    ) gx ON TRUE
    CROSS JOIN LATERAL (
        SELECT count(*) AS users
        FROM user_roles ur
        JOIN users u ON u.id = ur.user_id
        WHERE ur.role_id = r.id AND u.deleted_at IS NULL
    ) c
"#;

/// Gán quyền theo mã; số dòng chèn < số mã → có mã không tồn tại.
const GRANT_PERMISSIONS: &str = r#"
    INSERT INTO role_permissions (role_id, permission_id)
    SELECT $1, p.id FROM permissions p WHERE p.code = ANY($2)
"#;

const UPDATE_ROLE: &str = r#"
    UPDATE roles
    SET name = COALESCE($2::VARCHAR, name),
        description = COALESCE($3::TEXT, description),
        status = COALESCE($4::VARCHAR, status),
        deactivated_at = CASE
            WHEN $4::VARCHAR IS NULL THEN deactivated_at
            WHEN $4::VARCHAR = 'DEACTIVATED' THEN COALESCE(deactivated_at, NOW())
            ELSE NULL
        END
    WHERE id = $1
"#;

#[derive(sqlx::FromRow)]
struct RoleRow {
    id: uuid::Uuid,
    code: Option<String>,
    name: String,
    description: String,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    permission_codes: Vec<String>,
    grantable_roles: Json<Vec<RoleRefRow>>,
    user_count: i64,
}

#[derive(serde::Deserialize)]
struct RoleRefRow {
    id: uuid::Uuid,
    name: String,
    code: Option<String>,
}

impl TryFrom<RoleRow> for RoleRecord {
    type Error = DomainError;
    fn try_from(r: RoleRow) -> Result<Self, Self::Error> {
        Ok(RoleRecord {
            id: r.id,
            code: r.code,
            name: r.name,
            description: r.description,
            status: RoleStatus::from_str(&r.status)?,
            permission_codes: r.permission_codes,
            grantable_roles: r
                .grantable_roles
                .0
                .into_iter()
                .map(|g| RoleRef {
                    id: g.id,
                    name: g.name,
                    code: g.code,
                })
                .collect(),
            user_count: r.user_count.max(0) as u64,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

fn push_role_filters(qb: &mut QueryBuilder<Postgres>, f: &RoleFilter) {
    let mut cond = Where::default();
    if let Some(status) = f.status {
        cond.next(qb).push("r.status = ").push_bind(status.as_str());
    }
    if let Some(q) = &f.q {
        cond.next(qb)
            .push("r.name ILIKE ")
            .push_bind(contains_pattern(q))
            .push(" ESCAPE '\\'");
    }
}

/// Fragment SQL tĩnh theo danh sách trắng; luôn thêm `r.id` cùng chiều làm tiêu chí phụ.
/// Dùng alias `p` / `c` của `SELECT_ROLE_RECORD`.
fn role_order_by(f: &RoleFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            RoleSort::Name => ("lower(r.name)", ""),
            RoleSort::CreatedAt => ("r.created_at", ""),
            RoleSort::UpdatedAt => ("r.updated_at", ""),
            RoleSort::Status => ("CASE r.status WHEN 'ACTIVE' THEN 0 ELSE 1 END", ""),
            RoleSort::UserCount => ("c.users", ""),
            // array_agg không có dòng nào → NULL.
            RoleSort::PermissionCount => ("COALESCE(cardinality(p.codes), 0)", ""),
        },
        "r.id",
    )
}

async fn fetch_role<'e, E>(executor: E, id: uuid::Uuid) -> Result<Option<RoleRecord>, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    let sql = format!("{SELECT_ROLE_RECORD} WHERE r.id = $1");
    let row: Option<RoleRow> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(executor)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(RoleRecord::try_from).transpose()?)
}

async fn grant_permissions(
    tx: &mut Transaction<'_, Postgres>,
    role_id: uuid::Uuid,
    codes: &[String],
) -> Result<(), RepoError> {
    if codes.is_empty() {
        return Ok(());
    }
    let granted = sqlx::query(GRANT_PERMISSIONS)
        .bind(role_id)
        .bind(codes)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?
        .rows_affected();
    if granted != codes.len() as u64 {
        return Err(RepoError::ForeignKeyViolation(
            FK_ROLE_PERMISSIONS_PERMISSION.to_owned(),
        ));
    }
    Ok(())
}

async fn replace_grantables(
    tx: &mut Transaction<'_, Postgres>,
    role_id: uuid::Uuid,
    ids: &[uuid::Uuid],
) -> Result<(), RepoError> {
    for sql in [DELETE_REMOVED_GRANTABLES, INSERT_GRANTABLES] {
        sqlx::query(sql)
            .bind(role_id)
            .bind(ids)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
    }
    Ok(())
}

impl RoleAdminRepo for PgRoleRepo {
    async fn list(
        &self,
        filter: &RoleFilter,
        page: PageRequest,
    ) -> Result<Paged<RoleRecord>, RepoError> {
        let mut count = QueryBuilder::<Postgres>::new("SELECT count(*) FROM roles r");
        push_role_filters(&mut count, filter);
        let total: i64 = count
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_ROLE_RECORD);
        push_role_filters(&mut rows, filter);
        rows.push(role_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<RoleRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Paged {
            items: items
                .into_iter()
                .map(RoleRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: total.max(0) as u64,
        })
    }

    async fn find(&self, id: uuid::Uuid) -> Result<Option<RoleRecord>, RepoError> {
        fetch_role(&self.pool, id).await
    }

    async fn create(&self, role: NewRole, actor: &str) -> Result<RoleRecord, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let id: uuid::Uuid =
            sqlx::query_scalar("INSERT INTO roles (name, description) VALUES ($1, $2) RETURNING id")
                .bind(&role.name)
                .bind(&role.description)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        grant_permissions(&mut tx, id, &role.permission_codes).await?;
        replace_grantables(&mut tx, id, &role.grantable_role_ids).await?;

        let record = fetch_role(&mut *tx, id).await?.ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(record)
    }

    async fn update(
        &self,
        id: uuid::Uuid,
        patch: RolePatch,
        actor: &str,
    ) -> Result<Option<RoleRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM roles WHERE id = $1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if locked.is_none() {
            return Ok(None);
        }

        if patch.name.is_some() || patch.description.is_some() || patch.status.is_some() {
            sqlx::query(UPDATE_ROLE)
                .bind(id)
                .bind(patch.name.as_deref())
                .bind(patch.description.as_deref())
                .bind(patch.status.map(RoleStatus::as_str))
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        if let Some(codes) = &patch.permission_codes {
            sqlx::query("DELETE FROM role_permissions WHERE role_id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
            grant_permissions(&mut tx, id, codes).await?;
        }
        if let Some(ids) = &patch.grantable_role_ids {
            replace_grantables(&mut tx, id, ids).await?;
        }

        let record = fetch_role(&mut *tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(record)
    }

    async fn delete(&self, id: uuid::Uuid, actor: &str) -> Result<RoleDeletion, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        // Khoá dòng role: gán role này cho user (ASSIGN_ROLES ... FOR SHARE) phải chờ.
        let code: Option<Option<String>> =
            sqlx::query_scalar("SELECT code FROM roles WHERE id = $1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        match code {
            None => return Ok(RoleDeletion::NotFound),
            Some(Some(_)) => return Ok(RoleDeletion::System),
            Some(None) => {}
        }

        let users: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM user_roles ur JOIN users u ON u.id = ur.user_id \
             WHERE ur.role_id = $1 AND u.deleted_at IS NULL",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if users > 0 {
            return Ok(RoleDeletion::InUse {
                users: users as u64,
            });
        }

        // Còn lại chỉ là lượt gán của user đã xoá mềm (không khôi phục được) → xoá cùng role,
        // kèm các cạnh "vai trò được gán" cả hai chiều. Audit ghi lại từng dòng bị xoá.
        for sql in [
            "DELETE FROM user_roles WHERE role_id = $1",
            "DELETE FROM role_grantable_roles WHERE role_id = $1 OR grantable_role_id = $1",
            "DELETE FROM role_permissions WHERE role_id = $1",
            "DELETE FROM roles WHERE id = $1",
        ] {
            match sqlx::query(sql).bind(id).execute(&mut *tx).await.map_err(map_sqlx_error) {
                Ok(_) => {}
                // Bảng khác (thêm sau) còn trỏ tới role → không xoá được.
                Err(RepoError::ForeignKeyViolation(_)) => return Ok(RoleDeletion::Referenced),
                Err(e) => return Err(e),
            }
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(RoleDeletion::Deleted)
    }

    async fn list_permissions(&self) -> Result<Vec<PermissionInfo>, RepoError> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT code, description FROM permissions ORDER BY code")
                .fetch_all(&self.pool)
                .await
                .map_err(map_sqlx_error)?;
        Ok(rows
            .into_iter()
            .map(|(code, description)| PermissionInfo { code, description })
            .collect())
    }
}

impl RoleRepo for PgRoleRepo {
    async fn find_assignable(&self, ids: &[uuid::Uuid]) -> Result<Vec<AssignableRole>, RepoError> {
        let rows: Vec<(uuid::Uuid, Vec<String>)> = sqlx::query_as(ASSIGNABLE_ROLES)
            .bind(ids)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(rows
            .into_iter()
            .map(|(id, permission_codes)| AssignableRole {
                id,
                permission_codes,
            })
            .collect())
    }

    async fn find_permission_codes_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> Result<Vec<String>, RepoError> {
        let codes: Vec<String> = sqlx::query_scalar(PERMISSION_CODES_FOR_USER)
            .bind(user_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(codes)
    }

    async fn find_grantable_role_ids(
        &self,
        user_id: uuid::Uuid,
    ) -> Result<Vec<uuid::Uuid>, RepoError> {
        sqlx::query_scalar(GRANTABLE_ROLE_IDS)
            .bind(user_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)
    }

    async fn find_role_ids_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> Result<Vec<uuid::Uuid>, RepoError> {
        sqlx::query_scalar("SELECT role_id FROM user_roles WHERE user_id = $1")
            .bind(user_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)
    }

    async fn list_active_roles(
        &self,
        only: Option<&[uuid::Uuid]>,
    ) -> Result<Vec<RoleOption>, RepoError> {
        let rows: Vec<(uuid::Uuid, String, String, Option<String>)> =
            sqlx::query_as(ACTIVE_ROLE_OPTIONS)
                .bind(only)
                .fetch_all(&self.pool)
                .await
                .map_err(map_sqlx_error)?;
        Ok(rows
            .into_iter()
            .map(|(id, name, description, code)| RoleOption {
                id,
                name,
                description,
                code,
            })
            .collect())
    }

    async fn is_super_admin(&self, user_id: uuid::Uuid) -> Result<bool, RepoError> {
        sqlx::query_scalar(IS_SUPER_ADMIN)
            .bind(user_id)
            .bind(SUPER_ADMIN.code)
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)
    }
}
