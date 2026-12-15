use domain::permissions::{self, SystemRoleDef};
use sqlx::{PgPool, Postgres, Transaction, types::uuid::Uuid};

#[derive(Debug, Default)]
pub struct SyncReport {
    pub permissions_changed: u64,
    pub orphan_permissions: Vec<String>,
    pub roles_created: u64,
    pub grants_added: u64,
    pub uoms_created: u64,
    pub uoms_conflicting: Vec<String>,
    pub orphan_uoms: Vec<String>,
}

pub async fn sync_system(pool: &PgPool) -> Result<SyncReport, sqlx::Error> {
    let mut tx = pool.begin().await?;
    super::lock(&mut tx).await?;

    let mut report = SyncReport::default();

    let codes: Vec<String> = permissions::ALL.iter().map(|p| p.code.to_owned()).collect();
    let descriptions: Vec<String> = permissions::ALL
        .iter()
        .map(|p| p.description.to_owned())
        .collect();

    report.permissions_changed = sqlx::query(
        r#"
        INSERT INTO permissions (code, description)
        SELECT * FROM UNNEST($1::text[], $2::text[])
        ON CONFLICT (code) DO UPDATE
            SET description = EXCLUDED.description
            WHERE permissions.description IS DISTINCT FROM EXCLUDED.description
        "#,
    )
    .bind(&codes)
    .bind(&descriptions)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    report.orphan_permissions = sqlx::query_scalar(
        "SELECT code FROM permissions WHERE code <> ALL($1::text[]) ORDER BY code",
    )
    .bind(&codes)
    .fetch_all(&mut *tx)
    .await?;

    for code in &report.orphan_permissions {
        tracing::warn!(
            permission = %code,
            "permission có trong DB nhưng không còn trong code; không tự xoá — dọn tay nếu chắc chắn"
        );
    }

    for role in permissions::SYSTEM_ROLES {
        let (role_id, created) = upsert_system_role(&mut tx, role).await?;
        if created {
            report.roles_created += 1;
        }

        if role.grant_all_permissions {
            report.grants_added += sqlx::query(
                r#"
                INSERT INTO role_permissions (role_id, permission_id)
                SELECT $1, id FROM permissions
                ON CONFLICT DO NOTHING
                "#,
            )
            .bind(role_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        }
    }

    let uoms = super::uoms::sync_standard_uoms(&mut tx).await?;
    report.uoms_created = uoms.created;
    report.uoms_conflicting = uoms.conflicting;
    report.orphan_uoms = uoms.orphans;

    tx.commit().await?;
    Ok(report)
}

async fn upsert_system_role(
    tx: &mut Transaction<'_, Postgres>,
    role: &SystemRoleDef,
) -> Result<(Uuid, bool), sqlx::Error> {
    let inserted: Option<Uuid> = sqlx::query_scalar(
        r#"
        INSERT INTO roles (code, name, description)
        VALUES ($1, $2, $3)
        ON CONFLICT (code) DO NOTHING
        RETURNING id
        "#,
    )
    .bind(role.code)
    .bind(role.default_name)
    .bind(role.description)
    .fetch_optional(&mut **tx)
    .await?;

    if let Some(id) = inserted {
        return Ok((id, true));
    }

    let id = sqlx::query_scalar("SELECT id FROM roles WHERE code = $1")
        .bind(role.code)
        .fetch_one(&mut **tx)
        .await?;
    Ok((id, false))
}

pub async fn system_role_id(pool: &PgPool, code: &str) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM roles WHERE code = $1")
        .bind(code)
        .fetch_optional(pool)
        .await
}
