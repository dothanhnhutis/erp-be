use chrono::{DateTime, Duration, Utc};
use domain::{
    entities::stock::{LotStatus, StockDocStatus},
    permissions::{
        StockTransferCreate, StockTransferDelete, StockTransferPost, StockTransferUpdate,
        StockTransferView,
    },
    repositories::stock_transfer::{
        NewStockTransfer, NewTransferLine, StockTransferPatch, StockTransferRepo,
        TransferLinePatch, TransferLineRejection, TransferWrite,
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
        line_order::ReorderLinesRequest,
        pagination::Page,
        purchasing::MAX_LINES_PER_REQUEST,
        stock::CancelStockDocRequest,
        stock_transfer::{
            CreateStockTransferRequest, StockTransferDetailResponse, StockTransferListQuery,
            StockTransferResponse, TransferLineRequest, UpdateStockTransferRequest,
            UpdateTransferLineRequest,
        },
    },
    errors::{AppError, LINES_CHANGED},
    services::{
        master_data::{DecimalLimit, check_decimal, normalize_optional_text},
        purchasing::purchase_order::{INVALID_QTY, TOO_MANY_LINES},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const TRANSFER_NOT_FOUND: &str = "Không tìm thấy phiếu chuyển kho";
pub const TRANSFER_LINE_NOT_FOUND: &str = "Không tìm thấy dòng trong phiếu chuyển kho";
pub const USER_REQUIRED: &str =
    "Chỉ người dùng đăng nhập mới lập, ghi sổ hoặc huỷ phiếu chuyển kho";
pub const TRANSFERRED_AT_IN_FUTURE: &str = "Thời điểm chuyển kho không được sau hiện tại";
pub const NO_LINES: &str = "Phiếu chưa có dòng nào";
pub const ONLY_DRAFT_DELETABLE: &str = "Chỉ xoá được phiếu nháp; phiếu đã ghi sổ hãy huỷ";
pub const ONLY_DRAFT_LINES_EDITABLE: &str = "Chỉ sửa được dòng của phiếu nháp";

const CLOCK_SKEW_MINUTES: i64 = 5;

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

fn allowed_destination(status: LotStatus) -> &'static str {
    match status {
        LotStatus::Quarantine => "vị trí tạm trữ",
        LotStatus::Released => "vị trí bảo quản",
        LotStatus::Rejected => "khu hàng trả về hoặc loại bỏ",
        LotStatus::Retest => "vị trí bảo quản hoặc tạm trữ",
    }
}

fn rejection_reason(r: TransferLineRejection) -> String {
    match r {
        TransferLineRejection::LotNotFound => "lô không tồn tại".into(),
        TransferLineRejection::FromBinNotFound => "vị trí đi không tồn tại".into(),
        TransferLineRejection::ToBinNotFound => "vị trí đến không tồn tại".into(),
        TransferLineRejection::SameBin => "vị trí đến trùng vị trí đi".into(),
        TransferLineRejection::ToBinInactive => {
            "vị trí đến, khu vực hoặc kho của nó đang tắt".into()
        }
        TransferLineRejection::ToBinZoneMismatch => {
            "khu vực của vị trí đến không dành cho loại hàng này".into()
        }
        TransferLineRejection::ToBinTypeMismatch(status) => format!(
            "lô đang ở trạng thái {} chỉ chuyển được tới {}",
            lot_status_label(status),
            allowed_destination(status)
        ),
        TransferLineRejection::BinCounting => "vị trí đi hoặc đến đang kiểm kê".into(),
        TransferLineRejection::UomNotUsable => "đơn vị tính không dùng được cho hàng hoá này \
             (chỉ đơn vị chính, đơn vị cùng nhóm hoặc đơn vị đã khai báo quy đổi)"
            .into(),
        TransferLineRejection::FactorTooPrecise => {
            "đơn vị quá nhỏ so với đơn vị chính (hệ số quy đổi quá 6 chữ số thập phân)".into()
        }
        TransferLineRejection::BeforeLotReceived => {
            "thời điểm chuyển kho trước lúc nhận lô (sửa thời điểm chuyển của phiếu)".into()
        }
    }
}

fn lines_message(rejected: &[(i32, TransferLineRejection)]) -> String {
    rejected
        .iter()
        .map(|(no, r)| format!("Dòng {no}: {}", rejection_reason(*r)))
        .collect::<Vec<_>>()
        .join("; ")
}

fn map_write<T>(written: TransferWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        TransferWrite::Done(value) => Ok(value),
        TransferWrite::NotFound => Err(AppError::NotFound(TRANSFER_NOT_FOUND.into())),
        TransferWrite::LineNotFound => Err(AppError::NotFound(TRANSFER_LINE_NOT_FOUND.into())),
        TransferWrite::LinesChanged => Err(AppError::Conflict(LINES_CHANGED.into())),
        TransferWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        TransferWrite::LinesRejected(rejected) => {
            Err(AppError::Validation(lines_message(&rejected)))
        }
        TransferWrite::NoLines => Err(AppError::Validation(NO_LINES.into())),
        TransferWrite::Shortfall(short) => Err(match op {
            Op::Cancel => shortfall_error("huỷ phiếu", &short),
            _ => not_enough_stock_error(&short),
        }),
        TransferWrite::BinsCounting(bins) => Err(bins_counting_error("huỷ phiếu", bins)),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

fn check_transferred_at(at: DateTime<Utc>) -> Result<DateTime<Utc>, AppError> {
    if at > Utc::now() + Duration::minutes(CLOCK_SKEW_MINUTES) {
        return Err(AppError::Validation(TRANSFERRED_AT_IN_FUTURE.into()));
    }
    Ok(at)
}

fn qty(value: Decimal) -> Result<Decimal, AppError> {
    check_decimal(value, QTY_LIMIT, INVALID_QTY)
}

fn new_line(req: TransferLineRequest) -> Result<NewTransferLine, AppError> {
    Ok(NewTransferLine {
        lot_id: req.lot_id,
        from_bin_id: req.from_bin_id,
        to_bin_id: req.to_bin_id,
        uom_id: req.uom_id,
        qty: qty(req.qty)?,
        notes: req.notes.as_deref().and_then(normalize_optional_text),
    })
}

pub struct StockTransferService<R: StockTransferRepo> {
    repo: R,
}

impl<R: StockTransferRepo> StockTransferService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<StockTransferView>,
        query: StockTransferListQuery,
    ) -> Result<Page<StockTransferResponse>, AppError> {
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
        _granted: Granted<StockTransferView>,
        id: Uuid,
    ) -> Result<StockTransferDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(TRANSFER_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<StockTransferCreate>,
        actor: &Actor,
        req: CreateStockTransferRequest,
    ) -> Result<StockTransferDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        if req.lines.len() > MAX_LINES_PER_REQUEST {
            return Err(AppError::Validation(TOO_MANY_LINES.into()));
        }
        let transfer = NewStockTransfer {
            transferred_at: req.transferred_at.map(check_transferred_at).transpose()?,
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
            self.repo.create(transfer, &actor.audit_id()).await?,
            Op::Update,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), transfer_id = %detail.transfer.id,
            transfer_number = %detail.transfer.transfer_number, lines = detail.lines.len(),
            "đã tạo phiếu chuyển kho"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<StockTransferUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateStockTransferRequest,
    ) -> Result<StockTransferDetailResponse, AppError> {
        let patch = StockTransferPatch {
            transferred_at: req.transferred_at.map(check_transferred_at).transpose()?,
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
        tracing::info!(actor = %actor.audit_id(), transfer_id = %id, "đã sửa phiếu chuyển kho");
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<StockTransferDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), transfer_id = %id, "đã xoá phiếu chuyển kho nháp");
        Ok(())
    }

    pub async fn add_line(
        &self,
        _granted: Granted<StockTransferUpdate>,
        actor: &Actor,
        transfer_id: Uuid,
        req: TransferLineRequest,
    ) -> Result<StockTransferDetailResponse, AppError> {
        let line = new_line(req)?;
        let detail = map_write(
            self.repo
                .add_line(transfer_id, line, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), transfer_id = %transfer_id, "đã thêm dòng phiếu chuyển kho"
        );
        Ok(detail.into())
    }

    pub async fn update_line(
        &self,
        _granted: Granted<StockTransferUpdate>,
        actor: &Actor,
        transfer_id: Uuid,
        line_id: Uuid,
        req: UpdateTransferLineRequest,
    ) -> Result<StockTransferDetailResponse, AppError> {
        let patch = TransferLinePatch {
            from_bin_id: req.from_bin_id,
            to_bin_id: req.to_bin_id,
            uom_id: req.uom_id,
            qty: req.qty.map(qty).transpose()?,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo
                .update_line(transfer_id, line_id, patch, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), transfer_id = %transfer_id, line_id = %line_id,
            "đã sửa dòng phiếu chuyển kho"
        );
        Ok(detail.into())
    }

    pub async fn delete_line(
        &self,
        _granted: Granted<StockTransferUpdate>,
        actor: &Actor,
        transfer_id: Uuid,
        line_id: Uuid,
    ) -> Result<(), AppError> {
        map_write(
            self.repo
                .delete_line(transfer_id, line_id, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), transfer_id = %transfer_id, line_id = %line_id,
            "đã xoá dòng phiếu chuyển kho"
        );
        Ok(())
    }

    pub async fn reorder_lines(
        &self,
        _granted: Granted<StockTransferUpdate>,
        actor: &Actor,
        transfer_id: Uuid,
        req: ReorderLinesRequest,
    ) -> Result<StockTransferDetailResponse, AppError> {
        let detail = map_write(
            self.repo
                .reorder_lines(transfer_id, req.line_ids, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), transfer_id = %transfer_id,
            "đã sắp xếp lại dòng phiếu chuyển kho"
        );
        Ok(detail.into())
    }

    pub async fn post(
        &self,
        _granted: Granted<StockTransferPost>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<StockTransferDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(self.repo.post(id, user, &actor.audit_id()).await?, Op::Post)?;
        tracing::info!(
            actor = %actor.audit_id(), transfer_id = %id, lines = detail.lines.len(),
            "đã ghi sổ phiếu chuyển kho"
        );
        Ok(detail.into())
    }

    pub async fn cancel(
        &self,
        _granted: Granted<StockTransferPost>,
        actor: &Actor,
        id: Uuid,
        req: CancelStockDocRequest,
    ) -> Result<StockTransferDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(CANCEL_REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), transfer_id = %id, "đã huỷ phiếu chuyển kho");
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::{
            stock::StockShortfall,
            stock_transfer::{StockTransferDetail, StockTransferRecord},
        },
        pagination::{PageRequest, Paged},
        repositories::{RepoError, stock_transfer::StockTransferFilter},
    };
    use serde_json::json;

    use super::*;

    #[derive(Default)]
    struct FakeTransfers {
        created: Mutex<Vec<NewStockTransfer>>,
        patches: Mutex<Vec<StockTransferPatch>>,
        line_patches: Mutex<Vec<TransferLinePatch>>,
        result: Option<TransferWrite<()>>,
    }

    impl FakeTransfers {
        fn answer<T>(&self) -> TransferWrite<T> {
            match self.result.clone().unwrap_or(TransferWrite::NotFound) {
                TransferWrite::Done(()) => panic!("fake không dựng chi tiết phiếu"),
                TransferWrite::NotFound => TransferWrite::NotFound,
                TransferWrite::LineNotFound => TransferWrite::LineNotFound,
                TransferWrite::LinesChanged => TransferWrite::LinesChanged,
                TransferWrite::WrongStatus(s) => TransferWrite::WrongStatus(s),
                TransferWrite::LinesRejected(r) => TransferWrite::LinesRejected(r),
                TransferWrite::NoLines => TransferWrite::NoLines,
                TransferWrite::Shortfall(s) => TransferWrite::Shortfall(s),
                TransferWrite::BinsCounting(b) => TransferWrite::BinsCounting(b),
            }
        }
    }

    impl StockTransferRepo for FakeTransfers {
        async fn list(
            &self,
            _: &StockTransferFilter,
            _: PageRequest,
        ) -> Result<Paged<StockTransferRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<StockTransferDetail>, RepoError> {
            Ok(None)
        }
        async fn create(
            &self,
            transfer: NewStockTransfer,
            _: &str,
        ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
            self.created.lock().unwrap().push(transfer);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            patch: StockTransferPatch,
            _: &str,
        ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<TransferWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn add_line(
            &self,
            _: Uuid,
            _: NewTransferLine,
            _: &str,
        ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn update_line(
            &self,
            _: Uuid,
            _: Uuid,
            patch: TransferLinePatch,
            _: &str,
        ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
            self.line_patches.lock().unwrap().push(patch);
            Ok(self.answer())
        }
        async fn delete_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<TransferWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn reorder_lines(
            &self,
            _: Uuid,
            _: Vec<Uuid>,
            _: &str,
        ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn post(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn cancel(
            &self,
            _: Uuid,
            _: Uuid,
            _: String,
            _: &str,
        ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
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
            "lot_id": Uuid::now_v7(), "from_bin_id": Uuid::now_v7(),
            "to_bin_id": Uuid::now_v7(), "qty": "10"
        });
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        base
    }

    fn create_req(body: serde_json::Value) -> CreateStockTransferRequest {
        serde_json::from_value(body).unwrap()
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
    async fn create_normalizes_input_and_checks_limits() {
        let svc = StockTransferService::new(FakeTransfers::default());
        let actor = user();
        let err = svc
            .create(grant(), &Actor::System, create_req(json!({})))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Forbidden(m) if m == USER_REQUIRED));

        let _ = svc
            .create(
                grant(),
                &actor,
                create_req(json!({
                    "reason": "  cất hàng ", "notes": " ",
                    "lines": [line(json!({"qty": "2.500", "notes": " "}))]
                })),
            )
            .await;
        {
            let created = svc.repo.created.lock().unwrap();
            let t = &created[0];
            assert_eq!(t.transferred_at, None);
            assert_eq!(t.reason.as_deref(), Some("cất hàng"));
            assert_eq!(t.notes, None);
            assert_eq!(Some(t.created_by), actor.user_id());
            assert_eq!(t.lines[0].qty.to_string(), "2.5");
            assert_eq!(t.lines[0].notes, None);
            assert_eq!(t.lines[0].uom_id, None);
        }

        let later = Utc::now() + Duration::hours(1);
        for (body, message) in [
            (json!({"transferred_at": later}), TRANSFERRED_AT_IN_FUTURE),
            (json!({"lines": [line(json!({"qty": 0}))]}), INVALID_QTY),
            (
                json!({"lines": [line(json!({"qty": "1.0001"}))]}),
                INVALID_QTY,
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
        assert_eq!(svc.repo.created.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn patches_reject_empty_and_map_clearing_values() {
        let svc = StockTransferService::new(FakeTransfers::default());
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
                serde_json::from_value(json!({"reason": "", "notes": " x "})).unwrap(),
            )
            .await;
        let _ = svc
            .update_line(
                grant(),
                &actor,
                id,
                line_id,
                serde_json::from_value(json!({"notes": "", "qty": "3"})).unwrap(),
            )
            .await;
        let patch = &svc.repo.patches.lock().unwrap()[0];
        assert_eq!(patch.reason, Some(None));
        assert_eq!(patch.notes, Some(Some("x".into())));
        let line_patch = &svc.repo.line_patches.lock().unwrap()[0];
        assert_eq!(line_patch.notes, Some(None));
        assert_eq!(line_patch.qty, Some("3".parse().unwrap()));
    }

    #[tokio::test]
    async fn results_map_to_vietnamese_messages() {
        let with = |result| {
            StockTransferService::new(FakeTransfers {
                result: Some(result),
                ..Default::default()
            })
        };
        let actor = user();
        let id = Uuid::now_v7();

        let svc = with(TransferWrite::LinesRejected(vec![
            (
                1,
                TransferLineRejection::ToBinTypeMismatch(LotStatus::Released),
            ),
            (
                2,
                TransferLineRejection::ToBinTypeMismatch(LotStatus::Rejected),
            ),
            (3, TransferLineRejection::BeforeLotReceived),
        ]));
        let m = validation(svc.post(grant(), &actor, id).await.unwrap_err());
        assert!(
            m.starts_with(
                "Dòng 1: lô đang ở trạng thái đã duyệt chỉ chuyển được tới vị trí bảo quản; "
            ),
            "{m}"
        );
        assert!(
            m.contains(
                "Dòng 2: lô đang ở trạng thái không đạt chỉ chuyển được tới khu hàng trả về"
            ),
            "{m}"
        );
        assert!(
            m.contains("Dòng 3: thời điểm chuyển kho trước lúc nhận lô"),
            "{m}"
        );

        let short = StockShortfall {
            item_code: "GLY".into(),
            lot_code: "L1".into(),
            bin_path: "K1/NL/TT".into(),
            needed_qty_base: "110".parse().unwrap(),
            available_qty_base: "100".parse().unwrap(),
        };
        let svc = with(TransferWrite::Shortfall(vec![short]));
        let m = conflict(svc.post(grant(), &actor, id).await.unwrap_err());
        assert_eq!(
            m,
            "Không đủ tồn để ghi sổ — GLY lô L1 tại K1/NL/TT: cần 110, còn 100"
        );
        let cancel = || CancelStockDocRequest {
            reason: "nhầm".into(),
        };
        let m = conflict(svc.cancel(grant(), &actor, id, cancel()).await.unwrap_err());
        assert!(
            m.starts_with("Không huỷ phiếu được vì hàng đã xuất / chuyển bớt"),
            "{m}"
        );

        let svc = with(TransferWrite::WrongStatus(StockDocStatus::Posted));
        assert_eq!(
            conflict(svc.delete(grant(), &actor, id).await.unwrap_err()),
            ONLY_DRAFT_DELETABLE
        );
        let err = svc
            .cancel(
                grant(),
                &actor,
                id,
                CancelStockDocRequest {
                    reason: "  ".into(),
                },
            )
            .await
            .unwrap_err();
        assert_eq!(validation(err), CANCEL_REASON_REQUIRED);
        assert_eq!(
            validation(
                with(TransferWrite::NoLines)
                    .post(grant(), &actor, id)
                    .await
                    .unwrap_err()
            ),
            NO_LINES
        );
        let err = with(TransferWrite::LineNotFound)
            .delete_line(grant(), &actor, id, id)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == TRANSFER_LINE_NOT_FOUND));
    }
}
