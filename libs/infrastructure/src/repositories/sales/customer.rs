use std::collections::HashMap;

use domain::{
    entities::customer::{CustomerAddressRecord, CustomerRecord},
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        sales::{
            AddressWrite, CustomerAddressPatch, CustomerDeletion, CustomerFilter, CustomerPatch,
            CustomerRepo, CustomerSort, NewCustomer, NewCustomerAddress,
        },
    },
};
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        query::{Where, order_by, push_contains_any, push_set},
        tx::begin_as,
    },
    repositories::catalog::count,
};

#[derive(Clone)]
pub struct PgCustomerRepo {
    pool: PgPool,
}

impl PgCustomerRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

macro_rules! customer_columns {
    () => {
        "c.id, c.code, c.name, c.alias, c.tax_code, c.address, c.phone, c.email, c.contact_name, \
         c.payment_term_days, c.notes, c.is_active, c.created_at, c.updated_at"
    };
}

const SELECT_CUSTOMER: &str = concat!("SELECT ", customer_columns!(), " FROM customers c");

const INSERT_CUSTOMER: &str = concat!(
    "INSERT INTO customers AS c (code, name, alias, tax_code, address, phone, email, \
     contact_name, payment_term_days, notes) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING ",
    customer_columns!()
);

const ADDRESS_COLUMNS: &str = "id, label, address, contact_name, phone, is_default";

const HAS_DOCUMENTS: &str = "SELECT EXISTS (SELECT 1 FROM sales_orders WHERE customer_id = $1) \
     OR EXISTS (SELECT 1 FROM stock_issues WHERE customer_id = $1) \
     OR EXISTS (SELECT 1 FROM customer_returns WHERE customer_id = $1)";

#[derive(sqlx::FromRow)]
struct CustomerRow {
    id: Uuid,
    code: String,
    name: String,
    alias: Option<String>,
    tax_code: Option<String>,
    address: Option<String>,
    phone: Option<String>,
    email: Option<String>,
    contact_name: Option<String>,
    payment_term_days: Option<i32>,
    notes: Option<String>,
    is_active: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<CustomerRow> for CustomerRecord {
    fn from(r: CustomerRow) -> Self {
        CustomerRecord {
            id: r.id,
            code: r.code,
            name: r.name,
            alias: r.alias,
            tax_code: r.tax_code,
            address: r.address,
            phone: r.phone,
            email: r.email,
            contact_name: r.contact_name,
            payment_term_days: r.payment_term_days,
            notes: r.notes,
            is_active: r.is_active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(sqlx::FromRow)]
struct AddressRow {
    id: Uuid,
    label: String,
    address: String,
    contact_name: Option<String>,
    phone: Option<String>,
    is_default: bool,
}

impl From<AddressRow> for CustomerAddressRecord {
    fn from(r: AddressRow) -> Self {
        CustomerAddressRecord {
            id: r.id,
            label: r.label,
            address: r.address,
            contact_name: r.contact_name,
            phone: r.phone,
            is_default: r.is_default,
        }
    }
}

pub(crate) async fn fetch_customers(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, CustomerRecord>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_CUSTOMER);
    qb.push(" WHERE c.id = ANY(")
        .push_bind(ids.to_vec())
        .push(")");
    let rows: Vec<CustomerRow> = qb
        .build_query_as()
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows.into_iter().map(|r| (r.id, r.into())).collect())
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &CustomerFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &[
                "c.code",
                "c.name",
                "c.alias",
                "c.tax_code",
                "c.phone",
                "c.email",
                "c.contact_name",
            ],
            q,
        );
    }
    if let Some(active) = f.is_active {
        cond.next(qb).push("c.is_active = ").push_bind(active);
    }
}

fn customer_order_by(f: &CustomerFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            CustomerSort::Code => ("c.code", ""),
            CustomerSort::Name => ("lower(c.name)", ""),
            CustomerSort::CreatedAt => ("c.created_at", ""),
            CustomerSort::UpdatedAt => ("c.updated_at", ""),
        },
        "c.id",
    )
}

async fn lock_customer(conn: &mut PgConnection, id: Uuid) -> Result<bool, RepoError> {
    let found: Option<i32> = sqlx::query_scalar("SELECT 1 FROM customers WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(found.is_some())
}

async fn clear_default(conn: &mut PgConnection, customer_id: Uuid) -> Result<(), RepoError> {
    sqlx::query(
        "UPDATE customer_addresses SET is_default = FALSE WHERE customer_id = $1 AND is_default",
    )
    .bind(customer_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

impl CustomerRepo for PgCustomerRepo {
    async fn list(
        &self,
        filter: &CustomerFilter,
        page: PageRequest,
    ) -> Result<Paged<CustomerRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*) FROM customers c");
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_CUSTOMER);
        push_filters(&mut rows, filter);
        rows.push(customer_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<CustomerRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        Ok(Paged {
            items: items.into_iter().map(Into::into).collect(),
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<CustomerRecord>, RepoError> {
        let mut qb = QueryBuilder::<Postgres>::new(SELECT_CUSTOMER);
        qb.push(" WHERE c.id = ").push_bind(id);
        let row: Option<CustomerRow> = qb
            .build_query_as()
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(row.map(Into::into))
    }

    async fn create(
        &self,
        customer: NewCustomer,
        actor: &str,
    ) -> Result<CustomerRecord, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let row: CustomerRow = sqlx::query_as(INSERT_CUSTOMER)
            .bind(&customer.code)
            .bind(&customer.name)
            .bind(customer.alias.as_deref())
            .bind(customer.tax_code.as_deref())
            .bind(customer.address.as_deref())
            .bind(customer.phone.as_deref())
            .bind(customer.email.as_deref())
            .bind(customer.contact_name.as_deref())
            .bind(customer.payment_term_days)
            .bind(customer.notes.as_deref())
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(row.into())
    }

    async fn update(
        &self,
        id: Uuid,
        patch: CustomerPatch,
        actor: &str,
    ) -> Result<Option<CustomerRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let mut qb = QueryBuilder::<Postgres>::new("UPDATE customers c SET ");
        let mut set = qb.separated(", ");
        push_set(&mut set, "code", &patch.code);
        push_set(&mut set, "name", &patch.name);
        push_set(&mut set, "alias", &patch.alias);
        push_set(&mut set, "tax_code", &patch.tax_code);
        push_set(&mut set, "address", &patch.address);
        push_set(&mut set, "phone", &patch.phone);
        push_set(&mut set, "email", &patch.email);
        push_set(&mut set, "contact_name", &patch.contact_name);
        push_set(&mut set, "payment_term_days", &patch.payment_term_days);
        push_set(&mut set, "notes", &patch.notes);
        push_set(&mut set, "is_active", &patch.is_active);
        qb.push(" WHERE c.id = ")
            .push_bind(id)
            .push(concat!(" RETURNING ", customer_columns!()));
        let row: Option<CustomerRow> = qb
            .build_query_as()
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(row.map(Into::into))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<CustomerDeletion, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if !lock_customer(&mut tx, id).await? {
            return Ok(CustomerDeletion::NotFound);
        }
        let used: bool = sqlx::query_scalar(HAS_DOCUMENTS)
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if used {
            return Ok(CustomerDeletion::HasDocuments);
        }
        for sql in [
            "DELETE FROM customer_addresses WHERE customer_id = $1",
            "DELETE FROM customers WHERE id = $1",
        ] {
            match sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)
            {
                Ok(_) => {}
                Err(RepoError::ForeignKeyViolation(_)) => {
                    return Ok(CustomerDeletion::HasDocuments);
                }
                Err(e) => return Err(e),
            }
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(CustomerDeletion::Deleted)
    }

    async fn list_addresses(
        &self,
        customer_id: Uuid,
    ) -> Result<Option<Vec<CustomerAddressRecord>>, RepoError> {
        let exists: Option<i32> = sqlx::query_scalar("SELECT 1 FROM customers WHERE id = $1")
            .bind(customer_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        if exists.is_none() {
            return Ok(None);
        }
        let mut qb = QueryBuilder::<Postgres>::new("SELECT ");
        qb.push(ADDRESS_COLUMNS)
            .push(" FROM customer_addresses WHERE customer_id = ")
            .push_bind(customer_id)
            .push(" ORDER BY is_default DESC, lower(label), id");
        let rows: Vec<AddressRow> = qb
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Some(rows.into_iter().map(Into::into).collect()))
    }

    async fn add_address(
        &self,
        customer_id: Uuid,
        address: NewCustomerAddress,
        actor: &str,
    ) -> Result<AddressWrite<CustomerAddressRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if !lock_customer(&mut tx, customer_id).await? {
            return Ok(AddressWrite::CustomerNotFound);
        }
        if address.is_default {
            clear_default(&mut tx, customer_id).await?;
        }
        let row: AddressRow = sqlx::query_as(
            "INSERT INTO customer_addresses \
             (customer_id, label, address, contact_name, phone, is_default) \
             VALUES ($1, $2, $3, $4, $5, $6) \
             RETURNING id, label, address, contact_name, phone, is_default",
        )
        .bind(customer_id)
        .bind(&address.label)
        .bind(&address.address)
        .bind(address.contact_name.as_deref())
        .bind(address.phone.as_deref())
        .bind(address.is_default)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(AddressWrite::Done(row.into()))
    }

    async fn update_address(
        &self,
        customer_id: Uuid,
        address_id: Uuid,
        patch: CustomerAddressPatch,
        actor: &str,
    ) -> Result<AddressWrite<CustomerAddressRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if !lock_customer(&mut tx, customer_id).await? {
            return Ok(AddressWrite::CustomerNotFound);
        }
        let is_default: Option<bool> = sqlx::query_scalar(
            "SELECT is_default FROM customer_addresses WHERE id = $2 AND customer_id = $1",
        )
        .bind(customer_id)
        .bind(address_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some(is_default) = is_default else {
            return Ok(AddressWrite::AddressNotFound);
        };
        if patch.is_default == Some(true) && !is_default {
            clear_default(&mut tx, customer_id).await?;
        }
        let mut qb = QueryBuilder::<Postgres>::new("UPDATE customer_addresses SET ");
        let mut set = qb.separated(", ");
        push_set(&mut set, "label", &patch.label);
        push_set(&mut set, "address", &patch.address);
        push_set(&mut set, "contact_name", &patch.contact_name);
        push_set(&mut set, "phone", &patch.phone);
        push_set(&mut set, "is_default", &patch.is_default);
        qb.push(" WHERE id = ")
            .push_bind(address_id)
            .push(" RETURNING ")
            .push(ADDRESS_COLUMNS);
        let row: AddressRow = qb
            .build_query_as()
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(AddressWrite::Done(row.into()))
    }

    async fn delete_address(
        &self,
        customer_id: Uuid,
        address_id: Uuid,
        actor: &str,
    ) -> Result<AddressWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if !lock_customer(&mut tx, customer_id).await? {
            return Ok(AddressWrite::CustomerNotFound);
        }
        let deleted =
            sqlx::query("DELETE FROM customer_addresses WHERE id = $2 AND customer_id = $1")
                .bind(customer_id)
                .bind(address_id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
        if deleted == 0 {
            return Ok(AddressWrite::AddressNotFound);
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(AddressWrite::Done(()))
    }
}
