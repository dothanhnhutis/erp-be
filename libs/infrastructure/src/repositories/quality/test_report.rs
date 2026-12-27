use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        document_event::DocumentAction,
        notification::{NotificationEntity, NotificationType},
        quality::{
            QualityDoc, ReleaseCheck,
            spec::{Criterion, CriterionKind},
            test_report::{
                ReportLot, TestReportDetail, TestReportRecord, TestReportStatus, TestResultLine,
                conclude, judge,
            },
        },
        stock::{LotStatus, ReevaluationResult},
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        quality::{
            QualityRefusal, Refusable,
            test_report::{TestReportContent, TestReportFilter, TestReportRepo},
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder, Transaction,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{
    UserCol, accept, current_release_check, log, request_review, sign, spec::CriterionCols,
    user_json,
};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, push_contains_any},
        tx::begin_as,
    },
    repositories::{
        catalog::count,
        document_event::fetch_events,
        notification,
        stock::{ITEM_COLUMNS, ItemCols, ledger::record_status_event, lot_reevaluation::FAIL_LOT},
    },
};

const DOC_TYPE: &str = "PKN";
const LOT_NOTES_MAX_CHARS: usize = 1000;

#[derive(Clone)]
pub struct PgTestReportRepo {
    pool: PgPool,
}

impl PgTestReportRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn begin(&self, user_id: Uuid) -> Result<Transaction<'static, Postgres>, RepoError> {
        begin_as(&self.pool, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)
    }
}

const REPORT_FROM: &str = "FROM lot_test_reports r JOIN lots l ON l.id = r.lot_id \
     JOIN item_specs s ON s.id = r.spec_id JOIN items i ON i.id = l.item_id \
     JOIN uoms bu ON bu.id = i.base_uom_id";

static SELECT_REPORT: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT r.id, r.report_number, r.lot_id, l.lot_code, l.status AS lot_status, r.spec_id, \
         s.version AS spec_version, r.revision, r.status, r.result, r.sampled_on, r.sampled_by, \
         r.sample_qty, r.tested_on, r.lab_name, r.lab_report_no, r.notes, r.review_notes, \
         r.cancel_reason, r.submitted_at, r.approved_at, r.cancelled_at, r.created_at, \
         r.updated_at, {}, {}, {}, {}, {ITEM_COLUMNS} {REPORT_FROM}",
        user_json("r", "created_by"),
        user_json("r", "submitted_by"),
        user_json("r", "approved_by"),
        user_json("r", "cancelled_by"),
    )
});

static COUNT_REPORTS: LazyLock<String> = LazyLock::new(|| format!("SELECT count(*) {REPORT_FROM}"));

#[derive(sqlx::FromRow)]
struct ReportRow {
    id: Uuid,
    report_number: String,
    lot_id: Uuid,
    lot_code: String,
    lot_status: String,
    spec_id: Uuid,
    spec_version: i32,
    revision: i32,
    status: String,
    result: Option<String>,
    sampled_on: Option<NaiveDate>,
    sampled_by: Option<String>,
    sample_qty: Option<String>,
    tested_on: Option<NaiveDate>,
    lab_name: Option<String>,
    lab_report_no: Option<String>,
    notes: Option<String>,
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
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<ReportRow> for TestReportRecord {
    type Error = DomainError;
    fn try_from(r: ReportRow) -> Result<Self, Self::Error> {
        Ok(TestReportRecord {
            id: r.id,
            report_number: r.report_number,
            lot: ReportLot {
                id: r.lot_id,
                lot_code: r.lot_code,
                status: LotStatus::from_str(&r.lot_status)?,
            },
            item: r.item.try_into()?,
            spec_id: r.spec_id,
            spec_version: r.spec_version,
            revision: r.revision,
            status: TestReportStatus::from_str(&r.status)?,
            result: r
                .result
                .as_deref()
                .map(ReevaluationResult::from_str)
                .transpose()?,
            sampled_on: r.sampled_on,
            sampled_by: r.sampled_by,
            sample_qty: r.sample_qty,
            tested_on: r.tested_on,
            lab_name: r.lab_name,
            lab_report_no: r.lab_report_no,
            notes: r.notes,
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

#[derive(sqlx::FromRow)]
struct ResultRow {
    line_no: i32,
    value: Option<Decimal>,
    observed: Option<String>,
    passed: Option<bool>,
    #[sqlx(flatten)]
    criterion: CriterionCols,
}

impl TryFrom<ResultRow> for TestResultLine {
    type Error = DomainError;
    fn try_from(r: ResultRow) -> Result<Self, Self::Error> {
        Ok(TestResultLine {
            line_no: r.line_no,
            criterion: r.criterion.try_into()?,
            value: r.value,
            observed: r.observed,
            passed: r.passed,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &TestReportFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &["r.report_number", "l.lot_code", "i.code", "i.name"],
            q,
        );
    }
    if let Some(lot_id) = f.lot_id {
        cond.next(qb).push("r.lot_id = ").push_bind(lot_id);
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb).push("l.item_id = ").push_bind(item_id);
    }
    if let Some(status) = f.status {
        cond.next(qb).push("r.status = ").push_bind(status.as_str());
    }
    if let Some(result) = f.result {
        cond.next(qb).push("r.result = ").push_bind(result.as_str());
    }
}

async fn fetch_results(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Vec<TestResultLine>, RepoError> {
    let rows: Vec<ResultRow> = sqlx::query_as(
        "SELECT line_no, name, method, kind, min_value, max_value, unit, expected, value, \
         observed, passed FROM lot_test_report_results WHERE report_id = $1 ORDER BY line_no",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(TestResultLine::try_from)
        .collect::<Result<_, _>>()?)
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<TestReportDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_REPORT.as_str());
    qb.push(" WHERE r.id = ").push_bind(id);
    let row: Option<ReportRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let sampling: Option<String> =
        sqlx::query_scalar("SELECT sampling FROM item_specs WHERE id = $1")
            .bind(row.spec_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    Ok(Some(TestReportDetail {
        report: row.try_into()?,
        sampling,
        results: fetch_results(conn, id).await?,
        events: fetch_events(conn, QualityDoc::LotTestReport.document_type(), id).await?,
    }))
}

async fn finish(
    mut tx: Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<Refusable<TestReportDetail>, RepoError> {
    let detail = fetch_detail(&mut tx, id)
        .await?
        .ok_or(RepoError::NotFound)?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(Ok(detail))
}

struct Locked {
    lot_id: Uuid,
    status: TestReportStatus,
    revision: i32,
    created_by: Uuid,
    submitted_by: Option<Uuid>,
}

impl Locked {
    fn is(self, status: TestReportStatus) -> Refusable<Self> {
        if self.status != status {
            return Err(QualityRefusal::WrongStatus(self.status.as_str()));
        }
        Ok(self)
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
        "SELECT lot_id, status, revision, created_by, submitted_by \
         FROM lot_test_reports WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let Some((lot_id, status, revision, created_by, submitted_by)) = row else {
        return Ok(Err(QualityRefusal::NotFound));
    };
    Ok(Ok(Locked {
        lot_id,
        status: TestReportStatus::from_str(&status)?,
        revision,
        created_by,
        submitted_by,
    }))
}

fn unfinished(report: &TestReportRecord, results: &[TestResultLine]) -> Vec<String> {
    let mut out = Vec::new();
    if report.sampled_on.is_none() {
        out.push("ngày lấy mẫu".to_owned());
    }
    if report.sampled_by.is_none() {
        out.push("người lấy mẫu".to_owned());
    }
    if report.tested_on.is_none() {
        out.push("ngày kiểm".to_owned());
    }
    for r in results {
        if r.passed.is_none() {
            out.push(format!("kết quả \"{}\"", r.criterion.name));
        } else if r.passed == Some(false)
            && r.criterion.kind == CriterionKind::Qualitative
            && r.observed.is_none()
        {
            out.push(format!("ghi nhận thực tế của \"{}\"", r.criterion.name));
        }
    }
    out
}

fn fail_notes(report_number: &str, results: &[TestResultLine]) -> String {
    let failed: Vec<&str> = results
        .iter()
        .filter(|r| r.passed == Some(false))
        .map(|r| r.criterion.name.as_str())
        .collect();
    let mut notes = format!(
        "Phiếu kiểm nghiệm {report_number} không đạt: {}",
        failed.join(", ")
    );
    if notes.chars().count() > LOT_NOTES_MAX_CHARS {
        notes = notes.chars().take(LOT_NOTES_MAX_CHARS - 1).collect();
        notes.push('…');
    }
    notes
}

async fn reject_lot(
    tx: &mut Transaction<'_, Postgres>,
    lot_id: Uuid,
    notes: &str,
    user_id: Uuid,
) -> Result<(), RepoError> {
    let status: String = sqlx::query_scalar("SELECT status FROM lots WHERE id = $1 FOR UPDATE")
        .bind(lot_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    let from = LotStatus::from_str(&status)?;
    if from == LotStatus::Rejected {
        return Ok(());
    }
    sqlx::query(FAIL_LOT)
        .bind(lot_id)
        .bind(user_id)
        .bind(notes)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    record_status_event(
        tx,
        lot_id,
        Some(from),
        LotStatus::Rejected,
        Some(notes),
        user_id,
    )
    .await?;
    notification::enqueue(
        tx,
        &CreateNotificationJob::new(
            NotificationType::LotRejected,
            NotificationEntity::Lot,
            lot_id,
            Some(user_id),
        ),
    )
    .await
}

impl TestReportRepo for PgTestReportRepo {
    async fn list(
        &self,
        filter: &TestReportFilter,
        page: PageRequest,
    ) -> Result<Paged<TestReportRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(COUNT_REPORTS.as_str());
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let mut rows = QueryBuilder::<Postgres>::new(SELECT_REPORT.as_str());
        push_filters(&mut rows, filter);
        rows.push(" ORDER BY r.created_at DESC, r.id DESC LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let rows: Vec<ReportRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: rows
                .into_iter()
                .map(TestReportRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<TestReportDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        lot_id: Uuid,
        user_id: Uuid,
    ) -> Result<Refusable<TestReportDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let lot: Option<(String, Uuid)> =
            sqlx::query_as("SELECT status, item_id FROM lots WHERE id = $1 FOR UPDATE")
                .bind(lot_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        let Some((status, item_id)) = lot else {
            return Ok(Err(QualityRefusal::LotNotFound));
        };
        let status = LotStatus::from_str(&status)?;
        if status == LotStatus::Rejected {
            return Ok(Err(QualityRefusal::LotWrongStatus(status)));
        }
        let open: Option<String> = sqlx::query_scalar(
            "SELECT report_number FROM lot_test_reports \
             WHERE lot_id = $1 AND status IN ('DRAFT', 'SUBMITTED')",
        )
        .bind(lot_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if let Some(number) = open {
            return Ok(Err(QualityRefusal::ReportOpen(number)));
        }
        let spec_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM item_specs WHERE item_id = $1 AND status = 'ACTIVE' FOR SHARE",
        )
        .bind(item_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some(spec_id) = spec_id else {
            return Ok(Err(QualityRefusal::SpecMissing));
        };
        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO lot_test_reports (report_number, lot_id, spec_id, created_by) \
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(&number)
        .bind(lot_id)
        .bind(spec_id)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        sqlx::query(
            "INSERT INTO lot_test_report_results \
             (report_id, line_no, name, method, kind, min_value, max_value, unit, expected) \
             SELECT $1, line_no, name, method, kind, min_value, max_value, unit, expected \
             FROM item_spec_criteria WHERE spec_id = $2",
        )
        .bind(id)
        .bind(spec_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        finish(tx, id).await
    }

    async fn update(
        &self,
        id: Uuid,
        revision: i32,
        content: TestReportContent,
        user_id: Uuid,
    ) -> Result<Refusable<TestReportDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let locked = accept!(lock(&mut tx, id).await?);
        accept!(
            locked
                .is(TestReportStatus::Draft)
                .and_then(|r| r.at_revision(revision))
        );
        let lines = fetch_results(&mut tx, id).await?;
        for input in &content.results {
            let Some(line) = lines.iter().find(|l| l.line_no == input.line_no) else {
                return Ok(Err(QualityRefusal::UnknownLine(input.line_no)));
            };
            let criterion: &Criterion = &line.criterion;
            let (value, passed) = judge(criterion, input.value, input.passed);
            sqlx::query(
                "UPDATE lot_test_report_results SET value = $3, observed = $4, passed = $5 \
                 WHERE report_id = $1 AND line_no = $2",
            )
            .bind(id)
            .bind(input.line_no)
            .bind(value)
            .bind(input.observed.as_deref())
            .bind(passed)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        }
        sqlx::query(
            "UPDATE lot_test_reports SET sampled_on = $2, sampled_by = $3, sample_qty = $4, \
             tested_on = $5, lab_name = $6, lab_report_no = $7, notes = $8, \
             revision = revision + 1 WHERE id = $1",
        )
        .bind(id)
        .bind(content.sampled_on)
        .bind(content.sampled_by.as_deref())
        .bind(content.sample_qty.as_deref())
        .bind(content.tested_on)
        .bind(content.lab_name.as_deref())
        .bind(content.lab_report_no.as_deref())
        .bind(content.notes.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        finish(tx, id).await
    }

    async fn submit(
        &self,
        id: Uuid,
        user_id: Uuid,
    ) -> Result<Refusable<TestReportDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let locked = accept!(lock(&mut tx, id).await?);
        accept!(locked.is(TestReportStatus::Draft));
        let detail = fetch_detail(&mut tx, id)
            .await?
            .ok_or(RepoError::NotFound)?;
        let missing = unfinished(&detail.report, &detail.results);
        let passed: Vec<Option<bool>> = detail.results.iter().map(|r| r.passed).collect();
        let Some(result) = conclude(&passed).filter(|_| missing.is_empty()) else {
            return Ok(Err(QualityRefusal::Incomplete(missing)));
        };
        sqlx::query(
            "UPDATE lot_test_reports SET status = 'SUBMITTED', result = $3, \
             submitted_at = now(), submitted_by = $2, review_notes = NULL WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(result.as_str())
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        request_review(&mut tx, QualityDoc::LotTestReport, id, user_id).await?;
        finish(tx, id).await
    }

    async fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
    ) -> Result<Refusable<TestReportDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let locked = accept!(lock(&mut tx, id).await?);
        let report = accept!(
            locked
                .is(TestReportStatus::Submitted)
                .and_then(|r| r.at_revision(revision))
        );
        if user_id == report.created_by || Some(user_id) == report.submitted_by {
            return Ok(Err(QualityRefusal::SelfApproval));
        }
        let (number, result): (String, String) = sqlx::query_as(
            "UPDATE lot_test_reports SET status = 'APPROVED', approved_at = now(), \
             approved_by = $2 WHERE id = $1 RETURNING report_number, result",
        )
        .bind(id)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        log(
            &mut tx,
            QualityDoc::LotTestReport,
            id,
            DocumentAction::Approve,
            None,
            user_id,
        )
        .await?;
        if ReevaluationResult::from_str(&result)? == ReevaluationResult::Fail {
            let notes = fail_notes(&number, &fetch_results(&mut tx, id).await?);
            reject_lot(&mut tx, report.lot_id, &notes, user_id).await?;
        }
        finish(tx, id).await
    }

    async fn reject(
        &self,
        id: Uuid,
        reason: String,
        user_id: Uuid,
    ) -> Result<Refusable<TestReportDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let locked = accept!(lock(&mut tx, id).await?);
        accept!(locked.is(TestReportStatus::Submitted));
        sqlx::query(
            "UPDATE lot_test_reports SET status = 'DRAFT', result = NULL, submitted_at = NULL, \
             submitted_by = NULL, review_notes = $2, revision = revision + 1 WHERE id = $1",
        )
        .bind(id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        log(
            &mut tx,
            QualityDoc::LotTestReport,
            id,
            DocumentAction::Reject,
            Some(&reason),
            user_id,
        )
        .await?;
        finish(tx, id).await
    }

    async fn cancel(
        &self,
        id: Uuid,
        reason: String,
        user_id: Uuid,
    ) -> Result<Refusable<TestReportDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let locked = accept!(lock(&mut tx, id).await?);
        if !matches!(
            locked.status,
            TestReportStatus::Draft | TestReportStatus::Submitted
        ) {
            return Ok(Err(QualityRefusal::WrongStatus(locked.status.as_str())));
        }
        sqlx::query(
            "UPDATE lot_test_reports SET status = 'CANCELLED', cancelled_at = now(), \
             cancelled_by = $2, cancel_reason = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        log(
            &mut tx,
            QualityDoc::LotTestReport,
            id,
            DocumentAction::Cancel,
            Some(&reason),
            user_id,
        )
        .await?;
        finish(tx, id).await
    }

    async fn release_check(&self, lot_id: Uuid) -> Result<Option<ReleaseCheck>, RepoError> {
        current_release_check(&self.pool, lot_id).await
    }
}
