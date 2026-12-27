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

use domain::{
    entities::quality::{QualityDoc, ReleaseCheckItem, ReleaseCheckKind, ReleaseCheckState},
    permissions::codes,
    repositories::quality::{QualityRefusal, Refusable},
};
use uuid::Uuid;

use crate::{
    authz::Actor,
    dto::production::ReasonRequest,
    errors::AppError,
    services::{
        master_data::{DecimalLimit, normalize_optional_text},
        production::order::status_label as production_order_status_label,
        stock::lot::lot_status_label,
    },
};

pub const USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới lập, gửi duyệt hoặc duyệt hồ sơ";
pub const REASON_REQUIRED: &str = "Vui lòng nhập lý do (tối đa 1000 ký tự)";
pub const ITEM_NOT_USABLE: &str =
    "Hàng hoá không tồn tại, đang tắt hoặc không quản lý tồn kho; không lập tiêu chuẩn được";
pub const NO_CRITERIA: &str = "Tiêu chuẩn phải có ít nhất một chỉ tiêu mới gửi duyệt được";
pub const SPEC_MISSING: &str =
    "Hàng của lô chưa có tiêu chuẩn đang dùng; lập và duyệt tiêu chuẩn trước";
pub const LOT_NOT_FOUND: &str = "Không tìm thấy lô";
pub const ITEM_NOT_FOUND: &str = "Không tìm thấy hàng hoá";
pub const CUSTOMER_NOT_FOUND: &str = "Không tìm thấy khách hàng";
pub const DOCUMENT_NOT_FOUND: &str = "Không tìm thấy tài liệu";
pub const CODE_TAKEN: &str = "Mã này đã được dùng";
pub const LOG_NOT_FOUND: &str = "Không tìm thấy dòng nhật ký này";
pub const LOG_CHECKED: &str = "Dòng nhật ký này đã có người kiểm";
pub const ORDER_NOT_FOUND: &str = "Không tìm thấy lệnh sản xuất";
pub const BOM_LOCKED: &str =
    "Chỉ sửa được các bước sản xuất khi công thức còn nháp và chưa gửi duyệt";
pub const STEP_NOT_FOUND: &str = "Không tìm thấy bước này trong hồ sơ lô";
pub const STEP_NOT_DONE: &str = "Bước này chưa ghi kết quả nên chưa kiểm được";
pub const STEP_KEPT: &str = "Không xoá được bước đã ghi hoặc bước lấy từ công thức";
pub const REASON_NEEDED: &str = "Bước này đã ghi rồi; nhập lý do sửa để lưu lại";
pub const FAILURE_UNEXPLAINED: &str = "Bước không đạt phải ghi rõ thực tế thế nào";
pub const SELF_CHECK: &str = "Người kiểm phải khác người làm";
pub const PARTICIPATED: &str =
    "Người duyệt hồ sơ lô phải là người không làm và không kiểm bước nào trong hồ sơ";

pub(crate) const VALUE_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 6,
    int_digits: 12,
    allow_zero: true,
};

pub fn doc_name(doc: QualityDoc) -> &'static str {
    match doc {
        QualityDoc::ItemSpec => "tiêu chuẩn",
        QualityDoc::LotTestReport => "phiếu kiểm nghiệm",
        QualityDoc::BatchRecord => "hồ sơ lô sản xuất",
        QualityDoc::Deviation => "phiếu sai lệch",
        QualityDoc::Complaint => "phiếu khiếu nại",
        QualityDoc::Equipment => "thiết bị",
        QualityDoc::ControlledDocument => "tài liệu",
        QualityDoc::InternalAudit => "đợt tự kiểm tra",
        QualityDoc::Training => "hồ sơ đào tạo",
    }
}

fn status_name(code: &str) -> &str {
    match code {
        "DRAFT" => "nháp",
        "SUBMITTED" => "chờ duyệt",
        "ACTIVE" => "đang dùng",
        "APPROVED" => "đã duyệt",
        "OBSOLETE" => "ngưng dùng",
        "CANCELLED" => "đã huỷ",
        other => other,
    }
}

pub fn release_item_message(item: ReleaseCheckItem) -> &'static str {
    match (item.kind, item.state) {
        (ReleaseCheckKind::Coa, _) => "chưa có COA",
        (ReleaseCheckKind::TestReport, ReleaseCheckState::Failed) => {
            "phiếu kiểm nghiệm gần nhất không đạt"
        }
        (ReleaseCheckKind::TestReport, _) => "chưa có phiếu kiểm nghiệm đạt đã duyệt",
        (ReleaseCheckKind::BatchRecord, _) => "hồ sơ lô sản xuất chưa được duyệt",
        (ReleaseCheckKind::Deviation, ReleaseCheckState::Failed) => {
            "phiếu sai lệch kết luận loại bỏ lô"
        }
        (ReleaseCheckKind::Deviation, _) => "còn phiếu sai lệch chưa đóng",
    }
}

pub fn release_blocked(items: &[ReleaseCheckItem]) -> AppError {
    let missing: Vec<&str> = items.iter().map(|i| release_item_message(*i)).collect();
    AppError::Conflict(format!(
        "Chưa đủ điều kiện duyệt lô theo GMP: {}",
        missing.join("; ")
    ))
}

pub(crate) fn unwrap<T>(doc: QualityDoc, written: Refusable<T>) -> Result<T, AppError> {
    written.map_err(|r| refusal(doc, r))
}

pub(crate) fn not_found(doc: QualityDoc) -> AppError {
    AppError::NotFound(format!("Không tìm thấy {}", doc_name(doc)))
}

fn refusal(doc: QualityDoc, r: QualityRefusal) -> AppError {
    let name = doc_name(doc);
    match r {
        QualityRefusal::NotFound => not_found(doc),
        QualityRefusal::WrongStatus(status) => AppError::Conflict(format!(
            "Không thực hiện được khi {name} ở trạng thái {}",
            status_name(status)
        )),
        QualityRefusal::Stale => AppError::Stale(format!(
            "Hồ sơ ({name}) vừa được người khác sửa; tải bản mới rồi làm lại để không ghi đè"
        )),
        QualityRefusal::AlreadySubmitted => {
            AppError::Conflict(format!("Đã gửi duyệt {name}, đang chờ duyệt"))
        }
        QualityRefusal::NotSubmitted => AppError::Conflict(format!("Chưa gửi duyệt {name}")),
        QualityRefusal::SelfApproval => AppError::Conflict(format!(
            "Người duyệt {name} phải khác người lập và người gửi duyệt"
        )),
        QualityRefusal::ItemNotUsable => AppError::Validation(ITEM_NOT_USABLE.into()),
        QualityRefusal::NoCriteria => AppError::Validation(NO_CRITERIA.into()),
        QualityRefusal::LotNotFound => AppError::NotFound(LOT_NOT_FOUND.into()),
        QualityRefusal::LotWrongStatus(s) => AppError::Conflict(format!(
            "Không lập được {name} cho lô ở trạng thái {}",
            lot_status_label(s)
        )),
        QualityRefusal::SpecMissing => AppError::Conflict(SPEC_MISSING.into()),
        QualityRefusal::ReportOpen(number) => AppError::Conflict(format!(
            "Lô đang có phiếu kiểm nghiệm {number} chưa xong; hoàn tất hoặc huỷ phiếu đó trước"
        )),
        QualityRefusal::UnknownLine(line) => {
            AppError::Validation(format!("Không có dòng {line} trong {name}"))
        }
        QualityRefusal::Incomplete(missing) => {
            AppError::Validation(format!("Còn thiếu: {}", missing.join("; ")))
        }
        QualityRefusal::ReleaseBlocked(items) => release_blocked(&items),
        QualityRefusal::ItemNotFound => AppError::NotFound(ITEM_NOT_FOUND.into()),
        QualityRefusal::CustomerNotFound => AppError::NotFound(CUSTOMER_NOT_FOUND.into()),
        QualityRefusal::DocumentNotFound => AppError::NotFound(DOCUMENT_NOT_FOUND.into()),
        QualityRefusal::VersionOpen(number) => AppError::Conflict(format!(
            "Mã tài liệu này đang có bản {number} chưa duyệt xong; hoàn tất hoặc huỷ bản đó trước"
        )),
        QualityRefusal::CodeTaken => AppError::Conflict(CODE_TAKEN.into()),
        QualityRefusal::LogNotFound => AppError::NotFound(LOG_NOT_FOUND.into()),
        QualityRefusal::LogChecked => AppError::Conflict(LOG_CHECKED.into()),
        QualityRefusal::OrderNotFound => AppError::NotFound(ORDER_NOT_FOUND.into()),
        QualityRefusal::OrderWrongStatus(status) => AppError::Conflict(format!(
            "Không lập được {name} khi lệnh sản xuất ở trạng thái {}",
            production_order_status_label(status)
        )),
        QualityRefusal::RecordExists(number) => {
            AppError::Conflict(format!("Lệnh sản xuất này đã có {name} {number}"))
        }
        QualityRefusal::BomLocked => AppError::Conflict(BOM_LOCKED.into()),
        QualityRefusal::StepNotFound => AppError::NotFound(STEP_NOT_FOUND.into()),
        QualityRefusal::StepNotDone => AppError::Conflict(STEP_NOT_DONE.into()),
        QualityRefusal::StepKept => AppError::Conflict(STEP_KEPT.into()),
        QualityRefusal::ReasonNeeded => AppError::Validation(REASON_NEEDED.into()),
        QualityRefusal::FailureUnexplained => AppError::Validation(FAILURE_UNEXPLAINED.into()),
        QualityRefusal::SelfCheck => AppError::Conflict(SELF_CHECK.into()),
        QualityRefusal::Participated => AppError::Conflict(PARTICIPATED.into()),
    }
}

pub(crate) fn may_write(actor: &Actor, doc: QualityDoc) -> bool {
    actor.has(codes::LOT_QC)
        || (matches!(
            doc,
            QualityDoc::BatchRecord | QualityDoc::Deviation | QualityDoc::Equipment
        ) && actor.has(codes::PRODUCTION_ORDER_UPDATE))
}

pub(crate) fn require_user(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

pub(crate) fn require_reason(req: &ReasonRequest) -> Result<String, AppError> {
    normalize_optional_text(&req.reason).ok_or_else(|| AppError::Validation(REASON_REQUIRED.into()))
}

pub(crate) fn text(value: Option<String>) -> Option<String> {
    value.as_deref().and_then(normalize_optional_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_name_the_document_and_what_is_missing() {
        let message = |r| match refusal(QualityDoc::LotTestReport, r) {
            AppError::Conflict(m) | AppError::Validation(m) => m,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            message(QualityRefusal::WrongStatus("APPROVED")),
            "Không thực hiện được khi phiếu kiểm nghiệm ở trạng thái đã duyệt"
        );
        assert_eq!(
            message(QualityRefusal::Incomplete(vec![
                "ngày kiểm".into(),
                "pH".into()
            ])),
            "Còn thiếu: ngày kiểm; pH"
        );
        assert_eq!(
            message(QualityRefusal::ReleaseBlocked(vec![ReleaseCheckItem {
                kind: ReleaseCheckKind::TestReport,
                state: ReleaseCheckState::Missing,
            }])),
            "Chưa đủ điều kiện duyệt lô theo GMP: chưa có phiếu kiểm nghiệm đạt đã duyệt"
        );
    }

    #[test]
    fn production_staff_write_only_what_happens_on_the_floor() {
        let maker = Actor::user(Uuid::nil(), [codes::PRODUCTION_ORDER_UPDATE.to_owned()]);
        assert!(may_write(&maker, QualityDoc::BatchRecord));
        assert!(may_write(&maker, QualityDoc::Deviation));
        assert!(may_write(&maker, QualityDoc::Equipment));
        assert!(!may_write(&maker, QualityDoc::Complaint));
        assert!(!may_write(&maker, QualityDoc::ItemSpec));
        let qc = Actor::user(Uuid::nil(), [codes::LOT_QC.to_owned()]);
        assert!(QualityDoc::ALL.iter().all(|d| may_write(&qc, *d)));
    }

    #[test]
    fn reasons_cannot_be_blank() {
        assert!(
            require_reason(&ReasonRequest {
                reason: "  ".into()
            })
            .is_err()
        );
        assert_eq!(
            require_reason(&ReasonRequest {
                reason: " sai ".into()
            })
            .unwrap(),
            "sai"
        );
        assert!(require_user(&Actor::System).is_err());
    }
}
