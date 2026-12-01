use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        item::{
            ConversionRecord, ItemDetail, ItemRecord, ItemStockLevels, ItemType, ItemUnit,
            UnitSource, UomDimension, check_conversion,
        },
        item_file::ItemImageRef,
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        item::{
            ConversionWrite, ItemCreate, ItemDeletion, ItemFilter, ItemPatch, ItemRepo, ItemSort,
            NewItem,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    Executor, PgConnection, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{
    count,
    item_file::{fetch_images, retire_item_files},
    uom_ref,
};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
};

#[derive(Clone)]
pub struct PgItemRepo {
    pool: PgPool,
}

impl PgItemRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Hàng hoá + đơn vị chính + ảnh chính (tối đa 1: unique index `uq_item_images_one_primary`).
/// Ghép thêm WHERE / ORDER BY.
const SELECT_ITEM: &str = "SELECT i.id, i.code, i.name, i.alias, i.item_type, \
     i.is_lot_managed, i.requires_qc, i.is_stock_tracked, i.is_active, i.created_at, \
     i.updated_at, i.min_stock_qty_base, i.reorder_qty_base, i.expiry_warning_days, \
     i.shelf_life_months, \
     u.id AS uom_id, u.code AS uom_code, u.name AS uom_name, u.dimension AS uom_dimension, \
     u.is_active AS uom_is_active, \
     pf.id AS image_file_id, pf.destination AS image_destination \
     FROM items i JOIN uoms u ON u.id = i.base_uom_id \
     LEFT JOIN item_images ii ON ii.item_id = i.id AND ii.is_primary \
     LEFT JOIN files pf ON pf.id = ii.file_id";

/// `$4` = có đổi tên gọi khác không (`$5` NULL = xoá); tương tự `$10`–`$15` cho mức tồn.
/// Không có `base_uom_id`.
const UPDATE_ITEM: &str = r#"
    UPDATE items
    SET code = COALESCE($2::VARCHAR, code),
        name = COALESCE($3::VARCHAR, name),
        alias = CASE WHEN $4::BOOLEAN THEN $5::VARCHAR ELSE alias END,
        item_type = COALESCE($6::VARCHAR, item_type),
        is_lot_managed = COALESCE($7::BOOLEAN, is_lot_managed),
        requires_qc = COALESCE($8::BOOLEAN, requires_qc),
        is_active = COALESCE($9::BOOLEAN, is_active),
        min_stock_qty_base = CASE WHEN $10::BOOLEAN THEN $11::NUMERIC ELSE min_stock_qty_base END,
        reorder_qty_base = CASE WHEN $12::BOOLEAN THEN $13::NUMERIC ELSE reorder_qty_base END,
        expiry_warning_days = CASE WHEN $14::BOOLEAN THEN $15::INTEGER ELSE expiry_warning_days END,
        shelf_life_months = CASE WHEN $16::BOOLEAN THEN $17::INTEGER ELSE shelf_life_months END
    WHERE id = $1
    RETURNING id
"#;

/// Đơn vị dùng được của hàng hoá `$1`: đơn vị chính → đơn vị đang bật cùng nhóm (hệ số từ tỉ lệ)
/// → dòng quy đổi có đơn vị đang bật. Hệ số cùng nhóm làm tròn 10 chữ số thập phân: đủ chính
/// xác, và mọi thương của 2 số `NUMERIC(18, 6)` vẫn vừa 28 chữ số của `Decimal`.
pub(crate) const SELECT_UNITS: &str = r#"
    SELECT u.id, u.code, u.name, u.dimension, u.is_active,
           1::NUMERIC AS factor_to_base, 'BASE' AS source, 0 AS ord
    FROM items i JOIN uoms u ON u.id = i.base_uom_id
    WHERE i.id = $1
    UNION ALL
    SELECT s.id, s.code, s.name, s.dimension, s.is_active,
           round(s.ratio_to_anchor / b.ratio_to_anchor, 10), 'STANDARD', 1
    FROM items i
    JOIN uoms b ON b.id = i.base_uom_id
    JOIN uoms s ON s.dimension = b.dimension AND s.id <> b.id
    WHERE i.id = $1 AND b.ratio_to_anchor IS NOT NULL AND s.is_active
    UNION ALL
    SELECT u.id, u.code, u.name, u.dimension, u.is_active, c.factor_to_base, 'CONVERSION', 2
    FROM item_uom_conversions c JOIN uoms u ON u.id = c.uom_id
    WHERE c.item_id = $1 AND u.is_active
    ORDER BY ord, factor_to_base, code
"#;

/// Hệ số về đơn vị chính lưu vào `NUMERIC(18, 6)` ở dòng chứng từ.
const FACTOR_MAX_SCALE: u32 = 6;

/// Đơn vị `$2` trong các đơn vị dùng được của hàng `$1` (cùng luật với `units` của hàng hoá).
static SELECT_UNIT_FOR_UOM: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT u.code, u.name, u.factor_to_base FROM ({SELECT_UNITS}) u WHERE u.id = $2 LIMIT 1"
    )
});

/// Đơn vị của dòng chứng từ đã kiểm tra, kèm bản chụp lưu vào dòng.
pub(crate) struct ResolvedUnit {
    pub uom_code: String,
    pub uom_name: String,
    pub factor: Decimal,
}

/// Vì sao đơn vị không dùng được cho dòng chứng từ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnitRejection {
    /// Không phải đơn vị chính, đơn vị chuẩn cùng nhóm đang bật, hay đơn vị có quy đổi.
    NotUsable,
    /// Hệ số về đơn vị chính có hơn 6 chữ số thập phân.
    FactorTooPrecise,
}

/// Đơn vị phải là đơn vị dùng được của hàng; hệ số phải vừa `NUMERIC(18, 6)`.
pub(crate) async fn resolve_unit(
    conn: &mut PgConnection,
    item_id: Uuid,
    uom_id: Uuid,
) -> Result<Result<ResolvedUnit, UnitRejection>, RepoError> {
    let unit: Option<(String, String, Decimal)> = sqlx::query_as(SELECT_UNIT_FOR_UOM.as_str())
        .bind(item_id)
        .bind(uom_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some((uom_code, uom_name, factor)) = unit else {
        return Ok(Err(UnitRejection::NotUsable));
    };
    let factor = factor.normalize();
    if factor.scale() > FACTOR_MAX_SCALE {
        return Ok(Err(UnitRejection::FactorTooPrecise));
    }
    Ok(Ok(ResolvedUnit {
        uom_code,
        uom_name,
        factor,
    }))
}

const SELECT_CONVERSION: &str = r#"
    SELECT c.item_id, c.factor_to_base, c.created_at, c.updated_at,
           u.id AS uom_id, u.code AS uom_code, u.name AS uom_name, u.dimension AS uom_dimension,
           u.is_active AS uom_is_active
    FROM item_uom_conversions c JOIN uoms u ON u.id = c.uom_id
    WHERE c.item_id = $1 AND c.uom_id = $2
"#;

#[derive(sqlx::FromRow)]
struct ItemRow {
    id: Uuid,
    code: String,
    name: String,
    alias: Option<String>,
    item_type: String,
    is_lot_managed: bool,
    requires_qc: bool,
    is_stock_tracked: bool,
    is_active: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    min_stock_qty_base: Option<Decimal>,
    reorder_qty_base: Option<Decimal>,
    expiry_warning_days: Option<i32>,
    shelf_life_months: Option<i32>,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    uom_dimension: String,
    uom_is_active: bool,
    image_file_id: Option<Uuid>,
    image_destination: Option<String>,
}

impl TryFrom<ItemRow> for ItemRecord {
    type Error = DomainError;
    fn try_from(r: ItemRow) -> Result<Self, Self::Error> {
        Ok(ItemRecord {
            id: r.id,
            code: r.code,
            name: r.name,
            alias: r.alias,
            item_type: ItemType::from_str(&r.item_type)?,
            base_uom: uom_ref(
                r.uom_id,
                r.uom_code,
                r.uom_name,
                &r.uom_dimension,
                r.uom_is_active,
            )?,
            is_lot_managed: r.is_lot_managed,
            requires_qc: r.requires_qc,
            is_stock_tracked: r.is_stock_tracked,
            stock_levels: ItemStockLevels {
                min_stock_qty_base: r.min_stock_qty_base,
                reorder_qty_base: r.reorder_qty_base,
                expiry_warning_days: r.expiry_warning_days,
                shelf_life_months: r.shelf_life_months,
            },
            is_active: r.is_active,
            primary_image: r.image_file_id.zip(r.image_destination).map(
                |(file_id, destination)| ItemImageRef {
                    file_id,
                    destination,
                },
            ),
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct UnitRow {
    id: Uuid,
    code: String,
    name: String,
    dimension: String,
    is_active: bool,
    factor_to_base: Decimal,
    source: String,
}

impl TryFrom<UnitRow> for ItemUnit {
    type Error = DomainError;
    fn try_from(r: UnitRow) -> Result<Self, Self::Error> {
        let source = match r.source.as_str() {
            "BASE" => UnitSource::Base,
            "STANDARD" => UnitSource::Standard,
            _ => UnitSource::Conversion,
        };
        Ok(ItemUnit {
            uom: uom_ref(r.id, r.code, r.name, &r.dimension, r.is_active)?,
            factor_to_base: r.factor_to_base,
            source,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ConversionRow {
    item_id: Uuid,
    factor_to_base: Decimal,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    uom_dimension: String,
    uom_is_active: bool,
}

impl TryFrom<ConversionRow> for ConversionRecord {
    type Error = DomainError;
    fn try_from(r: ConversionRow) -> Result<Self, Self::Error> {
        Ok(ConversionRecord {
            item_id: r.item_id,
            uom: uom_ref(
                r.uom_id,
                r.uom_code,
                r.uom_name,
                &r.uom_dimension,
                r.uom_is_active,
            )?,
            factor_to_base: r.factor_to_base,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &ItemFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(&mut cond, qb, &["i.code", "i.name", "i.alias"], q);
    }
    if let Some(item_type) = f.item_type {
        cond.next(qb)
            .push("i.item_type = ")
            .push_bind(item_type.as_str());
    }
    if let Some(uom_id) = f.base_uom_id {
        cond.next(qb).push("i.base_uom_id = ").push_bind(uom_id);
    }
    if let Some(lot) = f.is_lot_managed {
        cond.next(qb).push("i.is_lot_managed = ").push_bind(lot);
    }
    if let Some(qc) = f.requires_qc {
        cond.next(qb).push("i.requires_qc = ").push_bind(qc);
    }
    if let Some(tracked) = f.is_stock_tracked {
        cond.next(qb)
            .push("i.is_stock_tracked = ")
            .push_bind(tracked);
    }
    if let Some(active) = f.is_active {
        cond.next(qb).push("i.is_active = ").push_bind(active);
    }
}

fn item_order_by(f: &ItemFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            ItemSort::Code => ("i.code", ""),
            ItemSort::Name => ("lower(i.name)", ""),
            ItemSort::ItemType => ("i.item_type", ""),
            ItemSort::BaseUomCode => ("u.code", ""),
            ItemSort::CreatedAt => ("i.created_at", ""),
            ItemSort::UpdatedAt => ("i.updated_at", ""),
        },
        "i.id",
    )
}

async fn fetch_item<'e, E>(executor: E, id: Uuid) -> Result<Option<ItemRecord>, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_ITEM);
    qb.push(" WHERE i.id = ").push_bind(id);
    let row: Option<ItemRow> = qb
        .build_query_as()
        .fetch_optional(executor)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(ItemRecord::try_from).transpose()?)
}

async fn fetch_conversion<'e, E>(
    executor: E,
    item_id: Uuid,
    uom_id: Uuid,
) -> Result<Option<ConversionRecord>, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    let row: Option<ConversionRow> = sqlx::query_as(SELECT_CONVERSION)
        .bind(item_id)
        .bind(uom_id)
        .fetch_optional(executor)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(ConversionRecord::try_from).transpose()?)
}

impl ItemRepo for PgItemRepo {
    async fn list(
        &self,
        filter: &ItemFilter,
        page: PageRequest,
    ) -> Result<Paged<ItemRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM items i JOIN uoms u ON u.id = i.base_uom_id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_ITEM);
        push_filters(&mut rows, filter);
        rows.push(item_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<ItemRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Paged {
            items: items
                .into_iter()
                .map(ItemRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<ItemDetail>, RepoError> {
        let Some(item) = fetch_item(&self.pool, id).await? else {
            return Ok(None);
        };
        let units: Vec<UnitRow> = sqlx::query_as(SELECT_UNITS)
            .bind(id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Some(ItemDetail {
            item,
            units: units
                .into_iter()
                .map(ItemUnit::try_from)
                .collect::<Result<_, _>>()?,
            images: fetch_images(&self.pool, id).await?,
        }))
    }

    async fn create(&self, item: NewItem, actor: &str) -> Result<ItemCreate, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        // FOR SHARE: đơn vị chính không bị tắt / xoá xen giữa lúc kiểm tra và lúc ghi.
        let uom_active: Option<bool> =
            sqlx::query_scalar("SELECT is_active FROM uoms WHERE id = $1 FOR SHARE")
                .bind(item.base_uom_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        match uom_active {
            None => return Ok(ItemCreate::UomNotFound),
            Some(false) => return Ok(ItemCreate::UomInactive),
            Some(true) => {}
        }

        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO items \
             (code, name, alias, item_type, base_uom_id, is_lot_managed, requires_qc, \
              is_stock_tracked, min_stock_qty_base, reorder_qty_base, expiry_warning_days, \
              shelf_life_months) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) RETURNING id",
        )
        .bind(&item.code)
        .bind(&item.name)
        .bind(item.alias.as_deref())
        .bind(item.item_type.as_str())
        .bind(item.base_uom_id)
        .bind(item.is_lot_managed)
        .bind(item.requires_qc)
        .bind(item.is_stock_tracked)
        .bind(item.stock_levels.min_stock_qty_base)
        .bind(item.stock_levels.reorder_qty_base)
        .bind(item.stock_levels.expiry_warning_days)
        .bind(item.stock_levels.shelf_life_months)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let record = fetch_item(&mut *tx, id).await?.ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ItemCreate::Done(Box::new(record)))
    }

    async fn update(
        &self,
        id: Uuid,
        patch: ItemPatch,
        actor: &str,
    ) -> Result<Option<ItemRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let updated: Option<Uuid> = sqlx::query_scalar(UPDATE_ITEM)
            .bind(id)
            .bind(patch.code.as_deref())
            .bind(patch.name.as_deref())
            .bind(patch.alias.is_some())
            .bind(patch.alias.as_ref().and_then(|a| a.as_deref()))
            .bind(patch.item_type.map(ItemType::as_str))
            .bind(patch.is_lot_managed)
            .bind(patch.requires_qc)
            .bind(patch.is_active)
            .bind(patch.min_stock_qty_base.is_some())
            .bind(patch.min_stock_qty_base.flatten())
            .bind(patch.reorder_qty_base.is_some())
            .bind(patch.reorder_qty_base.flatten())
            .bind(patch.expiry_warning_days.is_some())
            .bind(patch.expiry_warning_days.flatten())
            .bind(patch.shelf_life_months.is_some())
            .bind(patch.shelf_life_months.flatten())
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if updated.is_none() {
            return Ok(None);
        }

        let record = fetch_item(&mut *tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(record)
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<ItemDeletion, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM items WHERE id = $1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if locked.is_none() {
            return Ok(ItemDeletion::NotFound);
        }

        // Quy đổi, danh sách NCC, ảnh và tài liệu là một phần của hàng hoá → xoá cùng (object
        // trên storage: xếp job xoá). Bảng khác (phiếu mua hàng, tồn kho...) chặn → rollback hết.
        retire_item_files(&mut tx, id).await?;
        for sql in [
            "DELETE FROM item_uom_conversions WHERE item_id = $1",
            "DELETE FROM vendor_items WHERE item_id = $1",
            "DELETE FROM items WHERE id = $1",
        ] {
            match sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)
            {
                Ok(_) => {}
                Err(RepoError::ForeignKeyViolation(_)) => return Ok(ItemDeletion::Referenced),
                Err(e) => return Err(e),
            }
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ItemDeletion::Deleted)
    }

    async fn put_conversion(
        &self,
        item_id: Uuid,
        uom_id: Uuid,
        factor_to_base: Decimal,
        actor: &str,
    ) -> Result<ConversionWrite, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        // KEY SHARE: hàng hoá không bị xoá xen giữa, nhưng vẫn sửa được thông tin khác.
        let base: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT i.base_uom_id, b.dimension FROM items i \
             JOIN uoms b ON b.id = i.base_uom_id \
             WHERE i.id = $1 FOR KEY SHARE OF i",
        )
        .bind(item_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((base_id, base_dimension)) = base else {
            return Ok(ConversionWrite::ItemNotFound);
        };

        // FOR SHARE: đơn vị không bị tắt / xoá xen giữa.
        let uom: Option<(String, bool)> =
            sqlx::query_as("SELECT dimension, is_active FROM uoms WHERE id = $1 FOR SHARE")
                .bind(uom_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        let Some((uom_dimension, uom_active)) = uom else {
            return Ok(ConversionWrite::UomNotFound);
        };

        if let Err(rejection) = check_conversion(
            base_id,
            UomDimension::from_str(&base_dimension)?,
            uom_id,
            UomDimension::from_str(&uom_dimension)?,
        ) {
            return Ok(ConversionWrite::Rejected(rejection));
        }

        let exists: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM item_uom_conversions WHERE item_id = $1 AND uom_id = $2 FOR UPDATE",
        )
        .bind(item_id)
        .bind(uom_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let created = exists.is_none();
        if created && !uom_active {
            return Ok(ConversionWrite::UomInactive);
        }

        sqlx::query(
            "INSERT INTO item_uom_conversions (item_id, uom_id, factor_to_base) \
             VALUES ($1, $2, $3) \
             ON CONFLICT (item_id, uom_id) DO UPDATE SET factor_to_base = EXCLUDED.factor_to_base",
        )
        .bind(item_id)
        .bind(uom_id)
        .bind(factor_to_base)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let record = fetch_conversion(&mut *tx, item_id, uom_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ConversionWrite::Done { record, created })
    }

    async fn delete_conversion(
        &self,
        item_id: Uuid,
        uom_id: Uuid,
        actor: &str,
    ) -> Result<bool, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let deleted =
            sqlx::query("DELETE FROM item_uom_conversions WHERE item_id = $1 AND uom_id = $2")
                .bind(item_id)
                .bind(uom_id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(deleted > 0)
    }
}
