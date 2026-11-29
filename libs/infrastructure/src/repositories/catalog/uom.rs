use std::str::FromStr;

use domain::{
    entities::item::{UomDimension, UomRecord},
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        item::{NewUom, UomDeletion, UomFilter, UomPatch, UomRepo, UomSort},
    },
};
use rust_decimal::Decimal;
use sqlx::{
    Executor, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::count;
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
};

#[derive(Clone)]
pub struct PgUomRepo {
    pool: PgPool,
}

impl PgUomRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Ghép thêm WHERE / ORDER BY.
const SELECT_UOM: &str = "SELECT u.id, u.code, u.name, u.dimension, u.ratio_to_anchor, \
     u.is_system, u.is_active, u.created_at, u.updated_at FROM uoms u";

/// Không có `dimension` / `ratio_to_anchor`: không đổi sau khi tạo.
const UPDATE_UOM: &str = r#"
    UPDATE uoms
    SET code = COALESCE($2::VARCHAR, code),
        name = COALESCE($3::VARCHAR, name),
        is_active = COALESCE($4::BOOLEAN, is_active)
    WHERE id = $1
    RETURNING id
"#;

/// Số hàng hoá đang dùng đơn vị (làm đơn vị chính hoặc trong bảng quy đổi).
const COUNT_ITEMS_USING: &str = r#"
    SELECT count(*) FROM (
        SELECT id FROM items WHERE base_uom_id = $1
        UNION
        SELECT item_id FROM item_uom_conversions WHERE uom_id = $1
    ) t
"#;

#[derive(sqlx::FromRow)]
struct UomRow {
    id: Uuid,
    code: String,
    name: String,
    dimension: String,
    ratio_to_anchor: Option<Decimal>,
    is_system: bool,
    is_active: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl TryFrom<UomRow> for UomRecord {
    type Error = DomainError;
    fn try_from(r: UomRow) -> Result<Self, Self::Error> {
        Ok(UomRecord {
            id: r.id,
            code: r.code,
            name: r.name,
            dimension: UomDimension::from_str(&r.dimension)?,
            ratio_to_anchor: r.ratio_to_anchor,
            is_system: r.is_system,
            is_active: r.is_active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &UomFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(&mut cond, qb, &["u.code", "u.name"], q);
    }
    if let Some(dimension) = f.dimension {
        cond.next(qb)
            .push("u.dimension = ")
            .push_bind(dimension.as_str());
    }
    if let Some(system) = f.is_system {
        cond.next(qb).push("u.is_system = ").push_bind(system);
    }
    if let Some(active) = f.is_active {
        cond.next(qb).push("u.is_active = ").push_bind(active);
    }
}

fn uom_order_by(f: &UomFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            UomSort::Code => ("u.code", ""),
            UomSort::Name => ("lower(u.name)", ""),
            UomSort::Dimension => ("u.dimension", ""),
            UomSort::CreatedAt => ("u.created_at", ""),
            UomSort::UpdatedAt => ("u.updated_at", ""),
        },
        "u.id",
    )
}

async fn fetch_uom<'e, E>(executor: E, id: Uuid) -> Result<Option<UomRecord>, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_UOM);
    qb.push(" WHERE u.id = ").push_bind(id);
    let row: Option<UomRow> = qb
        .build_query_as()
        .fetch_optional(executor)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(UomRecord::try_from).transpose()?)
}

impl UomRepo for PgUomRepo {
    async fn list(
        &self,
        filter: &UomFilter,
        page: PageRequest,
    ) -> Result<Paged<UomRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*) FROM uoms u");
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_UOM);
        push_filters(&mut rows, filter);
        rows.push(uom_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<UomRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Paged {
            items: items
                .into_iter()
                .map(UomRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<UomRecord>, RepoError> {
        fetch_uom(&self.pool, id).await
    }

    async fn create(&self, uom: NewUom, actor: &str) -> Result<UomRecord, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO uoms (code, name, dimension, ratio_to_anchor) \
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(&uom.code)
        .bind(&uom.name)
        .bind(uom.dimension.as_str())
        .bind(uom.ratio_to_anchor)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let record = fetch_uom(&mut *tx, id).await?.ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(record)
    }

    async fn update(
        &self,
        id: Uuid,
        patch: UomPatch,
        actor: &str,
    ) -> Result<Option<UomRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let updated: Option<Uuid> = sqlx::query_scalar(UPDATE_UOM)
            .bind(id)
            .bind(patch.code.as_deref())
            .bind(patch.name.as_deref())
            .bind(patch.is_active)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if updated.is_none() {
            return Ok(None);
        }

        let record = fetch_uom(&mut *tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(record)
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<UomDeletion, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        // FOR UPDATE: tạo hàng hoá / thêm quy đổi khoá chia sẻ đơn vị → chờ nhau, không lọt.
        let system: Option<bool> =
            sqlx::query_scalar("SELECT is_system FROM uoms WHERE id = $1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        match system {
            None => return Ok(UomDeletion::NotFound),
            Some(true) => return Ok(UomDeletion::System),
            Some(false) => {}
        }

        let using: i64 = sqlx::query_scalar(COUNT_ITEMS_USING)
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if using > 0 {
            return Ok(UomDeletion::InUse(count(using)));
        }

        match sqlx::query("DELETE FROM uoms WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)
        {
            Ok(_) => {}
            Err(RepoError::ForeignKeyViolation(_)) => return Ok(UomDeletion::Referenced),
            Err(e) => return Err(e),
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(UomDeletion::Deleted)
    }
}
