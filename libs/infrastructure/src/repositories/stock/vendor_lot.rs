use std::sync::LazyLock;

use domain::{
    entities::{
        operation_mode::OperationMode,
        stock::{CoaFile, PartialDate, VendorLotRecord},
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        stock::{
            NewCoaFile, NewVendorLot, VendorLotFilter, VendorLotPatch, VendorLotRepo,
            VendorLotSort, VendorLotWrite,
        },
    },
};
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder, Transaction,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{ITEM_COLUMNS, ItemCols, TODAY_VN, partial_date, user_ref, vendor_ref};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::{
        catalog::{count, item_file::retire_document_files},
        operation_mode::operation_mode,
    },
};

#[derive(Clone)]
pub struct PgVendorLotRepo {
    pool: PgPool,
}

impl PgVendorLotRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const VENDOR_LOT_FROM: &str = "FROM vendor_lots vl \
     JOIN items i ON i.id = vl.item_id \
     JOIN uoms bu ON bu.id = i.base_uom_id \
     LEFT JOIN vendors lv ON lv.id = vl.vendor_id \
     LEFT JOIN files f ON f.id = vl.coa_file_id \
     LEFT JOIN users fu ON fu.id = f.uploaded_by";

static SELECT_VENDOR_LOTS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT vl.id, vl.vendor_lot_code, vl.coa_name, vl.manufacturer, vl.origin, vl.mfg_date, \
         vl.mfg_date_precision, \
         vl.expiry_date, vl.expiry_date_precision, vl.notes, vl.created_at, vl.updated_at, \
         COALESCE(vl.expiry_date <= {TODAY_VN}, FALSE) AS is_expired, \
         (SELECT count(*) FROM lots x WHERE x.vendor_lot_id = vl.id) AS lot_count, \
         lv.id AS vendor_id, lv.code AS vendor_code, lv.name AS vendor_name, \
         lv.is_active AS vendor_is_active, \
         f.id AS coa_file_id, f.path AS coa_key, f.original_name AS coa_original_name, \
         f.mime_type AS coa_mime_type, f.size AS coa_size, f.created_at AS coa_uploaded_at, \
         fu.id AS coa_uploaded_by_id, fu.username AS coa_uploaded_by_username, \
         fu.email AS coa_uploaded_by_email, \
         {ITEM_COLUMNS} {VENDOR_LOT_FROM}"
    )
});

pub(crate) const INSERT_FILE: &str = r#"
    INSERT INTO files
        (id, original_name, mime_type, destination, file_name, path, size, uploaded_by, visibility)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'PRIVATE')
"#;

const UPDATE_VENDOR_LOT: &str = r#"
    UPDATE vendor_lots
    SET vendor_lot_code = COALESCE($2::VARCHAR, vendor_lot_code),
        manufacturer = CASE WHEN $3::BOOLEAN THEN $4::VARCHAR ELSE manufacturer END,
        mfg_date = CASE WHEN $5::BOOLEAN THEN $6::DATE ELSE mfg_date END,
        mfg_date_precision = CASE WHEN $5::BOOLEAN THEN $7::VARCHAR ELSE mfg_date_precision END,
        expiry_date = CASE WHEN $8::BOOLEAN THEN $9::DATE ELSE expiry_date END,
        expiry_date_precision = CASE WHEN $8::BOOLEAN THEN $10::VARCHAR ELSE expiry_date_precision END,
        notes = CASE WHEN $11::BOOLEAN THEN $12::TEXT ELSE notes END,
        coa_name = CASE WHEN $13::BOOLEAN THEN $14::VARCHAR ELSE coa_name END,
        origin = CASE WHEN $15::BOOLEAN THEN $16::VARCHAR ELSE origin END
    WHERE id = $1
"#;

const SUGGEST_COA_NAME: &str = r#"
    SELECT COALESCE(
        (
            SELECT coa_name FROM vendor_lots
            WHERE item_id = $1 AND vendor_id IS NOT DISTINCT FROM $2 AND coa_name IS NOT NULL
            ORDER BY created_at DESC, id DESC
            LIMIT 1
        ),
        (SELECT vendor_item_name FROM vendor_items WHERE item_id = $1 AND vendor_id = $2)
    )
"#;

#[derive(sqlx::FromRow)]
struct VendorLotRow {
    id: Uuid,
    vendor_lot_code: String,
    coa_name: Option<String>,
    manufacturer: Option<String>,
    origin: Option<String>,
    mfg_date: Option<NaiveDate>,
    mfg_date_precision: Option<String>,
    expiry_date: Option<NaiveDate>,
    expiry_date_precision: Option<String>,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    is_expired: bool,
    lot_count: i64,
    vendor_id: Option<Uuid>,
    vendor_code: Option<String>,
    vendor_name: Option<String>,
    vendor_is_active: Option<bool>,
    coa_file_id: Option<Uuid>,
    coa_key: Option<String>,
    coa_original_name: Option<String>,
    coa_mime_type: Option<String>,
    coa_size: Option<i64>,
    coa_uploaded_at: Option<DateTime<Utc>>,
    coa_uploaded_by_id: Option<Uuid>,
    coa_uploaded_by_username: Option<String>,
    coa_uploaded_by_email: Option<String>,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<VendorLotRow> for VendorLotRecord {
    type Error = DomainError;
    fn try_from(r: VendorLotRow) -> Result<Self, Self::Error> {
        let uploaded_by = user_ref(
            r.coa_uploaded_by_id,
            r.coa_uploaded_by_username,
            r.coa_uploaded_by_email,
        );
        let coa = match (
            r.coa_file_id,
            r.coa_key,
            r.coa_original_name,
            r.coa_mime_type,
            r.coa_size,
            r.coa_uploaded_at,
            uploaded_by,
        ) {
            (
                Some(file_id),
                Some(key),
                Some(original_name),
                Some(mime_type),
                Some(size),
                Some(uploaded_at),
                Some(uploaded_by),
            ) => Some(CoaFile {
                file_id,
                key,
                original_name,
                mime_type,
                size,
                uploaded_by,
                uploaded_at,
            }),
            _ => None,
        };
        Ok(VendorLotRecord {
            id: r.id,
            item: r.item.try_into()?,
            vendor: vendor_ref(
                r.vendor_id,
                r.vendor_code,
                r.vendor_name,
                r.vendor_is_active,
            ),
            vendor_lot_code: r.vendor_lot_code,
            coa_name: r.coa_name,
            manufacturer: r.manufacturer,
            origin: r.origin,
            mfg: partial_date(r.mfg_date, r.mfg_date_precision.as_deref())?,
            expiry: partial_date(r.expiry_date, r.expiry_date_precision.as_deref())?,
            is_expired: r.is_expired,
            coa,
            notes: r.notes,
            lot_count: count(r.lot_count),
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &VendorLotFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &[
                "vl.vendor_lot_code",
                "vl.coa_name",
                "vl.manufacturer",
                "vl.origin",
                "i.code",
                "i.name",
                "i.alias",
            ],
            q,
        );
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb).push("vl.item_id = ").push_bind(item_id);
    }
    if let Some(vendor_id) = f.vendor_id {
        cond.next(qb).push("vl.vendor_id = ").push_bind(vendor_id);
    }
    match f.has_coa {
        Some(true) => {
            cond.next(qb).push("vl.coa_file_id IS NOT NULL");
        }
        Some(false) => {
            cond.next(qb).push("vl.coa_file_id IS NULL");
        }
        None => {}
    }
    if let Some(expired) = f.expired {
        cond.next(qb)
            .push(format!("COALESCE(vl.expiry_date <= {TODAY_VN}, FALSE) = "))
            .push_bind(expired);
    }
}

fn vendor_lot_order_by(f: &VendorLotFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            VendorLotSort::VendorLotCode => ("vl.vendor_lot_code", ""),
            VendorLotSort::ItemCode => ("i.code", ""),
            VendorLotSort::ExpiryDate => ("vl.expiry_date", " NULLS LAST"),
            VendorLotSort::CreatedAt => ("vl.created_at", ""),
        },
        "vl.id",
    )
}

async fn fetch(conn: &mut PgConnection, id: Uuid) -> Result<Option<VendorLotRecord>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_VENDOR_LOTS.as_str());
    qb.push(" WHERE vl.id = ").push_bind(id);
    let row: Option<VendorLotRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(VendorLotRecord::try_from).transpose()?)
}

async fn lock(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<Option<Option<Uuid>>, RepoError> {
    sqlx::query_scalar("SELECT coa_file_id FROM vendor_lots WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)
}

async fn approved_lots(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    expiry_only: bool,
) -> Result<Vec<String>, RepoError> {
    let any_basis = operation_mode(tx).await? == OperationMode::Gmp;
    sqlx::query_scalar(
        "SELECT lot_code FROM lots WHERE vendor_lot_id = $1 \
         AND status IN ('RELEASED', 'RETEST') AND (NOT $2 OR expiry_date IS NULL) \
         AND ($3 OR release_basis = 'QC') \
         ORDER BY lot_code",
    )
    .bind(id)
    .bind(expiry_only)
    .bind(any_basis)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)
}

async fn expiry_changes(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    expiry: Option<PartialDate>,
) -> Result<bool, RepoError> {
    sqlx::query_scalar(
        "SELECT (expiry_date, expiry_date_precision) IS DISTINCT FROM ($2::DATE, $3::VARCHAR) \
         FROM vendor_lots WHERE id = $1",
    )
    .bind(id)
    .bind(expiry.map(|d| d.date()))
    .bind(expiry.map(|d| d.precision().as_str()))
    .fetch_one(&mut **tx)
    .await
    .map_err(map_sqlx_error)
}

async fn renames_coa(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    name: Option<&str>,
) -> Result<bool, RepoError> {
    sqlx::query_scalar(
        "SELECT coa_name IS NOT NULL AND coa_name IS DISTINCT FROM $2::VARCHAR \
         FROM vendor_lots WHERE id = $1",
    )
    .bind(id)
    .bind(name)
    .fetch_one(&mut **tx)
    .await
    .map_err(map_sqlx_error)
}

async fn refetch(
    mut tx: Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<VendorLotWrite<VendorLotRecord>, RepoError> {
    let record = fetch(&mut tx, id).await?.ok_or(RepoError::NotFound)?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(VendorLotWrite::Done(record))
}

fn change<T>(value: Option<Option<T>>) -> (bool, Option<T>) {
    match value {
        Some(v) => (true, v),
        None => (false, None),
    }
}

impl VendorLotRepo for PgVendorLotRepo {
    async fn list(
        &self,
        filter: &VendorLotFilter,
        page: PageRequest,
    ) -> Result<Paged<VendorLotRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(format!("SELECT count(*) {VENDOR_LOT_FROM}"));
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_VENDOR_LOTS.as_str());
        push_filters(&mut rows, filter);
        rows.push(vendor_lot_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<VendorLotRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(VendorLotRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<VendorLotRecord>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch(&mut conn, id).await
    }

    async fn suggest_coa_name(
        &self,
        item_id: Uuid,
        vendor_id: Option<Uuid>,
    ) -> Result<Option<String>, RepoError> {
        sqlx::query_scalar(SUGGEST_COA_NAME)
            .bind(item_id)
            .bind(vendor_id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)
    }

    async fn create(
        &self,
        lot: NewVendorLot,
        actor: &str,
    ) -> Result<VendorLotWrite<VendorLotRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let item: Option<(bool, bool)> =
            sqlx::query_as("SELECT is_active, is_stock_tracked FROM items WHERE id = $1 FOR SHARE")
                .bind(lot.item_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        match item {
            None => return Ok(VendorLotWrite::ItemNotFound),
            Some((false, _)) => return Ok(VendorLotWrite::ItemInactive),
            Some((true, false)) => return Ok(VendorLotWrite::ItemUntracked),
            Some((true, true)) => {}
        }
        if let Some(vendor_id) = lot.vendor_id {
            let active: Option<bool> =
                sqlx::query_scalar("SELECT is_active FROM vendors WHERE id = $1 FOR SHARE")
                    .bind(vendor_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(map_sqlx_error)?;
            match active {
                None => return Ok(VendorLotWrite::VendorNotFound),
                Some(false) => return Ok(VendorLotWrite::VendorInactive),
                Some(true) => {}
            }
            let supplied: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM vendor_items WHERE vendor_id = $1 AND item_id = $2)",
            )
            .bind(vendor_id)
            .bind(lot.item_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
            if !supplied {
                return Ok(VendorLotWrite::ItemNotSupplied);
            }
        }

        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO vendor_lots (item_id, vendor_id, vendor_lot_code, manufacturer, \
             mfg_date, mfg_date_precision, expiry_date, expiry_date_precision, notes, coa_name, origin) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING id",
        )
        .bind(lot.item_id)
        .bind(lot.vendor_id)
        .bind(&lot.vendor_lot_code)
        .bind(&lot.manufacturer)
        .bind(lot.mfg.map(|d| d.date()))
        .bind(lot.mfg.map(|d| d.precision().as_str()))
        .bind(lot.expiry.map(|d| d.date()))
        .bind(lot.expiry.map(|d| d.precision().as_str()))
        .bind(&lot.notes)
        .bind(&lot.coa_name)
        .bind(&lot.origin)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        refetch(tx, id).await
    }

    async fn update(
        &self,
        id: Uuid,
        patch: VendorLotPatch,
        actor: &str,
    ) -> Result<VendorLotWrite<VendorLotRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if lock(&mut tx, id).await?.is_none() {
            return Ok(VendorLotWrite::NotFound);
        }
        if let Some(expiry) = patch.expiry
            && expiry_changes(&mut tx, id, expiry).await?
        {
            let lots = approved_lots(&mut tx, id, true).await?;
            if !lots.is_empty() {
                return Ok(VendorLotWrite::QcDone(lots));
            }
        }
        if let Some(coa_name) = &patch.coa_name
            && renames_coa(&mut tx, id, coa_name.as_deref()).await?
        {
            let lots = approved_lots(&mut tx, id, false).await?;
            if !lots.is_empty() {
                return Ok(VendorLotWrite::CoaNameLocked(lots));
            }
        }
        let (manufacturer_set, manufacturer) = change(patch.manufacturer);
        let (mfg_set, mfg) = change(patch.mfg);
        let (expiry_set, expiry) = change(patch.expiry);
        let (notes_set, notes) = change(patch.notes);
        let (coa_name_set, coa_name) = change(patch.coa_name);
        let (origin_set, origin) = change(patch.origin);
        sqlx::query(UPDATE_VENDOR_LOT)
            .bind(id)
            .bind(&patch.vendor_lot_code)
            .bind(manufacturer_set)
            .bind(&manufacturer)
            .bind(mfg_set)
            .bind(mfg.map(|d| d.date()))
            .bind(mfg.map(|d| d.precision().as_str()))
            .bind(expiry_set)
            .bind(expiry.map(|d| d.date()))
            .bind(expiry.map(|d| d.precision().as_str()))
            .bind(notes_set)
            .bind(&notes)
            .bind(coa_name_set)
            .bind(&coa_name)
            .bind(origin_set)
            .bind(&origin)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        refetch(tx, id).await
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<VendorLotWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(coa) = lock(&mut tx, id).await? else {
            return Ok(VendorLotWrite::NotFound);
        };
        let in_use: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM lots WHERE vendor_lot_id = $1) \
             OR EXISTS (SELECT 1 FROM goods_receipt_lines WHERE vendor_lot_id = $1) \
             OR EXISTS (SELECT 1 FROM stock_opening_lines WHERE vendor_lot_id = $1)",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if in_use {
            return Ok(VendorLotWrite::InUse);
        }
        sqlx::query("DELETE FROM vendor_lots WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        retire_document_files(&mut tx, coa.as_slice()).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(VendorLotWrite::Done(()))
    }

    async fn attach_coa(
        &self,
        id: Uuid,
        coa: NewCoaFile,
        uploader: Uuid,
    ) -> Result<VendorLotWrite<VendorLotRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, &uploader.to_string())
            .await
            .map_err(map_sqlx_error)?;
        let Some(old) = lock(&mut tx, id).await? else {
            return Ok(VendorLotWrite::NotFound);
        };
        if old.is_some() {
            let lots = approved_lots(&mut tx, id, false).await?;
            if !lots.is_empty() {
                return Ok(VendorLotWrite::QcDone(lots));
            }
        }
        sqlx::query(INSERT_FILE)
            .bind(coa.file_id)
            .bind(&coa.original_name)
            .bind(coa.mime_type)
            .bind(&coa.destination)
            .bind(&coa.file_name)
            .bind(format!("{}/{}", coa.destination, coa.file_name))
            .bind(coa.size)
            .bind(uploader)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query("UPDATE vendor_lots SET coa_file_id = $2 WHERE id = $1")
            .bind(id)
            .bind(coa.file_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        retire_document_files(&mut tx, old.as_slice()).await?;
        refetch(tx, id).await
    }

    async fn remove_coa(
        &self,
        id: Uuid,
        actor: &str,
    ) -> Result<VendorLotWrite<VendorLotRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let old = match lock(&mut tx, id).await? {
            None => return Ok(VendorLotWrite::NotFound),
            Some(None) => return Ok(VendorLotWrite::NoCoa),
            Some(Some(old)) => old,
        };
        let lots = approved_lots(&mut tx, id, false).await?;
        if !lots.is_empty() {
            return Ok(VendorLotWrite::QcDone(lots));
        }
        sqlx::query("UPDATE vendor_lots SET coa_file_id = NULL WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        retire_document_files(&mut tx, &[old]).await?;
        refetch(tx, id).await
    }
}
