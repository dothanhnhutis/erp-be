pub mod batch_record;
pub mod case;
pub mod complaint;
pub mod deviation;
pub mod document;
pub mod equipment;
pub mod file;
pub mod internal_audit;
pub mod spec;
pub mod test_report;
pub mod training;
mod workflow;

use std::str::FromStr;

use domain::{
    entities::{
        document_event::DocumentAction,
        notification::{NotificationEntity, NotificationType},
        operation_mode::OperationMode,
        purchase_order::UserRef,
        quality::{
            QualityDoc, ReleaseCheck, ReleaseCheckItem, ReleaseCheckKind, ReleaseCheckState,
            Signature,
        },
        stock::LotStatus,
    },
    outbox::CreateNotificationJob,
    repositories::{RepoError, notification::NotificationFacts},
};
use sqlx::{
    PgConnection, PgPool, Postgres, Transaction,
    types::{
        Json,
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{
    document_event::record_event,
    notification,
    operation_mode::operation_mode,
    stock::{ledger::record_status_event, lot_reevaluation::FAIL_LOT},
};
use crate::persistence::error::map_sqlx_error;

macro_rules! accept {
    ($checked:expr) => {
        match $checked {
            Ok(v) => v,
            Err(refusal) => return Ok(Err(refusal)),
        }
    };
}
pub(crate) use accept;

#[derive(Debug, serde::Deserialize)]
pub(crate) struct UserJson {
    id: Uuid,
    username: Option<String>,
    email: String,
}

impl From<UserJson> for UserRef {
    fn from(u: UserJson) -> Self {
        Self {
            id: u.id,
            username: u.username,
            email: u.email,
        }
    }
}

pub(crate) type UserCol = Json<UserJson>;

pub(crate) fn user_json(table: &str, column: &str) -> String {
    format!(
        "(SELECT jsonb_build_object('id', u.id, 'username', u.username, 'email', u.email) \
         FROM users u WHERE u.id = {table}.{column}) AS {column}"
    )
}

pub(crate) fn sign(by: Option<UserCol>, at: Option<DateTime<Utc>>) -> Option<Signature> {
    Some(Signature {
        by: by?.0.into(),
        at: at?,
    })
}

pub(crate) async fn log(
    tx: &mut Transaction<'_, Postgres>,
    doc: QualityDoc,
    id: Uuid,
    action: DocumentAction,
    reason: Option<&str>,
    user_id: Uuid,
) -> Result<(), RepoError> {
    record_event(tx, doc.document_type(), id, action, reason, user_id).await
}

pub(crate) async fn request_review(
    tx: &mut Transaction<'_, Postgres>,
    doc: QualityDoc,
    id: Uuid,
    user_id: Uuid,
) -> Result<(), RepoError> {
    log(tx, doc, id, DocumentAction::Submit, None, user_id).await?;
    let Some(entity) = doc.notification_entity() else {
        return Ok(());
    };
    notification::enqueue(
        tx,
        &CreateNotificationJob::new(
            NotificationType::QualityPendingReview,
            entity,
            id,
            Some(user_id),
        ),
    )
    .await
}

const SPEC_FACTS: &str = "SELECT 'Tiêu chuẩn ' || i.code || ' v' || s.version, \
     'Hàng: ' || i.code || ' – ' || i.name || E'\\nSố chỉ tiêu: ' || \
     (SELECT count(*) FROM item_spec_criteria c WHERE c.spec_id = s.id) \
     FROM item_specs s JOIN items i ON i.id = s.item_id \
     WHERE s.id = $1 AND s.status = 'DRAFT' AND s.submitted_at IS NOT NULL";

const TEST_REPORT_FACTS: &str = "SELECT 'Phiếu kiểm nghiệm ' || r.report_number, \
     'Lô: ' || l.lot_code || E'\\nHàng: ' || i.code || ' – ' || i.name || \
     E'\\nKết luận: ' || CASE r.result WHEN 'PASS' THEN 'đạt' ELSE 'không đạt' END \
     FROM lot_test_reports r JOIN lots l ON l.id = r.lot_id JOIN items i ON i.id = l.item_id \
     WHERE r.id = $1 AND r.status = 'SUBMITTED'";

const BATCH_RECORD_FACTS: &str = "SELECT 'Hồ sơ lô ' || r.record_number, \
     'Lệnh: ' || o.order_number || ' – lô ' || o.batch_no || \
     E'\\nHàng: ' || i.code || ' – ' || i.name || E'\\nBước không đạt: ' || \
     (SELECT count(*) FROM batch_record_steps s WHERE s.record_id = r.id AND NOT s.passed) \
     FROM batch_records r JOIN production_orders o ON o.id = r.order_id \
     JOIN items i ON i.id = o.item_id WHERE r.id = $1 AND r.status = 'SUBMITTED'";

const DEVIATION_FACTS: &str = "SELECT 'Phiếu sai lệch ' || d.doc_number, \
     d.title || E'\\nMức độ: ' || CASE d.severity WHEN 'MINOR' THEN 'nhẹ' \
     WHEN 'MAJOR' THEN 'nặng' ELSE 'nghiêm trọng' END || \
     E'\\nKết luận: ' || CASE d.disposition WHEN 'ACCEPT' THEN 'chấp nhận' \
     WHEN 'REWORK' THEN 'làm lại' WHEN 'REJECT' THEN 'loại bỏ' ELSE 'không liên quan lô hàng' END \
     FROM deviations d WHERE d.id = $1 AND d.status = 'SUBMITTED'";

const COMPLAINT_FACTS: &str = "SELECT 'Khiếu nại ' || d.doc_number, \
     d.title || E'\\nKhách: ' || COALESCE((SELECT c.name FROM customers c \
     WHERE c.id = d.customer_id), d.contact) || \
     CASE WHEN d.recall_needed THEN E'\\nCần thu hồi hàng' ELSE '' END \
     FROM complaints d WHERE d.id = $1 AND d.status = 'SUBMITTED'";

const DOCUMENT_FACTS: &str = "SELECT 'Tài liệu ' || d.code || ' v' || d.version, \
     d.title || E'\\nThay đổi: ' || d.change_summary \
     FROM controlled_documents d WHERE d.id = $1 AND d.status = 'SUBMITTED'";

const TRAINING_FACTS: &str = "SELECT 'Hồ sơ đào tạo ' || d.doc_number, \
     d.title || E'\\nSố người dự: ' || jsonb_array_length(d.attendees) \
     FROM training_records d WHERE d.id = $1 AND d.status = 'SUBMITTED'";

const INTERNAL_AUDIT_FACTS: &str = "SELECT 'Đợt tự kiểm tra ' || d.doc_number, \
     d.title || E'\\nSố điểm phát hiện: ' || jsonb_array_length(d.findings) \
     FROM internal_audits d WHERE d.id = $1 AND d.status = 'SUBMITTED'";

pub(crate) async fn review_facts(
    pool: &PgPool,
    doc: QualityDoc,
    id: Uuid,
) -> Result<Option<NotificationFacts>, RepoError> {
    let sql = match doc {
        QualityDoc::ItemSpec => SPEC_FACTS,
        QualityDoc::LotTestReport => TEST_REPORT_FACTS,
        QualityDoc::BatchRecord => BATCH_RECORD_FACTS,
        QualityDoc::Deviation => DEVIATION_FACTS,
        QualityDoc::Complaint => COMPLAINT_FACTS,
        QualityDoc::ControlledDocument => DOCUMENT_FACTS,
        QualityDoc::Training => TRAINING_FACTS,
        QualityDoc::InternalAudit => INTERNAL_AUDIT_FACTS,
        _ => return Ok(None),
    };
    let row: Option<(String, String)> = sqlx::query_as(sql)
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(|(name, body)| NotificationFacts::QualityPendingReview { name, body }))
}

const SELECT_RELEASE_STATE: &str = "SELECT \
     CASE WHEN l.production_order_id IS NOT NULL OR NOT i.is_lot_managed THEN 'NOT_NEEDED' \
          WHEN EXISTS (SELECT 1 FROM vendor_lots v \
                       WHERE v.id = l.vendor_lot_id AND v.coa_file_id IS NOT NULL) THEN 'OK' \
          ELSE 'MISSING' END, \
     lot_report_state(l.id), lot_batch_record_state(l.id), \
     lot_deviation_state(l.id) \
     FROM lots l JOIN items i ON i.id = l.item_id WHERE l.id = $1";

fn report_state(code: &str) -> Result<ReleaseCheckState, RepoError> {
    Ok(match code {
        "PASS" => ReleaseCheckState::Ok,
        "FAIL" => ReleaseCheckState::Failed,
        other => ReleaseCheckState::from_str(other)?,
    })
}

pub(crate) async fn release_check(
    conn: &mut PgConnection,
    lot_id: Uuid,
    mode: OperationMode,
) -> Result<Option<ReleaseCheck>, RepoError> {
    let row: Option<(String, String, String, String)> = sqlx::query_as(SELECT_RELEASE_STATE)
        .bind(lot_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some((coa, report, batch, deviation)) = row else {
        return Ok(None);
    };
    Ok(Some(ReleaseCheck {
        mode,
        items: vec![
            ReleaseCheckItem {
                kind: ReleaseCheckKind::Coa,
                state: ReleaseCheckState::from_str(&coa)?,
            },
            ReleaseCheckItem {
                kind: ReleaseCheckKind::TestReport,
                state: report_state(&report)?,
            },
            ReleaseCheckItem {
                kind: ReleaseCheckKind::BatchRecord,
                state: ReleaseCheckState::from_str(&batch)?,
            },
            ReleaseCheckItem {
                kind: ReleaseCheckKind::Deviation,
                state: ReleaseCheckState::from_str(&deviation)?,
            },
        ],
    }))
}

pub(crate) async fn current_release_check(
    pool: &PgPool,
    lot_id: Uuid,
) -> Result<Option<ReleaseCheck>, RepoError> {
    let mut conn = pool.acquire().await.map_err(map_sqlx_error)?;
    let mode = operation_mode(&mut conn).await?;
    release_check(&mut conn, lot_id, mode).await
}

pub(crate) async fn reject_lot(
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
