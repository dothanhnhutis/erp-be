//! Phiếu tồn đầu kỳ: nháp → ghi sổ (tạo lô + tồn + giá vốn) → huỷ (đảo bút toán).

use domain::{
    entities::stock::{LotStatus, StockDocStatus},
    permissions::{
        StockOpeningCreate, StockOpeningDelete, StockOpeningPost, StockOpeningUpdate,
        StockOpeningView,
    },
    repositories::stock_opening::{
        NewOpeningLine, NewStockOpening, OpeningLinePatch, OpeningLineRejection, OpeningWrite,
        StockOpeningPatch, StockOpeningRepo,
    },
};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{
    CANCEL_REASON_REQUIRED, bins_counting_error, doc_status_label, shortfall_error, today_vn,
};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        purchasing::MAX_LINES_PER_REQUEST,
        stock::CancelStockDocRequest,
        stock_opening::{
            CreateStockOpeningRequest, OpeningLineRequest, StockOpeningDetailResponse,
            StockOpeningListQuery, StockOpeningResponse, UpdateOpeningLineRequest,
            UpdateStockOpeningRequest,
        },
    },
    errors::AppError,
    services::{
        master_data::{DecimalLimit, check_decimal, normalize_optional_text},
        purchasing::purchase_order::{INVALID_QTY, TOO_MANY_LINES},
        stock::receipt::{PACKAGE_SPLIT_FAILED, package_count},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const OPENING_NOT_FOUND: &str = "Không tìm thấy phiếu tồn đầu kỳ";
pub const OPENING_LINE_NOT_FOUND: &str = "Không tìm thấy dòng trong phiếu tồn đầu kỳ";
pub const USER_REQUIRED: &str =
    "Chỉ người dùng đăng nhập mới lập, ghi sổ hoặc huỷ phiếu tồn đầu kỳ";
pub const INVALID_UNIT_COST: &str =
    "Giá vốn phải từ 0 trở lên, tối đa 12 chữ số phần nguyên và 6 chữ số thập phân";
pub const INVALID_LOT_CODE: &str = "Mã lô chỉ gồm chữ cái không dấu, số và các ký tự . _ / - \
     (bắt đầu bằng chữ hoặc số, tối đa 50 ký tự)";
pub const LOT_CODE_RESERVED: &str =
    "Mã lô dạng LOTyymm-nnnn do hệ thống cấp; để trống để hệ thống tự cấp mã";
pub const RETEST_NOT_ALLOWED: &str = "Tồn đầu kỳ không khai được trạng thái chờ kiểm nghiệm lại; \
     hãy khai lô đã duyệt (kèm ngày kiểm lại) hoặc chờ QC";
pub const OPENING_DATE_IN_FUTURE: &str = "Ngày chốt tồn đầu kỳ không được sau hôm nay";
pub const NO_LINES: &str = "Phiếu chưa có dòng nào";
pub const ONLY_DRAFT_DELETABLE: &str = "Chỉ xoá được phiếu nháp; phiếu đã ghi sổ hãy huỷ";
pub const ONLY_DRAFT_LINES_EDITABLE: &str = "Chỉ sửa được dòng của phiếu nháp";

/// Mã lô: khớp CHECK `chk_lots_lot_code` / `chk_stock_opening_lines_lot_code`, `VARCHAR(50)`.
const LOT_CODE_MAX_CHARS: usize = 50;

/// Khớp cột: `qty NUMERIC(15, 3)`, `unit_cost_vnd NUMERIC(18, 6)`.
const QTY_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 3,
    int_digits: 12,
    allow_zero: false,
};
const UNIT_COST_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 6,
    int_digits: 12,
    allow_zero: true,
};

/// Thao tác đang làm — chọn thông báo khi trạng thái phiếu không cho phép.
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

fn rejection_reason(r: OpeningLineRejection) -> String {
    match r {
        OpeningLineRejection::ItemNotFound => "hàng hoá không tồn tại".into(),
        OpeningLineRejection::ItemInactive => "hàng hoá đang tắt".into(),
        OpeningLineRejection::ItemUntracked => "hàng hoá không quản lý tồn kho".into(),
        OpeningLineRejection::BinNotFound => "vị trí không tồn tại".into(),
        OpeningLineRejection::BinInactive => "vị trí, khu vực hoặc kho đang tắt".into(),
        OpeningLineRejection::BinZoneMismatch => {
            "khu vực của vị trí không dành cho loại hàng này".into()
        }
        OpeningLineRejection::BinTypeMismatch => "loại vị trí không hợp trạng thái QC của lô \
             (chờ QC → tạm trữ; đã duyệt → bảo quản hoặc tạm trữ; không đạt → hàng trả về / \
             loại bỏ)"
            .into(),
        OpeningLineRejection::BinCounting => "vị trí đang kiểm kê".into(),
        OpeningLineRejection::UomNotUsable => "đơn vị tính không dùng được cho hàng hoá này \
             (chỉ đơn vị chính, đơn vị cùng nhóm hoặc đơn vị đã khai báo quy đổi)"
            .into(),
        OpeningLineRejection::FactorTooPrecise => {
            "đơn vị quá nhỏ so với đơn vị chính (hệ số quy đổi quá 6 chữ số thập phân)".into()
        }
        OpeningLineRejection::VendorLotNotFound => {
            "lô NCC không tồn tại hoặc thuộc hàng hoá khác".into()
        }
        OpeningLineRejection::LotCodeTaken => "mã lô đã có trong hệ thống".into(),
        OpeningLineRejection::LotCodeOtherItem => "mã lô đã dùng cho hàng hoá khác".into(),
        OpeningLineRejection::PackageCountTooHigh => PACKAGE_SPLIT_FAILED.into(),
        OpeningLineRejection::LotMismatch(first) => format!(
            "cùng mã lô với dòng {first} nhưng khác giá vốn, trạng thái QC hoặc lô NCC \
             (các dòng cùng mã lô gộp thành một lô)"
        ),
    }
}

/// `"Dòng 1: …; Dòng 3: …"`.
fn lines_message(rejected: &[(i32, OpeningLineRejection)]) -> String {
    rejected
        .iter()
        .map(|(no, r)| format!("Dòng {no}: {}", rejection_reason(*r)))
        .collect::<Vec<_>>()
        .join("; ")
}

fn map_write<T>(written: OpeningWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        OpeningWrite::Done(value) => Ok(value),
        OpeningWrite::NotFound => Err(AppError::NotFound(OPENING_NOT_FOUND.into())),
        OpeningWrite::LineNotFound => Err(AppError::NotFound(OPENING_LINE_NOT_FOUND.into())),
        OpeningWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        OpeningWrite::LinesRejected(rejected) => {
            Err(AppError::Validation(lines_message(&rejected)))
        }
        OpeningWrite::NoLines => Err(AppError::Validation(NO_LINES.into())),
        OpeningWrite::Shortfall(short) => Err(shortfall_error("huỷ phiếu", &short)),
        OpeningWrite::BinsCounting(bins) => Err(bins_counting_error("huỷ phiếu", bins)),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

/// Mã lô dạng hệ thống cấp (`LOT2611-0001`): người dùng nhập trùng dạng này thì phiếu nhập sau
/// có thể được cấp đúng mã đó → chặn.
fn is_system_lot_code(code: &str) -> bool {
    let Some(rest) = code.strip_prefix("LOT") else {
        return false;
    };
    let (period, seq) = rest.split_at_checked(4).unwrap_or(("", ""));
    period.len() == 4
        && period.bytes().all(|b| b.is_ascii_digit())
        && seq
            .strip_prefix('-')
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

/// Trim + viết hoa; `""` → `None` (hệ thống cấp mã). Sai định dạng / trùng dạng mã hệ thống → 422.
pub fn normalize_lot_code(code: &str) -> Result<Option<String>, AppError> {
    let code = code.trim().to_ascii_uppercase();
    if code.is_empty() {
        return Ok(None);
    }
    let mut chars = code.chars();
    let valid = code.chars().count() <= LOT_CODE_MAX_CHARS
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'));
    if !valid {
        return Err(AppError::Validation(INVALID_LOT_CODE.into()));
    }
    if is_system_lot_code(&code) {
        return Err(AppError::Validation(LOT_CODE_RESERVED.into()));
    }
    Ok(Some(code))
}

pub const INVALID_MARKET_LOT_CODE: &str = "Số lô thị trường chỉ gồm chữ in hoa, số và . _ / - \
     (bắt đầu bằng chữ hoặc số), tối đa 50 ký tự";

/// Số lô thị trường: cùng dạng mã lô (in hoa), không cấm mẫu mã hệ thống. Trống → `None`.
pub fn normalize_market_lot_code(code: &str) -> Result<Option<String>, AppError> {
    let code = code.trim().to_ascii_uppercase();
    if code.is_empty() {
        return Ok(None);
    }
    let mut chars = code.chars();
    let valid = code.chars().count() <= LOT_CODE_MAX_CHARS
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'));
    if !valid {
        return Err(AppError::Validation(INVALID_MARKET_LOT_CODE.into()));
    }
    Ok(Some(code))
}

fn check_date(date: chrono::NaiveDate) -> Result<chrono::NaiveDate, AppError> {
    if date > today_vn() {
        return Err(AppError::Validation(OPENING_DATE_IN_FUTURE.into()));
    }
    Ok(date)
}

fn qty(value: Decimal) -> Result<Decimal, AppError> {
    check_decimal(value, QTY_LIMIT, INVALID_QTY)
}

fn unit_cost(value: Decimal) -> Result<Decimal, AppError> {
    check_decimal(value, UNIT_COST_LIMIT, INVALID_UNIT_COST)
}

fn lot_status(status: LotStatus) -> Result<LotStatus, AppError> {
    if status == LotStatus::Retest {
        return Err(AppError::Validation(RETEST_NOT_ALLOWED.into()));
    }
    Ok(status)
}

fn new_line(req: OpeningLineRequest) -> Result<NewOpeningLine, AppError> {
    Ok(NewOpeningLine {
        item_id: req.item_id,
        storage_bin_id: req.storage_bin_id,
        uom_id: req.uom_id,
        qty: qty(req.qty)?,
        lot_code: match req.lot_code.as_deref() {
            Some(code) => normalize_lot_code(code)?,
            None => None,
        },
        vendor_lot_id: req.vendor_lot_id,
        lot_status: lot_status(req.lot_status.unwrap_or(LotStatus::Released))?,
        unit_cost_vnd: unit_cost(req.unit_cost_vnd)?,
        package_count: req.package_count.map(package_count).transpose()?,
        notes: req.notes.as_deref().and_then(normalize_optional_text),
    })
}

pub struct StockOpeningService<R: StockOpeningRepo> {
    repo: R,
}

impl<R: StockOpeningRepo> StockOpeningService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<StockOpeningView>,
        query: StockOpeningListQuery,
    ) -> Result<Page<StockOpeningResponse>, AppError> {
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
        _granted: Granted<StockOpeningView>,
        id: Uuid,
    ) -> Result<StockOpeningDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(OPENING_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<StockOpeningCreate>,
        actor: &Actor,
        req: CreateStockOpeningRequest,
    ) -> Result<StockOpeningDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        if req.lines.len() > MAX_LINES_PER_REQUEST {
            return Err(AppError::Validation(TOO_MANY_LINES.into()));
        }
        let opening = NewStockOpening {
            opening_date: check_date(req.opening_date.unwrap_or_else(today_vn))?,
            notes: req.notes.as_deref().and_then(normalize_optional_text),
            created_by,
            lines: req
                .lines
                .into_iter()
                .map(new_line)
                .collect::<Result<_, _>>()?,
        };
        // Phiếu mới không có trạng thái cũ → không bao giờ `WrongStatus`.
        let detail = map_write(
            self.repo.create(opening, &actor.audit_id()).await?,
            Op::Update,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), opening_id = %detail.opening.id,
            opening_number = %detail.opening.opening_number, lines = detail.lines.len(),
            "đã tạo phiếu tồn đầu kỳ"
        );
        Ok(detail.into())
    }

    /// Chỉ phiếu nháp.
    pub async fn update(
        &self,
        _granted: Granted<StockOpeningUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateStockOpeningRequest,
    ) -> Result<StockOpeningDetailResponse, AppError> {
        let patch = StockOpeningPatch {
            opening_date: req.opening_date.map(check_date).transpose()?,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo.update(id, patch, &actor.audit_id()).await?,
            Op::Update,
        )?;
        tracing::info!(actor = %actor.audit_id(), opening_id = %id, "đã sửa phiếu tồn đầu kỳ");
        Ok(detail.into())
    }

    /// Chỉ phiếu nháp; xoá kèm các dòng.
    pub async fn delete(
        &self,
        _granted: Granted<StockOpeningDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), opening_id = %id, "đã xoá phiếu tồn đầu kỳ nháp");
        Ok(())
    }

    pub async fn add_line(
        &self,
        _granted: Granted<StockOpeningUpdate>,
        actor: &Actor,
        opening_id: Uuid,
        req: OpeningLineRequest,
    ) -> Result<StockOpeningDetailResponse, AppError> {
        let line = new_line(req)?;
        let detail = map_write(
            self.repo
                .add_line(opening_id, line, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), opening_id = %opening_id, "đã thêm dòng phiếu tồn đầu kỳ"
        );
        Ok(detail.into())
    }

    /// Không đổi được hàng của dòng; đổi đơn vị → lấy lại hệ số.
    pub async fn update_line(
        &self,
        _granted: Granted<StockOpeningUpdate>,
        actor: &Actor,
        opening_id: Uuid,
        line_id: Uuid,
        req: UpdateOpeningLineRequest,
    ) -> Result<StockOpeningDetailResponse, AppError> {
        let patch = OpeningLinePatch {
            storage_bin_id: req.storage_bin_id,
            uom_id: req.uom_id,
            qty: req.qty.map(qty).transpose()?,
            lot_code: req
                .lot_code
                .as_deref()
                .map(normalize_lot_code)
                .transpose()?,
            vendor_lot_id: req.vendor_lot_id,
            lot_status: req.lot_status.map(lot_status).transpose()?,
            unit_cost_vnd: req.unit_cost_vnd.map(unit_cost).transpose()?,
            package_count: req
                .package_count
                .map(|p| p.map(package_count).transpose())
                .transpose()?,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo
                .update_line(opening_id, line_id, patch, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), opening_id = %opening_id, line_id = %line_id,
            "đã sửa dòng phiếu tồn đầu kỳ"
        );
        Ok(detail.into())
    }

    pub async fn delete_line(
        &self,
        _granted: Granted<StockOpeningUpdate>,
        actor: &Actor,
        opening_id: Uuid,
        line_id: Uuid,
    ) -> Result<(), AppError> {
        map_write(
            self.repo
                .delete_line(opening_id, line_id, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), opening_id = %opening_id, line_id = %line_id,
            "đã xoá dòng phiếu tồn đầu kỳ"
        );
        Ok(())
    }

    /// DRAFT → POSTED: tạo lô, ghi tồn và giá vốn.
    pub async fn post(
        &self,
        _granted: Granted<StockOpeningPost>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<StockOpeningDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(self.repo.post(id, user, &actor.audit_id()).await?, Op::Post)?;
        tracing::info!(
            actor = %actor.audit_id(), opening_id = %id, lines = detail.lines.len(),
            "đã ghi sổ phiếu tồn đầu kỳ"
        );
        Ok(detail.into())
    }

    /// POSTED → CANCELLED: đảo bút toán (hàng phải còn nguyên ở các vị trí).
    pub async fn cancel(
        &self,
        _granted: Granted<StockOpeningPost>,
        actor: &Actor,
        id: Uuid,
        req: CancelStockDocRequest,
    ) -> Result<StockOpeningDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(CANCEL_REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), opening_id = %id, "đã huỷ phiếu tồn đầu kỳ");
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::{
            stock::StockShortfall,
            stock_opening::{StockOpeningDetail, StockOpeningRecord},
        },
        pagination::{PageRequest, Paged},
        repositories::{RepoError, stock_opening::StockOpeningFilter},
    };
    use serde_json::json;

    use super::*;

    /// Ghi lại dữ liệu nhận được; mọi thao tác trả `result` (mặc định `NotFound`).
    #[derive(Default)]
    struct FakeOpenings {
        created: Mutex<Vec<NewStockOpening>>,
        patches: Mutex<Vec<StockOpeningPatch>>,
        line_patches: Mutex<Vec<OpeningLinePatch>>,
        reasons: Mutex<Vec<String>>,
        result: Option<OpeningWrite<()>>,
    }

    impl FakeOpenings {
        fn answer<T>(&self) -> OpeningWrite<T> {
            match self.result.clone().unwrap_or(OpeningWrite::NotFound) {
                OpeningWrite::Done(()) => panic!("fake không dựng chi tiết phiếu"),
                OpeningWrite::NotFound => OpeningWrite::NotFound,
                OpeningWrite::LineNotFound => OpeningWrite::LineNotFound,
                OpeningWrite::WrongStatus(s) => OpeningWrite::WrongStatus(s),
                OpeningWrite::LinesRejected(r) => OpeningWrite::LinesRejected(r),
                OpeningWrite::NoLines => OpeningWrite::NoLines,
                OpeningWrite::Shortfall(s) => OpeningWrite::Shortfall(s),
                OpeningWrite::BinsCounting(b) => OpeningWrite::BinsCounting(b),
            }
        }
    }

    impl StockOpeningRepo for FakeOpenings {
        async fn list(
            &self,
            _: &StockOpeningFilter,
            _: PageRequest,
        ) -> Result<Paged<StockOpeningRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<StockOpeningDetail>, RepoError> {
            Ok(None)
        }
        async fn create(
            &self,
            opening: NewStockOpening,
            _: &str,
        ) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
            self.created.lock().unwrap().push(opening);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            patch: StockOpeningPatch,
            _: &str,
        ) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<OpeningWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn add_line(
            &self,
            _: Uuid,
            _: NewOpeningLine,
            _: &str,
        ) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn update_line(
            &self,
            _: Uuid,
            _: Uuid,
            patch: OpeningLinePatch,
            _: &str,
        ) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
            self.line_patches.lock().unwrap().push(patch);
            Ok(self.answer())
        }
        async fn delete_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<OpeningWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn post(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn cancel(
            &self,
            _: Uuid,
            _: Uuid,
            reason: String,
            _: &str,
        ) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
            self.reasons.lock().unwrap().push(reason);
            Ok(self.answer())
        }
    }

    fn user() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
    }

    fn line(extra: serde_json::Value) -> serde_json::Value {
        let mut base = json!({
            "item_id": Uuid::now_v7(), "storage_bin_id": Uuid::now_v7(),
            "uom_id": Uuid::now_v7(), "qty": "10", "unit_cost_vnd": "25000"
        });
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        base
    }

    fn create_req(body: serde_json::Value) -> CreateStockOpeningRequest {
        serde_json::from_value(body).unwrap()
    }

    fn validation(err: AppError) -> String {
        match err {
            AppError::Validation(m) => m,
            other => panic!("cần 422, nhận {other:?}"),
        }
    }

    #[test]
    fn lot_codes_are_normalized_and_system_codes_reserved() {
        assert_eq!(
            normalize_lot_code("  ab-01/2.x_y ").unwrap(),
            Some("AB-01/2.X_Y".into())
        );
        assert_eq!(normalize_lot_code("   ").unwrap(), None);
        for bad in ["-AB", "LÔ1", "A B", &"A".repeat(51)] {
            assert_eq!(
                validation(normalize_lot_code(bad).unwrap_err()),
                INVALID_LOT_CODE,
                "{bad}"
            );
        }
        for reserved in ["LOT2611-0001", "lot2701-12345"] {
            assert_eq!(
                validation(normalize_lot_code(reserved).unwrap_err()),
                LOT_CODE_RESERVED
            );
        }
        // Gần giống nhưng không phải dạng hệ thống → được dùng.
        for ok in [
            "LOT26-0001",
            "LOT2611-",
            "LOT2611-01A",
            "LOTX611-0001",
            "XLOT2611-0001",
        ] {
            assert!(normalize_lot_code(ok).unwrap().is_some(), "{ok}");
        }
    }

    #[tokio::test]
    async fn create_fills_defaults_and_checks_lines() {
        let svc = StockOpeningService::new(FakeOpenings::default());
        let actor = user();
        let err = svc
            .create(grant(), &Actor::System, create_req(json!({})))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Forbidden(m) if m == USER_REQUIRED));

        // Repo giả trả NotFound → 404, nhưng dữ liệu đã chuẩn hoá được ghi lại.
        let err = svc
            .create(
                grant(),
                &actor,
                create_req(json!({
                    "notes": "  ",
                    "lines": [line(json!({"lot_code": " l-01 ", "qty": "2.500"}))]
                })),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == OPENING_NOT_FOUND));
        {
            let created = svc.repo.created.lock().unwrap();
            let opening = &created[0];
            assert_eq!(opening.opening_date, today_vn());
            assert_eq!(opening.notes, None);
            assert_eq!(Some(opening.created_by), actor.user_id());
            let l = &opening.lines[0];
            assert_eq!(l.lot_code.as_deref(), Some("L-01"));
            assert_eq!(l.lot_status, LotStatus::Released);
            assert_eq!(l.qty.to_string(), "2.5");
        }

        let tomorrow = today_vn().succ_opt().unwrap();
        for (body, message) in [
            (json!({"opening_date": tomorrow}), OPENING_DATE_IN_FUTURE),
            (json!({"lines": [line(json!({"qty": 0}))]}), INVALID_QTY),
            (
                json!({"lines": [line(json!({"qty": "1.0001"}))]}),
                INVALID_QTY,
            ),
            (
                json!({"lines": [line(json!({"unit_cost_vnd": "-1"}))]}),
                INVALID_UNIT_COST,
            ),
            (
                json!({"lines": [line(json!({"unit_cost_vnd": "1.0000001"}))]}),
                INVALID_UNIT_COST,
            ),
            (
                json!({"lines": [line(json!({"lot_code": "LOT2611-0007"}))]}),
                LOT_CODE_RESERVED,
            ),
            (
                json!({"lines": [line(json!({"package_count": 1001}))]}),
                crate::services::stock::receipt::INVALID_PACKAGE_COUNT,
            ),
            (
                json!({"lines": [line(json!({"lot_status": "RETEST"}))]}),
                RETEST_NOT_ALLOWED,
            ),
        ] {
            let err = svc
                .create(grant(), &actor, create_req(body.clone()))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message, "{body}");
        }
        let many: Vec<_> = (0..=MAX_LINES_PER_REQUEST)
            .map(|_| line(json!({})))
            .collect();
        let err = svc
            .create(grant(), &actor, create_req(json!({"lines": many})))
            .await
            .unwrap_err();
        assert_eq!(validation(err), TOO_MANY_LINES);
        // Giá vốn 0 (hàng tặng / mẫu) vẫn hợp lệ.
        let _ = svc
            .create(
                grant(),
                &actor,
                create_req(json!({"lines": [line(json!({"unit_cost_vnd": 0}))]})),
            )
            .await;
        assert_eq!(svc.repo.created.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn patches_reject_empty_and_map_clearing_values() {
        let svc = StockOpeningService::new(FakeOpenings::default());
        let actor = user();
        let (id, line_id) = (Uuid::now_v7(), Uuid::now_v7());
        let err = svc
            .update(
                grant(),
                &actor,
                id,
                serde_json::from_value(json!({})).unwrap(),
            )
            .await
            .unwrap_err();
        assert_eq!(validation(err), NOTHING_TO_UPDATE);
        let err = svc
            .update_line(
                grant(),
                &actor,
                id,
                line_id,
                serde_json::from_value(json!({})).unwrap(),
            )
            .await
            .unwrap_err();
        assert_eq!(validation(err), NOTHING_TO_UPDATE);

        let _ = svc
            .update(
                grant(),
                &actor,
                id,
                serde_json::from_value(json!({"notes": ""})).unwrap(),
            )
            .await;
        let _ = svc
            .update_line(
                grant(),
                &actor,
                id,
                line_id,
                serde_json::from_value(
                    json!({"lot_code": "", "vendor_lot_id": null, "lot_status": "QUARANTINE"}),
                )
                .unwrap(),
            )
            .await;
        assert_eq!(svc.repo.patches.lock().unwrap()[0].notes, Some(None));
        {
            let patches = svc.repo.line_patches.lock().unwrap();
            assert_eq!(patches[0].lot_code, Some(None));
            assert_eq!(patches[0].vendor_lot_id, Some(None));
            assert_eq!(patches[0].lot_status, Some(LotStatus::Quarantine));
        }
        let err = svc
            .update_line(
                grant(),
                &actor,
                id,
                line_id,
                serde_json::from_value(json!({"lot_status": "RETEST"})).unwrap(),
            )
            .await
            .unwrap_err();
        assert_eq!(validation(err), RETEST_NOT_ALLOWED);
        assert_eq!(svc.repo.line_patches.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn results_map_to_vietnamese_messages_and_http_codes() {
        let with = |result| {
            StockOpeningService::new(FakeOpenings {
                result: Some(result),
                ..Default::default()
            })
        };
        let actor = user();
        let id = Uuid::now_v7();

        let svc = with(OpeningWrite::WrongStatus(StockDocStatus::Posted));
        let err = svc.delete(grant(), &actor, id).await.unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m == ONLY_DRAFT_DELETABLE));
        let err = svc.post(grant(), &actor, id).await.unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m) if m.contains("đã ghi sổ")),
            "{err:?}"
        );
        let svc = with(OpeningWrite::WrongStatus(StockDocStatus::Draft));
        let cancel = || CancelStockDocRequest {
            reason: " nhập sai giá ".into(),
        };
        let err = svc.cancel(grant(), &actor, id, cancel()).await.unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m) if m.contains("phiếu nháp hãy xoá")),
            "{err:?}"
        );
        assert_eq!(svc.repo.reasons.lock().unwrap()[0], "nhập sai giá");

        let svc = with(OpeningWrite::LinesRejected(vec![
            (2, OpeningLineRejection::BinTypeMismatch),
            (5, OpeningLineRejection::LotMismatch(2)),
        ]));
        let m = validation(svc.post(grant(), &actor, id).await.unwrap_err());
        assert!(
            m.starts_with("Dòng 2: loại vị trí không hợp trạng thái QC"),
            "{m}"
        );
        assert!(m.contains("; Dòng 5: cùng mã lô với dòng 2"), "{m}");

        let svc = with(OpeningWrite::Shortfall(vec![StockShortfall {
            item_code: "GLY".into(),
            lot_code: "L1".into(),
            bin_path: "K1/NL/A01".into(),
            needed_qty_base: "100".parse().unwrap(),
            available_qty_base: "80".parse().unwrap(),
        }]));
        let err = svc.cancel(grant(), &actor, id, cancel()).await.unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m)
                if m.ends_with("GLY lô L1 tại K1/NL/A01: cần 100, còn 80")),
            "{err:?}"
        );
        let svc = with(OpeningWrite::NoLines);
        assert_eq!(
            validation(svc.post(grant(), &actor, id).await.unwrap_err()),
            NO_LINES
        );
    }

    #[tokio::test]
    async fn cancel_needs_reason_and_user() {
        let svc = StockOpeningService::new(FakeOpenings::default());
        let blank = || CancelStockDocRequest {
            reason: "   ".into(),
        };
        let err = svc
            .cancel(grant(), &user(), Uuid::now_v7(), blank())
            .await
            .unwrap_err();
        assert_eq!(validation(err), CANCEL_REASON_REQUIRED);
        let err = svc
            .post(grant(), &Actor::System, Uuid::now_v7())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Forbidden(_)));
        assert!(svc.repo.reasons.lock().unwrap().is_empty());
    }
}
