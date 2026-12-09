//! Phiếu xuất kho: nháp (chọn lô FEFO) → ghi sổ (trừ tồn) → huỷ (đảo); gợi ý lô cho erp-web.

use chrono::{DateTime, Duration, Utc};
use domain::{
    entities::{stock::StockDocStatus, stock_issue::IssueType},
    permissions::{
        StockIssueCreate, StockIssueDelete, StockIssuePost, StockIssueUpdate, StockIssueView,
        StockIssueWeigh, StockView,
    },
    repositories::stock_issue::{
        IssueLinePatch, IssueLineRejection, IssueWrite, NewIssueLine, NewStockIssue,
        StockIssuePatch, StockIssueRepo,
    },
};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{
    CANCEL_REASON_REQUIRED, bins_counting_error, doc_status_label, lot::lot_status_label,
    not_enough_stock_error, shortfall_error,
};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        purchasing::MAX_LINES_PER_REQUEST,
        stock::CancelStockDocRequest,
        stock_issue::{
            AddIssueLinesRequest, CreateStockIssueRequest, IssueLineRequest, PickSuggestionRequest,
            PickSuggestionResponse, StockIssueDetailResponse, StockIssueListQuery,
            StockIssueResponse, UpdateIssueLineRequest, UpdateStockIssueRequest,
            WeighIssueLineRequest,
        },
    },
    errors::AppError,
    services::{
        master_data::{DecimalLimit, check_decimal, normalize_optional_text},
        purchasing::purchase_order::{INVALID_QTY, TOO_MANY_LINES},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const ISSUE_NOT_FOUND: &str = "Không tìm thấy phiếu xuất kho";
pub const ISSUE_LINE_NOT_FOUND: &str = "Không tìm thấy dòng trong phiếu xuất kho";
pub const USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới lập, ghi sổ hoặc huỷ phiếu xuất kho";
pub const ISSUED_AT_IN_FUTURE: &str = "Thời điểm xuất kho không được sau hiện tại";
pub const PRODUCTION_ORDER_RULE: &str =
    "Xuất sản xuất phải chọn lệnh sản xuất; loại phiếu khác không gắn lệnh sản xuất";
pub const ORDER_NOT_FOUND: &str = "Không tìm thấy lệnh sản xuất của phiếu";
pub const RETURN_TARGET_REQUIRED: &str =
    "Trả hàng nhà cung cấp phải chọn nhà cung cấp hoặc ghi bên nhận";
pub const NO_LINES: &str = "Phiếu chưa có dòng nào";
pub const ONLY_DRAFT_DELETABLE: &str = "Chỉ xoá được phiếu nháp; phiếu đã ghi sổ hãy huỷ";
pub const ONLY_DRAFT_LINES_EDITABLE: &str = "Chỉ sửa được dòng của phiếu nháp";
/// Số dòng tối đa của một lần gợi ý lô.
pub const MAX_SUGGESTION_LINES: usize = 100;
pub const TOO_MANY_SUGGESTION_LINES: &str = "Gợi ý lô tối đa 100 dòng mỗi lần";
pub const SUGGESTION_LINES_REQUIRED: &str = "Vui lòng gửi ít nhất một dòng cần gợi ý lô";

/// Đồng hồ máy người dùng có thể nhanh hơn server một chút.
const CLOCK_SKEW_MINUTES: i64 = 5;

/// Khớp cột `qty NUMERIC(15, 3)`.
const QTY_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 3,
    int_digits: 12,
    allow_zero: false,
};

#[derive(Debug, Clone, Copy)]
enum Op {
    Update,
    Delete,
    EditLines,
    Post,
    Cancel,
}

fn wrong_status(op: Op, status: StockDocStatus) -> AppError {
    let label = doc_status_label(status);
    AppError::Conflict(match op {
        Op::Update => format!("Chỉ sửa được phiếu nháp (phiếu đang ở trạng thái {label})"),
        Op::Delete => ONLY_DRAFT_DELETABLE.to_owned(),
        Op::EditLines => ONLY_DRAFT_LINES_EDITABLE.to_owned(),
        Op::Post => format!("Chỉ ghi sổ được phiếu nháp (phiếu đang ở trạng thái {label})"),
        Op::Cancel => format!(
            "Chỉ huỷ được phiếu đã ghi sổ (phiếu đang ở trạng thái {label}); phiếu nháp hãy xoá"
        ),
    })
}

fn rejection_reason(r: &IssueLineRejection) -> String {
    use IssueLineRejection::*;
    match r {
        ItemNotFound => "hàng hoá không tồn tại".into(),
        LotNotFound => "lô không tồn tại".into(),
        LotItemMismatch => "lô không thuộc hàng hoá của dòng".into(),
        BinNotFound => "vị trí không tồn tại".into(),
        LotRequired => "hàng quản lý theo lô, phải chọn lô".into(),
        LotStatusNotAllowed(status) => format!(
            "lô đang ở trạng thái {} không xuất được với loại phiếu này",
            lot_status_label(*status)
        ),
        LotExpired => "lô đã hết hạn tại ngày xuất".into(),
        LotRetestDue => "lô đã tới ngày kiểm lại tại ngày xuất (chờ QC kiểm nghiệm lại)".into(),
        BinTypeNotAllowed => "xuất sản xuất / bán chỉ lấy hàng ở vị trí bảo quản".into(),
        BinCounting => "vị trí đang kiểm kê".into(),
        UomNotUsable => "đơn vị tính không dùng được cho hàng hoá này \
             (chỉ đơn vị chính, đơn vị cùng nhóm hoặc đơn vị đã khai báo quy đổi)"
            .into(),
        FactorTooPrecise => {
            "đơn vị quá nhỏ so với đơn vị chính (hệ số quy đổi quá 6 chữ số thập phân)".into()
        }
        NotEnoughStock { available } => format!(
            "không đủ tồn có thể xuất (còn {} theo đơn vị chính ở các lô / vị trí được xuất)",
            available.normalize()
        ),
        CannotSplit => "không tách được số lượng theo lô (lẻ quá 3 chữ số thập phân); \
             hãy chọn lô / vị trí cụ thể hoặc dùng đơn vị chính"
            .into(),
        BeforeLotReceived => {
            "thời điểm xuất trước lúc nhận lô (sửa thời điểm xuất của phiếu)".into()
        }
        MaterialRequired => "lệnh sản xuất có nhiều (hoặc không có) dòng định mức của hàng này; \
             chọn dòng định mức"
            .into(),
        MaterialNotFound => "dòng định mức không thuộc lệnh sản xuất của phiếu".into(),
        MaterialItemMismatch => "dòng định mức là hàng khác".into(),
        MaterialNotAllowed => "chỉ phiếu xuất sản xuất mới gắn dòng định mức".into(),
        NotVerified => "chưa có người xác nhận cân".into(),
        NotWeighed => "chưa nhập số cân thực tế".into(),
        VerifierIsWeigher => "người xác nhận cân phải khác người cân".into(),
        WeighNotAllowed => "chỉ phiếu xuất sản xuất mới cân / xác nhận cân".into(),
    }
}

/// Thêm nhiều dòng một lần: tối đa.
const MAX_BULK_LINES: usize = 200;
pub const BULK_LINES_REQUIRED: &str = "Chọn ít nhất một dòng để thêm";

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn lines_message(rejected: &[(i32, IssueLineRejection)]) -> String {
    rejected
        .iter()
        .map(|(no, r)| match no {
            // 0 = lỗi của cả phiếu, không của một dòng.
            0 => capitalize(&rejection_reason(r)),
            _ => format!("Dòng {no}: {}", rejection_reason(r)),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn map_write<T>(written: IssueWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        IssueWrite::Done(value) => Ok(value),
        IssueWrite::NotFound => Err(AppError::NotFound(ISSUE_NOT_FOUND.into())),
        IssueWrite::LineNotFound => Err(AppError::NotFound(ISSUE_LINE_NOT_FOUND.into())),
        IssueWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        IssueWrite::LinesRejected(rejected) => Err(AppError::Validation(lines_message(&rejected))),
        IssueWrite::NoLines => Err(AppError::Validation(NO_LINES.into())),
        IssueWrite::Shortfall(short) => Err(match op {
            Op::Cancel => shortfall_error("huỷ phiếu", &short),
            _ => not_enough_stock_error(&short),
        }),
        IssueWrite::BinsCounting(bins) => Err(bins_counting_error("huỷ phiếu", bins)),
        IssueWrite::OrderNotFound => Err(AppError::Validation(ORDER_NOT_FOUND.into())),
        IssueWrite::OrderNotOpen(status) => Err(AppError::Conflict(format!(
            "Lệnh sản xuất đang ở trạng thái {}: chỉ lệnh đã phát / đang sản xuất mới xuất hoặc huỷ \
             xuất nguyên vật liệu được",
            crate::services::production::order::status_label(status)
        ))),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

fn check_issued_at(at: DateTime<Utc>) -> Result<DateTime<Utc>, AppError> {
    if at > Utc::now() + Duration::minutes(CLOCK_SKEW_MINUTES) {
        return Err(AppError::Validation(ISSUED_AT_IN_FUTURE.into()));
    }
    Ok(at)
}

fn qty(value: Decimal) -> Result<Decimal, AppError> {
    check_decimal(value, QTY_LIMIT, INVALID_QTY)
}

fn new_line(req: IssueLineRequest) -> Result<NewIssueLine, AppError> {
    Ok(NewIssueLine {
        item_id: req.item_id,
        lot_id: req.lot_id,
        storage_bin_id: req.storage_bin_id,
        location_id: req.location_id,
        uom_id: req.uom_id,
        qty: qty(req.qty)?,
        material_id: req.material_id,
        notes: req.notes.as_deref().and_then(normalize_optional_text),
    })
}

pub struct StockIssueService<R: StockIssueRepo> {
    repo: R,
}

impl<R: StockIssueRepo> StockIssueService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<StockIssueView>,
        query: StockIssueListQuery,
    ) -> Result<Page<StockIssueResponse>, AppError> {
        super::check_date_range(query.date_from, query.date_to)?;
        let (filter, page) = query.into_filter();
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn get(
        &self,
        _granted: Granted<StockIssueView>,
        id: Uuid,
    ) -> Result<StockIssueDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(ISSUE_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<StockIssueCreate>,
        actor: &Actor,
        req: CreateStockIssueRequest,
    ) -> Result<StockIssueDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        if req.lines.len() > MAX_LINES_PER_REQUEST {
            return Err(AppError::Validation(TOO_MANY_LINES.into()));
        }
        let counterparty = req
            .counterparty
            .as_deref()
            .and_then(normalize_optional_text);
        if (req.issue_type == IssueType::Production) != req.production_order_id.is_some() {
            return Err(AppError::Validation(PRODUCTION_ORDER_RULE.into()));
        }
        if req.issue_type == IssueType::ReturnVendor
            && req.vendor_id.is_none()
            && counterparty.is_none()
        {
            return Err(AppError::Validation(RETURN_TARGET_REQUIRED.into()));
        }
        let issue = NewStockIssue {
            issue_type: req.issue_type,
            production_order_id: req.production_order_id,
            vendor_id: req.vendor_id,
            counterparty,
            issued_at: req.issued_at.map(check_issued_at).transpose()?,
            reason: req.reason.as_deref().and_then(normalize_optional_text),
            notes: req.notes.as_deref().and_then(normalize_optional_text),
            created_by,
            lines: req
                .lines
                .into_iter()
                .map(new_line)
                .collect::<Result<_, _>>()?,
        };
        let detail = map_write(
            self.repo.create(issue, &actor.audit_id()).await?,
            Op::Update,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), issue_id = %detail.issue.id,
            issue_number = %detail.issue.issue_number, lines = detail.lines.len(),
            "đã tạo phiếu xuất kho"
        );
        Ok(detail.into())
    }

    /// Chỉ phiếu nháp. Bỏ NCC sai luật loại phiếu → 422 (ràng buộc DB).
    pub async fn update(
        &self,
        _granted: Granted<StockIssueUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateStockIssueRequest,
    ) -> Result<StockIssueDetailResponse, AppError> {
        let patch = StockIssuePatch {
            vendor_id: req.vendor_id,
            counterparty: req.counterparty.as_deref().map(normalize_optional_text),
            issued_at: req.issued_at.map(check_issued_at).transpose()?,
            reason: req.reason.as_deref().map(normalize_optional_text),
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo.update(id, patch, &actor.audit_id()).await?,
            Op::Update,
        )?;
        tracing::info!(actor = %actor.audit_id(), issue_id = %id, "đã sửa phiếu xuất kho");
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<StockIssueDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), issue_id = %id, "đã xoá phiếu xuất kho nháp");
        Ok(())
    }

    /// Có thể thêm nhiều dòng (tách theo FEFO).
    pub async fn add_line(
        &self,
        _granted: Granted<StockIssueUpdate>,
        actor: &Actor,
        issue_id: Uuid,
        req: IssueLineRequest,
    ) -> Result<StockIssueDetailResponse, AppError> {
        let line = new_line(req)?;
        let detail = map_write(
            self.repo
                .add_line(issue_id, line, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(actor = %actor.audit_id(), issue_id = %issue_id, "đã thêm dòng phiếu xuất kho");
        Ok(detail.into())
    }

    /// Thêm nhiều dòng một lần (vd chọn nhiều nguyên liệu trong định mức).
    pub async fn add_lines(
        &self,
        _granted: Granted<StockIssueUpdate>,
        actor: &Actor,
        issue_id: Uuid,
        req: AddIssueLinesRequest,
    ) -> Result<StockIssueDetailResponse, AppError> {
        if req.lines.is_empty() {
            return Err(AppError::Validation(BULK_LINES_REQUIRED.into()));
        }
        if req.lines.len() > MAX_BULK_LINES {
            return Err(AppError::Validation(TOO_MANY_LINES.into()));
        }
        let lines = req
            .lines
            .into_iter()
            .map(new_line)
            .collect::<Result<Vec<_>, _>>()?;
        let count = lines.len();
        let detail = map_write(
            self.repo
                .add_lines(issue_id, lines, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(actor = %actor.audit_id(), issue_id = %issue_id, count, "đã thêm nhiều dòng phiếu xuất kho");
        Ok(detail.into())
    }

    pub async fn update_line(
        &self,
        _granted: Granted<StockIssueUpdate>,
        actor: &Actor,
        issue_id: Uuid,
        line_id: Uuid,
        req: UpdateIssueLineRequest,
    ) -> Result<StockIssueDetailResponse, AppError> {
        let patch = IssueLinePatch {
            uom_id: req.uom_id,
            qty: req.qty.map(qty).transpose()?,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo
                .update_line(issue_id, line_id, patch, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), issue_id = %issue_id, line_id = %line_id,
            "đã sửa dòng phiếu xuất kho"
        );
        Ok(detail.into())
    }

    pub async fn delete_line(
        &self,
        _granted: Granted<StockIssueUpdate>,
        actor: &Actor,
        issue_id: Uuid,
        line_id: Uuid,
    ) -> Result<(), AppError> {
        map_write(
            self.repo
                .delete_line(issue_id, line_id, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), issue_id = %issue_id, line_id = %line_id,
            "đã xoá dòng phiếu xuất kho"
        );
        Ok(())
    }

    /// Người cân nhập số cân thực tế cho dòng phiếu xuất sản xuất (phiếu nháp).
    pub async fn weigh_line(
        &self,
        _granted: Granted<StockIssueWeigh>,
        actor: &Actor,
        issue_id: Uuid,
        line_id: Uuid,
        req: WeighIssueLineRequest,
    ) -> Result<StockIssueDetailResponse, AppError> {
        let user = user_id(actor)?;
        let qty = check_decimal(req.qty, QTY_LIMIT, INVALID_QTY)?;
        let detail = map_write(
            self.repo
                .weigh_line(issue_id, line_id, user, qty, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), issue_id = %issue_id, line_id = %line_id, %qty,
            "đã nhập số cân dòng phiếu xuất kho"
        );
        Ok(detail.into())
    }

    /// Người xác nhận cân (khác người cân) xác nhận dòng đã cân (phiếu nháp).
    pub async fn verify_line(
        &self,
        _granted: Granted<StockIssueWeigh>,
        actor: &Actor,
        issue_id: Uuid,
        line_id: Uuid,
    ) -> Result<StockIssueDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo
                .verify_line(issue_id, line_id, user, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), issue_id = %issue_id, line_id = %line_id,
            "đã kiểm cân dòng phiếu xuất kho"
        );
        Ok(detail.into())
    }

    /// DRAFT → POSTED: trừ tồn.
    pub async fn post(
        &self,
        _granted: Granted<StockIssuePost>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<StockIssueDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(self.repo.post(id, user, &actor.audit_id()).await?, Op::Post)?;
        tracing::info!(
            actor = %actor.audit_id(), issue_id = %id, lines = detail.lines.len(),
            "đã ghi sổ phiếu xuất kho"
        );
        Ok(detail.into())
    }

    /// POSTED → CANCELLED: hàng về lại đúng lô + vị trí.
    pub async fn cancel(
        &self,
        _granted: Granted<StockIssuePost>,
        actor: &Actor,
        id: Uuid,
        req: CancelStockDocRequest,
    ) -> Result<StockIssueDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(CANCEL_REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), issue_id = %id, "đã huỷ phiếu xuất kho");
        Ok(detail.into())
    }

    /// Gợi ý (lô, vị trí) theo FEFO cho từng dòng; dòng sai trả `error`, không làm hỏng cả yêu
    /// cầu. Thiếu tồn không phải lỗi (`short_qty_base` > 0).
    pub async fn suggest(
        &self,
        _granted: Granted<StockView>,
        req: PickSuggestionRequest,
    ) -> Result<Vec<PickSuggestionResponse>, AppError> {
        if req.lines.is_empty() {
            return Err(AppError::Validation(SUGGESTION_LINES_REQUIRED.into()));
        }
        if req.lines.len() > MAX_SUGGESTION_LINES {
            return Err(AppError::Validation(TOO_MANY_SUGGESTION_LINES.into()));
        }
        let at = match req.issued_at {
            Some(at) => check_issued_at(at)?,
            None => Utc::now(),
        };
        let lines: Vec<NewIssueLine> = req
            .lines
            .into_iter()
            .map(new_line)
            .collect::<Result<_, _>>()?;
        let outcomes = self
            .repo
            .suggest(req.issue_type, req.production_order_id, at, &lines)
            .await?;
        Ok(outcomes
            .into_iter()
            .enumerate()
            .map(|(i, o)| match o {
                Ok(o) => PickSuggestionResponse::found(i + 1, o),
                Err(r) => PickSuggestionResponse::rejected(i + 1, rejection_reason(&r)),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::{
            stock::{LotStatus, StockShortfall},
            stock_issue::{StockIssueDetail, StockIssueRecord},
        },
        pagination::{PageRequest, Paged},
        repositories::{
            RepoError,
            stock_issue::{PickOutcome, StockIssueFilter},
        },
    };
    use serde_json::json;

    use super::*;

    #[derive(Default)]
    struct FakeIssues {
        created: Mutex<Vec<NewStockIssue>>,
        patches: Mutex<Vec<StockIssuePatch>>,
        suggested: Mutex<Vec<(IssueType, usize)>>,
        result: Option<IssueWrite<()>>,
    }

    impl FakeIssues {
        fn answer<T>(&self) -> IssueWrite<T> {
            match self.result.clone().unwrap_or(IssueWrite::NotFound) {
                IssueWrite::Done(()) => panic!("fake không dựng chi tiết phiếu"),
                IssueWrite::NotFound => IssueWrite::NotFound,
                IssueWrite::LineNotFound => IssueWrite::LineNotFound,
                IssueWrite::WrongStatus(s) => IssueWrite::WrongStatus(s),
                IssueWrite::LinesRejected(r) => IssueWrite::LinesRejected(r),
                IssueWrite::NoLines => IssueWrite::NoLines,
                IssueWrite::Shortfall(s) => IssueWrite::Shortfall(s),
                IssueWrite::BinsCounting(b) => IssueWrite::BinsCounting(b),
                IssueWrite::OrderNotFound => IssueWrite::OrderNotFound,
                IssueWrite::OrderNotOpen(s) => IssueWrite::OrderNotOpen(s),
            }
        }
    }

    impl StockIssueRepo for FakeIssues {
        async fn list(
            &self,
            _: &StockIssueFilter,
            _: PageRequest,
        ) -> Result<Paged<StockIssueRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<StockIssueDetail>, RepoError> {
            Ok(None)
        }
        async fn create(
            &self,
            issue: NewStockIssue,
            _: &str,
        ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
            self.created.lock().unwrap().push(issue);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            patch: StockIssuePatch,
            _: &str,
        ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<IssueWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn add_line(
            &self,
            _: Uuid,
            _: NewIssueLine,
            _: &str,
        ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn update_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: IssueLinePatch,
            _: &str,
        ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn delete_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<IssueWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn post(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn cancel(
            &self,
            _: Uuid,
            _: Uuid,
            _: String,
            _: &str,
        ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn add_lines(
            &self,
            _: Uuid,
            _: Vec<NewIssueLine>,
            _: &str,
        ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn weigh_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: Decimal,
            _: &str,
        ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn verify_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<IssueWrite<StockIssueDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn suggest(
            &self,
            issue_type: IssueType,
            _: Option<Uuid>,
            _: DateTime<Utc>,
            lines: &[NewIssueLine],
        ) -> Result<Vec<Result<PickOutcome, IssueLineRejection>>, RepoError> {
            self.suggested
                .lock()
                .unwrap()
                .push((issue_type, lines.len()));
            Ok(lines
                .iter()
                .map(|_| Err(IssueLineRejection::LotRequired))
                .collect())
        }
    }

    fn user() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
    }

    fn line(extra: serde_json::Value) -> serde_json::Value {
        let mut base = json!({"item_id": Uuid::now_v7(), "qty": "10"});
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        base
    }

    fn validation(err: AppError) -> String {
        match err {
            AppError::Validation(m) => m,
            other => panic!("cần 422, nhận {other:?}"),
        }
    }

    fn conflict(err: AppError) -> String {
        match err {
            AppError::Conflict(m) => m,
            other => panic!("cần 409, nhận {other:?}"),
        }
    }

    #[tokio::test]
    async fn create_checks_header_rules_and_normalizes() {
        let svc = StockIssueService::new(FakeIssues::default());
        let actor = user();
        let req = |body| serde_json::from_value::<CreateStockIssueRequest>(body).unwrap();
        for (body, message) in [
            (json!({"issue_type": "PRODUCTION"}), PRODUCTION_ORDER_RULE),
            (
                json!({"issue_type": "SALE", "production_order_id": Uuid::now_v7()}),
                PRODUCTION_ORDER_RULE,
            ),
            (
                json!({"issue_type": "RETURN_VENDOR", "counterparty": ""}),
                RETURN_TARGET_REQUIRED,
            ),
            (
                json!({"issue_type": "SALE", "issued_at": Utc::now() + Duration::hours(1)}),
                ISSUED_AT_IN_FUTURE,
            ),
            (
                json!({"issue_type": "SALE", "lines": [line(json!({"qty": "0.0001"}))]}),
                INVALID_QTY,
            ),
        ] {
            let err = svc
                .create(grant(), &actor, req(body.clone()))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message, "{body}");
        }
        assert!(svc.repo.created.lock().unwrap().is_empty());

        let order_id = Uuid::now_v7();
        let _ = svc
            .create(
                grant(),
                &actor,
                req(json!({
                    "issue_type": "PRODUCTION", "production_order_id": order_id, "reason": " ",
                    "lines": [line(json!({"qty": "2.50", "notes": " ghi chú "}))]
                })),
            )
            .await;
        let created = svc.repo.created.lock().unwrap();
        let issue = &created[0];
        assert_eq!(issue.production_order_id, Some(order_id));
        assert_eq!(issue.reason, None);
        assert_eq!(issue.lines[0].qty.to_string(), "2.5");
        assert_eq!(issue.lines[0].notes.as_deref(), Some("ghi chú"));
    }

    #[tokio::test]
    async fn results_map_to_vietnamese_messages() {
        let with = |result| {
            StockIssueService::new(FakeIssues {
                result: Some(result),
                ..Default::default()
            })
        };
        let actor = user();
        let id = Uuid::now_v7();
        let svc = with(IssueWrite::LinesRejected(vec![
            (
                1,
                IssueLineRejection::LotStatusNotAllowed(LotStatus::Quarantine),
            ),
            (
                2,
                IssueLineRejection::NotEnoughStock {
                    available: "12.500".parse().unwrap(),
                },
            ),
            (3, IssueLineRejection::LotExpired),
            (4, IssueLineRejection::NotVerified),
        ]));
        let m = validation(svc.post(grant(), &actor, id).await.unwrap_err());
        assert!(
            m.starts_with("Dòng 1: lô đang ở trạng thái chờ QC không xuất được"),
            "{m}"
        );
        assert!(
            m.contains("Dòng 2: không đủ tồn có thể xuất (còn 12.5 "),
            "{m}"
        );
        assert!(m.contains("Dòng 3: lô đã hết hạn tại ngày xuất"), "{m}");
        assert!(m.ends_with("Dòng 4: chưa có người xác nhận cân"), "{m}");
        let svc = with(IssueWrite::OrderNotOpen(
            domain::entities::production::ProductionOrderStatus::Completed,
        ));
        let m = conflict(svc.post(grant(), &actor, id).await.unwrap_err());
        assert!(
            m.starts_with("Lệnh sản xuất đang ở trạng thái đã hoàn thành"),
            "{m}"
        );

        let short = StockShortfall {
            item_code: "GLY".into(),
            lot_code: "L1".into(),
            bin_path: "K1/NL/A01".into(),
            needed_qty_base: "5".parse().unwrap(),
            available_qty_base: "3".parse().unwrap(),
        };
        let svc = with(IssueWrite::Shortfall(vec![short]));
        assert_eq!(
            conflict(svc.post(grant(), &actor, id).await.unwrap_err()),
            "Không đủ tồn để ghi sổ — GLY lô L1 tại K1/NL/A01: cần 5, còn 3"
        );
        let svc = with(IssueWrite::WrongStatus(StockDocStatus::Draft));
        let m = conflict(
            svc.cancel(
                grant(),
                &actor,
                id,
                CancelStockDocRequest {
                    reason: "nhầm".into(),
                },
            )
            .await
            .unwrap_err(),
        );
        assert!(m.ends_with("phiếu nháp hãy xoá"), "{m}");
    }

    #[tokio::test]
    async fn suggestions_limit_lines_and_report_each_line() {
        let svc = StockIssueService::new(FakeIssues::default());
        let req = |lines: Vec<serde_json::Value>| {
            serde_json::from_value::<PickSuggestionRequest>(
                json!({"issue_type": "SALE", "lines": lines}),
            )
            .unwrap()
        };
        assert_eq!(
            validation(svc.suggest(grant(), req(vec![])).await.unwrap_err()),
            SUGGESTION_LINES_REQUIRED
        );
        let many = (0..=MAX_SUGGESTION_LINES)
            .map(|_| line(json!({})))
            .collect();
        assert_eq!(
            validation(svc.suggest(grant(), req(many)).await.unwrap_err()),
            TOO_MANY_SUGGESTION_LINES
        );
        let out = svc
            .suggest(grant(), req(vec![line(json!({})), line(json!({}))]))
            .await
            .unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[1].line, 2);
        assert_eq!(
            out[0].error.as_deref(),
            Some("hàng quản lý theo lô, phải chọn lô")
        );
        assert_eq!(svc.repo.suggested.lock().unwrap()[0], (IssueType::Sale, 2));
    }
}
