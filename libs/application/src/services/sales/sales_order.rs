use domain::{
    entities::{currency::Currency, sales_order::SoStatus},
    permissions::{
        SalesOrderConfirm, SalesOrderCreate, SalesOrderDelete, SalesOrderUpdate, SalesOrderView,
    },
    repositories::sales::{
        NewSalesOrder, NewSoLine, SalesOrderPatch, SalesOrderRepo, SoLinePatch, SoLineRejection,
        SoWrite,
    },
};
use uuid::Uuid;

use super::{changed_text, export::sales_order_columns, new_text};
use crate::{
    authz::{Actor, Granted},
    dto::{
        line_order::ReorderLinesRequest,
        pagination::Page,
        purchasing::MAX_LINES_PER_REQUEST,
        sales::{
            CreateSalesOrderRequest, ReasonRequest, RevisionRequest, SalesOrderDetailResponse,
            SalesOrderListQuery, SalesOrderResponse, SoAvailabilityResponse, SoLineRequest,
            UpdateSalesOrderRequest, UpdateSoLineRequest,
        },
    },
    errors::{AppError, EXPECTED_DATE_BEFORE_ORDER, LINES_CHANGED},
    excel::{ExportFile, export_list},
    services::{
        master_data::{check_decimal, normalize_optional_text},
        purchasing::purchase_order::{
            INVALID_DISCOUNT, INVALID_EXCHANGE_RATE, INVALID_QTY, INVALID_SHIPPING_FEE,
            INVALID_UNIT_PRICE, PRICE_LIMIT, QTY_LIMIT, RATE_LIMIT, TOO_MANY_LINES,
            check_line_amount, check_vat, exchange_rate, money,
        },
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const SO_NOT_FOUND: &str = "Không tìm thấy đơn bán hàng";
pub const SO_LINE_NOT_FOUND: &str = "Không tìm thấy dòng trong đơn bán hàng";
pub const SO_STALE: &str =
    "Đơn bán đã được người khác sửa sau khi bạn mở; hãy tải lại để xem bản mới";
pub const SO_CUSTOMER_NOT_FOUND: &str = "Khách hàng không tồn tại";
pub const SO_CUSTOMER_INACTIVE: &str = "Khách hàng đang tắt; hãy bật lại hoặc chọn khách hàng khác";
pub const SO_USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới tạo, xác nhận hoặc huỷ đơn bán";
pub const SO_NO_LINES: &str = "Đơn bán chưa có dòng nào";
pub const SO_NEGATIVE_TOTAL: &str =
    "Tổng tiền đơn không được âm (chiết khấu lớn hơn tổng tiền hàng, thuế và phí)";
pub const SO_HAS_DELIVERIES: &str =
    "Đơn đã giao hàng, không huỷ được; hãy đóng đơn nếu không giao tiếp";
pub const SO_CANCEL_REASON_REQUIRED: &str = "Vui lòng nhập lý do huỷ (tối đa 500 ký tự)";
pub const SO_CLOSE_REASON_REQUIRED: &str = "Vui lòng nhập lý do đóng (tối đa 500 ký tự)";
pub const OPEN_SO_EDITABLE_FIELDS: &str =
    "Đơn đã xác nhận chỉ sửa được ngày giao dự kiến và ghi chú";
pub const ONLY_DRAFT_SO_DELETABLE: &str = "Chỉ xoá được đơn nháp; đơn đã xác nhận hãy huỷ";
pub const ONLY_DRAFT_SO_LINES_EDITABLE: &str = "Chỉ sửa được dòng của đơn nháp";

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

pub(crate) fn so_status_label(status: SoStatus) -> &'static str {
    match status {
        SoStatus::Draft => "nháp",
        SoStatus::Confirmed => "đã xác nhận",
        SoStatus::PartiallyDelivered => "đã giao một phần",
        SoStatus::Delivered => "đã giao đủ",
        SoStatus::Closed => "đã đóng",
        SoStatus::Cancelled => "đã huỷ",
    }
}

fn wrong_status(op: Op, status: SoStatus) -> AppError {
    let label = so_status_label(status);
    AppError::Conflict(match op {
        Op::Update if status.is_open() => OPEN_SO_EDITABLE_FIELDS.to_owned(),
        Op::Update => format!("Đơn {label} không sửa được"),
        Op::Delete => ONLY_DRAFT_SO_DELETABLE.to_owned(),
        Op::EditLines => ONLY_DRAFT_SO_LINES_EDITABLE.to_owned(),
        Op::Confirm => format!("Chỉ xác nhận được đơn nháp (đơn đang ở trạng thái {label})"),
        Op::Cancel => format!(
            "Chỉ huỷ được đơn nháp hoặc đã xác nhận mà chưa giao hàng (đơn đang ở trạng thái {label})"
        ),
        Op::Close => format!("Chỉ đóng được đơn đã giao một phần (đơn đang ở trạng thái {label})"),
        Op::Reopen => format!("Chỉ mở lại được đơn đã đóng (đơn đang ở trạng thái {label})"),
    })
}

fn rejection_reason(r: SoLineRejection) -> &'static str {
    match r {
        SoLineRejection::ItemNotFound => "hàng hoá không tồn tại",
        SoLineRejection::ItemInactive => "hàng hoá đang tắt",
        SoLineRejection::ItemNotStockTracked => {
            "hàng hoá không quản lý tồn kho nên không bán theo đơn được"
        }
        SoLineRejection::UomNotUsable => {
            "đơn vị tính không dùng được cho hàng hoá này (chỉ đơn vị chính, đơn vị cùng nhóm \
             hoặc đơn vị đã khai báo quy đổi)"
        }
        SoLineRejection::FactorTooPrecise => {
            "đơn vị quá nhỏ so với đơn vị chính (hệ số quy đổi quá 6 chữ số thập phân)"
        }
    }
}

fn lines_message(rejected: &[(i32, SoLineRejection)]) -> String {
    rejected
        .iter()
        .map(|(no, r)| format!("Dòng {no}: {}", rejection_reason(*r)))
        .collect::<Vec<_>>()
        .join("; ")
}

fn map_write<T>(written: SoWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        SoWrite::Done(value) => Ok(value),
        SoWrite::NotFound => Err(AppError::NotFound(SO_NOT_FOUND.into())),
        SoWrite::LineNotFound => Err(AppError::NotFound(SO_LINE_NOT_FOUND.into())),
        SoWrite::LinesChanged => Err(AppError::Conflict(LINES_CHANGED.into())),
        SoWrite::Stale => Err(AppError::Stale(SO_STALE.into())),
        SoWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        SoWrite::CustomerNotFound => Err(AppError::Validation(SO_CUSTOMER_NOT_FOUND.into())),
        SoWrite::CustomerInactive => Err(AppError::Conflict(SO_CUSTOMER_INACTIVE.into())),
        SoWrite::LinesRejected(rejected) => Err(AppError::Validation(lines_message(&rejected))),
        SoWrite::NoLines => Err(AppError::Validation(SO_NO_LINES.into())),
        SoWrite::NegativeTotal => Err(AppError::Validation(SO_NEGATIVE_TOTAL.into())),
        SoWrite::HasDeliveries => Err(AppError::Conflict(SO_HAS_DELIVERIES.into())),
        SoWrite::DraftIssues(numbers) => Err(AppError::Conflict(format!(
            "Còn phiếu xuất nháp của đơn này: {}. Ghi sổ hoặc xoá các phiếu đó trước",
            numbers.join(", ")
        ))),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(SO_USER_REQUIRED.into()))
}

fn new_line(req: SoLineRequest) -> Result<NewSoLine, AppError> {
    let ordered_qty = check_decimal(req.ordered_qty, QTY_LIMIT, INVALID_QTY)?;
    let unit_price = check_decimal(req.unit_price, PRICE_LIMIT, INVALID_UNIT_PRICE)?;
    let vat_rate_pct = check_vat(req.vat_rate_pct.unwrap_or_default())?;
    check_line_amount(ordered_qty, unit_price, vat_rate_pct)?;
    Ok(NewSoLine {
        item_id: req.item_id,
        uom_id: req.uom_id,
        ordered_qty,
        unit_price,
        vat_rate_pct,
        notes: new_text(&req.notes),
    })
}

pub struct SalesOrderService<R: SalesOrderRepo> {
    repo: R,
}

impl<R: SalesOrderRepo> SalesOrderService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<SalesOrderView>,
        query: SalesOrderListQuery,
    ) -> Result<Page<SalesOrderResponse>, AppError> {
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
        _granted: Granted<SalesOrderView>,
        query: SalesOrderListQuery,
    ) -> Result<ExportFile, AppError> {
        let (filter, _) = query.into_filter();
        export_list(
            "don-ban-hang",
            "Đơn bán hàng",
            sales_order_columns(),
            |page| self.repo.list(&filter, page),
        )
        .await
    }

    pub async fn get(
        &self,
        _granted: Granted<SalesOrderView>,
        id: Uuid,
    ) -> Result<SalesOrderDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(SO_NOT_FOUND.into()))
    }

    pub async fn availability(
        &self,
        _granted: Granted<SalesOrderView>,
        id: Uuid,
    ) -> Result<Vec<SoAvailabilityResponse>, AppError> {
        let lines = self
            .repo
            .availability(id)
            .await?
            .ok_or_else(|| AppError::NotFound(SO_NOT_FOUND.into()))?;
        Ok(lines.into_iter().map(Into::into).collect())
    }

    pub async fn create(
        &self,
        _granted: Granted<SalesOrderCreate>,
        actor: &Actor,
        req: CreateSalesOrderRequest,
    ) -> Result<SalesOrderDetailResponse, AppError> {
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
        let order = NewSalesOrder {
            customer_id: req.customer_id,
            customer_po_no: new_text(&req.customer_po_no),
            order_date: req.order_date,
            expected_delivery_date: req.expected_delivery_date,
            ship_address: new_text(&req.ship_address),
            ship_contact: new_text(&req.ship_contact),
            ship_phone: new_text(&req.ship_phone),
            currency,
            exchange_rate: exchange_rate(currency, req.exchange_rate)?,
            shipping_fee: money(req.shipping_fee, INVALID_SHIPPING_FEE)?.unwrap_or_default(),
            discount_amount: money(req.discount_amount, INVALID_DISCOUNT)?.unwrap_or_default(),
            notes: new_text(&req.notes),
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
            actor = %actor.audit_id(), so_id = %detail.order.id, so_number = %detail.order.so_number,
            "đã tạo đơn bán hàng"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<SalesOrderUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateSalesOrderRequest,
    ) -> Result<SalesOrderDetailResponse, AppError> {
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
        let patch = SalesOrderPatch {
            customer_id: req.customer_id,
            customer_po_no: changed_text(&req.customer_po_no),
            order_date: req.order_date,
            expected_delivery_date: req.expected_delivery_date,
            ship_address: changed_text(&req.ship_address),
            ship_contact: changed_text(&req.ship_contact),
            ship_phone: changed_text(&req.ship_phone),
            currency: req.currency,
            exchange_rate,
            shipping_fee: money(req.shipping_fee, INVALID_SHIPPING_FEE)?,
            discount_amount: money(req.discount_amount, INVALID_DISCOUNT)?,
            notes: changed_text(&req.notes),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo
                .update(id, req.revision, patch, &actor.audit_id())
                .await?,
            Op::Update,
        )?;
        tracing::info!(actor = %actor.audit_id(), so_id = %id, "đã sửa đơn bán hàng");
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<SalesOrderDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), so_id = %id, "đã xoá đơn bán nháp");
        Ok(())
    }

    pub async fn add_line(
        &self,
        _granted: Granted<SalesOrderUpdate>,
        actor: &Actor,
        so_id: Uuid,
        req: SoLineRequest,
    ) -> Result<SalesOrderDetailResponse, AppError> {
        let line = new_line(req)?;
        let detail = map_write(
            self.repo.add_line(so_id, line, &actor.audit_id()).await?,
            Op::EditLines,
        )?;
        tracing::info!(actor = %actor.audit_id(), so_id = %so_id, "đã thêm dòng đơn bán");
        Ok(detail.into())
    }

    pub async fn update_line(
        &self,
        _granted: Granted<SalesOrderUpdate>,
        actor: &Actor,
        so_id: Uuid,
        line_id: Uuid,
        req: UpdateSoLineRequest,
    ) -> Result<SalesOrderDetailResponse, AppError> {
        let patch = SoLinePatch {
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
            notes: changed_text(&req.notes),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        if let (Some(qty), Some(price)) = (patch.ordered_qty, patch.unit_price) {
            check_line_amount(qty, price, patch.vat_rate_pct.unwrap_or_default())?;
        }
        let detail = map_write(
            self.repo
                .update_line(so_id, line_id, patch, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), so_id = %so_id, line_id = %line_id, "đã sửa dòng đơn bán"
        );
        Ok(detail.into())
    }

    pub async fn delete_line(
        &self,
        _granted: Granted<SalesOrderUpdate>,
        actor: &Actor,
        so_id: Uuid,
        line_id: Uuid,
    ) -> Result<(), AppError> {
        map_write(
            self.repo
                .delete_line(so_id, line_id, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), so_id = %so_id, line_id = %line_id, "đã xoá dòng đơn bán"
        );
        Ok(())
    }

    pub async fn reorder_lines(
        &self,
        _granted: Granted<SalesOrderUpdate>,
        actor: &Actor,
        so_id: Uuid,
        req: ReorderLinesRequest,
    ) -> Result<SalesOrderDetailResponse, AppError> {
        let detail = map_write(
            self.repo
                .reorder_lines(so_id, req.line_ids, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), so_id = %so_id,
            "đã sắp xếp lại dòng đơn bán"
        );
        Ok(detail.into())
    }

    pub async fn confirm(
        &self,
        _granted: Granted<SalesOrderConfirm>,
        actor: &Actor,
        id: Uuid,
        req: RevisionRequest,
    ) -> Result<SalesOrderDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo
                .confirm(id, req.revision, user, &actor.audit_id())
                .await?,
            Op::Confirm,
        )?;
        tracing::info!(actor = %actor.audit_id(), so_id = %id, "đã xác nhận đơn bán");
        Ok(detail.into())
    }

    pub async fn cancel(
        &self,
        _granted: Granted<SalesOrderConfirm>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<SalesOrderDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(SO_CANCEL_REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), so_id = %id, "đã huỷ đơn bán");
        Ok(detail.into())
    }

    pub async fn close(
        &self,
        _granted: Granted<SalesOrderConfirm>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<SalesOrderDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(SO_CLOSE_REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo.close(id, user, reason, &actor.audit_id()).await?,
            Op::Close,
        )?;
        tracing::info!(actor = %actor.audit_id(), so_id = %id, "đã đóng đơn bán giao thiếu");
        Ok(detail.into())
    }

    pub async fn reopen(
        &self,
        _granted: Granted<SalesOrderConfirm>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<SalesOrderDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo.reopen(id, user, &actor.audit_id()).await?,
            Op::Reopen,
        )?;
        tracing::info!(actor = %actor.audit_id(), so_id = %id, "đã mở lại đơn bán");
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::sales_order::{SalesOrderDetail, SalesOrderRecord, SoLineAvailability},
        pagination::{PageRequest, Paged},
        repositories::{RepoError, sales::SalesOrderFilter},
    };
    use rust_decimal::Decimal;
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        errors::VND_RATE_MUST_BE_ONE,
        services::purchasing::purchase_order::{
            INVALID_VAT, LINE_AMOUNT_TOO_LARGE, USD_RATE_REQUIRED,
        },
    };

    #[derive(Default)]
    struct FakeOrders {
        created: Mutex<Vec<NewSalesOrder>>,
        patches: Mutex<Vec<(i32, SalesOrderPatch)>>,
        revisions: Mutex<Vec<i32>>,
        reasons: Mutex<Vec<String>>,
        result: Option<SoWrite<()>>,
    }

    impl FakeOrders {
        fn answer<T>(&self) -> SoWrite<T> {
            match self.result.clone().unwrap_or(SoWrite::NotFound) {
                SoWrite::Done(()) => panic!("fake không dựng chi tiết đơn"),
                SoWrite::NotFound => SoWrite::NotFound,
                SoWrite::LineNotFound => SoWrite::LineNotFound,
                SoWrite::LinesChanged => SoWrite::LinesChanged,
                SoWrite::Stale => SoWrite::Stale,
                SoWrite::WrongStatus(s) => SoWrite::WrongStatus(s),
                SoWrite::CustomerNotFound => SoWrite::CustomerNotFound,
                SoWrite::CustomerInactive => SoWrite::CustomerInactive,
                SoWrite::LinesRejected(r) => SoWrite::LinesRejected(r),
                SoWrite::NoLines => SoWrite::NoLines,
                SoWrite::NegativeTotal => SoWrite::NegativeTotal,
                SoWrite::HasDeliveries => SoWrite::HasDeliveries,
                SoWrite::DraftIssues(n) => SoWrite::DraftIssues(n),
            }
        }
    }

    impl SalesOrderRepo for FakeOrders {
        async fn list(
            &self,
            _: &SalesOrderFilter,
            _: PageRequest,
        ) -> Result<Paged<SalesOrderRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<SalesOrderDetail>, RepoError> {
            Ok(None)
        }
        async fn availability(
            &self,
            _: Uuid,
        ) -> Result<Option<Vec<SoLineAvailability>>, RepoError> {
            Ok(None)
        }
        async fn create(
            &self,
            order: NewSalesOrder,
            _: &str,
        ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
            self.created.lock().unwrap().push(order);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            revision: i32,
            patch: SalesOrderPatch,
            _: &str,
        ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
            self.patches.lock().unwrap().push((revision, patch));
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<SoWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn add_line(
            &self,
            _: Uuid,
            _: NewSoLine,
            _: &str,
        ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn update_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: SoLinePatch,
            _: &str,
        ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn delete_line(&self, _: Uuid, _: Uuid, _: &str) -> Result<SoWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn reorder_lines(
            &self,
            _: Uuid,
            _: Vec<Uuid>,
            _: &str,
        ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn confirm(
            &self,
            _: Uuid,
            revision: i32,
            _: Uuid,
            _: &str,
        ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
            self.revisions.lock().unwrap().push(revision);
            Ok(self.answer())
        }
        async fn cancel(
            &self,
            _: Uuid,
            _: Uuid,
            reason: String,
            _: &str,
        ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
            self.reasons.lock().unwrap().push(reason);
            Ok(self.answer())
        }
        async fn close(
            &self,
            _: Uuid,
            _: Uuid,
            reason: String,
            _: &str,
        ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
            self.reasons.lock().unwrap().push(reason);
            Ok(self.answer())
        }
        async fn reopen(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<SoWrite<SalesOrderDetail>, RepoError> {
            Ok(self.answer())
        }
    }

    fn service(result: Option<SoWrite<()>>) -> SalesOrderService<FakeOrders> {
        SalesOrderService::new(FakeOrders {
            result,
            ..Default::default()
        })
    }

    fn user() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
    }

    fn create_req(body: Value) -> CreateSalesOrderRequest {
        let mut base = json!({"customer_id": Uuid::now_v7()});
        base.as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    fn line(qty: &str, price: &str, vat: Option<&str>) -> Value {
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

    fn conflict(err: AppError) -> String {
        match err {
            AppError::Conflict(m) => m,
            other => panic!("cần 409, nhận {other:?}"),
        }
    }

    #[tokio::test]
    async fn create_needs_a_user_and_fills_defaults() {
        let svc = service(None);
        let err = svc
            .create(grant(), &Actor::System, create_req(json!({})))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Forbidden(m) if m == SO_USER_REQUIRED));

        let actor = user();
        let _ = svc
            .create(
                grant(),
                &actor,
                create_req(json!({
                    "lines": [line("2.500", "1000", None)],
                    "ship_address": " 12 Lê Lợi ", "notes": "  "
                })),
            )
            .await;
        let created = svc.repo.created.lock().unwrap();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].currency, Currency::Vnd);
        assert_eq!(created[0].exchange_rate, Decimal::ONE);
        assert_eq!(created[0].ship_address.as_deref(), Some("12 Lê Lợi"));
        assert_eq!(created[0].notes, None);
        assert_eq!(Some(created[0].created_by), actor.user_id());
        assert_eq!(created[0].lines[0].ordered_qty.to_string(), "2.5");
    }

    #[tokio::test]
    async fn create_checks_money_dates_and_lines() {
        let svc = service(None);
        for (body, message) in [
            (json!({"exchange_rate": 2}), VND_RATE_MUST_BE_ONE),
            (json!({"currency": "USD"}), USD_RATE_REQUIRED),
            (json!({"shipping_fee": "-1"}), INVALID_SHIPPING_FEE),
            (json!({"discount_amount": "0.001"}), INVALID_DISCOUNT),
            (
                json!({"order_date": "2026-12-17", "expected_delivery_date": "2026-12-16"}),
                EXPECTED_DATE_BEFORE_ORDER,
            ),
            (json!({"lines": [line("0", "1", None)]}), INVALID_QTY),
            (
                json!({"lines": [line("1", "-1", None)]}),
                INVALID_UNIT_PRICE,
            ),
            (
                json!({"lines": [line("1", "1", Some("100.01"))]}),
                INVALID_VAT,
            ),
            (
                json!({"lines": [line("999999999999", "10000", None)]}),
                LINE_AMOUNT_TOO_LARGE,
            ),
        ] {
            let err = svc
                .create(grant(), &user(), create_req(body.clone()))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message, "{body}");
        }
        assert!(svc.repo.created.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn update_passes_revision_and_tells_stale_from_wrong_status() {
        let patch =
            |body: Value| -> UpdateSalesOrderRequest { serde_json::from_value(body).unwrap() };
        let id = Uuid::now_v7();

        let svc = service(Some(SoWrite::Stale));
        let err = svc
            .update(grant(), &user(), id, patch(json!({"revision": 3})))
            .await
            .unwrap_err();
        assert_eq!(validation(err), NOTHING_TO_UPDATE);
        let err = svc
            .update(
                grant(),
                &user(),
                id,
                patch(json!({"revision": 3, "ship_phone": null})),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Stale(m) if m == SO_STALE),
            "{err:?}"
        );
        {
            let patches = svc.repo.patches.lock().unwrap();
            assert_eq!(patches.len(), 1);
            assert_eq!(patches[0].0, 3);
            assert_eq!(patches[0].1.ship_phone, Some(None));
        }

        let svc = service(Some(SoWrite::WrongStatus(SoStatus::PartiallyDelivered)));
        let err = svc
            .update(
                grant(),
                &user(),
                id,
                patch(json!({"revision": 3, "shipping_fee": 1})),
            )
            .await
            .unwrap_err();
        assert_eq!(conflict(err), OPEN_SO_EDITABLE_FIELDS);
    }

    #[tokio::test]
    async fn confirm_sends_the_revision_seen_by_the_user() {
        let svc = service(Some(SoWrite::Stale));
        let err = svc
            .confirm(
                grant(),
                &user(),
                Uuid::now_v7(),
                RevisionRequest { revision: 7 },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Stale(m) if m == SO_STALE),
            "{err:?}"
        );
        assert_eq!(*svc.repo.revisions.lock().unwrap(), [7]);

        let svc = service(Some(SoWrite::LinesRejected(vec![
            (1, SoLineRejection::ItemInactive),
            (3, SoLineRejection::UomNotUsable),
        ])));
        let err = svc
            .confirm(
                grant(),
                &user(),
                Uuid::now_v7(),
                RevisionRequest { revision: 1 },
            )
            .await
            .unwrap_err();
        let m = validation(err);
        assert!(m.starts_with("Dòng 1: hàng hoá đang tắt; Dòng 3: "), "{m}");
    }

    #[tokio::test]
    async fn cancel_and_close_need_a_reason_and_name_draft_issues() {
        let reason = |text: &str| ReasonRequest {
            reason: text.into(),
        };
        let id = Uuid::now_v7();
        let svc = service(Some(SoWrite::DraftIssues(vec![
            "GI2612-0001".into(),
            "GI2612-0002".into(),
        ])));
        let err = svc
            .cancel(grant(), &user(), id, reason("  "))
            .await
            .unwrap_err();
        assert_eq!(validation(err), SO_CANCEL_REASON_REQUIRED);
        let err = svc
            .close(grant(), &user(), id, reason(""))
            .await
            .unwrap_err();
        assert_eq!(validation(err), SO_CLOSE_REASON_REQUIRED);
        assert!(svc.repo.reasons.lock().unwrap().is_empty());

        let err = svc
            .close(grant(), &user(), id, reason(" Khách ngừng lấy "))
            .await
            .unwrap_err();
        let m = conflict(err);
        assert!(m.contains("GI2612-0001, GI2612-0002"), "{m}");
        assert_eq!(*svc.repo.reasons.lock().unwrap(), ["Khách ngừng lấy"]);

        let svc = service(Some(SoWrite::HasDeliveries));
        let err = svc
            .cancel(grant(), &user(), id, reason("x"))
            .await
            .unwrap_err();
        assert_eq!(conflict(err), SO_HAS_DELIVERIES);
    }
}
