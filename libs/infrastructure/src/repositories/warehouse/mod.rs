macro_rules! zone_usable {
    () => {
        "(z.is_active AND l.is_active)"
    };
}

macro_rules! bin_usable {
    () => {
        "(b.is_active AND z.is_active AND l.is_active)"
    };
}

pub mod bin;
pub mod location;
pub mod zone;

use domain::{
    entities::warehouse::ParentRef,
    repositories::{RepoError, warehouse::WarehouseDeletion},
};
use sqlx::{PgPool, types::uuid::Uuid};

use crate::{persistence::error::map_sqlx_error, postgres::tx::begin_as};

pub const ZONE_USABLE_SQL: &str = zone_usable!();
pub const BIN_USABLE_SQL: &str = bin_usable!();

fn count(n: i64) -> u64 {
    n.max(0) as u64
}

fn parent(id: Uuid, code: String, name: String, is_active: bool) -> ParentRef {
    ParentRef {
        id,
        code,
        name,
        is_active,
    }
}

async fn delete_checked(
    pool: &PgPool,
    actor: &str,
    id: Uuid,
    lock_sql: &'static str,
    children_sql: Option<&'static str>,
    delete_sql: &'static str,
) -> Result<WarehouseDeletion, RepoError> {
    let mut tx = begin_as(pool, actor).await.map_err(map_sqlx_error)?;
    let locked: Option<i32> = sqlx::query_scalar(lock_sql)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
    if locked.is_none() {
        return Ok(WarehouseDeletion::NotFound);
    }

    if let Some(sql) = children_sql {
        let children: i64 = sqlx::query_scalar(sql)
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if children > 0 {
            return Ok(WarehouseDeletion::HasChildren(count(children)));
        }
    }

    match sqlx::query(delete_sql)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)
    {
        Ok(_) => {}
        Err(RepoError::ForeignKeyViolation(_)) => return Ok(WarehouseDeletion::Referenced),
        Err(e) => return Err(e),
    }
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(WarehouseDeletion::Deleted)
}
