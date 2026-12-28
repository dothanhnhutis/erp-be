use chrono::{DateTime, Duration, Utc};
use domain::{
    entities::{stock::StockDocStatus, stock_adjustment::AdjustmentReason},
    permissions::{
        StockAdjustmentCreate, StockAdjustmentDelete, StockAdjustmentPost, StockAdjustmentUpdate,
        StockAdjustmentView,
    },
    repositories::stock_adjustment::{
        AdjustmentLinePatch, AdjustmentLineRejection, AdjustmentWrite, NewAdjustmentLine,
        NewStockAdjustment, StockAdjustmentPatch, StockAdjustmentRepo,
    },
};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{
    CANCEL_REASON_REQUIRED, bins_counting_error, doc_status_label, not_enough_stock_error,
    shortfall_error,
};
use crate::{
    authz::{Actor, Granted},
    dto::{
        line_order::ReorderLinesRequest,
        pagination::Page,
        purchasing::MAX_LINES_PER_REQUEST,
        stock::CancelStockDocRequest,
        stock_adjustment::{
            AdjustmentLineRequest, CreateStockAdjustmentRequest, StockAdjustmentDetailResponse,
            StockAdjustmentListQuery, StockAdjustmentResponse, UpdateAdjustmentLineRequest,
            UpdateStockAdjustmentRequest,
        },
    },
    errors::{AppError, LINES_CHANGED},
    services::{
        master_data::{DecimalLimit, check_decimal, normalize_optional_text},
        purchasing::purchase_order::TOO_MANY_LINES,
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const ADJUSTMENT_NOT_FOUND: &str = "Không tìm thấy phiếu điều chỉnh tồn";
pub const ADJUSTMENT_LINE_NOT_FOUND: &str = "Không tìm thấy dòng trong phiếu điều chỉnh tồn";
pub const USER_REQUIRED: &str =
    "Chỉ người dùng đăng nhập mới lập, ghi sổ hoặc huỷ phiếu điều chỉnh tồn";
pub const ADJUSTED_AT_IN_FUTURE: &str = "Thời điểm điều chỉnh không được sau hiện tại";
pub const INVALID_QTY_DELTA: &str =
    "Lượng điều chỉnh phải khác 0, tối đa 12 chữ số phần nguyên và 6 chữ số thập phân";
pub const NO_LINES: &str = "Phiếu chưa có dòng nào";
pub const ONLY_DRAFT_DELETABLE: &str = "Chỉ xoá được phiếu nháp; phiếu đã ghi sổ hãy huỷ";
pub const ONLY_DRAFT_LINES_EDITABLE: &str = "Chỉ sửa được dòng của phiếu nháp";

const CLOCK_SKEW_MINUTES: i64 = 5;

const DELTA_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 6,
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

fn reason_label(r: AdjustmentReason) -> &'static str {
    match r {
        AdjustmentReason::Damage => "hỏng",
        AdjustmentReason::Loss => "mất / hao hụt",
        AdjustmentReason::Found => "tìm thấy",
        AdjustmentReason::Expired => "hết hạn",
        AdjustmentReason::Other => "khác",
    }
}

fn rejection_reason(r: AdjustmentLineRejection) -> String {
    use AdjustmentLineRejection::*;
    match r {
        LotNotFound => "lô không tồn tại".into(),
        BinNotFound => "vị trí không tồn tại".into(),
        BinInactive => "vị trí, khu vực hoặc kho đang tắt (không tăng tồn vào đây được)".into(),
        BinZoneMismatch => "khu vực của vị trí không dành cho loại hàng này".into(),
        WrongDirection(reason) => {
            let direction = if reason == AdjustmentReason::Found {
                "tăng"
            } else {
                "giảm"
            };
            format!(
                "lý do \"{}\" chỉ {direction} tồn (lượng điều chỉnh sai dấu)",
                reason_label(reason)
            )
        }
        BinCounting => "vị trí đang kiểm kê".into(),
        BeforeLotReceived => {
            "thời điểm điều chỉnh trước lúc nhận lô (sửa thời điểm của phiếu)".into()
        }
    }
}

fn lines_message(rejected: &[(i32, AdjustmentLineRejection)]) -> String {
    rejected
        .iter()
        .map(|(no, r)| format!("Dòng {no}: {}", rejection_reason(*r)))
        .collect::<Vec<_>>()
        .join("; ")
}

fn map_write<T>(written: AdjustmentWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        AdjustmentWrite::Done(value) => Ok(value),
        AdjustmentWrite::NotFound => Err(AppError::NotFound(ADJUSTMENT_NOT_FOUND.into())),
        AdjustmentWrite::LineNotFound => Err(AppError::NotFound(ADJUSTMENT_LINE_NOT_FOUND.into())),
        AdjustmentWrite::LinesChanged => Err(AppError::Conflict(LINES_CHANGED.into())),
        AdjustmentWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        AdjustmentWrite::LinesRejected(rejected) => {
            Err(AppError::Validation(lines_message(&rejected)))
        }
        AdjustmentWrite::NoLines => Err(AppError::Validation(NO_LINES.into())),
        AdjustmentWrite::Shortfall(short) => Err(match op {
            Op::Cancel => shortfall_error("huỷ phiếu", &short),
            _ => not_enough_stock_error(&short),
        }),
        AdjustmentWrite::BinsCounting(bins) => Err(bins_counting_error("huỷ phiếu", bins)),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

fn check_adjusted_at(at: DateTime<Utc>) -> Result<DateTime<Utc>, AppError> {
    if at > Utc::now() + Duration::minutes(CLOCK_SKEW_MINUTES) {
        return Err(AppError::Validation(ADJUSTED_AT_IN_FUTURE.into()));
    }
    Ok(at)
}

fn qty_delta(value: Decimal) -> Result<Decimal, AppError> {
    let abs = check_decimal(value.abs(), DELTA_LIMIT, INVALID_QTY_DELTA)?;
    Ok(if value.is_sign_negative() { -abs } else { abs })
}

fn new_line(req: AdjustmentLineRequest) -> Result<NewAdjustmentLine, AppError> {
    Ok(NewAdjustmentLine {
        lot_id: req.lot_id,
        storage_bin_id: req.storage_bin_id,
        qty_delta_base: qty_delta(req.qty_delta_base)?,
        notes: req.notes.as_deref().and_then(normalize_optional_text),
    })
}

pub struct StockAdjustmentService<R: StockAdjustmentRepo> {
    repo: R,
}

impl<R: StockAdjustmentRepo> StockAdjustmentService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<StockAdjustmentView>,
        query: StockAdjustmentListQuery,
    ) -> Result<Page<StockAdjustmentResponse>, AppError> {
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
        _granted: Granted<StockAdjustmentView>,
        id: Uuid,
    ) -> Result<StockAdjustmentDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(ADJUSTMENT_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<StockAdjustmentCreate>,
        actor: &Actor,
        req: CreateStockAdjustmentRequest,
    ) -> Result<StockAdjustmentDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        if req.lines.len() > MAX_LINES_PER_REQUEST {
            return Err(AppError::Validation(TOO_MANY_LINES.into()));
        }
        let adjustment = NewStockAdjustment {
            adjusted_at: req.adjusted_at.map(check_adjusted_at).transpose()?,
            reason_code: req.reason_code,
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
            self.repo.create(adjustment, &actor.audit_id()).await?,
            Op::Update,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), adjustment_id = %detail.adjustment.id,
            adjustment_number = %detail.adjustment.adjustment_number,
            lines = detail.lines.len(), "đã tạo phiếu điều chỉnh tồn"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<StockAdjustmentUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateStockAdjustmentRequest,
    ) -> Result<StockAdjustmentDetailResponse, AppError> {
        let patch = StockAdjustmentPatch {
            adjusted_at: req.adjusted_at.map(check_adjusted_at).transpose()?,
            reason_code: req.reason_code,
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
        tracing::info!(actor = %actor.audit_id(), adjustment_id = %id, "đã sửa phiếu điều chỉnh tồn");
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<StockAdjustmentDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(
            actor = %actor.audit_id(), adjustment_id = %id, "đã xoá phiếu điều chỉnh tồn nháp"
        );
        Ok(())
    }

    pub async fn add_line(
        &self,
        _granted: Granted<StockAdjustmentUpdate>,
        actor: &Actor,
        adjustment_id: Uuid,
        req: AdjustmentLineRequest,
    ) -> Result<StockAdjustmentDetailResponse, AppError> {
        let line = new_line(req)?;
        let detail = map_write(
            self.repo
                .add_line(adjustment_id, line, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), adjustment_id = %adjustment_id,
            "đã thêm dòng phiếu điều chỉnh tồn"
        );
        Ok(detail.into())
    }

    pub async fn update_line(
        &self,
        _granted: Granted<StockAdjustmentUpdate>,
        actor: &Actor,
        adjustment_id: Uuid,
        line_id: Uuid,
        req: UpdateAdjustmentLineRequest,
    ) -> Result<StockAdjustmentDetailResponse, AppError> {
        let patch = AdjustmentLinePatch {
            qty_delta_base: req.qty_delta_base.map(qty_delta).transpose()?,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo
                .update_line(adjustment_id, line_id, patch, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), adjustment_id = %adjustment_id, line_id = %line_id,
            "đã sửa dòng phiếu điều chỉnh tồn"
        );
        Ok(detail.into())
    }

    pub async fn delete_line(
        &self,
        _granted: Granted<StockAdjustmentUpdate>,
        actor: &Actor,
        adjustment_id: Uuid,
        line_id: Uuid,
    ) -> Result<(), AppError> {
        map_write(
            self.repo
                .delete_line(adjustment_id, line_id, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), adjustment_id = %adjustment_id, line_id = %line_id,
            "đã xoá dòng phiếu điều chỉnh tồn"
        );
        Ok(())
    }

    pub async fn reorder_lines(
        &self,
        _granted: Granted<StockAdjustmentUpdate>,
        actor: &Actor,
        adjustment_id: Uuid,
        req: ReorderLinesRequest,
    ) -> Result<StockAdjustmentDetailResponse, AppError> {
        let detail = map_write(
            self.repo
                .reorder_lines(adjustment_id, req.line_ids, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), adjustment_id = %adjustment_id,
            "đã sắp xếp lại dòng phiếu điều chỉnh tồn"
        );
        Ok(detail.into())
    }

    pub async fn post(
        &self,
        _granted: Granted<StockAdjustmentPost>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<StockAdjustmentDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(self.repo.post(id, user, &actor.audit_id()).await?, Op::Post)?;
        tracing::info!(
            actor = %actor.audit_id(), adjustment_id = %id, lines = detail.lines.len(),
            "đã ghi sổ phiếu điều chỉnh tồn"
        );
        Ok(detail.into())
    }

    pub async fn cancel(
        &self,
        _granted: Granted<StockAdjustmentPost>,
        actor: &Actor,
        id: Uuid,
        req: CancelStockDocRequest,
    ) -> Result<StockAdjustmentDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(CANCEL_REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), adjustment_id = %id, "đã huỷ phiếu điều chỉnh tồn");
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::stock_adjustment::{StockAdjustmentDetail, StockAdjustmentRecord},
        pagination::{PageRequest, Paged},
        repositories::{RepoError, stock_adjustment::StockAdjustmentFilter},
    };
    use serde_json::json;

    use super::*;

    #[derive(Default)]
    struct FakeAdjustments {
        created: Mutex<Vec<NewStockAdjustment>>,
        line_patches: Mutex<Vec<AdjustmentLinePatch>>,
        result: Option<AdjustmentWrite<()>>,
    }

    impl FakeAdjustments {
        fn answer<T>(&self) -> AdjustmentWrite<T> {
            match self.result.clone().unwrap_or(AdjustmentWrite::NotFound) {
                AdjustmentWrite::Done(()) => panic!("fake không dựng chi tiết phiếu"),
                AdjustmentWrite::NotFound => AdjustmentWrite::NotFound,
                AdjustmentWrite::LineNotFound => AdjustmentWrite::LineNotFound,
                AdjustmentWrite::LinesChanged => AdjustmentWrite::LinesChanged,
                AdjustmentWrite::WrongStatus(s) => AdjustmentWrite::WrongStatus(s),
                AdjustmentWrite::LinesRejected(r) => AdjustmentWrite::LinesRejected(r),
                AdjustmentWrite::NoLines => AdjustmentWrite::NoLines,
                AdjustmentWrite::Shortfall(s) => AdjustmentWrite::Shortfall(s),
                AdjustmentWrite::BinsCounting(b) => AdjustmentWrite::BinsCounting(b),
            }
        }
    }

    impl StockAdjustmentRepo for FakeAdjustments {
        async fn list(
            &self,
            _: &StockAdjustmentFilter,
            _: PageRequest,
        ) -> Result<Paged<StockAdjustmentRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<StockAdjustmentDetail>, RepoError> {
            Ok(None)
        }
        async fn create(
            &self,
            a: NewStockAdjustment,
            _: &str,
        ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
            self.created.lock().unwrap().push(a);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            _: StockAdjustmentPatch,
            _: &str,
        ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<AdjustmentWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn add_line(
            &self,
            _: Uuid,
            _: NewAdjustmentLine,
            _: &str,
        ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn update_line(
            &self,
            _: Uuid,
            _: Uuid,
            patch: AdjustmentLinePatch,
            _: &str,
        ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
            self.line_patches.lock().unwrap().push(patch);
            Ok(self.answer())
        }
        async fn delete_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<AdjustmentWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn reorder_lines(
            &self,
            _: Uuid,
            _: Vec<Uuid>,
            _: &str,
        ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn post(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn cancel(
            &self,
            _: Uuid,
            _: Uuid,
            _: String,
            _: &str,
        ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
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

    #[tokio::test]
    async fn deltas_keep_sign_and_respect_limits() {
        let svc = StockAdjustmentService::new(FakeAdjustments::default());
        let actor = user();
        let line = |q: &str| {
            json!({"lot_id": Uuid::now_v7(), "storage_bin_id": Uuid::now_v7(),
                   "qty_delta_base": q})
        };
        let req = |lines: Vec<serde_json::Value>| {
            serde_json::from_value::<CreateStockAdjustmentRequest>(
                json!({"reason_code": "OTHER", "lines": lines}),
            )
            .unwrap()
        };
        for bad in ["0", "-0.0000001", "1000000000000"] {
            let err = svc
                .create(grant(), &actor, req(vec![line(bad)]))
                .await
                .unwrap_err();
            assert_eq!(validation(err), INVALID_QTY_DELTA, "{bad}");
        }
        let _ = svc
            .create(grant(), &actor, req(vec![line("-2.500"), line("0.000001")]))
            .await;
        let created = svc.repo.created.lock().unwrap();
        let qtys: Vec<String> = created[0]
            .lines
            .iter()
            .map(|l| l.qty_delta_base.to_string())
            .collect();
        assert_eq!(qtys, ["-2.5", "0.000001"]);
    }

    #[tokio::test]
    async fn direction_errors_name_the_reason() {
        let svc = StockAdjustmentService::new(FakeAdjustments {
            result: Some(AdjustmentWrite::LinesRejected(vec![
                (
                    1,
                    AdjustmentLineRejection::WrongDirection(AdjustmentReason::Found),
                ),
                (
                    2,
                    AdjustmentLineRejection::WrongDirection(AdjustmentReason::Damage),
                ),
            ])),
            ..Default::default()
        });
        let m = validation(
            svc.post(grant(), &user(), Uuid::now_v7())
                .await
                .unwrap_err(),
        );
        assert_eq!(
            m,
            "Dòng 1: lý do \"tìm thấy\" chỉ tăng tồn (lượng điều chỉnh sai dấu); \
             Dòng 2: lý do \"hỏng\" chỉ giảm tồn (lượng điều chỉnh sai dấu)"
        );
        let err = svc
            .update_line(
                grant(),
                &user(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                serde_json::from_value(json!({})).unwrap(),
            )
            .await
            .unwrap_err();
        assert_eq!(validation(err), NOTHING_TO_UPDATE);
        assert!(svc.repo.line_patches.lock().unwrap().is_empty());
    }
}
