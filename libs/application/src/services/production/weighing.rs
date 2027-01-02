use domain::{
    permissions::{ProductionOrderRelease, ProductionOrderView, StockIssueWeigh},
    repositories::weighing::{AbortInput, AbortLine, NewWeighing, WeighingRepo},
};
use uuid::Uuid;

use super::{
    QTY_LIMIT,
    order::{ORDER_NOT_FOUND, abort_result, reason},
};
use crate::{
    authz::{Actor, Granted},
    dto::{
        production::ProductionOrderDetailResponse,
        purchasing::MAX_LINES_PER_REQUEST,
        weighing::{AbortOrderRequest, WeighRequest, WeighingOutcomeResponse, WeighingResponse},
    },
    errors::AppError,
    services::{
        master_data::{DecimalLimit, check_decimal},
        stock::issue::weighing_result,
    },
};

pub const WEIGH_USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới cân nguyên liệu hoặc huỷ mẻ";
pub const INVALID_WEIGHT: &str =
    "Số cân phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 3 chữ số thập phân";
pub const INVALID_RETURN_WEIGHT: &str =
    "Lượng trả kho phải từ 0 trở lên, tối đa 12 chữ số phần nguyên và 3 chữ số thập phân";
pub const TOO_MANY_ABORT_LINES: &str = "Mẻ có quá nhiều lần cân để huỷ một lần (tối đa 500)";

const RETURN_LIMIT: DecimalLimit = DecimalLimit {
    allow_zero: true,
    ..QTY_LIMIT
};

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(WEIGH_USER_REQUIRED.into()))
}

pub struct WeighingService<R: WeighingRepo> {
    repo: R,
}

impl<R: WeighingRepo> WeighingService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn get(
        &self,
        _granted: Granted<ProductionOrderView>,
        order_id: Uuid,
    ) -> Result<WeighingResponse, AppError> {
        self.repo
            .find(order_id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(ORDER_NOT_FOUND.into()))
    }

    pub async fn weigh(
        &self,
        _granted: Granted<StockIssueWeigh>,
        actor: &Actor,
        order_id: Uuid,
        req: WeighRequest,
    ) -> Result<WeighingOutcomeResponse, AppError> {
        let user = user_id(actor)?;
        let weighing = NewWeighing {
            lot_id: req.lot_id,
            storage_bin_id: req.storage_bin_id,
            uom_id: req.uom_id,
            qty: check_decimal(req.qty, QTY_LIMIT, INVALID_WEIGHT)?,
            material_id: req.material_id,
        };
        let outcome = weighing_result(
            self.repo
                .weigh(order_id, user, weighing, &actor.audit_id())
                .await?,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), order_id = %order_id, line_id = %outcome.line_id,
            "đã cân nguyên liệu cho lệnh sản xuất"
        );
        Ok(outcome.into())
    }

    pub async fn undo(
        &self,
        _granted: Granted<StockIssueWeigh>,
        actor: &Actor,
        order_id: Uuid,
        line_id: Uuid,
    ) -> Result<WeighingResponse, AppError> {
        let user = user_id(actor)?;
        let view = weighing_result(
            self.repo
                .undo(order_id, line_id, user, &actor.audit_id())
                .await?,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), order_id = %order_id, line_id = %line_id,
            "đã bỏ một lần cân"
        );
        Ok(view.into())
    }

    pub async fn close(
        &self,
        _granted: Granted<StockIssueWeigh>,
        actor: &Actor,
        order_id: Uuid,
    ) -> Result<WeighingResponse, AppError> {
        let user = user_id(actor)?;
        let view = weighing_result(self.repo.close(order_id, user, &actor.audit_id()).await?)?;
        tracing::info!(actor = %actor.audit_id(), order_id = %order_id, "đã kết thúc đợt cân");
        Ok(view.into())
    }

    pub async fn abort(
        &self,
        _granted: Granted<ProductionOrderRelease>,
        actor: &Actor,
        order_id: Uuid,
        req: AbortOrderRequest,
    ) -> Result<ProductionOrderDetailResponse, AppError> {
        let user_id = user_id(actor)?;
        let reason = reason(&req.reason)?;
        if req.lines.len() > MAX_LINES_PER_REQUEST {
            return Err(AppError::Validation(TOO_MANY_ABORT_LINES.into()));
        }
        let lines = req
            .lines
            .into_iter()
            .map(|l| {
                Ok(AbortLine {
                    issue_line_id: l.issue_line_id,
                    return_qty: check_decimal(l.return_qty, RETURN_LIMIT, INVALID_RETURN_WEIGHT)?,
                    storage_bin_id: l.storage_bin_id,
                })
            })
            .collect::<Result<_, AppError>>()?;
        let input = AbortInput {
            user_id,
            reason,
            lines,
        };
        let detail = abort_result(self.repo.abort(order_id, input, &actor.audit_id()).await?)?;
        tracing::info!(
            actor = %actor.audit_id(), order_id = %order_id, losses = detail.losses.len(),
            "đã huỷ mẻ đang cân"
        );
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use domain::{
        entities::{
            production::{ProductionOrderDetail, ProductionOrderStatus},
            weighing::{WeighingOutcome, WeighingView},
        },
        repositories::{
            RepoError,
            production::{OrderProblem, OrderWrite},
            stock_issue::{IssueLineRejection, IssueWrite},
        },
    };

    use super::*;
    use crate::services::stock::{CANCEL_REASON_REQUIRED, issue::NO_OPEN_WEIGHING};

    fn user() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
    }

    struct Fake;

    impl WeighingRepo for Fake {
        async fn find(&self, _: Uuid) -> Result<Option<WeighingView>, RepoError> {
            Ok(None)
        }
        async fn weigh(
            &self,
            _: Uuid,
            _: Uuid,
            _: NewWeighing,
            _: &str,
        ) -> Result<IssueWrite<WeighingOutcome>, RepoError> {
            Ok(IssueWrite::LinesRejected(vec![(
                0,
                IssueLineRejection::PackagingNotWeighed,
            )]))
        }
        async fn undo(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<IssueWrite<WeighingView>, RepoError> {
            Ok(IssueWrite::LineNotFound)
        }
        async fn close(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<IssueWrite<WeighingView>, RepoError> {
            Ok(IssueWrite::NoOpenWeighing)
        }
        async fn abort(
            &self,
            _: Uuid,
            input: AbortInput,
            _: &str,
        ) -> Result<OrderWrite<ProductionOrderDetail>, RepoError> {
            Ok(if input.lines.is_empty() {
                OrderWrite::WrongStatus(ProductionOrderStatus::Completed)
            } else {
                OrderWrite::Rejected(vec![OrderProblem::AbortLinesChanged])
            })
        }
    }

    fn service() -> WeighingService<Fake> {
        WeighingService::new(Fake)
    }

    fn weigh(qty: &str) -> WeighRequest {
        WeighRequest {
            lot_id: Uuid::now_v7(),
            storage_bin_id: Uuid::now_v7(),
            uom_id: None,
            qty: qty.parse().unwrap(),
            material_id: None,
        }
    }

    fn abort(reason: &str, returns: &[&str]) -> AbortOrderRequest {
        AbortOrderRequest {
            reason: reason.into(),
            lines: returns
                .iter()
                .map(|q| crate::dto::weighing::AbortLineRequest {
                    issue_line_id: Uuid::now_v7(),
                    return_qty: q.parse().unwrap(),
                    storage_bin_id: None,
                })
                .collect(),
        }
    }

    fn message(e: AppError) -> String {
        match e {
            AppError::Validation(m) | AppError::Conflict(m) | AppError::Forbidden(m) => m,
            other => panic!("lỗi khác: {other:?}"),
        }
    }

    #[tokio::test]
    async fn weights_are_checked_before_saving() {
        let (s, actor, id) = (service(), user(), Uuid::now_v7());
        for qty in ["0", "-1", "1.2345"] {
            let e = s.weigh(grant(), &actor, id, weigh(qty)).await.unwrap_err();
            assert_eq!(message(e), INVALID_WEIGHT);
        }
        let e = s.weigh(grant(), &actor, id, weigh("1")).await.unwrap_err();
        assert_eq!(message(e), "Lệnh đóng gói không có bước cân nguyên liệu");
        let e = s
            .weigh(grant(), &Actor::System, id, weigh("1"))
            .await
            .unwrap_err();
        assert_eq!(message(e), WEIGH_USER_REQUIRED);
        let e = s.close(grant(), &actor, id).await.unwrap_err();
        assert_eq!(message(e), NO_OPEN_WEIGHING);
    }

    #[tokio::test]
    async fn aborting_needs_a_reason_and_fresh_numbers() {
        let (s, actor, id) = (service(), user(), Uuid::now_v7());
        let run = async |req| message(s.abort(grant(), &actor, id, req).await.unwrap_err());
        assert_eq!(run(abort("  ", &[])).await, CANCEL_REASON_REQUIRED);
        assert_eq!(run(abort("hỏng", &["-1"])).await, INVALID_RETURN_WEIGHT);
        assert!(run(abort("hỏng", &["0"])).await.contains("vừa thay đổi"));
        assert!(run(abort("hỏng", &[])).await.contains("đã hoàn thành"));
    }
}
