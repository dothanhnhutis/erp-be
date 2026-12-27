use std::{marker::PhantomData, str::FromStr};

use domain::{
    entities::{
        document_event::DocumentAction,
        quality::{
            DocStatus,
            case::{Case, CaseDetail, CaseHeader, CodeRef, QualityCase},
            test_report::ReportLot,
        },
        stock::LotStatus,
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        quality::{
            QualityRefusal, Refusable,
            case::{CaseRepo, CaseWrite},
        },
    },
};
use sqlx::{
    AssertSqlSafe, FromRow, PgConnection, PgPool, Postgres, QueryBuilder, Transaction,
    postgres::PgRow,
    types::{
        Json,
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{UserCol, accept, log, sign, user_json, workflow::Workflow};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{doc_number::next_document_number, tx::begin_as},
    repositories::{catalog::count, document_event::fetch_events},
};

pub(crate) type Tx<'a> = Transaction<'a, Postgres>;

pub trait PgCase: QualityCase {
    const TABLE: &'static str;
    const PREFIX: &'static str;
    type Row: for<'r> FromRow<'r, PgRow> + Send + Unpin;

    fn columns() -> &'static str;
    fn push_filters(qb: &mut QueryBuilder<Postgres>, filter: &Self::Filter);
    fn body(row: Self::Row) -> Result<Self::Body, DomainError>;

    fn check(
        tx: &mut Transaction<'_, Postgres>,
        id: Option<Uuid>,
        content: &Self::Content,
    ) -> impl Future<Output = Result<Refusable<()>, RepoError>> + Send;

    fn insert(
        tx: &mut Transaction<'_, Postgres>,
        number: &str,
        content: &Self::Content,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Uuid, RepoError>> + Send;

    fn write(
        tx: &mut Transaction<'_, Postgres>,
        id: Uuid,
        content: &Self::Content,
    ) -> impl Future<Output = Result<(), RepoError>> + Send;

    fn approved(
        _tx: &mut Transaction<'_, Postgres>,
        _case: &Case<Self::Body>,
        _user_id: Uuid,
    ) -> impl Future<Output = Result<(), RepoError>> + Send {
        async { Ok(()) }
    }
}

pub struct PgCaseRepo<C> {
    pool: PgPool,
    kind: PhantomData<C>,
}

impl<C> PgCaseRepo<C> {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            kind: PhantomData,
        }
    }

    async fn begin(&self, user_id: Uuid) -> Result<Tx<'static>, RepoError> {
        begin_as(&self.pool, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)
    }
}

#[derive(FromRow)]
struct HeaderCols {
    id: Uuid,
    doc_number: String,
    revision: i32,
    status: String,
    review_notes: Option<String>,
    cancel_reason: Option<String>,
    submitted_at: Option<DateTime<Utc>>,
    approved_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    created_by: UserCol,
    submitted_by: Option<UserCol>,
    approved_by: Option<UserCol>,
    cancelled_by: Option<UserCol>,
}

impl TryFrom<HeaderCols> for CaseHeader {
    type Error = DomainError;
    fn try_from(r: HeaderCols) -> Result<Self, Self::Error> {
        Ok(CaseHeader {
            id: r.id,
            doc_number: r.doc_number,
            revision: r.revision,
            status: DocStatus::from_str(&r.status)?,
            review_notes: r.review_notes,
            cancel_reason: r.cancel_reason,
            created_by: r.created_by.0.into(),
            submitted: sign(r.submitted_by, r.submitted_at),
            approved: sign(r.approved_by, r.approved_at),
            cancelled: sign(r.cancelled_by, r.cancelled_at),
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

struct CaseRow<R> {
    header: HeaderCols,
    body: R,
}

impl<'r, R: FromRow<'r, PgRow>> FromRow<'r, PgRow> for CaseRow<R> {
    fn from_row(row: &'r PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            header: HeaderCols::from_row(row)?,
            body: R::from_row(row)?,
        })
    }
}

#[derive(serde::Deserialize)]
pub(super) struct CodeRefJson {
    id: Uuid,
    code: String,
    name: String,
}

impl From<CodeRefJson> for CodeRef {
    fn from(r: CodeRefJson) -> Self {
        Self {
            id: r.id,
            code: r.code,
            name: r.name,
        }
    }
}

pub(super) fn code_ref_json(table: &str, column: &str, alias: &str) -> String {
    format!(
        "(SELECT jsonb_build_object('id', x.id, 'code', x.code, 'name', x.name) \
         FROM {table} x WHERE x.id = d.{column}) AS {alias}"
    )
}

#[derive(serde::Deserialize)]
pub(super) struct LotJson {
    id: Uuid,
    lot_code: String,
    status: String,
}

pub(super) const LOT_JSON: &str =
    "jsonb_build_object('id', l.id, 'lot_code', l.lot_code, 'status', l.status)";

impl TryFrom<LotJson> for ReportLot {
    type Error = DomainError;
    fn try_from(l: LotJson) -> Result<Self, Self::Error> {
        Ok(Self {
            id: l.id,
            lot_code: l.lot_code,
            status: LotStatus::from_str(&l.status)?,
        })
    }
}

pub(super) type JsonCol<T> = Option<Json<T>>;

pub(super) async fn known(
    tx: &mut Tx<'_>,
    table: &'static str,
    ids: &[Uuid],
) -> Result<bool, RepoError> {
    let sql = format!(
        "SELECT count(*) = cardinality($1::UUID[]) FROM {table} WHERE id = ANY($1::UUID[])"
    );
    sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(ids)
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sqlx_error)
}

fn flow<C: PgCase>() -> Workflow {
    Workflow {
        doc: C::DOC,
        table: C::TABLE,
    }
}

fn select<C: PgCase>() -> String {
    format!(
        "SELECT d.id, d.doc_number, d.revision, d.status, d.review_notes, d.cancel_reason, \
         d.submitted_at, d.approved_at, d.cancelled_at, d.created_at, d.updated_at, \
         {}, {}, {}, {}, {} FROM {} d",
        user_json("d", "created_by"),
        user_json("d", "submitted_by"),
        user_json("d", "approved_by"),
        user_json("d", "cancelled_by"),
        C::columns(),
        C::TABLE,
    )
}

fn to_case<C: PgCase>(row: CaseRow<C::Row>) -> Result<Case<C::Body>, DomainError> {
    Ok(Case {
        header: row.header.try_into()?,
        body: C::body(row.body)?,
    })
}

async fn fetch<C: PgCase>(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<CaseDetail<C::Body>>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(select::<C>());
    qb.push(" WHERE d.id = ").push_bind(id);
    let row: Option<CaseRow<C::Row>> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(CaseDetail {
        case: to_case::<C>(row)?,
        events: fetch_events(conn, C::DOC.document_type(), id).await?,
    }))
}

async fn finish<C: PgCase>(mut tx: Tx<'_>, id: Uuid) -> CaseWrite<C::Body> {
    let detail = fetch::<C>(&mut tx, id).await?.ok_or(RepoError::NotFound)?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(Ok(detail))
}

impl<C: PgCase> CaseRepo<C> for PgCaseRepo<C> {
    async fn list(
        &self,
        filter: &C::Filter,
        page: PageRequest,
    ) -> Result<Paged<Case<C::Body>>, RepoError> {
        let mut total =
            QueryBuilder::<Postgres>::new(format!("SELECT count(*) FROM {} d", C::TABLE));
        C::push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let mut rows = QueryBuilder::<Postgres>::new(select::<C>());
        C::push_filters(&mut rows, filter);
        rows.push(" ORDER BY d.created_at DESC, d.id DESC LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let rows: Vec<CaseRow<C::Row>> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: rows
                .into_iter()
                .map(to_case::<C>)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<CaseDetail<C::Body>>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch::<C>(&mut conn, id).await
    }

    async fn create(&self, content: C::Content, user_id: Uuid) -> CaseWrite<C::Body> {
        let mut tx = self.begin(user_id).await?;
        accept!(C::check(&mut tx, None, &content).await?);
        let number = next_document_number(&mut tx, C::PREFIX)
            .await
            .map_err(map_sqlx_error)?;
        let id = C::insert(&mut tx, &number, &content, user_id).await?;
        finish::<C>(tx, id).await
    }

    async fn update(
        &self,
        id: Uuid,
        revision: i32,
        content: C::Content,
        user_id: Uuid,
    ) -> CaseWrite<C::Body> {
        let mut tx = self.begin(user_id).await?;
        accept!(
            flow::<C>()
                .lock_draft(&mut tx, id)
                .await?
                .and_then(|d| d.at_revision(revision))
        );
        accept!(C::check(&mut tx, Some(id), &content).await?);
        C::write(&mut tx, id, &content).await?;
        finish::<C>(tx, id).await
    }

    async fn submit(&self, id: Uuid, user_id: Uuid) -> CaseWrite<C::Body> {
        let mut tx = self.begin(user_id).await?;
        accept!(flow::<C>().lock_draft(&mut tx, id).await?);
        let detail = fetch::<C>(&mut tx, id).await?.ok_or(RepoError::NotFound)?;
        let missing = C::missing(&detail.case.body);
        if !missing.is_empty() {
            return Ok(Err(QualityRefusal::Incomplete(
                missing.into_iter().map(str::to_owned).collect(),
            )));
        }
        flow::<C>().submit(&mut tx, id, user_id).await?;
        finish::<C>(tx, id).await
    }

    async fn approve(&self, id: Uuid, revision: i32, user_id: Uuid) -> CaseWrite<C::Body> {
        let mut tx = self.begin(user_id).await?;
        accept!(flow::<C>().approve(&mut tx, id, revision, user_id).await?);
        let detail = fetch::<C>(&mut tx, id).await?.ok_or(RepoError::NotFound)?;
        C::approved(&mut tx, &detail.case, user_id).await?;
        finish::<C>(tx, id).await
    }

    async fn reject(&self, id: Uuid, reason: String, user_id: Uuid) -> CaseWrite<C::Body> {
        let mut tx = self.begin(user_id).await?;
        accept!(flow::<C>().reject(&mut tx, id, &reason, user_id).await?);
        finish::<C>(tx, id).await
    }

    async fn cancel(&self, id: Uuid, reason: String, user_id: Uuid) -> CaseWrite<C::Body> {
        let mut tx = self.begin(user_id).await?;
        accept!(flow::<C>().lock_draft(&mut tx, id).await?);
        let sql = format!(
            "UPDATE {} SET status = 'CANCELLED', cancelled_at = now(), cancelled_by = $2, \
             cancel_reason = $3 WHERE id = $1",
            C::TABLE
        );
        sqlx::query(AssertSqlSafe(sql))
            .bind(id)
            .bind(user_id)
            .bind(&reason)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        log(
            &mut tx,
            C::DOC,
            id,
            DocumentAction::Cancel,
            Some(&reason),
            user_id,
        )
        .await?;
        finish::<C>(tx, id).await
    }
}
