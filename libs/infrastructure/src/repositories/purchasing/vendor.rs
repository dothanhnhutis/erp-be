use domain::{
    entities::vendor::{VendorItemRecord, VendorRecord},
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        purchasing::{
            NewVendor, VendorDeletion, VendorFilter, VendorItemFilter, VendorItemNames,
            VendorItemWrite, VendorPatch, VendorRepo, VendorSort,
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

use super::{count, item_ref};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
};

#[derive(Clone)]
pub struct PgVendorRepo {
    pool: PgPool,
}

impl PgVendorRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Cột của [`VendorRow`], alias `v`.
macro_rules! vendor_columns {
    () => {
        "v.id, v.code, v.name, v.alias, v.tax_code, v.address, v.phone, v.email, v.notes, \
         v.is_active, v.created_at, v.updated_at"
    };
}

/// Ghép thêm WHERE / ORDER BY.
const SELECT_VENDOR: &str = concat!("SELECT ", vendor_columns!(), " FROM vendors v");

const INSERT_VENDOR: &str = concat!(
    "INSERT INTO vendors AS v (code, name, alias, tax_code, address, phone, email, notes) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING ",
    vendor_columns!()
);

/// Trường tuỳ chọn: `$n` = có đổi không, `$n+1` = giá trị mới (NULL = xoá).
const UPDATE_VENDOR: &str = concat!(
    r#"
    UPDATE vendors v
    SET code = COALESCE($2::VARCHAR, code),
        name = COALESCE($3::VARCHAR, name),
        alias = CASE WHEN $4::BOOLEAN THEN $5::VARCHAR ELSE alias END,
        tax_code = CASE WHEN $6::BOOLEAN THEN $7::VARCHAR ELSE tax_code END,
        address = CASE WHEN $8::BOOLEAN THEN $9::VARCHAR ELSE address END,
        phone = CASE WHEN $10::BOOLEAN THEN $11::VARCHAR ELSE phone END,
        email = CASE WHEN $12::BOOLEAN THEN $13::VARCHAR ELSE email END,
        notes = CASE WHEN $14::BOOLEAN THEN $15::TEXT ELSE notes END,
        is_active = COALESCE($16::BOOLEAN, is_active)
    WHERE v.id = $1
    RETURNING "#,
    vendor_columns!()
);

/// Hàng trong danh sách của NCC + đơn vị chính. Ghép thêm WHERE / ORDER BY.
const SELECT_VENDOR_ITEM: &str = "SELECT vi.vendor_id, vi.created_at, \
     vi.vendor_item_code, vi.vendor_item_name, \
     i.id AS item_id, i.code AS item_code, i.name AS item_name, i.item_type, \
     i.is_active AS item_is_active, b.code AS base_uom_code \
     FROM vendor_items vi JOIN items i ON i.id = vi.item_id JOIN uoms b ON b.id = i.base_uom_id";

#[derive(sqlx::FromRow)]
struct VendorRow {
    id: Uuid,
    code: String,
    name: String,
    alias: Option<String>,
    tax_code: Option<String>,
    address: Option<String>,
    phone: Option<String>,
    email: Option<String>,
    notes: Option<String>,
    is_active: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<VendorRow> for VendorRecord {
    fn from(r: VendorRow) -> Self {
        VendorRecord {
            id: r.id,
            code: r.code,
            name: r.name,
            alias: r.alias,
            tax_code: r.tax_code,
            address: r.address,
            phone: r.phone,
            email: r.email,
            notes: r.notes,
            is_active: r.is_active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(sqlx::FromRow)]
struct VendorItemRow {
    vendor_id: Uuid,
    created_at: DateTime<Utc>,
    vendor_item_code: Option<String>,
    vendor_item_name: Option<String>,
    item_id: Uuid,
    item_code: String,
    item_name: String,
    item_type: String,
    item_is_active: bool,
    base_uom_code: String,
}

impl TryFrom<VendorItemRow> for VendorItemRecord {
    type Error = DomainError;
    fn try_from(r: VendorItemRow) -> Result<Self, Self::Error> {
        Ok(VendorItemRecord {
            vendor_id: r.vendor_id,
            item: item_ref(
                r.item_id,
                r.item_code,
                r.item_name,
                &r.item_type,
                r.base_uom_code,
                r.item_is_active,
            )?,
            vendor_item_code: r.vendor_item_code,
            vendor_item_name: r.vendor_item_name,
            created_at: r.created_at,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &VendorFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &[
                "v.code",
                "v.name",
                "v.alias",
                "v.tax_code",
                "v.phone",
                "v.email",
            ],
            q,
        );
    }
    if let Some(active) = f.is_active {
        cond.next(qb).push("v.is_active = ").push_bind(active);
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM vendor_items vi WHERE vi.vendor_id = v.id AND vi.item_id = ",
            )
            .push_bind(item_id)
            .push(")");
    }
}

fn vendor_order_by(f: &VendorFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            VendorSort::Code => ("v.code", ""),
            VendorSort::Name => ("lower(v.name)", ""),
            VendorSort::CreatedAt => ("v.created_at", ""),
            VendorSort::UpdatedAt => ("v.updated_at", ""),
        },
        "v.id",
    )
}

fn push_item_filters(qb: &mut QueryBuilder<Postgres>, vendor_id: Uuid, f: &VendorItemFilter) {
    let mut cond = Where::default();
    cond.next(qb).push("vi.vendor_id = ").push_bind(vendor_id);
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &[
                "i.code",
                "i.name",
                "i.alias",
                "vi.vendor_item_code",
                "vi.vendor_item_name",
            ],
            q,
        );
    }
    if let Some(active) = f.is_active {
        cond.next(qb).push("i.is_active = ").push_bind(active);
    }
}

async fn fetch_vendor_item<'e, E>(
    executor: E,
    vendor_id: Uuid,
    item_id: Uuid,
) -> Result<Option<VendorItemRecord>, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_VENDOR_ITEM);
    qb.push(" WHERE vi.vendor_id = ")
        .push_bind(vendor_id)
        .push(" AND vi.item_id = ")
        .push_bind(item_id);
    let row: Option<VendorItemRow> = qb
        .build_query_as()
        .fetch_optional(executor)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(VendorItemRecord::try_from).transpose()?)
}

impl VendorRepo for PgVendorRepo {
    async fn list(
        &self,
        filter: &VendorFilter,
        page: PageRequest,
    ) -> Result<Paged<VendorRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*) FROM vendors v");
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_VENDOR);
        push_filters(&mut rows, filter);
        rows.push(vendor_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<VendorRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Paged {
            items: items.into_iter().map(Into::into).collect(),
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<VendorRecord>, RepoError> {
        let mut qb = QueryBuilder::<Postgres>::new(SELECT_VENDOR);
        qb.push(" WHERE v.id = ").push_bind(id);
        let row: Option<VendorRow> = qb
            .build_query_as()
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(row.map(Into::into))
    }

    async fn create(&self, vendor: NewVendor, actor: &str) -> Result<VendorRecord, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let row: VendorRow = sqlx::query_as(INSERT_VENDOR)
            .bind(&vendor.code)
            .bind(&vendor.name)
            .bind(vendor.alias.as_deref())
            .bind(vendor.tax_code.as_deref())
            .bind(vendor.address.as_deref())
            .bind(vendor.phone.as_deref())
            .bind(vendor.email.as_deref())
            .bind(vendor.notes.as_deref())
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(row.into())
    }

    async fn update(
        &self,
        id: Uuid,
        patch: VendorPatch,
        actor: &str,
    ) -> Result<Option<VendorRecord>, RepoError> {
        fn changed(field: &Option<Option<String>>) -> (bool, Option<&str>) {
            (field.is_some(), field.as_ref().and_then(|v| v.as_deref()))
        }
        let (alias_set, alias) = changed(&patch.alias);
        let (tax_set, tax_code) = changed(&patch.tax_code);
        let (address_set, address) = changed(&patch.address);
        let (phone_set, phone) = changed(&patch.phone);
        let (email_set, email) = changed(&patch.email);
        let (notes_set, notes) = changed(&patch.notes);

        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let row: Option<VendorRow> = sqlx::query_as(UPDATE_VENDOR)
            .bind(id)
            .bind(patch.code.as_deref())
            .bind(patch.name.as_deref())
            .bind(alias_set)
            .bind(alias)
            .bind(tax_set)
            .bind(tax_code)
            .bind(address_set)
            .bind(address)
            .bind(phone_set)
            .bind(phone)
            .bind(email_set)
            .bind(email)
            .bind(notes_set)
            .bind(notes)
            .bind(patch.is_active)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(row.map(Into::into))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<VendorDeletion, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        // FOR UPDATE: chặn tạo phiếu mới (khoá FOR SHARE dòng NCC) trong lúc đếm và xoá.
        let locked: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM vendors WHERE id = $1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if locked.is_none() {
            return Ok(VendorDeletion::NotFound);
        }

        let orders: i64 =
            sqlx::query_scalar("SELECT count(*) FROM purchase_orders WHERE vendor_id = $1")
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if orders > 0 {
            return Ok(VendorDeletion::InUse(count(orders)));
        }
        // Khoá FOR UPDATE ở trên cũng chặn gắn tài liệu mới (khoá FOR SHARE dòng NCC).
        let documents: i64 =
            sqlx::query_scalar("SELECT count(*) FROM item_documents WHERE vendor_id = $1")
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if documents > 0 {
            return Ok(VendorDeletion::HasDocuments(count(documents)));
        }

        // Danh sách hàng là một phần của NCC → xoá cùng. Bảng khác chặn → rollback cả hai.
        for sql in [
            "DELETE FROM vendor_items WHERE vendor_id = $1",
            "DELETE FROM vendors WHERE id = $1",
        ] {
            match sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)
            {
                Ok(_) => {}
                Err(RepoError::ForeignKeyViolation(_)) => return Ok(VendorDeletion::Referenced),
                Err(e) => return Err(e),
            }
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(VendorDeletion::Deleted)
    }

    async fn list_items(
        &self,
        vendor_id: Uuid,
        filter: &VendorItemFilter,
        page: PageRequest,
    ) -> Result<Option<Paged<VendorItemRecord>>, RepoError> {
        let exists: Option<i32> = sqlx::query_scalar("SELECT 1 FROM vendors WHERE id = $1")
            .bind(vendor_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        if exists.is_none() {
            return Ok(None);
        }

        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM vendor_items vi JOIN items i ON i.id = vi.item_id",
        );
        push_item_filters(&mut total, vendor_id, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_VENDOR_ITEM);
        push_item_filters(&mut rows, vendor_id, filter);
        rows.push(" ORDER BY i.code, i.id LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<VendorItemRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Some(Paged {
            items: items
                .into_iter()
                .map(VendorItemRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        }))
    }

    async fn put_item(
        &self,
        vendor_id: Uuid,
        item_id: Uuid,
        names: &VendorItemNames,
        actor: &str,
    ) -> Result<VendorItemWrite, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        // KEY SHARE: NCC không bị xoá xen giữa, nhưng vẫn sửa được thông tin khác.
        let vendor: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM vendors WHERE id = $1 FOR KEY SHARE")
                .bind(vendor_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if vendor.is_none() {
            return Ok(VendorItemWrite::VendorNotFound);
        }

        // FOR SHARE: hàng không bị tắt / xoá xen giữa lúc kiểm tra và lúc ghi.
        let item: Option<(bool, bool)> =
            sqlx::query_as("SELECT is_active, is_stock_tracked FROM items WHERE id = $1 FOR SHARE")
                .bind(item_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        let Some((item_active, stock_tracked)) = item else {
            return Ok(VendorItemWrite::ItemNotFound);
        };
        // Không đổi sau khi tạo → hàng không quản lý tồn kho chưa bao giờ có trong danh sách.
        if !stock_tracked {
            return Ok(VendorItemWrite::ItemNotStockTracked);
        }

        let exists: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM vendor_items WHERE vendor_id = $1 AND item_id = $2")
                .bind(vendor_id)
                .bind(item_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        // Thêm mới hàng đang tắt bị chặn; hàng đã có thì vẫn sửa được mã / tên của NCC.
        if exists.is_none() && !item_active {
            return Ok(VendorItemWrite::ItemInactive);
        }
        // Hai request thêm cùng lúc: request sau không lỗi, chỉ thành "đã có" và ghi đè mã / tên.
        // `xmax = 0` ⇔ dòng vừa được INSERT (không phải nhánh DO UPDATE).
        let created: bool = sqlx::query_scalar(
            "INSERT INTO vendor_items (vendor_id, item_id, vendor_item_code, vendor_item_name) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (vendor_id, item_id) DO UPDATE \
             SET vendor_item_code = EXCLUDED.vendor_item_code, \
                 vendor_item_name = EXCLUDED.vendor_item_name \
             RETURNING (xmax = 0)",
        )
        .bind(vendor_id)
        .bind(item_id)
        .bind(names.vendor_item_code.as_deref())
        .bind(names.vendor_item_name.as_deref())
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let record = fetch_vendor_item(&mut *tx, vendor_id, item_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(VendorItemWrite::Done { record, created })
    }

    async fn delete_item(
        &self,
        vendor_id: Uuid,
        item_id: Uuid,
        actor: &str,
    ) -> Result<bool, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let deleted = sqlx::query("DELETE FROM vendor_items WHERE vendor_id = $1 AND item_id = $2")
            .bind(vendor_id)
            .bind(item_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(deleted > 0)
    }
}
