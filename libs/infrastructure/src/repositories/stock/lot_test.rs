use std::{fmt::Write as _, str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        notification::{NotificationEntity, NotificationType},
        stock::{CoaFile, LotDetail, LotStatus, LotTest, ReevaluationResult},
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    repositories::{
        RepoError,
        stock::{LotTestRepo, LotTestWrite, NewCoaFile, NewLotTest},
    },
};
use sqlx::{
    PgConnection,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{
    ledger::record_status_event, lot::PgLotRepo, lot_reevaluation::FAIL_LOT, user_ref,
    vendor_lot::INSERT_FILE,
};
use crate::{
    persistence::error::map_sqlx_error, postgres::tx::begin_as, repositories::notification,
};

const NOTES_MAX_CHARS: usize = 1000;

const TEST_COLUMNS: &str = "t.id, t.lot_id, t.result, t.lab_name, t.report_no, t.tested_on, \
     t.notes, t.created_at, u.id AS user_id, u.username, u.email, \
     f.id AS file_id, f.path AS file_key, f.original_name AS file_original_name, \
     f.mime_type AS file_mime_type, f.size AS file_size \
     FROM lot_tests t \
     JOIN files f ON f.id = t.file_id \
     JOIN users u ON u.id = t.created_by";

static SELECT_LOT_TESTS: LazyLock<String> = LazyLock::new(|| {
    format!("SELECT {TEST_COLUMNS} WHERE t.lot_id = $1 ORDER BY t.created_at DESC, t.id DESC")
});

static SELECT_TEST: LazyLock<String> =
    LazyLock::new(|| format!("SELECT {TEST_COLUMNS} WHERE t.id = $1 AND t.lot_id = $2"));

#[derive(sqlx::FromRow)]
struct TestRow {
    id: Uuid,
    lot_id: Uuid,
    result: String,
    lab_name: Option<String>,
    report_no: Option<String>,
    tested_on: NaiveDate,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    user_id: Uuid,
    username: Option<String>,
    email: String,
    file_id: Uuid,
    file_key: String,
    file_original_name: String,
    file_mime_type: String,
    file_size: i64,
}

impl TryFrom<TestRow> for LotTest {
    type Error = DomainError;
    fn try_from(r: TestRow) -> Result<Self, Self::Error> {
        let created_by = user_ref(Some(r.user_id), r.username, Some(r.email))
            .ok_or_else(|| DomainError::Conflict("thiếu người ghi kết quả kiểm nghiệm".into()))?;
        Ok(LotTest {
            id: r.id,
            lot_id: r.lot_id,
            result: ReevaluationResult::from_str(&r.result)?,
            lab_name: r.lab_name,
            report_no: r.report_no,
            tested_on: r.tested_on,
            file: CoaFile {
                file_id: r.file_id,
                key: r.file_key,
                original_name: r.file_original_name,
                mime_type: r.file_mime_type,
                size: r.file_size,
                uploaded_by: created_by.clone(),
                uploaded_at: r.created_at,
            },
            notes: r.notes,
            created_by,
            created_at: r.created_at,
        })
    }
}

pub(crate) async fn fetch_tests(
    conn: &mut PgConnection,
    lot_id: Uuid,
) -> Result<Vec<LotTest>, RepoError> {
    let rows: Vec<TestRow> = sqlx::query_as(SELECT_LOT_TESTS.as_str())
        .bind(lot_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(LotTest::try_from)
        .collect::<Result<_, _>>()?)
}

fn fail_notes(input: &NewLotTest) -> String {
    let mut s = String::from("Kiểm nghiệm không đạt");
    if let Some(lab) = &input.lab_name {
        let _ = write!(s, " ({lab})");
    }
    if let Some(no) = &input.report_no {
        let _ = write!(s, ", số {no}");
    }
    let _ = write!(s, ", kiểm ngày {}", input.tested_on.format("%d/%m/%Y"));
    if let Some(notes) = &input.notes {
        let _ = write!(s, ". {notes}");
    }
    if s.chars().count() > NOTES_MAX_CHARS {
        s = s.chars().take(NOTES_MAX_CHARS - 1).collect();
        s.push('…');
    }
    s
}

impl LotTestRepo for PgLotRepo {
    async fn record_test(
        &self,
        input: NewLotTest,
        file: NewCoaFile,
        user_id: Uuid,
    ) -> Result<LotTestWrite<LotDetail>, RepoError> {
        let mut tx = begin_as(self.pool(), &user_id.to_string())
            .await
            .map_err(map_sqlx_error)?;
        let lot: Option<(String, bool)> = sqlx::query_as(
            "SELECT l.status, l.production_order_id IS NOT NULL OR i.item_type = 'FINISHED_GOOD' \
             FROM lots l JOIN items i ON i.id = l.item_id WHERE l.id = $1 FOR UPDATE OF l",
        )
        .bind(input.lot_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((status, testable)) = lot else {
            return Ok(LotTestWrite::NotFound);
        };
        if !testable {
            return Ok(LotTestWrite::NotProduced);
        }
        let from = LotStatus::from_str(&status)?;
        if from == LotStatus::Rejected {
            return Ok(LotTestWrite::Rejected);
        }
        sqlx::query(INSERT_FILE)
            .bind(file.file_id)
            .bind(&file.original_name)
            .bind(file.mime_type)
            .bind(&file.destination)
            .bind(&file.file_name)
            .bind(format!("{}/{}", file.destination, file.file_name))
            .bind(file.size)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query(
            "INSERT INTO lot_tests \
             (lot_id, result, lab_name, report_no, tested_on, file_id, notes, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(input.lot_id)
        .bind(input.result.as_str())
        .bind(input.lab_name.as_deref())
        .bind(input.report_no.as_deref())
        .bind(input.tested_on)
        .bind(file.file_id)
        .bind(input.notes.as_deref())
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if input.result == ReevaluationResult::Fail {
            let notes = fail_notes(&input);
            sqlx::query(FAIL_LOT)
                .bind(input.lot_id)
                .bind(user_id)
                .bind(&notes)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
            record_status_event(
                &mut tx,
                input.lot_id,
                Some(from),
                LotStatus::Rejected,
                Some(&notes),
                user_id,
            )
            .await?;
            notification::enqueue(
                &mut tx,
                &CreateNotificationJob::new(
                    NotificationType::LotRejected,
                    NotificationEntity::Lot,
                    input.lot_id,
                    Some(user_id),
                ),
            )
            .await?;
        }
        let detail = super::lot::fetch_detail(&mut tx, input.lot_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(LotTestWrite::Done(detail))
    }

    async fn find_test(&self, lot_id: Uuid, id: Uuid) -> Result<Option<LotTest>, RepoError> {
        let row: Option<TestRow> = sqlx::query_as(SELECT_TEST.as_str())
            .bind(id)
            .bind(lot_id)
            .fetch_optional(self.pool())
            .await
            .map_err(map_sqlx_error)?;
        Ok(row.map(LotTest::try_from).transpose()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fail_notes_name_the_lab_and_reason() {
        let input = NewLotTest {
            lot_id: Uuid::nil(),
            result: ReevaluationResult::Fail,
            lab_name: Some("Viện Kiểm nghiệm".into()),
            report_no: Some("KN-9".into()),
            tested_on: NaiveDate::from_ymd_opt(2026, 12, 27).unwrap(),
            notes: Some("Vi sinh vượt mức".into()),
        };
        assert_eq!(
            fail_notes(&input),
            "Kiểm nghiệm không đạt (Viện Kiểm nghiệm), số KN-9, kiểm ngày 27/12/2026. \
             Vi sinh vượt mức"
        );
    }
}
