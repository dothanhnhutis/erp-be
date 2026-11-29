use std::str::FromStr;

use domain::{
    entities::warehouse::{BinRecord, BinType},
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        warehouse::{BinFilter, BinPatch, BinRepo, BinSort, ChildWrite, NewBin, WarehouseDeletion},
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
pub struct PgBinRepo {
    pool: PgPool,
}

impl PgBinRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Vị trí + khu vực + kho chứa nó. Ghép thêm WHERE / ORDER BY.
const SELECT_BIN: &str = concat!(
    "SELECT b.id, b.code, b.name, b.bin_type, b.is_active, ",
    bin_usable!(),
    " AS is_usable, b.created_at, b.updated_at, \
     z.id AS zone_id, z.code AS zone_code, z.name AS zone_name, z.is_active AS zone_is_active, \
     l.id AS location_id, l.code AS location_code, l.name AS location_name, \
     l.is_active AS location_is_active \
     FROM storage_bins b \
     JOIN warehouse_zones z ON z.id = b.zone_id \
     JOIN locations l ON l.id = z.location_id"
);

const UPDATE_BIN: &str = r#"
    UPDATE storage_bins
    SET code = COALESCE($2::VARCHAR, code),
        name = COALESCE($3::VARCHAR, name),
        bin_type = COALESCE($4::VARCHAR, bin_type),
        is_active = COALESCE($5::BOOLEAN, is_active)
    WHERE id = $1
"#;

#[derive(sqlx::FromRow)]
struct BinRow {
    id: Uuid,
    code: String,
    name: String,
    bin_type: String,
    is_active: bool,
    is_usable: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    zone_id: Uuid,
    zone_code: String,
    zone_name: String,
    zone_is_active: bool,
    location_id: Uuid,
    location_code: String,
    location_name: String,
    location_is_active: bool,
}

impl TryFrom<BinRow> for BinRecord {
    type Error = DomainError;
    fn try_from(r: BinRow) -> Result<Self, Self::Error> {
        Ok(BinRecord {
            id: r.id,
            location: parent(
                r.location_id,
                r.location_code,
                r.location_name,
                r.location_is_active,
            ),
            zone: parent(r.zone_id, r.zone_code, r.zone_name, r.zone_is_active),
            code: r.code,
            name: r.name,
            bin_type: BinType::from_str(&r.bin_type)?,
            is_active: r.is_active,
            is_usable: r.is_usable,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &BinFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(&mut cond, qb, &["b.code", "b.name"], q);
    }
    if let Some(location_id) = f.location_id {
        cond.next(qb)
            .push("z.location_id = ")
            .push_bind(location_id);
    }
    if let Some(zone_id) = f.zone_id {
        cond.next(qb).push("b.zone_id = ").push_bind(zone_id);
    }
    if let Some(bin_type) = f.bin_type {
        cond.next(qb)
            .push("b.bin_type = ")
            .push_bind(bin_type.as_str());
    }
    if let Some(active) = f.is_active {
        cond.next(qb).push("b.is_active = ").push_bind(active);
    }
    if let Some(usable) = f.usable {
        cond.next(qb)
            .push(bin_usable!())
            .push(" = ")
            .push_bind(usable);
    }
}

fn bin_order_by(f: &BinFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            BinSort::Code => ("b.code", ""),
            BinSort::Name => ("lower(b.name)", ""),
            BinSort::BinType => ("b.bin_type", ""),
            BinSort::ZoneCode => ("z.code", ""),
            BinSort::LocationCode => ("l.code", ""),
            BinSort::CreatedAt => ("b.created_at", ""),
            BinSort::UpdatedAt => ("b.updated_at", ""),
        },
        "b.id",
    )
}

async fn fetch_bin<'e, E>(executor: E, id: Uuid) -> Result<Option<BinRecord>, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_BIN);
    qb.push(" WHERE b.id = ").push_bind(id);
    let row: Option<BinRow> = qb
        .build_query_as()
        .fetch_optional(executor)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(BinRecord::try_from).transpose()?)
}

impl BinRepo for PgBinRepo {
    async fn list(
        &self,
        filter: &BinFilter,
        page: PageRequest,
    ) -> Result<Paged<BinRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM storage_bins b \
             JOIN warehouse_zones z ON z.id = b.zone_id \
             JOIN locations l ON l.id = z.location_id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_BIN);
        push_filters(&mut rows, filter);
        rows.push(bin_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<BinRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Paged {
            items: items
                .into_iter()
                .map(BinRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<BinRecord>, RepoError> {
        fetch_bin(&self.pool, id).await
    }

    async fn create(&self, bin: NewBin, actor: &str) -> Result<ChildWrite<BinRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        // FOR SHARE: khu vực và kho không bị tắt / xoá xen giữa lúc kiểm tra và lúc ghi.
        let parents_active: Option<bool> = sqlx::query_scalar(
            "SELECT z.is_active AND l.is_active FROM warehouse_zones z \
             JOIN locations l ON l.id = z.location_id \
             WHERE z.id = $1 FOR SHARE OF z, l",
        )
        .bind(bin.zone_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        match parents_active {
            None => return Ok(ChildWrite::ParentNotFound),
            Some(false) => return Ok(ChildWrite::ParentInactive),
            Some(true) => {}
        }

        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(bin.zone_id)
        .bind(&bin.code)
        .bind(&bin.name)
        .bind(bin.bin_type.as_str())
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let record = fetch_bin(&mut *tx, id).await?.ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ChildWrite::Done(record))
    }

    async fn update(
        &self,
        id: Uuid,
        patch: BinPatch,
        actor: &str,
    ) -> Result<ChildWrite<BinRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        // Khoá vị trí để sửa + khoá chia sẻ khu vực, kho để chúng không bị tắt xen giữa.
        let state: Option<(bool, bool)> = sqlx::query_as(
            "SELECT b.is_active, z.is_active AND l.is_active FROM storage_bins b \
             JOIN warehouse_zones z ON z.id = b.zone_id \
             JOIN locations l ON l.id = z.location_id \
             WHERE b.id = $1 FOR NO KEY UPDATE OF b FOR SHARE OF z, l",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((bin_active, parents_active)) = state else {
            return Ok(ChildWrite::NotFound);
        };
        // Chỉ chặn khi bật lại; vị trí đang bật thì vẫn sửa tên / mã được dù cấp trên đang tắt.
        if patch.is_active == Some(true) && !bin_active && !parents_active {
            return Ok(ChildWrite::ParentInactive);
        }

        sqlx::query(UPDATE_BIN)
            .bind(id)
            .bind(patch.code.as_deref())
            .bind(patch.name.as_deref())
            .bind(patch.bin_type.map(BinType::as_str))
            .bind(patch.is_active)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

        let record = fetch_bin(&mut *tx, id).await?.ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ChildWrite::Done(record))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<WarehouseDeletion, RepoError> {
        delete_checked(
            &self.pool,
            actor,
            id,
            "SELECT 1 FROM storage_bins WHERE id = $1 FOR UPDATE",
            None,
            "DELETE FROM storage_bins WHERE id = $1",
        )
        .await
    }
}
