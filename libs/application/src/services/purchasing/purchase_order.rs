use domain::{
    entities::purchase_order::{Currency, PoStatus},
    permissions::{
        PurchaseOrderConfirm, PurchaseOrderCreate, PurchaseOrderDelete, PurchaseOrderUpdate,
        PurchaseOrderView,
    },
    repositories::purchasing::{
        LineRejection, NewPoLine, NewPurchaseOrder, PoLinePatch, PoWrite, PurchaseOrderPatch,
        PurchaseOrderRepo,
    },
};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::export::purchase_order_columns;
use crate::{
    authz::{Actor, Granted},
    dto::{
        line_order::ReorderLinesRequest,
        pagination::Page,
        purchasing::{
            CancelPurchaseOrderRequest, ClosePurchaseOrderRequest, CreatePurchaseOrderRequest,
            MAX_LINES_PER_REQUEST, PoLineRequest, PurchaseOrderDetailResponse,
            PurchaseOrderListQuery, PurchaseOrderResponse, UpdatePoLineRequest,
            UpdatePurchaseOrderRequest,
        },
    },
    errors::{AppError, EXPECTED_DATE_BEFORE_ORDER, LINES_CHANGED, VND_RATE_MUST_BE_ONE},
    excel::{ExportFile, export_list},
    services::{
        master_data::{DecimalLimit, check_decimal, normalize_optional_text, ten_pow},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const PO_NOT_FOUND: &str = "Không tìm thấy phiếu mua hàng";
pub const PO_LINE_NOT_FOUND: &str = "Không tìm thấy dòng trong phiếu mua hàng";
pub const VENDOR_NOT_FOUND: &str = "Nhà cung cấp không tồn tại";
pub const VENDOR_INACTIVE: &str = "Nhà cung cấp đang tắt; hãy bật lại hoặc chọn nhà cung cấp khác";
pub const USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới tạo, duyệt hoặc huỷ phiếu mua hàng";
pub const USD_RATE_REQUIRED: &str = "Vui lòng nhập tỉ giá cho phiếu USD";
pub const INVALID_EXCHANGE_RATE: &str =
    "Tỉ giá phải lớn hơn 0, tối đa 9 chữ số phần nguyên và 6 chữ số thập phân";
pub const INVALID_QTY: &str =
    "Số lượng phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 3 chữ số thập phân";
pub const INVALID_UNIT_PRICE: &str =
    "Đơn giá phải từ 0 trở lên, tối đa 11 chữ số phần nguyên và 4 chữ số thập phân";
pub const INVALID_VAT: &str = "Thuế suất VAT phải từ 0 đến 100 (%), tối đa 2 chữ số thập phân";
pub const INVALID_SHIPPING_FEE: &str =
    "Phí vận chuyển phải từ 0 trở lên, tối đa 13 chữ số phần nguyên và 2 chữ số thập phân";
pub const INVALID_DISCOUNT: &str =
    "Chiết khấu phải từ 0 trở lên, tối đa 13 chữ số phần nguyên và 2 chữ số thập phân";
pub const LINE_AMOUNT_TOO_LARGE: &str =
    "Thành tiền của dòng vượt giới hạn (tối đa 13 chữ số phần nguyên)";
pub const TOO_MANY_LINES: &str = "Tối đa 500 dòng mỗi lần gửi";
pub const NO_LINES: &str = "Phiếu chưa có dòng nào";
pub const NEGATIVE_TOTAL: &str =
    "Tổng tiền phiếu không được âm (chiết khấu lớn hơn tổng tiền hàng, thuế và phí)";
pub const HAS_RECEIPTS: &str = "Phiếu đã nhận hàng, không huỷ được";
pub const CANCEL_REASON_REQUIRED: &str = "Vui lòng nhập lý do huỷ (tối đa 500 ký tự)";
pub const CLOSE_REASON_REQUIRED: &str = "Vui lòng nhập lý do đóng (tối đa 500 ký tự)";
pub const OPEN_ORDER_EDITABLE_FIELDS: &str =
    "Phiếu đã xác nhận chỉ sửa được ngày giao dự kiến và ghi chú";
pub const ONLY_DRAFT_DELETABLE: &str = "Chỉ xoá được phiếu nháp; phiếu đã xác nhận hãy huỷ";
pub const ONLY_DRAFT_LINES_EDITABLE: &str = "Chỉ sửa được dòng của phiếu nháp";

pub(crate) const QTY_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 3,
    int_digits: 12,
    allow_zero: false,
};
pub(crate) const PRICE_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 4,
    int_digits: 11,
    allow_zero: true,
};
const VAT_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 2,
    int_digits: 3,
    allow_zero: true,
};
pub(crate) const MONEY_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 2,
    int_digits: 13,
    allow_zero: true,
};
pub(crate) const RATE_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 6,
    int_digits: 9,
    allow_zero: false,
};
const LINE_AMOUNT_INT_DIGITS: u32 = 13;

#[derive(Debug, Clone, Copy)]
enum Op {
    Update,
    Delete,
    EditLines,
    Confirm,
    Cancel,
    Close,
    Reopen,
}

pub(crate) fn status_label(status: PoStatus) -> &'static str {
    match status {
        PoStatus::Draft => "nháp",
        PoStatus::Confirmed => "đã xác nhận",
        PoStatus::PartiallyReceived => "đã nhận một phần",
        PoStatus::Received => "đã nhận đủ",
        PoStatus::Closed => "đã đóng",
        PoStatus::Cancelled => "đã huỷ",
    }
}

fn wrong_status(op: Op, status: PoStatus) -> AppError {
    let label = status_label(status);
    AppError::Conflict(match op {
        Op::Update if status.is_open() => OPEN_ORDER_EDITABLE_FIELDS.to_owned(),
        Op::Update => format!("Phiếu {label} không sửa được"),
        Op::Delete => ONLY_DRAFT_DELETABLE.to_owned(),
        Op::EditLines => ONLY_DRAFT_LINES_EDITABLE.to_owned(),
        Op::Confirm => format!("Chỉ xác nhận được phiếu nháp (phiếu đang ở trạng thái {label})"),
        Op::Cancel => format!(
            "Chỉ huỷ được phiếu nháp hoặc đã xác nhận mà chưa nhận hàng (phiếu đang ở trạng thái {label})"
        ),
        Op::Close => {
            format!("Chỉ đóng được phiếu đã nhận một phần (phiếu đang ở trạng thái {label})")
        }
        Op::Reopen => format!("Chỉ mở lại được phiếu đã đóng (phiếu đang ở trạng thái {label})"),
    })
}

fn rejection_reason(r: LineRejection) -> &'static str {
    match r {
        LineRejection::ItemNotFound => "hàng hoá không tồn tại",
        LineRejection::ItemInactive => "hàng hoá đang tắt",
        LineRejection::ItemNotSupplied => "hàng hoá không có trong danh sách hàng của nhà cung cấp",
        LineRejection::UomNotUsable => {
            "đơn vị tính không dùng được cho hàng hoá này (chỉ đơn vị chính, đơn vị cùng nhóm \
             hoặc đơn vị đã khai báo quy đổi)"
        }
        LineRejection::FactorTooPrecise => {
            "đơn vị quá nhỏ so với đơn vị chính (hệ số quy đổi quá 6 chữ số thập phân)"
        }
    }
}

fn lines_message(rejected: &[(i32, LineRejection)]) -> String {
    rejected
        .iter()
        .map(|(no, r)| format!("Dòng {no}: {}", rejection_reason(*r)))
        .collect::<Vec<_>>()
        .join("; ")
}

fn map_write<T>(written: PoWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        PoWrite::Done(value) => Ok(value),
        PoWrite::NotFound => Err(AppError::NotFound(PO_NOT_FOUND.into())),
        PoWrite::LineNotFound => Err(AppError::NotFound(PO_LINE_NOT_FOUND.into())),
        PoWrite::LinesChanged => Err(AppError::Conflict(LINES_CHANGED.into())),
        PoWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        PoWrite::VendorNotFound => Err(AppError::Validation(VENDOR_NOT_FOUND.into())),
        PoWrite::VendorInactive => Err(AppError::Conflict(VENDOR_INACTIVE.into())),
        PoWrite::LinesRejected(rejected) => Err(AppError::Validation(lines_message(&rejected))),
        PoWrite::NoLines => Err(AppError::Validation(NO_LINES.into())),
        PoWrite::NegativeTotal => Err(AppError::Validation(NEGATIVE_TOTAL.into())),
        PoWrite::HasReceipts => Err(AppError::Conflict(HAS_RECEIPTS.into())),
        PoWrite::DraftReceipts(numbers) => Err(AppError::Conflict(format!(
            "Còn phiếu nhập nháp của đơn này: {}. Ghi sổ hoặc xoá các phiếu đó trước khi đóng",
            numbers.join(", ")
        ))),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

pub(crate) fn check_vat(vat: Decimal) -> Result<Decimal, AppError> {
    let vat = check_decimal(vat, VAT_LIMIT, INVALID_VAT)?;
    if vat > Decimal::ONE_HUNDRED {
        return Err(AppError::Validation(INVALID_VAT.into()));
    }
    Ok(vat)
}

pub(crate) fn check_line_amount(
    qty: Decimal,
    price: Decimal,
    vat: Decimal,
) -> Result<(), AppError> {
    let with_vat = qty
        .checked_mul(price)
        .and_then(|amount| amount.checked_mul(Decimal::ONE + vat / Decimal::ONE_HUNDRED));
    match with_vat {
        Some(v) if v.round_dp(2) < ten_pow(LINE_AMOUNT_INT_DIGITS) => Ok(()),
        _ => Err(AppError::Validation(LINE_AMOUNT_TOO_LARGE.into())),
    }
}

fn new_line(req: PoLineRequest) -> Result<NewPoLine, AppError> {
    let ordered_qty = check_decimal(req.ordered_qty, QTY_LIMIT, INVALID_QTY)?;
    let unit_price = check_decimal(req.unit_price, PRICE_LIMIT, INVALID_UNIT_PRICE)?;
    let vat_rate_pct = check_vat(req.vat_rate_pct.unwrap_or_default())?;
    check_line_amount(ordered_qty, unit_price, vat_rate_pct)?;
    Ok(NewPoLine {
        item_id: req.item_id,
        uom_id: req.uom_id,
        ordered_qty,
        unit_price,
        vat_rate_pct,
        notes: req.notes.as_deref().and_then(normalize_optional_text),
    })
}

pub(crate) fn exchange_rate(
    currency: Currency,
    rate: Option<Decimal>,
) -> Result<Decimal, AppError> {
    match (currency, rate) {
        (Currency::Vnd, None) => Ok(Decimal::ONE),
        (Currency::Vnd, Some(rate)) if rate == Decimal::ONE => Ok(Decimal::ONE),
        (Currency::Vnd, Some(_)) => Err(AppError::Validation(VND_RATE_MUST_BE_ONE.into())),
        (Currency::Usd, None) => Err(AppError::Validation(USD_RATE_REQUIRED.into())),
        (Currency::Usd, Some(rate)) => check_decimal(rate, RATE_LIMIT, INVALID_EXCHANGE_RATE),
    }
}

pub(crate) fn money(value: Option<Decimal>, message: &str) -> Result<Option<Decimal>, AppError> {
    value
        .map(|v| check_decimal(v, MONEY_LIMIT, message))
        .transpose()
}

pub struct PurchaseOrderService<R: PurchaseOrderRepo> {
    repo: R,
}

impl<R: PurchaseOrderRepo> PurchaseOrderService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<PurchaseOrderView>,
        query: PurchaseOrderListQuery,
    ) -> Result<Page<PurchaseOrderResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn export(
        &self,
        _granted: Granted<PurchaseOrderView>,
        query: PurchaseOrderListQuery,
    ) -> Result<ExportFile, AppError> {
        let (filter, _) = query.into_filter();
        export_list(
            "don-mua-hang",
            "Đơn mua hàng",
            purchase_order_columns(),
            |page| self.repo.list(&filter, page),
        )
        .await
    }

    pub async fn get(
        &self,
        _granted: Granted<PurchaseOrderView>,
        id: Uuid,
    ) -> Result<PurchaseOrderDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(PO_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<PurchaseOrderCreate>,
        actor: &Actor,
        req: CreatePurchaseOrderRequest,
    ) -> Result<PurchaseOrderDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        if req.lines.len() > MAX_LINES_PER_REQUEST {
            return Err(AppError::Validation(TOO_MANY_LINES.into()));
        }
        if let (Some(order), Some(expected)) = (req.order_date, req.expected_delivery_date)
            && expected < order
        {
            return Err(AppError::Validation(EXPECTED_DATE_BEFORE_ORDER.into()));
        }
        let currency = req.currency.unwrap_or(Currency::Vnd);
        let order = NewPurchaseOrder {
            vendor_id: req.vendor_id,
            order_date: req.order_date,
            expected_delivery_date: req.expected_delivery_date,
            currency,
            exchange_rate: exchange_rate(currency, req.exchange_rate)?,
            shipping_fee: money(req.shipping_fee, INVALID_SHIPPING_FEE)?.unwrap_or_default(),
            discount_amount: money(req.discount_amount, INVALID_DISCOUNT)?.unwrap_or_default(),
            notes: req.notes.as_deref().and_then(normalize_optional_text),
            created_by,
            lines: req
                .lines
                .into_iter()
                .map(new_line)
                .collect::<Result<_, _>>()?,
        };
        let detail = map_write(
            self.repo.create(order, &actor.audit_id()).await?,
            Op::Update,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), po_id = %detail.order.id, po_number = %detail.order.po_number,
            "đã tạo phiếu mua hàng"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<PurchaseOrderUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdatePurchaseOrderRequest,
    ) -> Result<PurchaseOrderDetailResponse, AppError> {
        let exchange_rate = match req.currency {
            Some(currency) if currency == Currency::Usd || req.exchange_rate.is_some() => {
                Some(exchange_rate(currency, req.exchange_rate)?)
            }
            Some(_) => None,
            None => req
                .exchange_rate
                .map(|r| check_decimal(r, RATE_LIMIT, INVALID_EXCHANGE_RATE))
                .transpose()?,
        };
        let patch = PurchaseOrderPatch {
            vendor_id: req.vendor_id,
            order_date: req.order_date,
            expected_delivery_date: req.expected_delivery_date,
            currency: req.currency,
            exchange_rate,
            shipping_fee: money(req.shipping_fee, INVALID_SHIPPING_FEE)?,
            discount_amount: money(req.discount_amount, INVALID_DISCOUNT)?,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo.update(id, patch, &actor.audit_id()).await?,
            Op::Update,
        )?;
        tracing::info!(actor = %actor.audit_id(), po_id = %id, "đã sửa phiếu mua hàng");
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<PurchaseOrderDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), po_id = %id, "đã xoá phiếu mua hàng nháp");
        Ok(())
    }

    pub async fn add_line(
        &self,
        _granted: Granted<PurchaseOrderUpdate>,
        actor: &Actor,
        po_id: Uuid,
        req: PoLineRequest,
    ) -> Result<PurchaseOrderDetailResponse, AppError> {
        let line = new_line(req)?;
        let detail = map_write(
            self.repo.add_line(po_id, line, &actor.audit_id()).await?,
            Op::EditLines,
        )?;
        tracing::info!(actor = %actor.audit_id(), po_id = %po_id, "đã thêm dòng phiếu mua hàng");
        Ok(detail.into())
    }

    pub async fn update_line(
        &self,
        _granted: Granted<PurchaseOrderUpdate>,
        actor: &Actor,
        po_id: Uuid,
        line_id: Uuid,
        req: UpdatePoLineRequest,
    ) -> Result<PurchaseOrderDetailResponse, AppError> {
        let patch = PoLinePatch {
            uom_id: req.uom_id,
            ordered_qty: req
                .ordered_qty
                .map(|q| check_decimal(q, QTY_LIMIT, INVALID_QTY))
                .transpose()?,
            unit_price: req
                .unit_price
                .map(|p| check_decimal(p, PRICE_LIMIT, INVALID_UNIT_PRICE))
                .transpose()?,
            vat_rate_pct: req.vat_rate_pct.map(check_vat).transpose()?,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        if let (Some(qty), Some(price)) = (patch.ordered_qty, patch.unit_price) {
            check_line_amount(qty, price, patch.vat_rate_pct.unwrap_or_default())?;
        }
        let detail = map_write(
            self.repo
                .update_line(po_id, line_id, patch, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), po_id = %po_id, line_id = %line_id,
            "đã sửa dòng phiếu mua hàng"
        );
        Ok(detail.into())
    }

    pub async fn delete_line(
        &self,
        _granted: Granted<PurchaseOrderUpdate>,
        actor: &Actor,
        po_id: Uuid,
        line_id: Uuid,
    ) -> Result<(), AppError> {
        map_write(
            self.repo
                .delete_line(po_id, line_id, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), po_id = %po_id, line_id = %line_id,
            "đã xoá dòng phiếu mua hàng"
        );
        Ok(())
    }

    pub async fn reorder_lines(
        &self,
        _granted: Granted<PurchaseOrderUpdate>,
        actor: &Actor,
        po_id: Uuid,
        req: ReorderLinesRequest,
    ) -> Result<PurchaseOrderDetailResponse, AppError> {
        let detail = map_write(
            self.repo
                .reorder_lines(po_id, req.line_ids, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), po_id = %po_id,
            "đã sắp xếp lại dòng phiếu mua hàng"
        );
        Ok(detail.into())
    }

    pub async fn confirm(
        &self,
        _granted: Granted<PurchaseOrderConfirm>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<PurchaseOrderDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo.confirm(id, user, &actor.audit_id()).await?,
            Op::Confirm,
        )?;
        tracing::info!(actor = %actor.audit_id(), po_id = %id, "đã xác nhận phiếu mua hàng");
        Ok(detail.into())
    }

    pub async fn cancel(
        &self,
        _granted: Granted<PurchaseOrderConfirm>,
        actor: &Actor,
        id: Uuid,
        req: CancelPurchaseOrderRequest,
    ) -> Result<PurchaseOrderDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(CANCEL_REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), po_id = %id, "đã huỷ phiếu mua hàng");
        Ok(detail.into())
    }

    pub async fn close(
        &self,
        _granted: Granted<PurchaseOrderConfirm>,
        actor: &Actor,
        id: Uuid,
        req: ClosePurchaseOrderRequest,
    ) -> Result<PurchaseOrderDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(CLOSE_REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo.close(id, user, reason, &actor.audit_id()).await?,
            Op::Close,
        )?;
        tracing::info!(actor = %actor.audit_id(), po_id = %id, "đã đóng phiếu mua hàng giao thiếu");
        Ok(detail.into())
    }

    pub async fn reopen(
        &self,
        _granted: Granted<PurchaseOrderConfirm>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<PurchaseOrderDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo.reopen(id, user, &actor.audit_id()).await?,
            Op::Reopen,
        )?;
        tracing::info!(actor = %actor.audit_id(), po_id = %id, "đã mở lại phiếu mua hàng");
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::{str::FromStr, sync::Mutex};

    use domain::{
        entities::purchase_order::{PurchaseOrderDetail, PurchaseOrderRecord},
        pagination::{PageRequest, Paged},
        repositories::{RepoError, purchasing::PurchaseOrderFilter},
    };
    use serde_json::json;

    use super::*;

    #[derive(Default)]
    struct FakeOrders {
        created: Mutex<Vec<NewPurchaseOrder>>,
        patches: Mutex<Vec<PurchaseOrderPatch>>,
        line_patches: Mutex<Vec<PoLinePatch>>,
        reasons: Mutex<Vec<String>>,
        result: Option<PoWrite<()>>,
    }

    impl FakeOrders {
        fn answer<T>(&self) -> PoWrite<T> {
            match self.result.clone().unwrap_or(PoWrite::NotFound) {
                PoWrite::Done(()) => panic!("fake không dựng chi tiết phiếu"),
                PoWrite::NotFound => PoWrite::NotFound,
                PoWrite::LineNotFound => PoWrite::LineNotFound,
                PoWrite::LinesChanged => PoWrite::LinesChanged,
                PoWrite::WrongStatus(s) => PoWrite::WrongStatus(s),
                PoWrite::VendorNotFound => PoWrite::VendorNotFound,
                PoWrite::VendorInactive => PoWrite::VendorInactive,
                PoWrite::LinesRejected(r) => PoWrite::LinesRejected(r),
                PoWrite::NoLines => PoWrite::NoLines,
                PoWrite::NegativeTotal => PoWrite::NegativeTotal,
                PoWrite::HasReceipts => PoWrite::HasReceipts,
                PoWrite::DraftReceipts(n) => PoWrite::DraftReceipts(n),
            }
        }
    }

    impl PurchaseOrderRepo for FakeOrders {
        async fn list(
            &self,
            _: &PurchaseOrderFilter,
            _: PageRequest,
        ) -> Result<Paged<PurchaseOrderRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<PurchaseOrderDetail>, RepoError> {
            Ok(None)
        }
        async fn create(
            &self,
            order: NewPurchaseOrder,
            _: &str,
        ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
            self.created.lock().unwrap().push(order);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            patch: PurchaseOrderPatch,
            _: &str,
        ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<PoWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn add_line(
            &self,
            _: Uuid,
            _: NewPoLine,
            _: &str,
        ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn update_line(
            &self,
            _: Uuid,
            _: Uuid,
            patch: PoLinePatch,
            _: &str,
        ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
            self.line_patches.lock().unwrap().push(patch);
            Ok(self.answer())
        }
        async fn delete_line(&self, _: Uuid, _: Uuid, _: &str) -> Result<PoWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn reorder_lines(
            &self,
            _: Uuid,
            _: Vec<Uuid>,
            _: &str,
        ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn confirm(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn cancel(
            &self,
            _: Uuid,
            _: Uuid,
            reason: String,
            _: &str,
        ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
            self.reasons.lock().unwrap().push(reason);
            Ok(self.answer())
        }
        async fn close(
            &self,
            _: Uuid,
            _: Uuid,
            reason: String,
            _: &str,
        ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
            self.reasons.lock().unwrap().push(reason);
            Ok(self.answer())
        }
        async fn reopen(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<PoWrite<PurchaseOrderDetail>, RepoError> {
            Ok(self.answer())
        }
    }

    fn user() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
    }

    fn create_req(body: serde_json::Value) -> CreatePurchaseOrderRequest {
        let mut base = json!({"vendor_id": Uuid::now_v7()});
        base.as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    fn line(qty: &str, price: &str, vat: Option<&str>) -> serde_json::Value {
        json!({
            "item_id": Uuid::now_v7(), "uom_id": Uuid::now_v7(),
            "ordered_qty": qty, "unit_price": price, "vat_rate_pct": vat
        })
    }

    fn validation(err: AppError) -> String {
        match err {
            AppError::Validation(m) => m,
            other => panic!("cần 422, nhận {other:?}"),
        }
    }

    #[tokio::test]
    async fn create_requires_a_logged_in_user() {
        let svc = PurchaseOrderService::new(FakeOrders::default());
        let err = svc
            .create(grant(), &Actor::System, create_req(json!({})))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Forbidden(m) if m == USER_REQUIRED));
        assert!(svc.repo.created.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn create_fills_defaults_and_checks_exchange_rate() {
        let svc = PurchaseOrderService::new(FakeOrders::default());
        let actor = user();
        let err = svc
            .create(
                grant(),
                &actor,
                create_req(json!({"lines": [line("2.500", "1000", None)], "notes": "  "})),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == PO_NOT_FOUND));
        {
            let created = svc.repo.created.lock().unwrap();
            let order = &created[0];
            assert_eq!(order.currency, Currency::Vnd);
            assert_eq!(order.exchange_rate, Decimal::ONE);
            assert_eq!(order.shipping_fee, Decimal::ZERO);
            assert_eq!(order.notes, None);
            assert_eq!(Some(order.created_by), actor.user_id());
            assert_eq!(order.lines[0].ordered_qty.to_string(), "2.5");
            assert_eq!(order.lines[0].vat_rate_pct, Decimal::ZERO);
        }

        for (body, message) in [
            (json!({"exchange_rate": 2}), VND_RATE_MUST_BE_ONE),
            (json!({"currency": "USD"}), USD_RATE_REQUIRED),
            (
                json!({"currency": "USD", "exchange_rate": "0.0000001"}),
                INVALID_EXCHANGE_RATE,
            ),
            (json!({"shipping_fee": "-1"}), INVALID_SHIPPING_FEE),
            (json!({"discount_amount": "0.001"}), INVALID_DISCOUNT),
            (
                json!({"order_date": "2026-11-28", "expected_delivery_date": "2026-11-27"}),
                EXPECTED_DATE_BEFORE_ORDER,
            ),
        ] {
            let err = svc
                .create(grant(), &actor, create_req(body.clone()))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message, "{body}");
        }
        let _ = svc
            .create(
                grant(),
                &actor,
                create_req(json!({"exchange_rate": "1.00"})),
            )
            .await;
        assert_eq!(svc.repo.created.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn lines_are_checked_against_column_limits() {
        let svc = PurchaseOrderService::new(FakeOrders::default());
        let actor = user();
        for (l, message) in [
            (line("0", "1", None), INVALID_QTY),
            (line("1.2345", "1", None), INVALID_QTY),
            (line("1", "-1", None), INVALID_UNIT_PRICE),
            (line("1", "1.12345", None), INVALID_UNIT_PRICE),
            (line("1", "1", Some("100.01")), INVALID_VAT),
            (line("1", "1", Some("-5")), INVALID_VAT),
            (line("999999999999", "10000", None), LINE_AMOUNT_TOO_LARGE),
            (
                line("1000000000", "9500", Some("10")),
                LINE_AMOUNT_TOO_LARGE,
            ),
        ] {
            let err = svc
                .create(grant(), &actor, create_req(json!({"lines": [l.clone()]})))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message, "{l}");
        }
        let _ = svc
            .create(
                grant(),
                &actor,
                create_req(json!({"lines": [line("1", "0", Some("100"))]})),
            )
            .await;
        assert_eq!(svc.repo.created.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn update_handles_currency_switch_and_empty_patch() {
        let svc = PurchaseOrderService::new(FakeOrders::default());
        let actor = user();
        let patch = |body: serde_json::Value| -> UpdatePurchaseOrderRequest {
            serde_json::from_value(body).unwrap()
        };
        let id = Uuid::now_v7();

        let err = svc
            .update(grant(), &actor, id, patch(json!({})))
            .await
            .unwrap_err();
        assert_eq!(validation(err), NOTHING_TO_UPDATE);
        let err = svc
            .update(grant(), &actor, id, patch(json!({"currency": "USD"})))
            .await
            .unwrap_err();
        assert_eq!(validation(err), USD_RATE_REQUIRED);

        let _ = svc
            .update(
                grant(),
                &actor,
                id,
                patch(json!({"currency": "VND", "expected_delivery_date": null, "notes": ""})),
            )
            .await;
        let _ = svc
            .update(
                grant(),
                &actor,
                id,
                patch(json!({"exchange_rate": "25400"})),
            )
            .await;
        let patches = svc.repo.patches.lock().unwrap();
        assert_eq!(patches[0].currency, Some(Currency::Vnd));
        assert_eq!(patches[0].exchange_rate, None);
        assert_eq!(patches[0].expected_delivery_date, Some(None));
        assert_eq!(patches[0].notes, Some(None));
        assert!(patches[0].touches_draft_only_fields());
        assert_eq!(
            patches[1].exchange_rate,
            Some(Decimal::from_str("25400").unwrap())
        );
    }

    #[tokio::test]
    async fn close_needs_a_reason_and_names_draft_receipts() {
        let close = async |result, reason: &str| {
            let svc = PurchaseOrderService::new(FakeOrders {
                result: Some(result),
                ..Default::default()
            });
            let req = ClosePurchaseOrderRequest {
                reason: reason.into(),
            };
            svc.close(grant(), &user(), Uuid::now_v7(), req)
                .await
                .unwrap_err()
        };
        assert_eq!(
            validation(close(PoWrite::NotFound, "  ").await),
            CLOSE_REASON_REQUIRED
        );
        let err = close(
            PoWrite::DraftReceipts(vec!["GR2612-0001".into(), "GR2612-0002".into()]),
            "NCC hết hàng",
        )
        .await;
        assert!(
            matches!(&err, AppError::Conflict(m) if m.contains("GR2612-0001, GR2612-0002")),
            "{err:?}"
        );
        let err = close(PoWrite::WrongStatus(PoStatus::Confirmed), "x").await;
        assert!(
            matches!(&err, AppError::Conflict(m) if m.contains("đã xác nhận")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn results_map_to_vietnamese_messages_and_http_codes() {
        let with = |result| {
            PurchaseOrderService::new(FakeOrders {
                result: Some(result),
                ..Default::default()
            })
        };
        let actor = user();
        let id = Uuid::now_v7();

        let svc = with(PoWrite::WrongStatus(PoStatus::Confirmed));
        let err = svc
            .update(
                grant(),
                &actor,
                id,
                serde_json::from_value(json!({"shipping_fee": 1})).unwrap(),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m == OPEN_ORDER_EDITABLE_FIELDS));
        let err = svc.delete(grant(), &actor, id).await.unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m == ONLY_DRAFT_DELETABLE));

        let svc = with(PoWrite::WrongStatus(PoStatus::Cancelled));
        let err = svc.confirm(grant(), &actor, id).await.unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m) if m.contains("đã huỷ")),
            "{err:?}"
        );

        let svc = with(PoWrite::LinesRejected(vec![
            (1, LineRejection::ItemNotSupplied),
            (3, LineRejection::UomNotUsable),
        ]));
        let err = svc.confirm(grant(), &actor, id).await.unwrap_err();
        let m = validation(err);
        assert!(
            m.starts_with("Dòng 1: hàng hoá không có trong danh sách"),
            "{m}"
        );
        assert!(m.contains("; Dòng 3: đơn vị tính không dùng được"), "{m}");

        let svc = with(PoWrite::VendorInactive);
        let err = svc.confirm(grant(), &actor, id).await.unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m == VENDOR_INACTIVE));
        let svc = with(PoWrite::HasReceipts);
        let cancel = CancelPurchaseOrderRequest {
            reason: " NCC ngừng cung cấp ".into(),
        };
        let err = svc.cancel(grant(), &actor, id, cancel).await.unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m == HAS_RECEIPTS));
        assert_eq!(svc.repo.reasons.lock().unwrap()[0], "NCC ngừng cung cấp");
    }

    #[tokio::test]
    async fn cancel_needs_reason_and_user() {
        let svc = PurchaseOrderService::new(FakeOrders::default());
        let blank = || CancelPurchaseOrderRequest {
            reason: "   ".into(),
        };
        let err = svc
            .cancel(grant(), &user(), Uuid::now_v7(), blank())
            .await
            .unwrap_err();
        assert_eq!(validation(err), CANCEL_REASON_REQUIRED);
        let err = svc
            .cancel(grant(), &Actor::System, Uuid::now_v7(), blank())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Forbidden(_)));
        assert!(svc.repo.reasons.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn line_patch_checks_values_and_rejects_empty() {
        let svc = PurchaseOrderService::new(FakeOrders::default());
        let actor = user();
        let patch = |body: serde_json::Value| -> UpdatePoLineRequest {
            serde_json::from_value(body).unwrap()
        };
        let (po, line_id) = (Uuid::now_v7(), Uuid::now_v7());
        let err = svc
            .update_line(grant(), &actor, po, line_id, patch(json!({})))
            .await
            .unwrap_err();
        assert_eq!(validation(err), NOTHING_TO_UPDATE);
        let err = svc
            .update_line(
                grant(),
                &actor,
                po,
                line_id,
                patch(json!({"vat_rate_pct": 120})),
            )
            .await
            .unwrap_err();
        assert_eq!(validation(err), INVALID_VAT);
        let err = svc
            .update_line(grant(), &actor, po, line_id, patch(json!({"notes": "  "})))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == PO_NOT_FOUND));
        assert_eq!(svc.repo.line_patches.lock().unwrap()[0].notes, Some(None));
    }
}
