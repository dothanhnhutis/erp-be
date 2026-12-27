use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        document_event::DocumentAction,
        quality::{
            QualityDoc,
            spec::{Criterion, CriterionKind, SpecDetail, SpecRecord, SpecStatus},
        },
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        quality::{
            QualityRefusal, Refusable,
            spec::{SpecContent, SpecFilter, SpecRepo},
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder, Transaction,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{UserCol, accept, log, request_review, sign, user_json};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        query::{Where, push_contains_any},
        tx::begin_as,
    },
    repositories::{
        catalog::count,
        document_event::fetch_events,
        stock::{ITEM_COLUMNS, ItemCols},
    },
};

#[derive(Clone)]
pub struct PgSpecRepo {
    pool: PgPool,
}

impl PgSpecRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn begin(&self, user_id: Uuid) -> Result<Transaction<'static, Postgres>, RepoError> {
        begin_as(&self.pool, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)
    }
}

const SPEC_FROM: &str = "FROM item_specs s JOIN items i ON i.id = s.item_id \
     JOIN uoms bu ON bu.id = i.base_uom_id";

static SELECT_SPEC: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT s.id, s.version, s.revision, s.status, s.sampling, s.notes, s.review_notes, \
         s.submitted_at, s.approved_at, s.obsoleted_at, s.created_at, s.updated_at, \
         (SELECT count(*) FROM item_spec_criteria c WHERE c.spec_id = s.id) AS criteria_count, \
         {}, {}, {}, {}, {ITEM_COLUMNS} {SPEC_FROM}",
        user_json("s", "created_by"),
        user_json("s", "submitted_by"),
        user_json("s", "approved_by"),
        user_json("s", "obsoleted_by"),
    )
});

static COUNT_SPECS: LazyLock<String> = LazyLock::new(|| format!("SELECT count(*) {SPEC_FROM}"));

#[derive(sqlx::FromRow)]
struct SpecRow {
    id: Uuid,
    version: i32,
    revision: i32,
    status: String,
    sampling: Option<String>,
    notes: Option<String>,
    review_notes: Option<String>,
    submitted_at: Option<DateTime<Utc>>,
    approved_at: Option<DateTime<Utc>>,
    obsoleted_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    criteria_count: i64,
    created_by: UserCol,
    submitted_by: Option<UserCol>,
    approved_by: Option<UserCol>,
    obsoleted_by: Option<UserCol>,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<SpecRow> for SpecRecord {
    type Error = DomainError;
    fn try_from(r: SpecRow) -> Result<Self, Self::Error> {
        Ok(SpecRecord {
            id: r.id,
            item: r.item.try_into()?,
            version: r.version,
            revision: r.revision,
            status: SpecStatus::from_str(&r.status)?,
            criteria_count: count(r.criteria_count),
            sampling: r.sampling,
            notes: r.notes,
            review_notes: r.review_notes,
            created_by: r.created_by.0.into(),
            submitted: sign(r.submitted_by, r.submitted_at),
            approved: sign(r.approved_by, r.approved_at),
            obsoleted: sign(r.obsoleted_by, r.obsoleted_at),
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct CriterionCols {
    name: String,
    method: Option<String>,
    kind: String,
    min_value: Option<Decimal>,
    max_value: Option<Decimal>,
    unit: Option<String>,
    expected: Option<String>,
}

impl TryFrom<CriterionCols> for Criterion {
    type Error = DomainError;
    fn try_from(c: CriterionCols) -> Result<Self, Self::Error> {
        Ok(Criterion {
            name: c.name,
            method: c.method,
            kind: CriterionKind::from_str(&c.kind)?,
            min_value: c.min_value,
            max_value: c.max_value,
            unit: c.unit,
            expected: c.expected,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &SpecFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(&mut cond, qb, &["i.code", "i.name"], q);
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb).push("s.item_id = ").push_bind(item_id);
    }
    if let Some(status) = f.status {
        cond.next(qb).push("s.status = ").push_bind(status.as_str());
    }
    match f.submitted {
        Some(true) => {
            cond.next(qb)
                .push("s.status = 'DRAFT' AND s.submitted_at IS NOT NULL");
        }
        Some(false) => {
            cond.next(qb)
                .push("s.status = 'DRAFT' AND s.submitted_at IS NULL");
        }
        None => {}
    }
}

async fn fetch_detail(conn: &mut PgConnection, id: Uuid) -> Result<Option<SpecDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_SPEC.as_str());
    qb.push(" WHERE s.id = ").push_bind(id);
    let row: Option<SpecRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let criteria: Vec<CriterionCols> = sqlx::query_as(
        "SELECT name, method, kind, min_value, max_value, unit, expected \
         FROM item_spec_criteria WHERE spec_id = $1 ORDER BY line_no",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let events = fetch_events(conn, QualityDoc::ItemSpec.document_type(), id).await?;
    Ok(Some(SpecDetail {
        spec: row.try_into()?,
        criteria: criteria
            .into_iter()
            .map(Criterion::try_from)
            .collect::<Result<_, _>>()?,
        events,
    }))
}

async fn finish(
    mut tx: Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<Refusable<SpecDetail>, RepoError> {
    let detail = fetch_detail(&mut tx, id)
        .await?
        .ok_or(RepoError::NotFound)?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(Ok(detail))
}

struct Locked {
    item_id: Uuid,
    status: SpecStatus,
    revision: i32,
    created_by: Uuid,
    submitted_by: Option<Uuid>,
}

impl Locked {
    fn draft(self) -> Refusable<Self> {
        if self.status != SpecStatus::Draft {
            return Err(QualityRefusal::WrongStatus(self.status.as_str()));
        }
        Ok(self)
    }

    fn editable(self) -> Refusable<Self> {
        let spec = self.draft()?;
        if spec.submitted_by.is_some() {
            return Err(QualityRefusal::AlreadySubmitted);
        }
        Ok(spec)
    }

    fn at_revision(self, revision: i32) -> Refusable<Self> {
        if self.revision != revision {
            return Err(QualityRefusal::Stale);
        }
        Ok(self)
    }
}

async fn lock(conn: &mut PgConnection, id: Uuid) -> Result<Refusable<Locked>, RepoError> {
    let row: Option<(Uuid, String, i32, Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT item_id, status, revision, created_by, submitted_by \
         FROM item_specs WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let Some((item_id, status, revision, created_by, submitted_by)) = row else {
        return Ok(Err(QualityRefusal::NotFound));
    };
    Ok(Ok(Locked {
        item_id,
        status: SpecStatus::from_str(&status)?,
        revision,
        created_by,
        submitted_by,
    }))
}

async fn lock_item(conn: &mut PgConnection, item_id: Uuid) -> Result<bool, RepoError> {
    let usable: Option<bool> = sqlx::query_scalar(
        "SELECT is_active AND is_stock_tracked FROM items WHERE id = $1 FOR NO KEY UPDATE",
    )
    .bind(item_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(usable.unwrap_or(false))
}

async fn write_criteria(
    tx: &mut Transaction<'_, Postgres>,
    spec_id: Uuid,
    criteria: &[Criterion],
) -> Result<(), RepoError> {
    sqlx::query("DELETE FROM item_spec_criteria WHERE spec_id = $1")
        .bind(spec_id)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    for (line_no, c) in (1..).zip(criteria) {
        sqlx::query(
            "INSERT INTO item_spec_criteria \
             (spec_id, line_no, name, method, kind, min_value, max_value, unit, expected) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(spec_id)
        .bind(line_no)
        .bind(&c.name)
        .bind(c.method.as_deref())
        .bind(c.kind.as_str())
        .bind(c.min_value)
        .bind(c.max_value)
        .bind(c.unit.as_deref())
        .bind(c.expected.as_deref())
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    }
    Ok(())
}

async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    item_id: Uuid,
    content: &SpecContent,
    user_id: Uuid,
) -> Result<Uuid, RepoError> {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO item_specs (item_id, version, sampling, notes, created_by) \
         SELECT $1, COALESCE(max(version), 0) + 1, $2, $3, $4 FROM item_specs WHERE item_id = $1 \
         RETURNING id",
    )
    .bind(item_id)
    .bind(content.sampling.as_deref())
    .bind(content.notes.as_deref())
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    write_criteria(tx, id, &content.criteria).await?;
    Ok(id)
}

impl SpecRepo for PgSpecRepo {
    async fn list(
        &self,
        filter: &SpecFilter,
        page: PageRequest,
    ) -> Result<Paged<SpecRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(COUNT_SPECS.as_str());
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let mut rows = QueryBuilder::<Postgres>::new(SELECT_SPEC.as_str());
        push_filters(&mut rows, filter);
        rows.push(" ORDER BY i.code, s.version DESC, s.id LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let rows: Vec<SpecRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: rows
                .into_iter()
                .map(SpecRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<SpecDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        item_id: Uuid,
        content: SpecContent,
        user_id: Uuid,
    ) -> Result<Refusable<SpecDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        if !lock_item(&mut tx, item_id).await? {
            return Ok(Err(QualityRefusal::ItemNotUsable));
        }
        let id = insert(&mut tx, item_id, &content, user_id).await?;
        finish(tx, id).await
    }

    async fn copy(&self, id: Uuid, user_id: Uuid) -> Result<Refusable<SpecDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let Some(source) = fetch_detail(&mut tx, id).await? else {
            return Ok(Err(QualityRefusal::NotFound));
        };
        if !lock_item(&mut tx, source.spec.item.id).await? {
            return Ok(Err(QualityRefusal::ItemNotUsable));
        }
        let content = SpecContent {
            sampling: source.spec.sampling,
            notes: source.spec.notes,
            criteria: source.criteria,
        };
        let id = insert(&mut tx, source.spec.item.id, &content, user_id).await?;
        finish(tx, id).await
    }

    async fn update(
        &self,
        id: Uuid,
        revision: i32,
        content: SpecContent,
        user_id: Uuid,
    ) -> Result<Refusable<SpecDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let locked = accept!(lock(&mut tx, id).await?);
        accept!(locked.editable().and_then(|s| s.at_revision(revision)));
        write_criteria(&mut tx, id, &content.criteria).await?;
        sqlx::query(
            "UPDATE item_specs SET sampling = $2, notes = $3, revision = revision + 1 \
             WHERE id = $1",
        )
        .bind(id)
        .bind(content.sampling.as_deref())
        .bind(content.notes.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        finish(tx, id).await
    }

    async fn delete(&self, id: Uuid, user_id: Uuid) -> Result<Refusable<()>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let locked = accept!(lock(&mut tx, id).await?);
        accept!(locked.editable());
        sqlx::query("DELETE FROM item_specs WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(Ok(()))
    }

    async fn submit(&self, id: Uuid, user_id: Uuid) -> Result<Refusable<SpecDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let locked = accept!(lock(&mut tx, id).await?);
        accept!(locked.editable());
        let has_criteria: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM item_spec_criteria WHERE spec_id = $1)",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if !has_criteria {
            return Ok(Err(QualityRefusal::NoCriteria));
        }
        sqlx::query(
            "UPDATE item_specs SET submitted_at = now(), submitted_by = $2, review_notes = NULL \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        request_review(&mut tx, QualityDoc::ItemSpec, id, user_id).await?;
        finish(tx, id).await
    }

    async fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
    ) -> Result<Refusable<SpecDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let locked = accept!(lock(&mut tx, id).await?);
        let spec = accept!(locked.draft().and_then(|s| s.at_revision(revision)));
        let Some(submitted_by) = spec.submitted_by else {
            return Ok(Err(QualityRefusal::NotSubmitted));
        };
        if user_id == spec.created_by || user_id == submitted_by {
            return Ok(Err(QualityRefusal::SelfApproval));
        }
        lock_item(&mut tx, spec.item_id).await?;
        let replaced: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE item_specs SET status = 'OBSOLETE', obsoleted_at = now(), obsoleted_by = $2 \
             WHERE item_id = $1 AND status = 'ACTIVE' RETURNING id",
        )
        .bind(spec.item_id)
        .bind(user_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        for old in replaced {
            log(
                &mut tx,
                QualityDoc::ItemSpec,
                old,
                DocumentAction::Obsolete,
                Some("Được thay bằng phiên bản mới"),
                user_id,
            )
            .await?;
        }
        sqlx::query(
            "UPDATE item_specs SET status = 'ACTIVE', approved_at = now(), approved_by = $2 \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        log(
            &mut tx,
            QualityDoc::ItemSpec,
            id,
            DocumentAction::Approve,
            None,
            user_id,
        )
        .await?;
        finish(tx, id).await
    }

    async fn reject(
        &self,
        id: Uuid,
        reason: String,
        user_id: Uuid,
    ) -> Result<Refusable<SpecDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let locked = accept!(lock(&mut tx, id).await?);
        if accept!(locked.draft()).submitted_by.is_none() {
            return Ok(Err(QualityRefusal::NotSubmitted));
        }
        sqlx::query(
            "UPDATE item_specs SET submitted_at = NULL, submitted_by = NULL, review_notes = $2, \
             revision = revision + 1 WHERE id = $1",
        )
        .bind(id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        log(
            &mut tx,
            QualityDoc::ItemSpec,
            id,
            DocumentAction::Reject,
            Some(&reason),
            user_id,
        )
        .await?;
        finish(tx, id).await
    }

    async fn obsolete(
        &self,
        id: Uuid,
        reason: String,
        user_id: Uuid,
    ) -> Result<Refusable<SpecDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let spec = accept!(lock(&mut tx, id).await?);
        if spec.status != SpecStatus::Active {
            return Ok(Err(QualityRefusal::WrongStatus(spec.status.as_str())));
        }
        sqlx::query(
            "UPDATE item_specs SET status = 'OBSOLETE', obsoleted_at = now(), obsoleted_by = $2 \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        log(
            &mut tx,
            QualityDoc::ItemSpec,
            id,
            DocumentAction::Obsolete,
            Some(&reason),
            user_id,
        )
        .await?;
        finish(tx, id).await
    }
}
