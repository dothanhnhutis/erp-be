use chrono::{DateTime, Duration, Utc};
use domain::{
    entities::{
        package::MAX_PACKAGES_PER_LINE, production::ProductionOrderStatus, warehouse::BinType,
    },
    permissions::{
        ProductionOrderComplete, ProductionOrderCreate, ProductionOrderDelete,
        ProductionOrderRelease, ProductionOrderUpdate, ProductionOrderView,
    },
    repositories::production::{
        CompletionInput, MaterialUsage, NewProductionOrder, NewProductionReturn, NewReturnLine,
        OrderProblem, OrderWrite, ProductionOrderPatch, ProductionOrderRepo, ReservationProblem,
        ReservationRequest, ReturnLineProblem,
    },
};
use uuid::Uuid;

use super::{BASE_QTY_LIMIT, BASE_QTY_OR_ZERO, QTY_LIMIT, bom_status_label};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        production::{
            CompleteProductionOrderRequest, CompletionDefaultsQuery, CompletionDefaultsResponse,
            CreateProductionOrderRequest, MaterialShortageResponse, ProductionOrderDetailResponse,
            ProductionOrderListQuery, ProductionOrderResponse, ProductionReturnRequest,
            ReasonRequest, ReserveRequest, ReserveResponse, UpdateProductionOrderRequest,
        },
        purchasing::MAX_LINES_PER_REQUEST,
    },
    errors::{AppError, BATCH_NO_TAKEN},
    services::{
        master_data::{check_decimal, normalize_optional_text},
        stock::{
            CANCEL_REASON_REQUIRED, DATE_RANGE_INVALID, bins_counting_error, doc_status_label,
            lot::lot_status_label,
            not_enough_stock_error,
            opening::{normalize_lot_code, normalize_market_lot_code},
            shortfall_error, today_vn,
        },
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const ORDER_NOT_FOUND: &str = "Không tìm thấy lệnh sản xuất";
pub const RESERVATION_NOT_FOUND: &str = "Không tìm thấy dòng đang giữ hàng của lệnh";
pub const RETURN_NOT_FOUND: &str = "Không tìm thấy phiếu trả vật tư của lệnh";
pub const USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới lập, phát, hoàn thành hoặc huỷ \
     lệnh sản xuất";
pub const BOM_OR_ITEM: &str = "Chọn đúng một trong công thức (bom_id) hoặc hàng (item_id)";
pub const INVALID_PLANNED_QTY: &str =
    "Lượng sản xuất phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 3 chữ số thập phân";
pub const INVALID_PRODUCED_QTY: &str =
    "Lượng nhập kho phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 3 chữ số thập phân";
pub const INVALID_RESERVATION_QTY: &str =
    "Lượng giữ phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 6 chữ số thập phân";
pub const INVALID_RETURN_QTY: &str =
    "Lượng trả phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 3 chữ số thập phân";
pub const INVALID_USAGE_QTY: &str =
    "Lượng dùng / hỏng phải từ 0 trở lên, tối đa 12 chữ số phần nguyên và 6 chữ số thập phân";
pub const INVALID_PACKAGE_COUNT: &str = "Số thùng phải từ 1 đến 1000";
pub const TOO_MANY_RESERVATIONS: &str = "Tối đa 500 dòng giữ hàng mỗi lần";
pub const RETURN_LINES_REQUIRED: &str = "Phiếu trả phải có ít nhất một dòng (tối đa 500)";
pub const TOO_MANY_USAGES: &str = "Tối đa 500 dòng khai lượng dùng";
pub const TIME_IN_FUTURE: &str = "Thời điểm không được sau hiện tại";
pub const MFG_DATE_IN_FUTURE: &str = "NSX không được sau hôm nay";

const CLOCK_SKEW_MINUTES: i64 = 5;

pub(crate) fn status_label(s: ProductionOrderStatus) -> &'static str {
    match s {
        ProductionOrderStatus::Draft => "nháp",
        ProductionOrderStatus::Released => "đã phát",
        ProductionOrderStatus::InProgress => "đang sản xuất",
        ProductionOrderStatus::Completed => "đã hoàn thành",
        ProductionOrderStatus::Cancelled => "đã huỷ",
    }
}

#[derive(Debug, Clone, Copy)]
enum Op {
    Edit,
    Delete,
    Release,
    Reserve,
    Return,
    Complete,
    Cancel,
    Abort,
}

fn wrong_status(op: Op, s: ProductionOrderStatus) -> AppError {
    let label = status_label(s);
    AppError::Conflict(match op {
        Op::Edit => format!("Chỉ sửa được lệnh nháp (lệnh đang ở trạng thái {label})"),
        Op::Delete => {
            format!("Chỉ xoá được lệnh nháp (lệnh đang ở trạng thái {label}); lệnh đã phát hãy huỷ")
        }
        Op::Release => format!("Chỉ phát được lệnh nháp (lệnh đang ở trạng thái {label})"),
        Op::Reserve | Op::Return => format!(
            "Chỉ lệnh đã phát / đang sản xuất mới giữ hàng, trả vật tư được (lệnh đang ở trạng \
             thái {label})"
        ),
        Op::Complete => {
            format!("Chỉ hoàn thành được lệnh đang sản xuất (lệnh đang ở trạng thái {label})")
        }
        Op::Cancel | Op::Abort => format!(
            "Chỉ huỷ được lệnh đã phát / đang sản xuất (lệnh đang ở trạng thái {label}); lệnh \
             nháp hãy xoá"
        ),
    })
}

fn reservation_message(p: &ReservationProblem) -> String {
    use ReservationProblem::*;
    match p {
        LotNotFound => "lô không tồn tại".into(),
        NotAMaterial => "hàng của lô không có trong định mức (có quản lý tồn) của lệnh".into(),
        LotStatus(s) => format!(
            "lô đang ở trạng thái {}, chỉ giữ được lô đã duyệt",
            lot_status_label(*s)
        ),
        LotExpired => "lô hết hạn trước khi kết thúc kế hoạch".into(),
        LotRetestDue => "lô đã tới ngày kiểm lại, chờ QC kiểm nghiệm lại".into(),
        BinNotFound => "vị trí không tồn tại".into(),
        BinTypeNotAllowed => "chỉ giữ được hàng ở vị trí bảo quản đang dùng".into(),
        BinCounting => "vị trí đang kiểm kê".into(),
        NotEnoughStock { available } => {
            format!("không đủ tồn chưa ai giữ tại vị trí (còn {available})")
        }
        ExceedsRequirement { remaining } => {
            format!("vượt lượng còn cần giữ của hàng (còn {remaining})")
        }
    }
}

fn return_message(p: &ReturnLineProblem) -> String {
    use ReturnLineProblem::*;
    match p {
        MaterialNotFound => "dòng định mức không thuộc lệnh hoặc khác hàng của lô".into(),
        MaterialRequired => "lệnh có nhiều (hoặc không có) dòng định mức của hàng này; chọn \
             dòng định mức"
            .into(),
        LotNotFound => "lô không tồn tại".into(),
        ExceedsIssued { available } => format!(
            "trả quá lượng đã xuất của lô cho dòng định mức (còn {available} theo đơn vị chính)"
        ),
        BinNotFound => "vị trí nhận không tồn tại".into(),
        BinNotUsable => "vị trí nhận đang tắt".into(),
        BinCounting => "vị trí nhận đang kiểm kê".into(),
        BinTypeNotAllowed => "vị trí nhận không đúng trạng thái QC của lô (đã duyệt → bảo \
             quản, chờ QC → tạm trữ, không đạt → hàng trả về / loại bỏ)"
            .into(),
        ZoneMismatch => "khu vực của vị trí nhận không đúng loại hàng".into(),
        UomNotUsable => "đơn vị tính không dùng được cho hàng này".into(),
        FactorTooPrecise => "đơn vị quá nhỏ (hệ số quy đổi quá 6 chữ số thập phân)".into(),
        BeforeIssued => "thời điểm trả trước lúc xuất lô cho lệnh".into(),
    }
}

fn problem_message(p: &OrderProblem) -> String {
    use OrderProblem::*;
    match p {
        BomNotFound => "công thức không tồn tại".into(),
        NoActiveBom => "hàng chưa có công thức đang dùng có hiệu lực tại ngày bắt đầu".into(),
        BomNotActive(s) => format!(
            "công thức đang ở trạng thái {}, chỉ dùng được công thức đã duyệt",
            bom_status_label(*s)
        ),
        BomNotEffective => "ngày bắt đầu kế hoạch nằm ngoài hiệu lực của công thức".into(),
        ItemNotFound => "hàng không tồn tại".into(),
        BomItemMismatch => "công thức không phải của hàng này".into(),
        ItemInactive => "hàng đang tắt".into(),
        UomNotUsable => "đơn vị tính không dùng được cho hàng này".into(),
        FactorTooPrecise => {
            "đơn vị quá nhỏ so với đơn vị chính (hệ số quy đổi quá 6 chữ số thập phân)".into()
        }
        BatchNoTaken => BATCH_NO_TAKEN.to_lowercase(),
        Reservation { index, problem } => {
            format!("dòng giữ {index}: {}", reservation_message(problem))
        }
        ReturnLine { line, problem } => format!("dòng trả {line}: {}", return_message(problem)),
        NoReturnLines => RETURN_LINES_REQUIRED.to_lowercase(),
        BinNotFound => "vị trí nhập không tồn tại".into(),
        BinNotUsable => "vị trí nhập đang tắt".into(),
        BinCounting => "vị trí nhập đang kiểm kê".into(),
        BinTypeNotAllowed(t) => match t {
            BinType::Temporary => {
                "hàng cần QC: lô ra phải nhập vào vị trí tạm trữ (chờ kiểm nghiệm)".into()
            }
            _ => "hàng không cần QC: lô ra phải nhập vào vị trí bảo quản".into(),
        },
        ZoneMismatch => "khu vực của vị trí nhập không đúng loại hàng".into(),
        DraftIssues(numbers) => format!(
            "còn phiếu xuất nháp của lệnh: {} (ghi sổ hoặc xoá trước)",
            numbers.join(", ")
        ),
        NothingIssued => "lệnh chưa xuất nguyên vật liệu nào".into(),
        MaterialNotFound(id) => format!("dòng định mức {id} không thuộc lệnh"),
        UsageRequired { line_no } => format!(
            "dòng định mức {line_no}: bao bì phải khai lượng dùng và lượng hỏng (đối chiếu bao bì)"
        ),
        VarianceNotesRequired { line_no, variance } => format!(
            "dòng định mức {line_no}: lệch {variance} (xuất − trả − dùng − hỏng) phải ghi chú"
        ),
        MfgDateAfterCompletion => "NSX không được sau ngày nhập kho".into(),
        ExpiryNotAfterMfg(d) => format!(
            "hạn dùng ({}) phải sau NSX (nếu là hạn tính ra: lô bán thành phẩm đã dùng hết hạn)",
            d.format("%d/%m/%Y")
        ),
        ExpiryAfterBulk(d) => format!(
            "hạn dùng không được sau hạn dùng sớm nhất của lô bán thành phẩm đã dùng ({})",
            d.format("%d/%m/%Y")
        ),
        CompletedBeforeLastIssue => {
            "thời điểm nhập kho trước lần xuất nguyên vật liệu cuối của lệnh".into()
        }
        MaterialsNotReturned(items) => format!(
            "còn nguyên vật liệu đã xuất chưa trả: {} (trả về kho hoặc huỷ phiếu xuất trước)",
            items
                .iter()
                .map(|(code, qty)| format!("{code} {qty}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        ReservationWeighed => "phần này giữ cho nguyên liệu đã cân; muốn nhả thì bỏ lần cân \
             hoặc huỷ phiếu xuất"
            .into(),
        AbortLinesChanged => "danh sách nguyên liệu đã cân vừa thay đổi, hãy mở lại để xem số \
             mới nhất"
            .into(),
        AbortReturnTooMuch { line, available } => {
            format!("dòng {line}: chỉ còn trả được tối đa {available}")
        }
        InvalidPackageCount => "số thùng không hợp lệ (mỗi thùng phải có lượng > 0)".into(),
    }
}

fn is_conflict(p: &OrderProblem) -> bool {
    matches!(
        p,
        OrderProblem::DraftIssues(_)
            | OrderProblem::NothingIssued
            | OrderProblem::MaterialsNotReturned(_)
            | OrderProblem::BatchNoTaken
            | OrderProblem::BomNotActive(_)
            | OrderProblem::BinCounting
            | OrderProblem::ReservationWeighed
            | OrderProblem::AbortLinesChanged
    )
}

fn map_write<T>(written: OrderWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        OrderWrite::Done(v) => Ok(v),
        OrderWrite::NotFound => Err(AppError::NotFound(ORDER_NOT_FOUND.into())),
        OrderWrite::WrongStatus(s) => Err(wrong_status(op, s)),
        OrderWrite::Rejected(problems) => {
            let message = problems
                .iter()
                .map(problem_message)
                .collect::<Vec<_>>()
                .join("; ");
            Err(if problems.iter().any(is_conflict) {
                AppError::Conflict(message)
            } else {
                AppError::Validation(message)
            })
        }
        OrderWrite::Shortfall(short) => Err(match op {
            Op::Return => not_enough_stock_error(&short),
            Op::Abort => shortfall_error("huỷ mẻ", &short),
            _ => shortfall_error("huỷ phiếu trả", &short),
        }),
        OrderWrite::BinsCounting(bins) => Err(bins_counting_error(
            match op {
                Op::Abort => "huỷ mẻ",
                _ => "huỷ phiếu trả",
            },
            bins,
        )),
        OrderWrite::ReservationNotFound => Err(AppError::NotFound(RESERVATION_NOT_FOUND.into())),
        OrderWrite::ReturnNotFound => Err(AppError::NotFound(RETURN_NOT_FOUND.into())),
        OrderWrite::ReturnWrongStatus(s) => Err(AppError::Conflict(format!(
            "Chỉ huỷ được phiếu trả đã ghi sổ (phiếu đang ở trạng thái {})",
            doc_status_label(s)
        ))),
    }
}

pub(crate) fn abort_result<T>(written: OrderWrite<T>) -> Result<T, AppError> {
    map_write(written, Op::Abort)
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

fn not_future(at: DateTime<Utc>) -> Result<DateTime<Utc>, AppError> {
    if at > Utc::now() + Duration::minutes(CLOCK_SKEW_MINUTES) {
        return Err(AppError::Validation(TIME_IN_FUTURE.into()));
    }
    Ok(at)
}

fn reservations(req: ReserveRequest) -> Result<Vec<ReservationRequest>, AppError> {
    if req.reservations.len() > MAX_LINES_PER_REQUEST {
        return Err(AppError::Validation(TOO_MANY_RESERVATIONS.into()));
    }
    req.reservations
        .into_iter()
        .map(|r| {
            Ok(ReservationRequest {
                lot_id: r.lot_id,
                storage_bin_id: r.storage_bin_id,
                qty_base: check_decimal(r.qty_base, BASE_QTY_LIMIT, INVALID_RESERVATION_QTY)?,
            })
        })
        .collect()
}

pub(crate) fn reason(raw: &str) -> Result<String, AppError> {
    normalize_optional_text(raw)
        .filter(|r| r.chars().count() <= 500)
        .ok_or_else(|| AppError::Validation(CANCEL_REASON_REQUIRED.into()))
}

fn batch_no(raw: Option<&str>) -> Result<Option<String>, AppError> {
    raw.map(normalize_lot_code).transpose().map(Option::flatten)
}

fn market_lot_code(raw: Option<&str>) -> Result<Option<String>, AppError> {
    raw.map(normalize_market_lot_code)
        .transpose()
        .map(Option::flatten)
}

pub struct ProductionOrderService<R: ProductionOrderRepo> {
    repo: R,
}

impl<R: ProductionOrderRepo> ProductionOrderService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<ProductionOrderView>,
        query: ProductionOrderListQuery,
    ) -> Result<Page<ProductionOrderResponse>, AppError> {
        crate::services::stock::check_date_range(query.planned_from, query.planned_to)?;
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
        _granted: Granted<ProductionOrderView>,
        id: Uuid,
    ) -> Result<ProductionOrderDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(ORDER_NOT_FOUND.into()))
    }

    pub async fn materials(
        &self,
        _granted: Granted<ProductionOrderView>,
        id: Uuid,
    ) -> Result<Vec<MaterialShortageResponse>, AppError> {
        Ok(self
            .repo
            .materials_status(id)
            .await?
            .ok_or_else(|| AppError::NotFound(ORDER_NOT_FOUND.into()))?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub async fn create(
        &self,
        _granted: Granted<ProductionOrderCreate>,
        actor: &Actor,
        req: CreateProductionOrderRequest,
    ) -> Result<ProductionOrderDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        if req.bom_id.is_some() == req.item_id.is_some() {
            return Err(AppError::Validation(BOM_OR_ITEM.into()));
        }
        if req.planned_end < req.planned_start {
            return Err(AppError::Validation(DATE_RANGE_INVALID.into()));
        }
        let order = NewProductionOrder {
            bom_id: req.bom_id,
            item_id: req.item_id,
            batch_no: batch_no(req.batch_no.as_deref())?,
            market_lot_code: market_lot_code(req.market_lot_code.as_deref())?,
            planned_qty: check_decimal(req.planned_qty, QTY_LIMIT, INVALID_PLANNED_QTY)?,
            uom_id: req.uom_id,
            planned_start: req.planned_start,
            planned_end: req.planned_end,
            notes: req.notes.as_deref().and_then(normalize_optional_text),
            created_by,
        };
        let detail = map_write(self.repo.create(order, &actor.audit_id()).await?, Op::Edit)?;
        tracing::info!(
            actor = %actor.audit_id(), order_id = %detail.order.id,
            order_number = %detail.order.order_number, "đã tạo lệnh sản xuất"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<ProductionOrderUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateProductionOrderRequest,
    ) -> Result<ProductionOrderDetailResponse, AppError> {
        if let (Some(start), Some(end)) = (req.planned_start, req.planned_end)
            && end < start
        {
            return Err(AppError::Validation(DATE_RANGE_INVALID.into()));
        }
        let patch = ProductionOrderPatch {
            bom_id: req.bom_id,
            batch_no: batch_no(req.batch_no.as_deref())?,
            market_lot_code: req
                .market_lot_code
                .as_deref()
                .map(normalize_market_lot_code)
                .transpose()?,
            planned_qty: req
                .planned_qty
                .map(|q| check_decimal(q, QTY_LIMIT, INVALID_PLANNED_QTY))
                .transpose()?,
            uom_id: req.uom_id,
            planned_start: req.planned_start,
            planned_end: req.planned_end,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo.update(id, patch, &actor.audit_id()).await?,
            Op::Edit,
        )?;
        tracing::info!(actor = %actor.audit_id(), order_id = %id, "đã sửa lệnh sản xuất");
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<ProductionOrderDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), order_id = %id, "đã xoá lệnh sản xuất nháp");
        Ok(())
    }

    pub async fn release(
        &self,
        _granted: Granted<ProductionOrderRelease>,
        actor: &Actor,
        id: Uuid,
        req: ReserveRequest,
    ) -> Result<ReserveResponse, AppError> {
        let user = user_id(actor)?;
        let requests = reservations(req)?;
        let outcome = map_write(
            self.repo
                .release(id, user, requests, &actor.audit_id())
                .await?,
            Op::Release,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), order_id = %id, shortages = outcome.shortages.len(),
            "đã phát lệnh sản xuất"
        );
        Ok(outcome.into())
    }

    pub async fn reserve(
        &self,
        _granted: Granted<ProductionOrderRelease>,
        actor: &Actor,
        id: Uuid,
        req: ReserveRequest,
    ) -> Result<ReserveResponse, AppError> {
        let user = user_id(actor)?;
        let requests = reservations(req)?;
        let outcome = map_write(
            self.repo
                .reserve(id, user, requests, &actor.audit_id())
                .await?,
            Op::Reserve,
        )?;
        tracing::info!(actor = %actor.audit_id(), order_id = %id, "đã giữ thêm hàng cho lệnh");
        Ok(outcome.into())
    }

    pub async fn unreserve(
        &self,
        _granted: Granted<ProductionOrderRelease>,
        actor: &Actor,
        id: Uuid,
        reservation_id: Uuid,
    ) -> Result<ProductionOrderDetailResponse, AppError> {
        let detail = map_write(
            self.repo
                .unreserve(id, reservation_id, &actor.audit_id())
                .await?,
            Op::Reserve,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), order_id = %id, reservation_id = %reservation_id,
            "đã nhả hàng giữ cho lệnh"
        );
        Ok(detail.into())
    }

    pub async fn create_return(
        &self,
        _granted: Granted<ProductionOrderUpdate>,
        actor: &Actor,
        id: Uuid,
        req: ProductionReturnRequest,
    ) -> Result<ProductionOrderDetailResponse, AppError> {
        let user = user_id(actor)?;
        if req.lines.is_empty() || req.lines.len() > MAX_LINES_PER_REQUEST {
            return Err(AppError::Validation(RETURN_LINES_REQUIRED.into()));
        }
        let ret = NewProductionReturn {
            returned_at: req.returned_at.map(not_future).transpose()?,
            notes: req.notes.as_deref().and_then(normalize_optional_text),
            lines: req
                .lines
                .into_iter()
                .map(|l| {
                    Ok(NewReturnLine {
                        material_id: l.material_id,
                        lot_id: l.lot_id,
                        storage_bin_id: l.storage_bin_id,
                        uom_id: l.uom_id,
                        qty: check_decimal(l.qty, QTY_LIMIT, INVALID_RETURN_QTY)?,
                        notes: l.notes.as_deref().and_then(normalize_optional_text),
                    })
                })
                .collect::<Result<_, AppError>>()?,
            user_id: user,
        };
        let detail = map_write(
            self.repo.create_return(id, ret, &actor.audit_id()).await?,
            Op::Return,
        )?;
        tracing::info!(actor = %actor.audit_id(), order_id = %id, "đã trả vật tư thừa về kho");
        Ok(detail.into())
    }

    pub async fn cancel_return(
        &self,
        _granted: Granted<ProductionOrderUpdate>,
        actor: &Actor,
        id: Uuid,
        return_id: Uuid,
        req: ReasonRequest,
    ) -> Result<ProductionOrderDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = reason(&req.reason)?;
        let detail = map_write(
            self.repo
                .cancel_return(id, return_id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), order_id = %id, return_id = %return_id,
            "đã huỷ phiếu trả vật tư"
        );
        Ok(detail.into())
    }

    pub async fn completion_defaults(
        &self,
        _granted: Granted<ProductionOrderComplete>,
        id: Uuid,
        query: CompletionDefaultsQuery,
    ) -> Result<CompletionDefaultsResponse, AppError> {
        self.repo
            .completion_defaults(id, query.mfg_date)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(ORDER_NOT_FOUND.into()))
    }

    pub async fn complete(
        &self,
        _granted: Granted<ProductionOrderComplete>,
        actor: &Actor,
        id: Uuid,
        req: CompleteProductionOrderRequest,
    ) -> Result<ProductionOrderDetailResponse, AppError> {
        let user = user_id(actor)?;
        if req
            .package_count
            .is_some_and(|n| !(1..=MAX_PACKAGES_PER_LINE).contains(&n))
        {
            return Err(AppError::Validation(INVALID_PACKAGE_COUNT.into()));
        }
        if req.materials.len() > MAX_LINES_PER_REQUEST {
            return Err(AppError::Validation(TOO_MANY_USAGES.into()));
        }
        if req.mfg_date.is_some_and(|d| d > today_vn()) {
            return Err(AppError::Validation(MFG_DATE_IN_FUTURE.into()));
        }
        let usage_qty = |q: Option<rust_decimal::Decimal>| {
            q.map(|q| check_decimal(q, BASE_QTY_OR_ZERO, INVALID_USAGE_QTY))
                .transpose()
        };
        let input = CompletionInput {
            produced_qty: check_decimal(req.produced_qty, QTY_LIMIT, INVALID_PRODUCED_QTY)?,
            uom_id: req.uom_id,
            storage_bin_id: req.storage_bin_id,
            completed_at: req.completed_at.map(not_future).transpose()?,
            mfg_date: req.mfg_date,
            expiry_date: req.expiry_date,
            market_lot_code: market_lot_code(req.market_lot_code.as_deref())?,
            package_count: req.package_count,
            materials: req
                .materials
                .into_iter()
                .map(|m| {
                    Ok(MaterialUsage {
                        material_id: m.material_id,
                        used_qty_base: usage_qty(m.used_qty_base)?,
                        damaged_qty_base: usage_qty(m.damaged_qty_base)?,
                        notes: m.notes.as_deref().and_then(normalize_optional_text),
                    })
                })
                .collect::<Result<_, AppError>>()?,
            notes: req.notes.as_deref().and_then(normalize_optional_text),
            user_id: user,
        };
        let detail = map_write(
            self.repo.complete(id, input, &actor.audit_id()).await?,
            Op::Complete,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), order_id = %id,
            produced = ?detail.order.produced_qty_base, "đã hoàn thành lệnh sản xuất"
        );
        Ok(detail.into())
    }

    pub async fn cancel(
        &self,
        _granted: Granted<ProductionOrderRelease>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<ProductionOrderDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = reason(&req.reason)?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), order_id = %id, "đã huỷ lệnh sản xuất");
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::{
            production::{MaterialShortage, ProductionOrderDetail, ProductionOrderRecord},
            stock::LotStatus,
        },
        pagination::{PageRequest, Paged},
        repositories::{
            RepoError,
            production::{ProductionOrderFilter, ReserveOutcome},
        },
    };
    use rust_decimal::Decimal;
    use serde_json::json;

    use super::*;

    #[derive(Default)]
    struct FakeOrders {
        created: Mutex<Vec<NewProductionOrder>>,
        completed: Mutex<Vec<CompletionInput>>,
        result: Option<OrderWrite<()>>,
    }

    impl FakeOrders {
        fn answer<T>(&self) -> OrderWrite<T> {
            match self.result.clone().unwrap_or(OrderWrite::NotFound) {
                OrderWrite::Done(()) => panic!("fake không dựng chi tiết lệnh"),
                OrderWrite::NotFound => OrderWrite::NotFound,
                OrderWrite::WrongStatus(s) => OrderWrite::WrongStatus(s),
                OrderWrite::Rejected(p) => OrderWrite::Rejected(p),
                OrderWrite::Shortfall(s) => OrderWrite::Shortfall(s),
                OrderWrite::BinsCounting(b) => OrderWrite::BinsCounting(b),
                OrderWrite::ReservationNotFound => OrderWrite::ReservationNotFound,
                OrderWrite::ReturnNotFound => OrderWrite::ReturnNotFound,
                OrderWrite::ReturnWrongStatus(s) => OrderWrite::ReturnWrongStatus(s),
            }
        }
    }

    impl ProductionOrderRepo for FakeOrders {
        async fn list(
            &self,
            _: &ProductionOrderFilter,
            _: PageRequest,
        ) -> Result<Paged<ProductionOrderRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<ProductionOrderDetail>, RepoError> {
            Ok(None)
        }
        async fn materials_status(
            &self,
            _: Uuid,
        ) -> Result<Option<Vec<MaterialShortage>>, RepoError> {
            Ok(None)
        }
        async fn create(
            &self,
            order: NewProductionOrder,
            _: &str,
        ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
            self.created.lock().unwrap().push(order);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            _: ProductionOrderPatch,
            _: &str,
        ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<OrderWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn release(
            &self,
            _: Uuid,
            _: Uuid,
            _: Vec<ReservationRequest>,
            _: &str,
        ) -> Result<OrderWrite<ReserveOutcome>, RepoError> {
            Ok(self.answer())
        }
        async fn reserve(
            &self,
            _: Uuid,
            _: Uuid,
            _: Vec<ReservationRequest>,
            _: &str,
        ) -> Result<OrderWrite<ReserveOutcome>, RepoError> {
            Ok(self.answer())
        }
        async fn unreserve(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn create_return(
            &self,
            _: Uuid,
            _: NewProductionReturn,
            _: &str,
        ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn cancel_return(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: String,
            _: &str,
        ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn completion_defaults(
            &self,
            _: Uuid,
            _: Option<chrono::NaiveDate>,
        ) -> Result<Option<domain::repositories::production::CompletionDefaults>, RepoError>
        {
            Ok(None)
        }
        async fn complete(
            &self,
            _: Uuid,
            input: CompletionInput,
            _: &str,
        ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
            self.completed.lock().unwrap().push(input);
            Ok(self.answer())
        }
        async fn cancel(
            &self,
            _: Uuid,
            _: Uuid,
            _: String,
            _: &str,
        ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
            Ok(self.answer())
        }
    }

    fn user() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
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
    async fn create_needs_one_source_valid_dates_and_batch_no() {
        let svc = ProductionOrderService::new(FakeOrders::default());
        let actor = user();
        let req = |extra: serde_json::Value| {
            let mut base = json!({
                "item_id": Uuid::now_v7(), "planned_qty": "5000",
                "planned_start": "2026-12-02", "planned_end": "2026-12-03",
            });
            base.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<CreateProductionOrderRequest>(base).unwrap()
        };
        for (extra, message) in [
            (json!({"bom_id": Uuid::now_v7()}), BOM_OR_ITEM),
            (json!({"planned_end": "2026-12-01"}), DATE_RANGE_INVALID),
            (json!({"planned_qty": "0"}), INVALID_PLANNED_QTY),
            (
                json!({"batch_no": "LOT2612-0001"}),
                crate::services::stock::opening::LOT_CODE_RESERVED,
            ),
        ] {
            let err = svc
                .create(grant(), &actor, req(extra.clone()))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message, "{extra}");
        }
        let _ = svc
            .create(grant(), &actor, req(json!({"batch_no": " kx-2612/01 "})))
            .await;
        let _ = svc
            .create(grant(), &actor, req(json!({"batch_no": "  "})))
            .await;
        let created = svc.repo.created.lock().unwrap();
        assert_eq!(created[0].batch_no.as_deref(), Some("KX-2612/01"));
        assert_eq!(created[1].batch_no, None);
    }

    #[tokio::test]
    async fn complete_checks_inputs() {
        let svc = ProductionOrderService::new(FakeOrders::default());
        let actor = user();
        let req = |extra: serde_json::Value| {
            let mut base = json!({"produced_qty": "4980", "storage_bin_id": Uuid::now_v7()});
            base.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<CompleteProductionOrderRequest>(base).unwrap()
        };
        let id = Uuid::now_v7();
        for (extra, message) in [
            (json!({"package_count": 0}), INVALID_PACKAGE_COUNT),
            (json!({"produced_qty": "-1"}), INVALID_PRODUCED_QTY),
            (
                json!({"materials": [{"material_id": Uuid::now_v7(), "used_qty_base": "-1"}]}),
                INVALID_USAGE_QTY,
            ),
            (
                json!({"completed_at": Utc::now() + Duration::hours(1)}),
                TIME_IN_FUTURE,
            ),
            (json!({"mfg_date": "2999-01-01"}), MFG_DATE_IN_FUTURE),
        ] {
            let err = svc
                .complete(grant(), &actor, id, req(extra.clone()))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message, "{extra}");
        }
        let _ = svc
            .complete(
                grant(),
                &actor,
                id,
                req(
                    json!({"materials": [{"material_id": id, "used_qty_base": "5000.000",
                                          "damaged_qty_base": "0", "notes": " "}]}),
                ),
            )
            .await;
        let done = svc.repo.completed.lock().unwrap();
        let usage = &done[0].materials[0];
        assert_eq!(usage.used_qty_base, Some(Decimal::from(5000)));
        assert_eq!(usage.damaged_qty_base, Some(Decimal::ZERO));
        assert_eq!(usage.notes, None);
    }

    #[tokio::test]
    async fn problems_map_to_422_or_409() {
        let with = |result| {
            ProductionOrderService::new(FakeOrders {
                result: Some(result),
                ..Default::default()
            })
        };
        let actor = user();
        let id = Uuid::now_v7();
        let reserve = || ReserveRequest::default();
        let m = validation(
            with(OrderWrite::Rejected(vec![
                OrderProblem::Reservation {
                    index: 1,
                    problem: ReservationProblem::LotStatus(LotStatus::Quarantine),
                },
                OrderProblem::Reservation {
                    index: 2,
                    problem: ReservationProblem::ExceedsRequirement {
                        remaining: "12.5".parse().unwrap(),
                    },
                },
            ]))
            .release(grant(), &actor, id, reserve())
            .await
            .unwrap_err(),
        );
        assert_eq!(
            m,
            "dòng giữ 1: lô đang ở trạng thái chờ QC, chỉ giữ được lô đã duyệt; dòng giữ 2: \
             vượt lượng còn cần giữ của hàng (còn 12.5)"
        );
        let m = conflict(
            with(OrderWrite::Rejected(vec![
                OrderProblem::MaterialsNotReturned(vec![("GLY".into(), "5".parse().unwrap())]),
                OrderProblem::DraftIssues(vec!["GI2612-0003".into()]),
            ]))
            .cancel(
                grant(),
                &actor,
                id,
                ReasonRequest {
                    reason: "hủy".into(),
                },
            )
            .await
            .unwrap_err(),
        );
        assert!(
            m.starts_with("còn nguyên vật liệu đã xuất chưa trả: GLY 5"),
            "{m}"
        );
        assert!(m.contains("GI2612-0003"), "{m}");
        let m = conflict(
            with(OrderWrite::WrongStatus(ProductionOrderStatus::Completed))
                .reserve(grant(), &actor, id, reserve())
                .await
                .unwrap_err(),
        );
        assert!(m.ends_with("(lệnh đang ở trạng thái đã hoàn thành)"), "{m}");
        assert_eq!(
            validation(
                with(OrderWrite::NotFound)
                    .cancel(
                        grant(),
                        &actor,
                        id,
                        ReasonRequest {
                            reason: "  ".into()
                        }
                    )
                    .await
                    .unwrap_err()
            ),
            CANCEL_REASON_REQUIRED
        );
    }
}
