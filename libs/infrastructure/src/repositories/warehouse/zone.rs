use std::str::FromStr;

use domain::{
    entities::warehouse::{ZoneRecord, ZoneType},
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        warehouse::{
            ChildWrite, NewZone, WarehouseDeletion, ZoneFilter, ZonePatch, ZoneRepo, ZoneSort,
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

use super::{count, delete_checked, parent};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
};

#[derive(Clone)]
pub struct PgZoneRepo {
    pool: PgPool,
}

impl PgZoneRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Khu vực + kho chứa nó + số vị trí. Ghép thêm WHERE / ORDER BY.
const SELECT_ZONE: &str = concat!(
    "SELECT z.id, z.code, z.name, z.zone_type, z.is_active, ",
    zone_usable!(),
    " AS is_usable, c.bins AS bin_count, z.created_at, z.updated_at, \
     l.id AS location_id, l.code AS location_code, l.name AS location_name, \
     l.is_active AS location_is_active \
     FROM warehouse_zones z \
     JOIN locations l ON l.id = z.location_id \
     CROSS JOIN LATERAL (SELECT count(*) AS bins FROM storage_bins b WHERE b.zone_id = z.id) c"
);

const UPDATE_ZONE: &str = r#"
    UPDATE warehouse_zones
    SET code = COALESCE($2::VARCHAR, code),
        name = COALESCE($3::VARCHAR, name),
        zone_type = COALESCE($4::VARCHAR, zone_type),
        is_active = COALESCE($5::BOOLEAN, is_active)
    WHERE id = $1
"#;

#[derive(sqlx::FromRow)]
struct ZoneRow {
    id: Uuid,
    code: String,
    name: String,
    zone_type: String,
    is_active: bool,
    is_usable: bool,
    bin_count: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    location_id: Uuid,
    location_code: String,
    location_name: String,
    location_is_active: bool,
}

impl TryFrom<ZoneRow> for ZoneRecord {
    type Error = DomainError;
    fn try_from(r: ZoneRow) -> Result<Self, Self::Error> {
        Ok(ZoneRecord {
            id: r.id,
            location: parent(
                r.location_id,
                r.location_code,
                r.location_name,
                r.location_is_active,
            ),
            code: r.code,
            name: r.name,
            zone_type: ZoneType::from_str(&r.zone_type)?,
            is_active: r.is_active,
            is_usable: r.is_usable,
            bin_count: count(r.bin_count),
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &ZoneFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(&mut cond, qb, &["z.code", "z.name"], q);
    }
    if let Some(location_id) = f.location_id {
        cond.next(qb)
            .push("z.location_id = ")
            .push_bind(location_id);
    }
    if let Some(zone_type) = f.zone_type {
        cond.next(qb)
            .push("z.zone_type = ")
            .push_bind(zone_type.as_str());
    }
    if let Some(active) = f.is_active {
        cond.next(qb).push("z.is_active = ").push_bind(active);
    }
    if let Some(usable) = f.usable {
        cond.next(qb)
            .push(zone_usable!())
            .push(" = ")
            .push_bind(usable);
    }
}

fn zone_order_by(f: &ZoneFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            ZoneSort::Code => ("z.code", ""),
            ZoneSort::Name => ("lower(z.name)", ""),
            ZoneSort::ZoneType => ("z.zone_type", ""),
            ZoneSort::LocationCode => ("l.code", ""),
            ZoneSort::CreatedAt => ("z.created_at", ""),
            ZoneSort::UpdatedAt => ("z.updated_at", ""),
            ZoneSort::BinCount => ("c.bins", ""),
        },
        "z.id",
    )
}

async fn fetch_zone<'e, E>(executor: E, id: Uuid) -> Result<Option<ZoneRecord>, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_ZONE);
    qb.push(" WHERE z.id = ").push_bind(id);
    let row: Option<ZoneRow> = qb
        .build_query_as()
        .fetch_optional(executor)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(ZoneRecord::try_from).transpose()?)
}

impl ZoneRepo for PgZoneRepo {
    async fn list(
        &self,
        filter: &ZoneFilter,
        page: PageRequest,
    ) -> Result<Paged<ZoneRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM warehouse_zones z JOIN locations l ON l.id = z.location_id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_ZONE);
        push_filters(&mut rows, filter);
        rows.push(zone_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<ZoneRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Paged {
            items: items
                .into_iter()
                .map(ZoneRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<ZoneRecord>, RepoError> {
        fetch_zone(&self.pool, id).await
    }

    async fn create(
        &self,
        zone: NewZone,
        actor: &str,
    ) -> Result<ChildWrite<ZoneRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        // FOR SHARE: kho không bị tắt / xoá xen giữa lúc kiểm tra và lúc ghi.
        let location_active: Option<bool> =
            sqlx::query_scalar("SELECT is_active FROM locations WHERE id = $1 FOR SHARE")
                .bind(zone.location_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        match location_active {
            None => return Ok(ChildWrite::ParentNotFound),
            Some(false) => return Ok(ChildWrite::ParentInactive),
            Some(true) => {}
        }

        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(zone.location_id)
        .bind(&zone.code)
        .bind(&zone.name)
        .bind(zone.zone_type.as_str())
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let record = fetch_zone(&mut *tx, id).await?.ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ChildWrite::Done(record))
    }

    async fn update(
        &self,
        id: Uuid,
        patch: ZonePatch,
        actor: &str,
    ) -> Result<ChildWrite<ZoneRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        // Khoá khu vực để sửa + khoá chia sẻ kho để kho không bị tắt xen giữa.
        let state: Option<(bool, bool)> = sqlx::query_as(
            "SELECT z.is_active, l.is_active FROM warehouse_zones z \
             JOIN locations l ON l.id = z.location_id \
             WHERE z.id = $1 FOR NO KEY UPDATE OF z FOR SHARE OF l",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((zone_active, location_active)) = state else {
            return Ok(ChildWrite::NotFound);
        };
        // Chỉ chặn khi bật lại; khu vực đang bật thì vẫn sửa tên / mã được dù kho đang tắt.
        if patch.is_active == Some(true) && !zone_active && !location_active {
            return Ok(ChildWrite::ParentInactive);
        }

        sqlx::query(UPDATE_ZONE)
            .bind(id)
            .bind(patch.code.as_deref())
            .bind(patch.name.as_deref())
            .bind(patch.zone_type.map(ZoneType::as_str))
            .bind(patch.is_active)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

        let record = fetch_zone(&mut *tx, id).await?.ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ChildWrite::Done(record))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<WarehouseDeletion, RepoError> {
        delete_checked(
            &self.pool,
            actor,
            id,
            "SELECT 1 FROM warehouse_zones WHERE id = $1 FOR UPDATE",
            Some("SELECT count(*) FROM storage_bins WHERE zone_id = $1"),
            "DELETE FROM warehouse_zones WHERE id = $1",
        )
        .await
    }
}
