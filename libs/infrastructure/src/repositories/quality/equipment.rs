use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::quality::{
        Signature,
        equipment::{Equipment, EquipmentContent, EquipmentKind, EquipmentLog, EquipmentLogKind},
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        quality::{
            QualityRefusal, Refusable,
            equipment::{EquipmentFilter, EquipmentRepo, NewEquipmentLog},
        },
    },
};
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{UserCol, accept, case::Tx, sign, user_json};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        query::{Where, push_contains_any},
        tx::begin_as,
    },
    repositories::{catalog::count, stock::TODAY_VN},
};

#[derive(Clone)]
pub struct PgEquipmentRepo {
    pool: PgPool,
}

impl PgEquipmentRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn begin(&self, user_id: Uuid) -> Result<Tx<'static>, RepoError> {
        begin_as(&self.pool, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)
    }
}

static FROM: LazyLock<String> = LazyLock::new(|| {
    format!(
        " FROM (SELECT e.*, equipment_due_on(e.id, 'CALIBRATION') AS calibration_due_on, \
         equipment_due_on(e.id, 'MAINTENANCE') AS maintenance_due_on, \
         equipment_faulty(e.id) AS faulty FROM equipment e) d \
         CROSS JOIN LATERAL (SELECT COALESCE(LEAST(d.calibration_due_on, d.maintenance_due_on) \
         < {TODAY_VN}, FALSE) AS overdue) o"
    )
});

static SELECT: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT d.id, d.code, d.name, d.kind, d.location, d.model, d.serial_no, d.limits, \
         d.calibration_days, d.maintenance_days, d.notes, d.is_active, d.revision, \
         d.calibration_due_on, d.maintenance_due_on, d.faulty, o.overdue, \
         (SELECT max(g.performed_at) FROM equipment_logs g WHERE g.equipment_id = d.id \
          AND g.kind = 'CLEANING' AND g.passed) AS last_cleaned_at, \
         {}, d.created_at, d.updated_at{}",
        user_json("d", "created_by"),
        FROM.as_str()
    )
});

static SELECT_LOGS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT g.id, g.kind, g.performed_at, g.details, g.reading, g.passed, g.next_due_on, \
         {}, g.created_at, {}, g.checked_at FROM equipment_logs g \
         WHERE g.equipment_id = $1 AND ($2::VARCHAR IS NULL OR g.kind = $2) \
         ORDER BY g.performed_at DESC, g.id DESC LIMIT $3 OFFSET $4",
        user_json("g", "created_by"),
        user_json("g", "checked_by"),
    )
});

#[derive(sqlx::FromRow)]
struct EquipmentRow {
    id: Uuid,
    code: String,
    name: String,
    kind: String,
    location: Option<String>,
    model: Option<String>,
    serial_no: Option<String>,
    limits: Option<String>,
    calibration_days: Option<i32>,
    maintenance_days: Option<i32>,
    notes: Option<String>,
    is_active: bool,
    revision: i32,
    calibration_due_on: Option<NaiveDate>,
    maintenance_due_on: Option<NaiveDate>,
    last_cleaned_at: Option<DateTime<Utc>>,
    overdue: bool,
    faulty: bool,
    created_by: UserCol,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl TryFrom<EquipmentRow> for Equipment {
    type Error = DomainError;
    fn try_from(r: EquipmentRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: r.id,
            content: EquipmentContent {
                code: r.code,
                name: r.name,
                kind: EquipmentKind::from_str(&r.kind)?,
                location: r.location,
                model: r.model,
                serial_no: r.serial_no,
                limits: r.limits,
                calibration_days: r.calibration_days,
                maintenance_days: r.maintenance_days,
                notes: r.notes,
                is_active: r.is_active,
            },
            revision: r.revision,
            calibration_due_on: r.calibration_due_on,
            maintenance_due_on: r.maintenance_due_on,
            last_cleaned_at: r.last_cleaned_at,
            overdue: r.overdue,
            faulty: r.faulty,
            created_by: r.created_by.0.into(),
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct LogRow {
    id: Uuid,
    kind: String,
    performed_at: DateTime<Utc>,
    details: String,
    reading: Option<String>,
    passed: bool,
    next_due_on: Option<NaiveDate>,
    created_by: UserCol,
    created_at: DateTime<Utc>,
    checked_by: Option<UserCol>,
    checked_at: Option<DateTime<Utc>>,
}

impl TryFrom<LogRow> for EquipmentLog {
    type Error = DomainError;
    fn try_from(r: LogRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: r.id,
            kind: EquipmentLogKind::from_str(&r.kind)?,
            performed_at: r.performed_at,
            details: r.details,
            reading: r.reading,
            passed: r.passed,
            next_due_on: r.next_due_on,
            created: Signature {
                by: r.created_by.0.into(),
                at: r.created_at,
            },
            checked: sign(r.checked_by, r.checked_at),
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &EquipmentFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &["d.code", "d.name", "d.location", "d.serial_no"],
            q,
        );
    }
    if let Some(kind) = f.kind {
        cond.next(qb).push("d.kind = ").push_bind(kind.as_str());
    }
    if let Some(is_active) = f.is_active {
        cond.next(qb).push("d.is_active = ").push_bind(is_active);
    }
    if f.attention {
        cond.next(qb)
            .push("d.is_active AND (o.overdue OR d.faulty)");
    }
}

async fn fetch(conn: &mut PgConnection, id: Uuid) -> Result<Option<Equipment>, RepoError> {
    let row: Option<EquipmentRow> = QueryBuilder::<Postgres>::new(SELECT.as_str())
        .push(" WHERE d.id = ")
        .push_bind(id)
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(TryInto::try_into).transpose()?)
}

async fn finish(mut tx: Tx<'_>, id: Uuid) -> Result<Refusable<Equipment>, RepoError> {
    let saved = fetch(&mut tx, id).await?.ok_or(RepoError::NotFound)?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(Ok(saved))
}

async fn lock_revision(tx: &mut Tx<'_>, id: Uuid) -> Result<Refusable<i32>, RepoError> {
    let revision = sqlx::query_scalar("SELECT revision FROM equipment WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    Ok(revision.ok_or(QualityRefusal::NotFound))
}

fn code_taken(e: sqlx::Error) -> Result<QualityRefusal, RepoError> {
    match map_sqlx_error(e) {
        RepoError::UniqueViolation(_) => Ok(QualityRefusal::CodeTaken),
        other => Err(other),
    }
}

impl EquipmentRepo for PgEquipmentRepo {
    async fn list(
        &self,
        filter: &EquipmentFilter,
        page: PageRequest,
    ) -> Result<Paged<Equipment>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*)");
        total.push(FROM.as_str());
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let mut rows = QueryBuilder::<Postgres>::new(SELECT.as_str());
        push_filters(&mut rows, filter);
        rows.push(" ORDER BY d.code LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let rows: Vec<EquipmentRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: rows
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<Equipment>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch(&mut conn, id).await
    }

    async fn create(
        &self,
        c: EquipmentContent,
        user_id: Uuid,
    ) -> Result<Refusable<Equipment>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let created = sqlx::query_scalar(
            "INSERT INTO equipment (code, name, kind, location, model, serial_no, limits, \
             calibration_days, maintenance_days, notes, is_active, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) RETURNING id",
        )
        .bind(&c.code)
        .bind(&c.name)
        .bind(c.kind.as_str())
        .bind(c.location.as_deref())
        .bind(c.model.as_deref())
        .bind(c.serial_no.as_deref())
        .bind(c.limits.as_deref())
        .bind(c.calibration_days)
        .bind(c.maintenance_days)
        .bind(c.notes.as_deref())
        .bind(c.is_active)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await;
        match created {
            Ok(id) => finish(tx, id).await,
            Err(e) => code_taken(e).map(Err),
        }
    }

    async fn update(
        &self,
        id: Uuid,
        revision: i32,
        c: EquipmentContent,
        user_id: Uuid,
    ) -> Result<Refusable<Equipment>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        if accept!(lock_revision(&mut tx, id).await?) != revision {
            return Ok(Err(QualityRefusal::Stale));
        }
        let updated = sqlx::query(
            "UPDATE equipment SET code = $2, name = $3, kind = $4, location = $5, model = $6, \
             serial_no = $7, limits = $8, calibration_days = $9, maintenance_days = $10, \
             notes = $11, is_active = $12, revision = revision + 1 WHERE id = $1",
        )
        .bind(id)
        .bind(&c.code)
        .bind(&c.name)
        .bind(c.kind.as_str())
        .bind(c.location.as_deref())
        .bind(c.model.as_deref())
        .bind(c.serial_no.as_deref())
        .bind(c.limits.as_deref())
        .bind(c.calibration_days)
        .bind(c.maintenance_days)
        .bind(c.notes.as_deref())
        .bind(c.is_active)
        .execute(&mut *tx)
        .await;
        match updated {
            Ok(_) => finish(tx, id).await,
            Err(e) => code_taken(e).map(Err),
        }
    }

    async fn logs(
        &self,
        id: Uuid,
        kind: Option<EquipmentLogKind>,
        page: PageRequest,
    ) -> Result<Paged<EquipmentLog>, RepoError> {
        let kind = kind.map(EquipmentLogKind::as_str);
        let total: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM equipment_logs WHERE equipment_id = $1 \
             AND ($2::VARCHAR IS NULL OR kind = $2)",
        )
        .bind(id)
        .bind(kind)
        .fetch_one(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        let rows: Vec<LogRow> = sqlx::query_as(SELECT_LOGS.as_str())
            .bind(id)
            .bind(kind)
            .bind(page.limit())
            .bind(page.offset())
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: rows
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn add_log(
        &self,
        id: Uuid,
        log: NewEquipmentLog,
        user_id: Uuid,
    ) -> Result<Refusable<Equipment>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        accept!(lock_revision(&mut tx, id).await?);
        sqlx::query(
            "INSERT INTO equipment_logs (equipment_id, kind, performed_at, details, reading, \
             passed, next_due_on, created_by) \
             SELECT e.id, $2, $3, $4, $5, $6, CASE WHEN $6 THEN COALESCE($7, \
             ($3 AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE + CASE $2 \
             WHEN 'CALIBRATION' THEN e.calibration_days \
             WHEN 'MAINTENANCE' THEN e.maintenance_days END) END, $8 \
             FROM equipment e WHERE e.id = $1",
        )
        .bind(id)
        .bind(log.kind.as_str())
        .bind(log.performed_at)
        .bind(&log.details)
        .bind(log.reading.as_deref())
        .bind(log.passed)
        .bind(log.next_due_on)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        finish(tx, id).await
    }

    async fn check_log(
        &self,
        id: Uuid,
        log_id: Uuid,
        user_id: Uuid,
    ) -> Result<Refusable<Equipment>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let log: Option<(Uuid, bool)> = sqlx::query_as(
            "SELECT created_by, checked_at IS NOT NULL FROM equipment_logs \
             WHERE id = $1 AND equipment_id = $2 FOR UPDATE",
        )
        .bind(log_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let refusal = match log {
            None => Some(QualityRefusal::LogNotFound),
            Some((_, true)) => Some(QualityRefusal::LogChecked),
            Some((author, _)) if author == user_id => Some(QualityRefusal::SelfCheck),
            Some(_) => None,
        };
        if let Some(refusal) = refusal {
            return Ok(Err(refusal));
        }
        sqlx::query("UPDATE equipment_logs SET checked_at = now(), checked_by = $2 WHERE id = $1")
            .bind(log_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        finish(tx, id).await
    }
}
