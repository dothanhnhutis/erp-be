use domain::{
    entities::warehouse::LocationRecord,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        warehouse::{
            LocationFilter, LocationPatch, LocationRepo, LocationSort, NewLocation,
            WarehouseDeletion,
        },
    },
};
use sqlx::{
    Executor, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{count, delete_checked};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
};

#[derive(Clone)]
pub struct PgLocationRepo {
    pool: PgPool,
}

impl PgLocationRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Kho + số khu vực + số vị trí. Ghép thêm WHERE / ORDER BY.
const SELECT_LOCATION: &str = r#"
    SELECT l.id, l.code, l.name, l.address, l.is_active, l.is_active AS is_usable,
           c.zones AS zone_count, c.bins AS bin_count, l.created_at, l.updated_at
    FROM locations l
    CROSS JOIN LATERAL (
        SELECT count(DISTINCT z.id) AS zones, count(b.id) AS bins
        FROM warehouse_zones z
        LEFT JOIN storage_bins b ON b.zone_id = z.id
        WHERE z.location_id = l.id
    ) c
"#;

/// `$4` = có đổi địa chỉ không (`$5` NULL = xoá địa chỉ).
const UPDATE_LOCATION: &str = r#"
    UPDATE locations
    SET code = COALESCE($2::VARCHAR, code),
        name = COALESCE($3::VARCHAR, name),
        address = CASE WHEN $4::BOOLEAN THEN $5::TEXT ELSE address END,
        is_active = COALESCE($6::BOOLEAN, is_active)
    WHERE id = $1
    RETURNING id
"#;

#[derive(sqlx::FromRow)]
struct LocationRow {
    id: Uuid,
    code: String,
    name: String,
    address: Option<String>,
    is_active: bool,
    is_usable: bool,
    zone_count: i64,
    bin_count: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<LocationRow> for LocationRecord {
    fn from(r: LocationRow) -> Self {
        LocationRecord {
            id: r.id,
            code: r.code,
            name: r.name,
            address: r.address,
            is_active: r.is_active,
            is_usable: r.is_usable,
            zone_count: count(r.zone_count),
            bin_count: count(r.bin_count),
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &LocationFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(&mut cond, qb, &["l.code", "l.name"], q);
    }
    if let Some(active) = f.is_active {
        cond.next(qb).push("l.is_active = ").push_bind(active);
    }
    // Kho không có cấp trên: dùng được = đang bật.
    if let Some(usable) = f.usable {
        cond.next(qb).push("l.is_active = ").push_bind(usable);
    }
}

fn location_order_by(f: &LocationFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            LocationSort::Code => ("l.code", ""),
            LocationSort::Name => ("lower(l.name)", ""),
            LocationSort::CreatedAt => ("l.created_at", ""),
            LocationSort::UpdatedAt => ("l.updated_at", ""),
            LocationSort::ZoneCount => ("c.zones", ""),
        },
        "l.id",
    )
}

async fn fetch_location<'e, E>(executor: E, id: Uuid) -> Result<Option<LocationRecord>, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_LOCATION);
    qb.push(" WHERE l.id = ").push_bind(id);
    let row: Option<LocationRow> = qb
        .build_query_as()
        .fetch_optional(executor)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(Into::into))
}

impl LocationRepo for PgLocationRepo {
    async fn list(
        &self,
        filter: &LocationFilter,
        page: PageRequest,
    ) -> Result<Paged<LocationRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*) FROM locations l");
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_LOCATION);
        push_filters(&mut rows, filter);
        rows.push(location_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<LocationRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Paged {
            items: items.into_iter().map(Into::into).collect(),
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<LocationRecord>, RepoError> {
        fetch_location(&self.pool, id).await
    }

    async fn create(
        &self,
        location: NewLocation,
        actor: &str,
    ) -> Result<LocationRecord, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO locations (code, name, address) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(&location.code)
        .bind(&location.name)
        .bind(&location.address)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let record = fetch_location(&mut *tx, id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(record)
    }

    async fn update(
        &self,
        id: Uuid,
        patch: LocationPatch,
        actor: &str,
    ) -> Result<Option<LocationRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let updated: Option<Uuid> = sqlx::query_scalar(UPDATE_LOCATION)
            .bind(id)
            .bind(patch.code.as_deref())
            .bind(patch.name.as_deref())
            .bind(patch.address.is_some())
            .bind(patch.address.flatten())
            .bind(patch.is_active)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if updated.is_none() {
            return Ok(None);
        }

        let record = fetch_location(&mut *tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(record)
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<WarehouseDeletion, RepoError> {
        delete_checked(
            &self.pool,
            actor,
            id,
            "SELECT 1 FROM locations WHERE id = $1 FOR UPDATE",
            Some("SELECT count(*) FROM warehouse_zones WHERE location_id = $1"),
            "DELETE FROM locations WHERE id = $1",
        )
        .await
    }
}
