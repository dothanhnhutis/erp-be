use std::collections::HashSet;

use domain::{
    entities::production_plan::{PlanAction, PlanStatus},
    permissions::{ProductionOrderCreate, ProductionOrderView, PurchaseOrderCreate},
    repositories::production_plan::{
        NewPlanLine, PlanInput, PlanLineProblem, PlanPurchaseLine, PlanPurchaseProblem,
        PlanPurchaseWrite, PlanWrite, ProductionPlanRepo,
    },
};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{BASE_QTY_LIMIT, QTY_LIMIT};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        production_plan::{
            ConfirmPlanRequest, DraftPurchaseOrderResponse, PlanDetailResponse, PlanLineRequest,
            PlanListQuery, PlanMaterialResponse, PlanPurchaseRequest, PlanRequest,
            PlanRequirementsResponse, PlanResponse,
        },
        purchasing::MAX_LINES_PER_REQUEST,
    },
    errors::AppError,
    excel::{Column, Export, ExportFile, Sheet, labels},
    services::master_data::{check_decimal, normalize_optional_text},
};

pub const PLAN_NOT_FOUND: &str = "Không tìm thấy kế hoạch sản xuất";
pub const USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới lập hoặc chốt kế hoạch sản xuất";
pub const LINES_REQUIRED: &str = "Kế hoạch phải có ít nhất một dòng sản phẩm cần sản xuất";
pub const TOO_MANY_LINES: &str = "Kế hoạch tối đa 100 dòng sản phẩm";
pub const INVALID_QTY: &str =
    "Số lượng cần sản xuất phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 3 chữ số thập phân";
pub const REVISION_REQUIRED: &str = "Thiếu số phiên bản của kế hoạch; tải lại trang rồi lưu lại";
pub const PLAN_STALE: &str =
    "Kế hoạch vừa được người khác sửa; tải bản mới rồi sửa lại để không ghi đè";
pub const PLAN_IS_DRAFT: &str = "Kế hoạch còn nháp; chốt kế hoạch trước khi tạo đơn mua";
pub const PLAN_IS_CONFIRMED: &str = "Kế hoạch đã chốt, không sửa hay xoá được nữa";
pub const PLAN_IS_CANCELLED: &str = "Kế hoạch đã huỷ";
pub const PURCHASE_LINES_REQUIRED: &str = "Chọn ít nhất một hàng cần mua";
pub const TOO_MANY_PURCHASE_LINES: &str = "Mỗi lần tạo tối đa 500 dòng đơn mua";
pub const DUPLICATE_PURCHASE_ITEM: &str = "Mỗi hàng chỉ được chọn một lần";
pub const INVALID_PURCHASE_QTY: &str =
    "Số lượng mua phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 6 chữ số thập phân";

const MAX_PLAN_LINES: usize = 100;

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

fn status_message(status: PlanStatus) -> &'static str {
    match status {
        PlanStatus::Draft => PLAN_IS_DRAFT,
        PlanStatus::Confirmed => PLAN_IS_CONFIRMED,
        PlanStatus::Cancelled => PLAN_IS_CANCELLED,
    }
}

pub(crate) fn line_problem_message(line: i32, p: PlanLineProblem) -> String {
    let what = match p {
        PlanLineProblem::BomNotFound => "không tìm thấy công thức",
        PlanLineProblem::BomNotActive => "công thức không ở trạng thái đang dùng",
        PlanLineProblem::BomNotInEffect => {
            "công thức không có hiệu lực vào ngày dự kiến sản xuất; chọn bản đang hiệu lực \
             vào ngày đó"
        }
        PlanLineProblem::UomNotUsable => "đơn vị tính không dùng được cho hàng này",
        PlanLineProblem::FactorTooPrecise => {
            "hệ số quy đổi của đơn vị có quá nhiều chữ số thập phân"
        }
    };
    format!("Dòng {line}: {what}")
}

pub(crate) fn purchase_problem_message(item: &str, p: PlanPurchaseProblem) -> String {
    let what = match p {
        PlanPurchaseProblem::NotInPlan => "không có trong danh sách nhu cầu của kế hoạch",
        PlanPurchaseProblem::NotPurchasable => {
            "là hàng tự sản xuất hoặc không mua được theo đơn vị này"
        }
        PlanPurchaseProblem::VendorNotFound => "không tìm thấy nhà cung cấp",
        PlanPurchaseProblem::VendorInactive => "nhà cung cấp đã ngưng giao dịch",
        PlanPurchaseProblem::NotSupplied => {
            "nhà cung cấp chưa được gán mặt hàng này (thêm ở trang nhà cung cấp)"
        }
        PlanPurchaseProblem::ItemInactive => "hàng đã ngưng sử dụng",
        PlanPurchaseProblem::QtyTooSmall => "số lượng mua phải lớn hơn 0",
    };
    format!("{item}: {what}")
}

fn map_write<T>(written: PlanWrite<T>) -> Result<T, AppError> {
    match written {
        PlanWrite::Done(v) => Ok(v),
        PlanWrite::NotFound => Err(AppError::NotFound(PLAN_NOT_FOUND.into())),
        PlanWrite::WrongStatus(s) => Err(AppError::Conflict(status_message(s).into())),
        PlanWrite::Stale => Err(AppError::Conflict(PLAN_STALE.into())),
        PlanWrite::NoLines => Err(AppError::Validation(LINES_REQUIRED.into())),
        PlanWrite::LinesRejected(problems) => Err(AppError::Validation(
            problems
                .into_iter()
                .map(|(line, p)| line_problem_message(line, p))
                .collect::<Vec<_>>()
                .join("; "),
        )),
    }
}

fn plan_line(req: PlanLineRequest) -> Result<NewPlanLine, AppError> {
    Ok(NewPlanLine {
        bom_id: req.bom_id,
        qty: check_decimal(req.qty, QTY_LIMIT, INVALID_QTY)?,
        uom_id: req.uom_id,
        planned_date: req.planned_date,
        notes: req.notes.as_deref().and_then(normalize_optional_text),
    })
}

pub(crate) fn plan_input(req: PlanRequest) -> Result<PlanInput, AppError> {
    if req.lines.is_empty() {
        return Err(AppError::Validation(LINES_REQUIRED.into()));
    }
    if req.lines.len() > MAX_PLAN_LINES {
        return Err(AppError::Validation(TOO_MANY_LINES.into()));
    }
    Ok(PlanInput {
        title: req.title.as_deref().and_then(normalize_optional_text),
        include_incoming: req.include_incoming.unwrap_or(true),
        include_min_stock: req.include_min_stock.unwrap_or(true),
        notes: req.notes.as_deref().and_then(normalize_optional_text),
        lines: req
            .lines
            .into_iter()
            .map(plan_line)
            .collect::<Result<_, _>>()?,
    })
}

pub(crate) fn purchase_lines(req: PlanPurchaseRequest) -> Result<Vec<PlanPurchaseLine>, AppError> {
    if req.lines.is_empty() {
        return Err(AppError::Validation(PURCHASE_LINES_REQUIRED.into()));
    }
    if req.lines.len() > MAX_LINES_PER_REQUEST {
        return Err(AppError::Validation(TOO_MANY_PURCHASE_LINES.into()));
    }
    let mut seen = HashSet::new();
    req.lines
        .into_iter()
        .map(|l| {
            if !seen.insert(l.item_id) {
                return Err(AppError::Validation(DUPLICATE_PURCHASE_ITEM.into()));
            }
            Ok(PlanPurchaseLine {
                item_id: l.item_id,
                vendor_id: l.vendor_id,
                qty_base: check_decimal(l.qty_base, BASE_QTY_LIMIT, INVALID_PURCHASE_QTY)?,
            })
        })
        .collect()
}

fn action_label(a: PlanAction) -> &'static str {
    match a {
        PlanAction::Buy => "Mua",
        PlanAction::Make => "Sản xuất thêm",
        PlanAction::NoBom => "Chưa có công thức",
    }
}

fn in_unit(m: &PlanMaterialResponse, qty: Decimal) -> Decimal {
    match &m.unit {
        Some(u) if u.base_per_unit > Decimal::ZERO => {
            (qty / u.base_per_unit).round_dp(6).normalize()
        }
        _ => qty,
    }
}

fn material_columns() -> Vec<Column<PlanMaterialResponse>> {
    type Row = PlanMaterialResponse;
    vec![
        Column::text("Mã hàng", 16.0, |r: &Row| r.item.code.clone()),
        Column::text("Tên hàng", 36.0, |r: &Row| r.item.name.clone()),
        Column::text("Loại", 16.0, |r: &Row| {
            labels::item_type(r.item.item_type)
        }),
        Column::text("Cách đáp ứng", 18.0, |r: &Row| action_label(r.action)),
        Column::text("Đơn vị", 10.0, |r: &Row| {
            r.unit
                .as_ref()
                .map_or_else(|| r.item.base_uom_code.clone(), |u| u.code.clone())
        }),
        Column::number("Cần dùng", 14.0, |r: &Row| in_unit(r, r.required)),
        Column::number("Tồn dùng được", 14.0, |r: &Row| {
            in_unit(r, r.available)
        }),
        Column::number("Chờ QC", 12.0, |r: &Row| in_unit(r, r.quarantine)),
        Column::number("Đang về", 12.0, |r: &Row| in_unit(r, r.incoming)),
        Column::number("Tồn tối thiểu", 14.0, |r: &Row| {
            in_unit(r, r.min_stock)
        }),
        Column::number("Thiếu", 14.0, |r: &Row| in_unit(r, r.shortage)),
        Column::number("Đề nghị", 14.0, |r: &Row| in_unit(r, r.suggested)),
        Column::number("Đã đặt từ kế hoạch", 16.0, |r: &Row| {
            in_unit(r, r.ordered)
        }),
        Column::number("Còn phải đặt", 14.0, |r: &Row| {
            in_unit(r, r.remaining)
        }),
        Column::text("Nhà cung cấp đề xuất", 30.0, |r: &Row| {
            r.suggested_vendor
                .as_ref()
                .map(|v| format!("{} – {}", v.code, v.name))
        }),
        Column::money(
            "Giá gần nhất / đơn vị (chưa VAT)",
            20.0,
            |r: &Row| {
                r.last_purchase.as_ref().map(|l| {
                    r.unit.as_ref().map_or(l.price_base_vnd, |u| {
                        (l.price_base_vnd * u.base_per_unit).round_dp(0)
                    })
                })
            },
        ),
        Column::money("Ước tính (chưa VAT)", 18.0, |r: &Row| r.estimated_vnd),
        Column::money("Ước tính (có VAT)", 18.0, |r: &Row| {
            r.estimated_vnd_with_vat
        }),
    ]
}

pub struct ProductionPlanService<R: ProductionPlanRepo> {
    repo: R,
}

impl<R: ProductionPlanRepo> ProductionPlanService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<ProductionOrderView>,
        query: PlanListQuery,
    ) -> Result<Page<PlanResponse>, AppError> {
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
    ) -> Result<PlanDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(PLAN_NOT_FOUND.into()))
    }

    pub async fn requirements(
        &self,
        _granted: Granted<ProductionOrderView>,
        id: Uuid,
    ) -> Result<PlanRequirementsResponse, AppError> {
        self.repo
            .requirements(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(PLAN_NOT_FOUND.into()))
    }

    pub async fn export(
        &self,
        _granted: Granted<ProductionOrderView>,
        id: Uuid,
    ) -> Result<ExportFile, AppError> {
        let export = Export::begin("ke-hoach-san-xuat").await?;
        let reqs: PlanRequirementsResponse = self
            .repo
            .requirements(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(PLAN_NOT_FOUND.into()))?;
        let (make, buy): (Vec<_>, Vec<_>) = reqs
            .materials
            .into_iter()
            .partition(|m| m.action == PlanAction::Make);
        export
            .finish(vec![
                Sheet::new("Cần mua", material_columns(), buy),
                Sheet::new("Cần sản xuất thêm", material_columns(), make),
            ])
            .await
    }

    pub async fn create(
        &self,
        _granted: Granted<ProductionOrderCreate>,
        actor: &Actor,
        req: PlanRequest,
    ) -> Result<PlanDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        let input = plan_input(req)?;
        let detail = map_write(
            self.repo
                .create(input, created_by, &actor.audit_id())
                .await?,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), plan_id = %detail.plan.id,
            plan_number = %detail.plan.plan_number, "đã lập kế hoạch sản xuất"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<ProductionOrderCreate>,
        actor: &Actor,
        id: Uuid,
        req: PlanRequest,
    ) -> Result<PlanDetailResponse, AppError> {
        let revision = req
            .revision
            .ok_or_else(|| AppError::Validation(REVISION_REQUIRED.into()))?;
        let input = plan_input(req)?;
        Ok(map_write(
            self.repo
                .update(id, revision, input, &actor.audit_id())
                .await?,
        )?
        .into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<ProductionOrderCreate>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?)
    }

    pub async fn confirm(
        &self,
        _granted: Granted<ProductionOrderCreate>,
        actor: &Actor,
        id: Uuid,
        req: ConfirmPlanRequest,
    ) -> Result<PlanDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo
                .confirm(id, req.revision, user, &actor.audit_id())
                .await?,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), plan_id = %id, "đã chốt kế hoạch sản xuất"
        );
        Ok(detail.into())
    }

    pub async fn cancel(
        &self,
        _granted: Granted<ProductionOrderCreate>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<PlanDetailResponse, AppError> {
        let user = user_id(actor)?;
        Ok(map_write(self.repo.cancel(id, user, &actor.audit_id()).await?)?.into())
    }

    pub async fn create_purchase_orders(
        &self,
        _granted: Granted<ProductionOrderCreate>,
        _purchase: Granted<PurchaseOrderCreate>,
        actor: &Actor,
        id: Uuid,
        req: PlanPurchaseRequest,
    ) -> Result<Vec<DraftPurchaseOrderResponse>, AppError> {
        let user = user_id(actor)?;
        let lines = purchase_lines(req)?;
        match self
            .repo
            .create_purchase_orders(id, lines, user, &actor.audit_id())
            .await?
        {
            PlanPurchaseWrite::Done(created) => {
                tracing::info!(
                    actor = %actor.audit_id(), plan_id = %id, count = created.len(),
                    "đã tạo đơn mua nháp từ kế hoạch sản xuất"
                );
                Ok(created.into_iter().map(Into::into).collect())
            }
            PlanPurchaseWrite::NotFound => Err(AppError::NotFound(PLAN_NOT_FOUND.into())),
            PlanPurchaseWrite::WrongStatus(s) => Err(AppError::Conflict(status_message(s).into())),
            PlanPurchaseWrite::Rejected(problems) => Err(AppError::Validation(
                problems
                    .iter()
                    .map(|(item, p)| purchase_problem_message(item, *p))
                    .collect::<Vec<_>>()
                    .join("; "),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use chrono::NaiveDate;

    use super::*;
    use crate::dto::production_plan::PlanPurchaseLineRequest;

    fn dec(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    fn validation(err: AppError) -> String {
        match err {
            AppError::Validation(m) => m,
            other => panic!("cần lỗi dữ liệu: {other:?}"),
        }
    }

    fn request(lines: Vec<PlanLineRequest>) -> PlanRequest {
        PlanRequest {
            revision: None,
            title: Some("  ".into()),
            include_incoming: None,
            include_min_stock: Some(false),
            notes: None,
            lines,
        }
    }

    fn line(qty: &str) -> PlanLineRequest {
        PlanLineRequest {
            bom_id: Uuid::nil(),
            qty: dec(qty),
            uom_id: None,
            planned_date: NaiveDate::from_ymd_opt(2027, 1, 5).unwrap(),
            notes: Some(" ".into()),
        }
    }

    #[test]
    fn plan_input_checks_lines_and_defaults() {
        assert_eq!(
            validation(plan_input(request(vec![])).unwrap_err()),
            LINES_REQUIRED
        );
        assert_eq!(
            validation(plan_input(request(vec![line("0")])).unwrap_err()),
            INVALID_QTY
        );
        assert_eq!(
            validation(plan_input(request(vec![line("1.2345")])).unwrap_err()),
            INVALID_QTY
        );
        let many = (0..=MAX_PLAN_LINES).map(|_| line("1")).collect();
        assert_eq!(
            validation(plan_input(request(many)).unwrap_err()),
            TOO_MANY_LINES
        );
        let input = plan_input(request(vec![line("1000")])).unwrap();
        assert_eq!(input.title, None);
        assert!(input.include_incoming);
        assert!(!input.include_min_stock);
        assert_eq!(input.lines[0].notes, None);
    }

    #[test]
    fn purchase_lines_refuse_duplicates_and_bad_quantities() {
        let req = |items: Vec<(u128, &str)>| PlanPurchaseRequest {
            lines: items
                .into_iter()
                .map(|(item, qty)| PlanPurchaseLineRequest {
                    item_id: Uuid::from_u128(item),
                    vendor_id: Uuid::nil(),
                    qty_base: dec(qty),
                })
                .collect(),
        };
        assert_eq!(
            validation(purchase_lines(req(vec![])).unwrap_err()),
            PURCHASE_LINES_REQUIRED
        );
        assert_eq!(
            validation(purchase_lines(req(vec![(1, "1"), (1, "2")])).unwrap_err()),
            DUPLICATE_PURCHASE_ITEM
        );
        assert_eq!(
            validation(purchase_lines(req(vec![(1, "-1")])).unwrap_err()),
            INVALID_PURCHASE_QTY
        );
        assert_eq!(purchase_lines(req(vec![(1, "20.8")])).unwrap().len(), 1);
    }

    #[test]
    fn problems_read_in_vietnamese() {
        assert_eq!(
            line_problem_message(2, PlanLineProblem::BomNotActive),
            "Dòng 2: công thức không ở trạng thái đang dùng"
        );
        assert_eq!(
            purchase_problem_message("GLY", PlanPurchaseProblem::VendorInactive),
            "GLY: nhà cung cấp đã ngưng giao dịch"
        );
        assert!(matches!(
            map_write::<()>(PlanWrite::WrongStatus(PlanStatus::Confirmed)),
            Err(AppError::Conflict(m)) if m == PLAN_IS_CONFIRMED
        ));
        assert!(matches!(
            map_write::<()>(PlanWrite::LinesRejected(vec![
                (1, PlanLineProblem::BomNotFound),
                (3, PlanLineProblem::UomNotUsable),
            ])),
            Err(AppError::Validation(m))
                if m == "Dòng 1: không tìm thấy công thức; \
                         Dòng 3: đơn vị tính không dùng được cho hàng này"
        ));
    }
}
