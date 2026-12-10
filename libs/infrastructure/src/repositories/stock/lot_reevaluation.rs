//! Đánh giá lại lô (gia hạn HSD / kết luận kiểm nghiệm lại): ghi `lot_reevaluations` + đổi
//! trạng thái lô trong một transaction. File bằng chứng do application upload trước.

use std::{fmt::Write as _, str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        notification::{NotificationEntity, NotificationType},
        stock::{
            CoaFile, LotReevaluation, LotStatus, ReevaluationMethod, ReevaluationResult,
            reevaluation_allowed,
        },
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    repositories::{
        RepoError,
        stock::{LotReevaluationRepo, NewCoaFile, NewReevaluation, ReevaluationWrite},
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
    TODAY_VN, ledger::record_status_event, lot::PgLotRepo, partial_date, user_ref,
    vendor_lot::INSERT_FILE,
};
use crate::{
    persistence::error::map_sqlx_error, postgres::tx::begin_as, repositories::notification,
};

/// Ghi chú QC tối đa (`lots.qc_notes`, `lot_status_events.notes`).
const NOTES_MAX_CHARS: usize = 1000;

/// Khoá các lô theo thứ tự id (tránh deadlock giữa hai lần ghi chồng lô).
const LOCK_LOTS: &str =
    "SELECT id, vendor_lot_id FROM lots WHERE id = ANY($1) ORDER BY id FOR UPDATE";

/// Lô NCC khoá `FOR SHARE`: COA / hạn không bị gỡ / sửa giữa lúc kiểm và lúc ghi.
const LOCK_VENDOR_LOTS: &str =
    "SELECT id FROM vendor_lots WHERE id = ANY($1) ORDER BY id FOR SHARE";

/// Trạng thái + HSD hiệu lực của các lô đã khoá.
static LOT_STATES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT l.id, l.lot_code, l.status, l.item_id, l.vendor_lot_id, i.is_lot_managed, \
         l.production_order_id IS NOT NULL AS produced, \
         vl.coa_file_id IS NOT NULL AS has_coa, \
         COALESCE(l.expiry_date, vl.expiry_date) AS expiry_date, \
         CASE WHEN l.expiry_date IS NOT NULL THEN 'DAY' ELSE vl.expiry_date_precision END \
             AS expiry_date_precision, \
         COALESCE(COALESCE(l.expiry_date, vl.expiry_date) <= {TODAY_VN}, FALSE) AS expired \
         FROM lots l JOIN items i ON i.id = l.item_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         WHERE l.id = ANY($1)"
    )
});

const INSERT_REEVALUATION: &str = r#"
    INSERT INTO lot_reevaluations
        (lot_id, method, lab_name, report_no, tested_on, result, old_expiry_date,
         new_expiry_date, new_retest_date, file_id, notes, created_by)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
"#;

/// Đạt: duyệt lại + ngày kiểm lại mới (NULL = bỏ) + HSD mới (nếu có).
const PASS_LOT: &str = r#"
    UPDATE lots
    SET status = 'RELEASED',
        released_at = now(),
        released_by = $2,
        qc_notes = $3,
        retest_date = $4,
        expiry_date = COALESCE($5, expiry_date),
        expiry_extended = expiry_extended OR $5 IS NOT NULL
    WHERE id = $1
"#;

/// Không đạt: loại; ngày kiểm lại giữ nguyên như khi loại thường.
const FAIL_LOT: &str = r#"
    UPDATE lots
    SET status = 'REJECTED', rejected_at = now(), rejected_by = $2, qc_notes = $3
    WHERE id = $1
"#;

/// Cột một lần đánh giá lại + file + người chốt.
const REEVALUATION_COLUMNS: &str = "r.id, r.lot_id, r.method, r.lab_name, \
     r.report_no, r.tested_on, r.result, r.old_expiry_date, r.new_expiry_date, \
     r.new_retest_date, r.notes, r.created_at, \
     u.id AS user_id, u.username, u.email, \
     f.id AS file_id, f.path AS file_key, f.original_name AS file_original_name, \
     f.mime_type AS file_mime_type, f.size AS file_size \
     FROM lot_reevaluations r \
     JOIN files f ON f.id = r.file_id \
     JOIN users u ON u.id = r.created_by";

static SELECT_LOT_REEVALUATIONS: LazyLock<String> = LazyLock::new(|| {
    format!("SELECT {REEVALUATION_COLUMNS} WHERE r.lot_id = $1 ORDER BY r.created_at, r.id")
});

static SELECT_REEVALUATION: LazyLock<String> =
    LazyLock::new(|| format!("SELECT {REEVALUATION_COLUMNS} WHERE r.id = $1 AND r.lot_id = $2"));

#[derive(sqlx::FromRow)]
struct LotState {
    id: Uuid,
    lot_code: String,
    status: String,
    item_id: Uuid,
    vendor_lot_id: Option<Uuid>,
    is_lot_managed: bool,
    produced: bool,
    has_coa: Option<bool>,
    expiry_date: Option<NaiveDate>,
    expiry_date_precision: Option<String>,
    expired: bool,
}

#[derive(sqlx::FromRow)]
struct ReevaluationRow {
    id: Uuid,
    lot_id: Uuid,
    method: String,
    lab_name: Option<String>,
    report_no: Option<String>,
    tested_on: NaiveDate,
    result: String,
    old_expiry_date: Option<NaiveDate>,
    new_expiry_date: Option<NaiveDate>,
    new_retest_date: Option<NaiveDate>,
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

impl TryFrom<ReevaluationRow> for LotReevaluation {
    type Error = DomainError;
    fn try_from(r: ReevaluationRow) -> Result<Self, Self::Error> {
        let created_by = user_ref(Some(r.user_id), r.username, Some(r.email))
            .ok_or_else(|| DomainError::Conflict("thiếu người chốt đánh giá lại".into()))?;
        Ok(LotReevaluation {
            id: r.id,
            lot_id: r.lot_id,
            method: ReevaluationMethod::from_str(&r.method)?,
            lab_name: r.lab_name,
            report_no: r.report_no,
            tested_on: r.tested_on,
            result: ReevaluationResult::from_str(&r.result)?,
            old_expiry_date: r.old_expiry_date,
            new_expiry_date: r.new_expiry_date,
            new_retest_date: r.new_retest_date,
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

/// Các lần đánh giá lại của một lô, cũ nhất trước.
pub(crate) async fn fetch_reevaluations(
    conn: &mut PgConnection,
    lot_id: Uuid,
) -> Result<Vec<LotReevaluation>, RepoError> {
    let rows: Vec<ReevaluationRow> = sqlx::query_as(SELECT_LOT_REEVALUATIONS.as_str())
        .bind(lot_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(LotReevaluation::try_from)
        .collect::<Result<_, _>>()?)
}

fn method_label(method: ReevaluationMethod) -> &'static str {
    match method {
        ReevaluationMethod::VendorCoa => "COA / thư gia hạn của NCC",
        ReevaluationMethod::InHouse => "tự kiểm nghiệm",
        ReevaluationMethod::ExternalLab => "gửi kiểm nghiệm",
    }
}

/// Ghi chú QC của lô / hồ sơ QC: tóm tắt lần đánh giá lại + ghi chú của QC (cắt 1000 ký tự).
pub(crate) fn event_notes(input: &NewReevaluation) -> String {
    let mut s = String::from(match input.result {
        ReevaluationResult::Pass => "Đánh giá lại đạt",
        ReevaluationResult::Fail => "Đánh giá lại không đạt",
    });
    let _ = write!(s, " — {}", method_label(input.method));
    if let Some(lab) = &input.lab_name {
        let _ = write!(s, " ({lab})");
    }
    if let Some(no) = &input.report_no {
        let _ = write!(s, ", số {no}");
    }
    let _ = write!(s, ", kiểm ngày {}", input.tested_on.format("%d/%m/%Y"));
    if let Some(e) = input.new_expiry_date {
        let _ = write!(s, "; HSD mới {}", e.format("%d/%m/%Y"));
    }
    if let Some(r) = input.new_retest_date {
        let _ = write!(s, "; kiểm lại {}", r.format("%d/%m/%Y"));
    }
    if let Some(notes) = &input.notes {
        let _ = write!(s, ". {notes}");
    }
    if s.chars().count() > NOTES_MAX_CHARS {
        s = s.chars().take(NOTES_MAX_CHARS - 1).collect();
        s.push('…');
    }
    s
}

/// Kiểm một lô; `main` = lô chính (để so hàng / lô NCC của lô áp chung).
fn check_lot(
    lot: &LotState,
    main: &LotState,
    input: &NewReevaluation,
) -> Result<Option<ReevaluationWrite<()>>, DomainError> {
    let lot_code = || lot.lot_code.clone();
    let status = LotStatus::from_str(&lot.status)?;
    if !reevaluation_allowed(status, lot.expired) {
        return Ok(Some(ReevaluationWrite::WrongStatus {
            lot_code: lot_code(),
            status,
        }));
    }
    if lot.id != main.id
        && (main.vendor_lot_id.is_none()
            || lot.vendor_lot_id != main.vendor_lot_id
            || lot.item_id != main.item_id)
    {
        return Ok(Some(ReevaluationWrite::NotSameVendorLot {
            lot_code: lot_code(),
        }));
    }
    if input.method == ReevaluationMethod::VendorCoa && lot.vendor_lot_id.is_none() {
        return Ok(Some(ReevaluationWrite::NoVendorLot {
            lot_code: lot_code(),
        }));
    }
    if input.result == ReevaluationResult::Fail {
        return Ok(None);
    }
    let expiry = partial_date(lot.expiry_date, lot.expiry_date_precision.as_deref())?;
    match (input.new_expiry_date, expiry) {
        (None, Some(expiry)) if lot.expired => {
            return Ok(Some(ReevaluationWrite::ExpiryRequired {
                lot_code: lot_code(),
                expiry,
            }));
        }
        (Some(new), Some(expiry)) if new <= expiry.date() => {
            return Ok(Some(ReevaluationWrite::ExpiryNotExtended {
                lot_code: lot_code(),
                expiry,
            }));
        }
        (None, Some(expiry)) if input.new_retest_date.is_some_and(|r| r >= expiry.date()) => {
            return Ok(Some(ReevaluationWrite::RetestNotBeforeExpiry {
                lot_code: lot_code(),
                expiry,
            }));
        }
        _ => {}
    }
    // Lô chờ QC (chưa từng duyệt) phải đủ điều kiện như khi duyệt thường.
    if status == LotStatus::Quarantine && !lot.produced && lot.is_lot_managed {
        if lot.vendor_lot_id.is_none() {
            return Ok(Some(ReevaluationWrite::VendorLotMissing {
                lot_code: lot_code(),
            }));
        }
        if !lot.has_coa.unwrap_or(false) {
            return Ok(Some(ReevaluationWrite::CoaMissing {
                lot_code: lot_code(),
            }));
        }
    }
    Ok(None)
}

/// Đổi kiểu lỗi kiểm tra sang kiểu kết quả của lần ghi.
fn reject<T>(w: ReevaluationWrite<()>) -> ReevaluationWrite<T> {
    match w {
        ReevaluationWrite::Done(()) | ReevaluationWrite::NotFound => ReevaluationWrite::NotFound,
        ReevaluationWrite::OtherLotNotFound(id) => ReevaluationWrite::OtherLotNotFound(id),
        ReevaluationWrite::WrongStatus { lot_code, status } => {
            ReevaluationWrite::WrongStatus { lot_code, status }
        }
        ReevaluationWrite::NoVendorLot { lot_code } => ReevaluationWrite::NoVendorLot { lot_code },
        ReevaluationWrite::NotSameVendorLot { lot_code } => {
            ReevaluationWrite::NotSameVendorLot { lot_code }
        }
        ReevaluationWrite::ExpiryRequired { lot_code, expiry } => {
            ReevaluationWrite::ExpiryRequired { lot_code, expiry }
        }
        ReevaluationWrite::ExpiryNotExtended { lot_code, expiry } => {
            ReevaluationWrite::ExpiryNotExtended { lot_code, expiry }
        }
        ReevaluationWrite::RetestNotBeforeExpiry { lot_code, expiry } => {
            ReevaluationWrite::RetestNotBeforeExpiry { lot_code, expiry }
        }
        ReevaluationWrite::VendorLotMissing { lot_code } => {
            ReevaluationWrite::VendorLotMissing { lot_code }
        }
        ReevaluationWrite::CoaMissing { lot_code } => ReevaluationWrite::CoaMissing { lot_code },
    }
}

impl LotReevaluationRepo for PgLotRepo {
    async fn reevaluate(
        &self,
        input: NewReevaluation,
        file: NewCoaFile,
        user_id: Uuid,
    ) -> Result<ReevaluationWrite<domain::entities::stock::LotDetail>, RepoError> {
        let Some(&main_id) = input.lot_ids.first() else {
            return Ok(ReevaluationWrite::NotFound);
        };
        let mut tx = begin_as(self.pool(), &user_id.to_string())
            .await
            .map_err(map_sqlx_error)?;

        let locked: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(LOCK_LOTS)
            .bind(&input.lot_ids)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if !locked.iter().any(|(id, _)| *id == main_id) {
            return Ok(ReevaluationWrite::NotFound);
        }
        if let Some(missing) = input
            .lot_ids
            .iter()
            .find(|id| !locked.iter().any(|(l, _)| l == *id))
        {
            return Ok(ReevaluationWrite::OtherLotNotFound(*missing));
        }
        let mut vendor_lots: Vec<Uuid> = locked.iter().filter_map(|(_, v)| *v).collect();
        vendor_lots.sort_unstable();
        vendor_lots.dedup();
        if !vendor_lots.is_empty() {
            sqlx::query(LOCK_VENDOR_LOTS)
                .bind(&vendor_lots)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }

        let states: Vec<LotState> = sqlx::query_as(LOT_STATES.as_str())
            .bind(&input.lot_ids)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let main = states
            .iter()
            .find(|s| s.id == main_id)
            .ok_or(RepoError::NotFound)?;
        // Theo thứ tự gửi lên: lỗi báo lô đầu tiên sai.
        let mut ordered = Vec::with_capacity(input.lot_ids.len());
        for id in &input.lot_ids {
            let lot = states
                .iter()
                .find(|s| s.id == *id)
                .ok_or(RepoError::NotFound)?;
            if let Some(problem) = check_lot(lot, main, &input)? {
                return Ok(reject(problem));
            }
            ordered.push(lot);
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

        let notes = event_notes(&input);
        let to = input.result.target();
        for lot in ordered {
            sqlx::query(INSERT_REEVALUATION)
                .bind(lot.id)
                .bind(input.method.as_str())
                .bind(input.lab_name.as_deref())
                .bind(input.report_no.as_deref())
                .bind(input.tested_on)
                .bind(input.result.as_str())
                .bind(lot.expiry_date)
                .bind(input.new_expiry_date)
                .bind(input.new_retest_date)
                .bind(file.file_id)
                .bind(input.notes.as_deref())
                .bind(user_id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
            match input.result {
                ReevaluationResult::Pass => sqlx::query(PASS_LOT)
                    .bind(lot.id)
                    .bind(user_id)
                    .bind(&notes)
                    .bind(input.new_retest_date)
                    .bind(input.new_expiry_date),
                ReevaluationResult::Fail => sqlx::query(FAIL_LOT)
                    .bind(lot.id)
                    .bind(user_id)
                    .bind(&notes),
            }
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
            let from = LotStatus::from_str(&lot.status)?;
            record_status_event(&mut tx, lot.id, Some(from), to, Some(&notes), user_id).await?;
            let kind = match input.result {
                ReevaluationResult::Pass => NotificationType::LotReleased,
                ReevaluationResult::Fail => NotificationType::LotRejected,
            };
            notification::enqueue(
                &mut tx,
                &CreateNotificationJob::new(kind, NotificationEntity::Lot, lot.id, Some(user_id)),
            )
            .await?;
        }

        let detail = super::lot::fetch_detail(&mut tx, main_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ReevaluationWrite::Done(detail))
    }

    async fn find_reevaluation(
        &self,
        lot_id: Uuid,
        id: Uuid,
    ) -> Result<Option<LotReevaluation>, RepoError> {
        let row: Option<ReevaluationRow> = sqlx::query_as(SELECT_REEVALUATION.as_str())
            .bind(id)
            .bind(lot_id)
            .fetch_optional(self.pool())
            .await
            .map_err(map_sqlx_error)?;
        Ok(row.map(LotReevaluation::try_from).transpose()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(result: ReevaluationResult) -> NewReevaluation {
        NewReevaluation {
            lot_ids: vec![Uuid::nil()],
            method: ReevaluationMethod::ExternalLab,
            lab_name: Some("Viện Kiểm nghiệm".into()),
            report_no: Some("KN-01".into()),
            tested_on: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            result,
            new_expiry_date: NaiveDate::from_ymd_opt(2027, 6, 1),
            new_retest_date: None,
            notes: Some("Đạt chỉ tiêu".into()),
        }
    }

    #[test]
    fn event_notes_summarise_the_evaluation() {
        assert_eq!(
            event_notes(&input(ReevaluationResult::Pass)),
            "Đánh giá lại đạt — gửi kiểm nghiệm (Viện Kiểm nghiệm), số KN-01, kiểm ngày \
             01/12/2026; HSD mới 01/06/2027. Đạt chỉ tiêu"
        );
    }

    #[test]
    fn event_notes_are_capped() {
        let mut i = input(ReevaluationResult::Fail);
        i.new_expiry_date = None;
        i.notes = Some("x".repeat(2000));
        let notes = event_notes(&i);
        assert_eq!(notes.chars().count(), NOTES_MAX_CHARS);
        assert!(notes.starts_with("Đánh giá lại không đạt"));
        assert!(notes.ends_with('…'));
    }

    fn state(status: &str, expired: bool) -> LotState {
        LotState {
            id: Uuid::nil(),
            lot_code: "L1".into(),
            status: status.into(),
            item_id: Uuid::nil(),
            vendor_lot_id: None,
            is_lot_managed: true,
            produced: true,
            has_coa: None,
            expiry_date: NaiveDate::from_ymd_opt(2026, 12, 1),
            expiry_date_precision: Some("DAY".into()),
            expired,
        }
    }

    #[test]
    fn check_lot_rules() {
        let pass = input(ReevaluationResult::Pass);
        let lot = state("RETEST", true);
        assert_eq!(check_lot(&lot, &lot, &pass).unwrap(), None);

        let released = state("RELEASED", false);
        assert!(matches!(
            check_lot(&released, &released, &pass).unwrap(),
            Some(ReevaluationWrite::WrongStatus { .. })
        ));
        let fresh_quarantine = state("QUARANTINE", false);
        assert!(matches!(
            check_lot(&fresh_quarantine, &fresh_quarantine, &pass).unwrap(),
            Some(ReevaluationWrite::WrongStatus { .. })
        ));

        let mut no_expiry = pass.clone();
        no_expiry.new_expiry_date = None;
        assert!(matches!(
            check_lot(&lot, &lot, &no_expiry).unwrap(),
            Some(ReevaluationWrite::ExpiryRequired { .. })
        ));

        let mut shorter = pass.clone();
        shorter.new_expiry_date = NaiveDate::from_ymd_opt(2026, 11, 1);
        assert!(matches!(
            check_lot(&lot, &lot, &shorter).unwrap(),
            Some(ReevaluationWrite::ExpiryNotExtended { .. })
        ));

        let valid = state("RETEST", false);
        let mut late_retest = no_expiry.clone();
        late_retest.new_retest_date = NaiveDate::from_ymd_opt(2026, 12, 1);
        assert!(matches!(
            check_lot(&valid, &valid, &late_retest).unwrap(),
            Some(ReevaluationWrite::RetestNotBeforeExpiry { .. })
        ));

        let mut vendor_coa = pass.clone();
        vendor_coa.method = ReevaluationMethod::VendorCoa;
        assert!(matches!(
            check_lot(&lot, &lot, &vendor_coa).unwrap(),
            Some(ReevaluationWrite::NoVendorLot { .. })
        ));

        // Không đạt: không xét HSD.
        let mut fail = no_expiry.clone();
        fail.result = ReevaluationResult::Fail;
        assert_eq!(check_lot(&lot, &lot, &fail).unwrap(), None);

        // Lô áp chung phải cùng lô NCC với lô chính (lô chính không có lô NCC → không áp chung).
        let mut other = state("RETEST", true);
        other.id = Uuid::from_u128(1);
        assert!(matches!(
            check_lot(&other, &lot, &pass).unwrap(),
            Some(ReevaluationWrite::NotSameVendorLot { .. })
        ));
    }
}
