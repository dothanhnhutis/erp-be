use chrono::{DateTime, Duration, Utc};
use domain::{
    entities::{customer_return::ReturnDecision, stock::StockDocStatus},
    permissions::{
        CustomerReturnCreate, CustomerReturnDelete, CustomerReturnPost, CustomerReturnUpdate,
        CustomerReturnView, LotQc,
    },
    repositories::customer_return::{
        CustomerReturnLinePatch, CustomerReturnPatch, CustomerReturnRepo, LineDecision,
        NewCustomerReturn, NewCustomerReturnLine, ReturnLineRejection, ReturnWrite, Returnable,
    },
};
use uuid::Uuid;

use super::{changed_text, new_text};
use crate::{
    authz::{Actor, Granted},
    dto::{
        customer_return::{
            CreateCustomerReturnRequest, CustomerReturnDetailResponse, CustomerReturnLineRequest,
            CustomerReturnListQuery, CustomerReturnResponse, ReturnDecisionRequest,
            ReturnableLineResponse, ReturnableQuery, UpdateCustomerReturnLineRequest,
            UpdateCustomerReturnRequest,
        },
        line_order::ReorderLinesRequest,
        pagination::Page,
        purchasing::MAX_LINES_PER_REQUEST,
        sales::{ReasonRequest, RevisionRequest},
    },
    errors::{AppError, LINES_CHANGED},
    services::{
        master_data::{check_decimal, normalize_optional_text},
        purchasing::purchase_order::{INVALID_QTY, QTY_LIMIT, TOO_MANY_LINES},
        stock::{
            CANCEL_REASON_REQUIRED, bins_counting_error, check_date_range, doc_status_label,
            issue::ISSUE_NOT_FOUND, lot::lot_status_label, shortfall_error,
        },
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const RETURN_NOT_FOUND: &str = "Không tìm thấy phiếu khách trả hàng";
pub const RETURN_LINE_NOT_FOUND: &str = "Không tìm thấy dòng trong phiếu khách trả hàng";
pub const RETURN_STALE: &str =
    "Phiếu trả đã được người khác sửa sau khi bạn mở; hãy tải lại để xem bản mới";
pub const RETURN_USER_REQUIRED: &str =
    "Chỉ người dùng đăng nhập mới lập, ghi sổ, huỷ hoặc kết luận phiếu khách trả hàng";
pub const RETURN_REASON_REQUIRED: &str = "Vui lòng nhập lý do khách trả (tối đa 500 ký tự)";
pub const RETURN_NO_LINES: &str = "Phiếu chưa có dòng nào";
pub const RETURNED_AT_IN_FUTURE: &str = "Thời điểm nhận hàng trả không được sau hiện tại";
pub const RETURNED_BEFORE_ISSUED: &str =
    "Thời điểm nhận hàng trả không được trước thời điểm xuất kho của phiếu xuất";
pub const ISSUE_NOT_RETURNABLE: &str =
    "Chỉ nhận hàng trả theo phiếu xuất bán đã ghi sổ và có khách hàng";
pub const ONLY_DRAFT_RETURN_DELETABLE: &str = "Chỉ xoá được phiếu nháp; phiếu đã ghi sổ hãy huỷ";
pub const ONLY_DRAFT_RETURN_LINES_EDITABLE: &str = "Chỉ sửa được dòng của phiếu nháp";
pub const DECISION_REQUIRED: &str = "Chọn kết luận nhận lại hoặc loại bỏ";
pub const REJECT_NOTES_REQUIRED: &str = "Vui lòng ghi lý do loại bỏ hàng trả (tối đa 500 ký tự)";
pub const ALREADY_DECIDED: &str = "Dòng này đã có kết luận QC, không đổi lại được";
pub const RETURN_HAS_DECISIONS: &str = "Phiếu đã có dòng được QC kết luận nên không huỷ được nữa";

const CLOCK_SKEW_MINUTES: i64 = 5;

#[derive(Debug, Clone, Copy)]
enum Op {
    Update,
    Delete,
    EditLines,
    Post,
    Cancel,
    Decide,
}

fn wrong_status(op: Op, status: StockDocStatus) -> AppError {
    let label = doc_status_label(status);
    AppError::Conflict(match op {
        Op::Update => format!("Chỉ sửa được phiếu nháp (phiếu đang ở trạng thái {label})"),
        Op::Delete => ONLY_DRAFT_RETURN_DELETABLE.to_owned(),
        Op::EditLines => ONLY_DRAFT_RETURN_LINES_EDITABLE.to_owned(),
        Op::Post => format!("Chỉ ghi sổ được phiếu nháp (phiếu đang ở trạng thái {label})"),
        Op::Cancel => format!(
            "Chỉ huỷ được phiếu đã ghi sổ (phiếu đang ở trạng thái {label}); phiếu nháp hãy xoá"
        ),
        Op::Decide => format!(
            "Chỉ kết luận được hàng trả của phiếu đã ghi sổ (phiếu đang ở trạng thái {label})"
        ),
    })
}

fn rejection_reason(r: ReturnLineRejection) -> String {
    use ReturnLineRejection::*;
    match r {
        IssueLineNotFound => "dòng hàng không thuộc phiếu xuất này".into(),
        BinNotFound => "vị trí không tồn tại".into(),
        BinNotUsable => "vị trí (hoặc khu / kho của nó) đang tắt".into(),
        BinTypeNotAllowed => "hàng khách trả chỉ nhận vào vị trí loại hàng trả".into(),
        BinZoneMismatch => "khu vực của vị trí nhận không đúng loại hàng".into(),
        BinCounting => "vị trí đang kiểm kê".into(),
        UomNotUsable => "đơn vị tính không dùng được cho hàng hoá này \
             (chỉ đơn vị chính, đơn vị cùng nhóm hoặc đơn vị đã khai báo quy đổi)"
            .into(),
        FactorTooPrecise => {
            "đơn vị quá nhỏ so với đơn vị chính (hệ số quy đổi quá 6 chữ số thập phân)".into()
        }
        ExceedsIssued { returnable } => format!(
            "trả vượt số đã xuất (còn được trả {} theo đơn vị chính)",
            returnable.normalize()
        ),
    }
}

fn lines_message(rejected: &[(i32, ReturnLineRejection)]) -> String {
    rejected
        .iter()
        .map(|(no, r)| format!("Dòng {no}: {}", rejection_reason(*r)))
        .collect::<Vec<_>>()
        .join("; ")
}

fn map_write<T>(written: ReturnWrite<T>, op: Op) -> Result<T, AppError> {
    let action = match op {
        Op::Decide => "loại bỏ hàng trả",
        _ => "huỷ phiếu",
    };
    match written {
        ReturnWrite::Done(value) => Ok(value),
        ReturnWrite::NotFound => Err(AppError::NotFound(RETURN_NOT_FOUND.into())),
        ReturnWrite::LineNotFound => Err(AppError::NotFound(RETURN_LINE_NOT_FOUND.into())),
        ReturnWrite::LinesChanged => Err(AppError::Conflict(LINES_CHANGED.into())),
        ReturnWrite::Stale => Err(AppError::Stale(RETURN_STALE.into())),
        ReturnWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        ReturnWrite::IssueNotFound => Err(AppError::Validation(ISSUE_NOT_FOUND.into())),
        ReturnWrite::IssueNotReturnable => Err(AppError::Validation(ISSUE_NOT_RETURNABLE.into())),
        ReturnWrite::BeforeIssued => Err(AppError::Validation(RETURNED_BEFORE_ISSUED.into())),
        ReturnWrite::LinesRejected(rejected) => Err(AppError::Validation(lines_message(&rejected))),
        ReturnWrite::NoLines => Err(AppError::Validation(RETURN_NO_LINES.into())),
        ReturnWrite::AlreadyDecided => Err(AppError::Conflict(ALREADY_DECIDED.into())),
        ReturnWrite::HasDecisions => Err(AppError::Conflict(RETURN_HAS_DECISIONS.into())),
        ReturnWrite::LotNotReleased(status) => Err(AppError::Conflict(format!(
            "Lô đang ở trạng thái {}: chỉ nhận lại được hàng của lô đã duyệt; hãy xử lý lô trước \
             hoặc loại bỏ hàng trả",
            lot_status_label(status)
        ))),
        ReturnWrite::BinsCounting(bins) => Err(bins_counting_error(action, bins)),
        ReturnWrite::Shortfall(short) => Err(shortfall_error(action, &short)),
        ReturnWrite::HasCreditNotes(numbers) => Err(AppError::Conflict(format!(
            "Phiếu trả hàng đã được lập hoá đơn điều chỉnh giảm ({}); huỷ hoặc xoá hoá đơn \
             điều chỉnh trước rồi mới huỷ phiếu",
            numbers.join(", ")
        ))),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(RETURN_USER_REQUIRED.into()))
}

fn check_returned_at(at: DateTime<Utc>) -> Result<DateTime<Utc>, AppError> {
    if at > Utc::now() + Duration::minutes(CLOCK_SKEW_MINUTES) {
        return Err(AppError::Validation(RETURNED_AT_IN_FUTURE.into()));
    }
    Ok(at)
}

fn required_reason(reason: &str) -> Result<String, AppError> {
    normalize_optional_text(reason)
        .ok_or_else(|| AppError::Validation(RETURN_REASON_REQUIRED.into()))
}

fn new_line(req: CustomerReturnLineRequest) -> Result<NewCustomerReturnLine, AppError> {
    Ok(NewCustomerReturnLine {
        issue_line_id: req.issue_line_id,
        storage_bin_id: req.storage_bin_id,
        uom_id: req.uom_id,
        qty: check_decimal(req.qty, QTY_LIMIT, INVALID_QTY)?,
        notes: new_text(&req.notes),
    })
}

pub struct CustomerReturnService<R: CustomerReturnRepo> {
    repo: R,
}

impl<R: CustomerReturnRepo> CustomerReturnService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<CustomerReturnView>,
        query: CustomerReturnListQuery,
    ) -> Result<Page<CustomerReturnResponse>, AppError> {
        check_date_range(query.date_from, query.date_to)?;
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
        _granted: Granted<CustomerReturnView>,
        id: Uuid,
    ) -> Result<CustomerReturnDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(RETURN_NOT_FOUND.into()))
    }

    pub async fn returnable(
        &self,
        _granted: Granted<CustomerReturnView>,
        query: ReturnableQuery,
    ) -> Result<Vec<ReturnableLineResponse>, AppError> {
        match self.repo.returnable(query.issue_id).await? {
            Returnable::Lines(lines) => Ok(lines.into_iter().map(Into::into).collect()),
            Returnable::IssueNotFound => Err(AppError::NotFound(ISSUE_NOT_FOUND.into())),
            Returnable::IssueNotReturnable => {
                Err(AppError::Validation(ISSUE_NOT_RETURNABLE.into()))
            }
        }
    }

    pub async fn create(
        &self,
        _granted: Granted<CustomerReturnCreate>,
        actor: &Actor,
        req: CreateCustomerReturnRequest,
    ) -> Result<CustomerReturnDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        if req.lines.len() > MAX_LINES_PER_REQUEST {
            return Err(AppError::Validation(TOO_MANY_LINES.into()));
        }
        let ret = NewCustomerReturn {
            issue_id: req.issue_id,
            returned_at: req.returned_at.map(check_returned_at).transpose()?,
            reason: required_reason(&req.reason)?,
            notes: new_text(&req.notes),
            created_by,
            lines: req
                .lines
                .into_iter()
                .map(new_line)
                .collect::<Result<_, _>>()?,
        };
        let detail = map_write(self.repo.create(ret, &actor.audit_id()).await?, Op::Update)?;
        tracing::info!(
            actor = %actor.audit_id(), return_id = %detail.header.id,
            return_number = %detail.header.return_number, "đã lập phiếu khách trả hàng"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<CustomerReturnUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateCustomerReturnRequest,
    ) -> Result<CustomerReturnDetailResponse, AppError> {
        let patch = CustomerReturnPatch {
            returned_at: req.returned_at.map(check_returned_at).transpose()?,
            reason: req.reason.as_deref().map(required_reason).transpose()?,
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
        tracing::info!(actor = %actor.audit_id(), return_id = %id, "đã sửa phiếu khách trả hàng");
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<CustomerReturnDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), return_id = %id, "đã xoá phiếu khách trả nháp");
        Ok(())
    }

    pub async fn add_line(
        &self,
        _granted: Granted<CustomerReturnUpdate>,
        actor: &Actor,
        id: Uuid,
        req: CustomerReturnLineRequest,
    ) -> Result<CustomerReturnDetailResponse, AppError> {
        let line = new_line(req)?;
        let detail = map_write(
            self.repo.add_line(id, line, &actor.audit_id()).await?,
            Op::EditLines,
        )?;
        tracing::info!(actor = %actor.audit_id(), return_id = %id, "đã thêm dòng hàng trả");
        Ok(detail.into())
    }

    pub async fn update_line(
        &self,
        _granted: Granted<CustomerReturnUpdate>,
        actor: &Actor,
        id: Uuid,
        line_id: Uuid,
        req: UpdateCustomerReturnLineRequest,
    ) -> Result<CustomerReturnDetailResponse, AppError> {
        let patch = CustomerReturnLinePatch {
            storage_bin_id: req.storage_bin_id,
            uom_id: req.uom_id,
            qty: req
                .qty
                .map(|q| check_decimal(q, QTY_LIMIT, INVALID_QTY))
                .transpose()?,
            notes: changed_text(&req.notes),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo
                .update_line(id, line_id, patch, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), return_id = %id, line_id = %line_id, "đã sửa dòng hàng trả"
        );
        Ok(detail.into())
    }

    pub async fn delete_line(
        &self,
        _granted: Granted<CustomerReturnUpdate>,
        actor: &Actor,
        id: Uuid,
        line_id: Uuid,
    ) -> Result<(), AppError> {
        map_write(
            self.repo
                .delete_line(id, line_id, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), return_id = %id, line_id = %line_id, "đã xoá dòng hàng trả"
        );
        Ok(())
    }

    pub async fn reorder_lines(
        &self,
        _granted: Granted<CustomerReturnUpdate>,
        actor: &Actor,
        id: Uuid,
        req: ReorderLinesRequest,
    ) -> Result<CustomerReturnDetailResponse, AppError> {
        let detail = map_write(
            self.repo
                .reorder_lines(id, req.line_ids, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), return_id = %id,
            "đã sắp xếp lại dòng phiếu khách trả hàng"
        );
        Ok(detail.into())
    }

    pub async fn post(
        &self,
        _granted: Granted<CustomerReturnPost>,
        actor: &Actor,
        id: Uuid,
        req: RevisionRequest,
    ) -> Result<CustomerReturnDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo
                .post(id, req.revision, user, &actor.audit_id())
                .await?,
            Op::Post,
        )?;
        tracing::info!(actor = %actor.audit_id(), return_id = %id, "đã ghi sổ phiếu khách trả");
        Ok(detail.into())
    }

    pub async fn cancel(
        &self,
        _granted: Granted<CustomerReturnPost>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<CustomerReturnDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(CANCEL_REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), return_id = %id, "đã huỷ phiếu khách trả");
        Ok(detail.into())
    }

    pub async fn decide(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        line_id: Uuid,
        req: ReturnDecisionRequest,
    ) -> Result<CustomerReturnDetailResponse, AppError> {
        let user = user_id(actor)?;
        let notes = new_text(&req.notes);
        let decision = match req.decision {
            ReturnDecision::Pending => return Err(AppError::Validation(DECISION_REQUIRED.into())),
            ReturnDecision::Accepted => LineDecision::Accept { notes },
            ReturnDecision::Rejected => LineDecision::Reject {
                notes: notes.ok_or_else(|| AppError::Validation(REJECT_NOTES_REQUIRED.into()))?,
            },
        };
        let detail = map_write(
            self.repo
                .decide(id, line_id, decision, user, &actor.audit_id())
                .await?,
            Op::Decide,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), return_id = %id, line_id = %line_id,
            decision = req.decision.as_str(), "đã kết luận hàng khách trả"
        );
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::{
            customer_return::{CustomerReturnDetail, CustomerReturnRecord},
            stock::LotStatus,
        },
        pagination::{PageRequest, Paged},
        repositories::{RepoError, customer_return::CustomerReturnFilter},
    };
    use rust_decimal::Decimal;
    use serde_json::{Value, json};

    use super::*;

    #[derive(Default)]
    struct FakeReturns {
        created: Mutex<Vec<NewCustomerReturn>>,
        patches: Mutex<Vec<CustomerReturnPatch>>,
        decisions: Mutex<Vec<LineDecision>>,
    }

    impl CustomerReturnRepo for FakeReturns {
        async fn list(
            &self,
            _: &CustomerReturnFilter,
            _: PageRequest,
        ) -> Result<Paged<CustomerReturnRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<CustomerReturnDetail>, RepoError> {
            Ok(None)
        }
        async fn returnable(&self, _: Uuid) -> Result<Returnable, RepoError> {
            Ok(Returnable::IssueNotReturnable)
        }
        async fn create(
            &self,
            ret: NewCustomerReturn,
            _: &str,
        ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
            self.created.lock().unwrap().push(ret);
            Ok(ReturnWrite::IssueNotReturnable)
        }
        async fn update(
            &self,
            _: Uuid,
            _: i32,
            patch: CustomerReturnPatch,
            _: &str,
        ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(ReturnWrite::Stale)
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<ReturnWrite<()>, RepoError> {
            Ok(ReturnWrite::WrongStatus(StockDocStatus::Posted))
        }
        async fn add_line(
            &self,
            _: Uuid,
            _: NewCustomerReturnLine,
            _: &str,
        ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
            unreachable!()
        }
        async fn update_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: CustomerReturnLinePatch,
            _: &str,
        ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
            unreachable!()
        }
        async fn delete_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<ReturnWrite<()>, RepoError> {
            unreachable!()
        }
        async fn reorder_lines(
            &self,
            _: Uuid,
            _: Vec<Uuid>,
            _: &str,
        ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
            unreachable!()
        }
        async fn post(
            &self,
            _: Uuid,
            _: i32,
            _: Uuid,
            _: &str,
        ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
            Ok(ReturnWrite::NoLines)
        }
        async fn cancel(
            &self,
            _: Uuid,
            _: Uuid,
            _: String,
            _: &str,
        ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
            Ok(ReturnWrite::HasDecisions)
        }
        async fn decide(
            &self,
            _: Uuid,
            _: Uuid,
            decision: LineDecision,
            _: Uuid,
            _: &str,
        ) -> Result<ReturnWrite<CustomerReturnDetail>, RepoError> {
            self.decisions.lock().unwrap().push(decision);
            Ok(ReturnWrite::LotNotReleased(LotStatus::Quarantine))
        }
    }

    fn service() -> CustomerReturnService<FakeReturns> {
        CustomerReturnService::new(FakeReturns::default())
    }

    fn user() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    async fn create(
        svc: &CustomerReturnService<FakeReturns>,
        body: Value,
    ) -> Result<CustomerReturnDetailResponse, AppError> {
        let req = serde_json::from_value(body).unwrap();
        svc.create(Actor::System.require().unwrap(), &user(), req)
            .await
    }

    #[tokio::test]
    async fn create_needs_a_reason_a_positive_qty_and_a_past_time() {
        let svc = service();
        let line = |qty: &str| json!({"issue_line_id": Uuid::now_v7(), "storage_bin_id": Uuid::now_v7(), "qty": qty});
        for (body, want) in [
            (
                json!({"issue_id": Uuid::now_v7(), "reason": "  "}),
                RETURN_REASON_REQUIRED,
            ),
            (
                json!({"issue_id": Uuid::now_v7(), "reason": "x", "lines": [line("0")]}),
                INVALID_QTY,
            ),
            (
                json!({"issue_id": Uuid::now_v7(), "reason": "x",
                       "returned_at": Utc::now() + Duration::hours(1)}),
                RETURNED_AT_IN_FUTURE,
            ),
        ] {
            let err = create(&svc, body).await.unwrap_err();
            assert!(
                matches!(&err, AppError::Validation(m) if m == want),
                "{err:?}"
            );
        }
        assert!(svc.repo.created.lock().unwrap().is_empty());

        let body = json!({"issue_id": Uuid::now_v7(), "reason": " vỡ hộp ", "notes": " ",
                          "lines": [line("1.50")]});
        let err = create(&svc, body).await.unwrap_err();
        assert!(matches!(err, AppError::Validation(m) if m == ISSUE_NOT_RETURNABLE));
        let created = svc.repo.created.lock().unwrap();
        assert_eq!(created[0].reason, "vỡ hộp");
        assert_eq!(created[0].notes, None);
        assert_eq!(created[0].lines[0].qty, Decimal::new(15, 1));
    }

    #[tokio::test]
    async fn stale_edit_is_reported_and_reason_cannot_be_cleared() {
        let svc = service();
        let edit = |body: Value| {
            let req = serde_json::from_value(body).unwrap();
            let svc = &svc;
            async move {
                svc.update(
                    Actor::System.require().unwrap(),
                    &user(),
                    Uuid::now_v7(),
                    req,
                )
                .await
                .unwrap_err()
            }
        };
        let err = edit(json!({"revision": 1})).await;
        assert!(matches!(err, AppError::Validation(m) if m == NOTHING_TO_UPDATE));
        let err = edit(json!({"revision": 1, "reason": " "})).await;
        assert!(matches!(err, AppError::Validation(m) if m == RETURN_REASON_REQUIRED));
        let err = edit(json!({"revision": 1, "notes": null})).await;
        assert!(matches!(err, AppError::Stale(m) if m == RETURN_STALE));
        assert_eq!(svc.repo.patches.lock().unwrap()[0].notes, Some(None));
    }

    #[tokio::test]
    async fn rejecting_needs_notes_and_pending_is_not_a_decision() {
        let svc = service();
        let decide = |body: Value| {
            let req = serde_json::from_value(body).unwrap();
            let svc = &svc;
            async move {
                svc.decide(
                    Actor::System.require().unwrap(),
                    &user(),
                    Uuid::now_v7(),
                    Uuid::now_v7(),
                    req,
                )
                .await
                .unwrap_err()
            }
        };
        let err = decide(json!({"decision": "PENDING"})).await;
        assert!(matches!(err, AppError::Validation(m) if m == DECISION_REQUIRED));
        let err = decide(json!({"decision": "REJECTED", "notes": " "})).await;
        assert!(matches!(err, AppError::Validation(m) if m == REJECT_NOTES_REQUIRED));
        assert!(svc.repo.decisions.lock().unwrap().is_empty());
        let err = decide(json!({"decision": "ACCEPTED"})).await;
        assert!(
            matches!(&err, AppError::Conflict(m) if m.contains("chỉ nhận lại được hàng của lô")),
            "{err:?}"
        );
    }

    #[test]
    fn rejected_lines_are_named() {
        let text = lines_message(&[
            (1, ReturnLineRejection::BinTypeNotAllowed),
            (
                3,
                ReturnLineRejection::ExceedsIssued {
                    returnable: Decimal::new(2500, 3),
                },
            ),
        ]);
        assert_eq!(
            text,
            "Dòng 1: hàng khách trả chỉ nhận vào vị trí loại hàng trả; \
             Dòng 3: trả vượt số đã xuất (còn được trả 2.5 theo đơn vị chính)"
        );
    }
}
