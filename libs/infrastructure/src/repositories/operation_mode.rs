use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        operation_mode::{GmpReadiness, OperationMode, OperationModeChange},
        purchase_order::UserRef,
    },
    errors::DomainError,
    repositories::{RepoError, operation_mode::OperationModeRepo, stock::LotPending},
};
use sqlx::{
    PgConnection, PgPool,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{
    catalog::count,
    stock::{TODAY_VN, lot::pending_condition},
};
use crate::{persistence::error::map_sqlx_error, postgres::tx::begin_as};

const SWITCH_LOCK: &str = "SELECT pg_advisory_xact_lock(hashtext('operation_mode'))";

pub(crate) async fn operation_mode(conn: &mut PgConnection) -> Result<OperationMode, RepoError> {
    let mode: Option<String> = sqlx::query_scalar(
        "SELECT mode FROM operation_mode_changes ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(match mode {
        Some(m) => OperationMode::from_str(&m)?,
        None => OperationMode::Gmp,
    })
}

static SELECT_READINESS: LazyLock<String> = LazyLock::new(|| {
    let counted = |pending| format!("count(*) FILTER (WHERE {})", pending_condition(pending));
    format!(
        "SELECT {}, count(*) FILTER (WHERE COALESCE(stk.qty_base, 0) > 0 \
         AND l.status <> 'REJECTED' \
         AND COALESCE(COALESCE(l.expiry_date, vl.expiry_date) <= {TODAY_VN}, FALSE)), \
         {}, {}, {}, \
         count(*) FILTER (WHERE COALESCE(stk.qty_base, 0) > 0 AND {}) \
         FROM lots l JOIN items i ON i.id = l.item_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         LEFT JOIN LATERAL (SELECT sum(x.qty_base) AS qty_base FROM stock_balances x \
                            WHERE x.lot_id = l.id) stk ON TRUE",
        counted(LotPending::MissingCoa),
        counted(LotPending::ExpiredInUse),
        counted(LotPending::Untested),
        counted(LotPending::SaleBlocked),
        pending_condition(LotPending::WarehouseAccepted),
    )
});

type ChangeRow = (
    Uuid,
    String,
    String,
    DateTime<Utc>,
    Uuid,
    Option<String>,
    String,
);

#[derive(Clone)]
pub struct PgOperationModeRepo {
    pool: PgPool,
}

impl PgOperationModeRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl OperationModeRepo for PgOperationModeRepo {
    async fn current(&self) -> Result<OperationMode, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        operation_mode(&mut conn).await
    }

    async fn history(&self) -> Result<Vec<OperationModeChange>, RepoError> {
        let rows: Vec<ChangeRow> = sqlx::query_as(
            "SELECT c.id, c.mode, c.reason, c.created_at, u.id, u.username, u.email \
             FROM operation_mode_changes c JOIN users u ON u.id = c.created_by \
             ORDER BY c.created_at DESC, c.id DESC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        rows.into_iter()
            .map(|(id, mode, reason, created_at, user_id, username, email)| {
                Ok(OperationModeChange {
                    id,
                    mode: OperationMode::from_str(&mode)?,
                    reason,
                    created_by: UserRef {
                        id: user_id,
                        username,
                        email,
                    },
                    created_at,
                })
            })
            .collect::<Result<_, DomainError>>()
            .map_err(RepoError::from)
    }

    async fn readiness(&self) -> Result<GmpReadiness, RepoError> {
        let (missing_coa, expired_in_stock, expired_in_use, untested, sale_blocked, accepted): (
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = sqlx::query_as(SELECT_READINESS.as_str())
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let without_spec: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM items i WHERE i.is_active AND i.is_stock_tracked \
             AND i.requires_qc AND NOT EXISTS (SELECT 1 FROM item_specs s \
                                               WHERE s.item_id = i.id AND s.status = 'ACTIVE')",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        Ok(GmpReadiness {
            missing_coa: count(missing_coa),
            expired_in_stock: count(expired_in_stock),
            expired_in_use: count(expired_in_use),
            untested: count(untested),
            sale_blocked: count(sale_blocked),
            warehouse_accepted: count(accepted),
            items_without_spec: count(without_spec),
        })
    }

    async fn change(
        &self,
        mode: OperationMode,
        reason: String,
        user_id: Uuid,
    ) -> Result<bool, RepoError> {
        let mut tx = begin_as(&self.pool, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query(SWITCH_LOCK)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if operation_mode(&mut tx).await? == mode {
            return Ok(false);
        }
        sqlx::query(
            "INSERT INTO operation_mode_changes (mode, reason, created_by) VALUES ($1, $2, $3)",
        )
        .bind(mode.as_str())
        .bind(&reason)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(true)
    }
}
