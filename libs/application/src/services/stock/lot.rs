use chrono::NaiveDate;
use domain::{
    entities::stock::{LotStatus, PartialDate, QcAction},
    permissions::{LotQc, LotUpdate, StockView},
    repositories::stock::{LotEditWrite, LotQcWrite, LotRepo, LotWrite},
};
use uuid::Uuid;

use super::{DATE_RANGE_INVALID, LOT_NOT_FOUND, today_vn};
use crate::{
    authz::{Actor, Granted},
    dto::{
        lot_trace::{
            LotTraceQuery, LotTraceResponse, MarketLotDetailResponse, MarketLotListQuery,
            MarketLotQuery, MarketLotSummaryResponse,
        },
        pagination::Page,
        recall::LotRecallResponse,
        stock::{
            LotDatesRequest, LotDetailResponse, LotListQuery, LotQcRequest, LotResponse,
            MarketLotCodeRequest, RetestDateRequest, UpdateLotRequest,
        },
    },
    errors::AppError,
    services::quality::release_blocked,
    services::{
        master_data::normalize_optional_text, stock::opening::normalize_market_lot_code,
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const VENDOR_LOT_MISSING: &str = "Lô NCC không tồn tại";
pub const VENDOR_LOT_OTHER_ITEM: &str = "Lô NCC thuộc hàng hoá khác";
pub const VENDOR_LOT_OTHER_VENDOR: &str =
    "Lô NCC thuộc nhà cung cấp khác với nhà cung cấp trên phiếu nhập";
pub const LOT_QC_DONE: &str =
    "Lô đã qua QC, không đổi hoặc gỡ lô NCC được (chỉ gắn được khi lô chưa có lô NCC)";
pub const QC_REASON_REQUIRED: &str = "Vui lòng nhập lý do (tối đa 1000 ký tự)";
pub const QC_USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới duyệt / loại / tạm giữ lô";
pub const QC_VENDOR_LOT_MISSING: &str =
    "Hàng quản lý theo lô: gắn lô NCC (kèm COA) cho lô trước khi duyệt";
pub const QC_COA_MISSING: &str = "Lô NCC của lô chưa có COA; upload COA trước khi duyệt";
pub const RETEST_ONLY_ON_RELEASE: &str = "Chỉ đặt ngày kiểm lại khi duyệt lô";
pub const RETEST_DATE_NOT_FUTURE: &str = "Ngày kiểm lại phải sau hôm nay";
pub const RETEST_DATE_REQUIRED: &str =
    "Vui lòng gửi retest_date (ngày YYYY-MM-DD, hoặc null để bỏ ngày kiểm lại)";
pub const RETEST_LOT_NOT_RELEASED: &str = "Chỉ lô đã duyệt mới có ngày kiểm lại";
pub const PRODUCED_LOT_NO_VENDOR_LOT: &str =
    "Lô tự sản xuất không gắn lô NCC (NSX / HSD sửa trực tiếp trên lô)";
pub const LOT_NOT_PRODUCED: &str =
    "Chỉ lô tự sản xuất mới sửa được ở đây (lô mua về: sửa NSX / HSD ở lô NCC)";
pub const LOT_EXPIRY_NOT_AFTER_MFG: &str = "Hạn dùng phải sau ngày sản xuất";
pub const MARKET_LOT_NOT_FOUND: &str = "Không có lô nào mang số lô thị trường này";
pub const LOT_EXPIRY_EXTENDED: &str =
    "Lô đã được gia hạn hạn dùng qua đánh giá lại; không đổi / gỡ lô NCC được nữa";
pub const LOT_ALREADY_SOLD: &str =
    "Lô đã có phiếu xuất bán ghi sổ; không đổi số lô thị trường được nữa";

fn edit_done<T>(w: LotEditWrite<T>) -> Result<T, AppError> {
    Err(match w {
        LotEditWrite::Done(d) => return Ok(d),
        LotEditWrite::NotFound => AppError::NotFound(LOT_NOT_FOUND.into()),
        LotEditWrite::NotProduced => AppError::Conflict(LOT_NOT_PRODUCED.into()),
        LotEditWrite::ExpiryNotAfterMfg => AppError::Validation(LOT_EXPIRY_NOT_AFTER_MFG.into()),
        LotEditWrite::MfgAfterReceived(d) => AppError::Validation(format!(
            "Ngày sản xuất không được sau ngày nhập kho của lô ({})",
            d.format("%d/%m/%Y")
        )),
        LotEditWrite::ExpiryAfterBulk(d) => AppError::Validation(format!(
            "Hạn dùng không được sau hạn dùng sớm nhất của lô bán thành phẩm đã dùng ({})",
            d.format("%d/%m/%Y")
        )),
        LotEditWrite::AlreadySold => AppError::Conflict(LOT_ALREADY_SOLD.into()),
    })
}

fn check_retest_date(date: NaiveDate) -> Result<NaiveDate, AppError> {
    if date > today_vn() {
        Ok(date)
    } else {
        Err(AppError::Validation(RETEST_DATE_NOT_FUTURE.into()))
    }
}

pub(crate) fn lot_status_label(status: LotStatus) -> &'static str {
    match status {
        LotStatus::Quarantine => "chờ QC",
        LotStatus::Released => "đã duyệt",
        LotStatus::Rejected => "không đạt",
        LotStatus::Retest => "chờ kiểm nghiệm lại",
    }
}

fn qc_action_label(action: QcAction) -> &'static str {
    match action {
        QcAction::Release => "duyệt",
        QcAction::Reject => "loại",
        QcAction::Hold => "tạm giữ",
        QcAction::Retest => "kiểm lại",
    }
}

fn qc_wrong_status(action: QcAction, status: LotStatus) -> AppError {
    let mut message = format!(
        "Không {} được lô đang ở trạng thái {}",
        qc_action_label(action),
        lot_status_label(status)
    );
    if action == QcAction::Release && status == LotStatus::Rejected {
        message.push_str("; hãy tạm giữ (đưa về chờ QC) để kiểm lại trước khi duyệt");
    }
    if action == QcAction::Hold && status == LotStatus::Retest {
        message.push_str("; lô đang chờ QC — hãy duyệt hoặc loại");
    }
    AppError::Conflict(message)
}

fn qc_expired(expiry: PartialDate) -> AppError {
    AppError::Conflict(format!(
        "Lô đã hết hạn (hạn dùng {expiry}); không duyệt được — dùng \"Đánh giá lại\" để gia hạn \
         hoặc loại lô (sửa hạn của lô NCC nếu nhập sai)"
    ))
}

pub struct LotService<R: LotRepo> {
    repo: R,
}

impl<R: LotRepo> LotService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<StockView>,
        query: LotListQuery,
    ) -> Result<Page<LotResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let result = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            result.items.into_iter().map(Into::into).collect(),
            page,
            result.total,
        ))
    }

    pub async fn get(
        &self,
        _granted: Granted<StockView>,
        id: Uuid,
    ) -> Result<LotDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(LOT_NOT_FOUND.into()))
    }

    pub async fn trace(
        &self,
        _granted: Granted<StockView>,
        id: Uuid,
        query: LotTraceQuery,
    ) -> Result<LotTraceResponse, AppError> {
        self.repo
            .trace(id, query.direction)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(LOT_NOT_FOUND.into()))
    }

    pub async fn market_lots(
        &self,
        _granted: Granted<StockView>,
        query: MarketLotListQuery,
    ) -> Result<Page<MarketLotSummaryResponse>, AppError> {
        if let (Some(from), Some(to)) = (query.from, query.to)
            && from > to
        {
            return Err(AppError::Validation(DATE_RANGE_INVALID.into()));
        }
        let (filter, page) = query.into_filter();
        let result = self.repo.market_lots(&filter, page).await?;
        Ok(Page::new(
            result.items.into_iter().map(Into::into).collect(),
            page,
            result.total,
        ))
    }

    pub async fn market_lot(
        &self,
        _granted: Granted<StockView>,
        code: &str,
        query: MarketLotQuery,
    ) -> Result<MarketLotDetailResponse, AppError> {
        let code = normalize_market_lot_code(code)
            .ok()
            .flatten()
            .ok_or_else(|| AppError::NotFound(MARKET_LOT_NOT_FOUND.into()))?;
        self.repo
            .market_lot(&code, query.item_id)
            .await?
            .map(|d| MarketLotDetailResponse::new(code, d))
            .ok_or_else(|| AppError::NotFound(MARKET_LOT_NOT_FOUND.into()))
    }

    pub async fn recall(
        &self,
        _granted: Granted<StockView>,
        id: Uuid,
    ) -> Result<LotRecallResponse, AppError> {
        self.repo
            .recall(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(LOT_NOT_FOUND.into()))
    }

    pub async fn market_lot_recall(
        &self,
        _granted: Granted<StockView>,
        code: &str,
        query: MarketLotQuery,
    ) -> Result<LotRecallResponse, AppError> {
        let code = normalize_market_lot_code(code)
            .ok()
            .flatten()
            .ok_or_else(|| AppError::NotFound(MARKET_LOT_NOT_FOUND.into()))?;
        self.repo
            .market_lot_recall(&code, query.item_id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(MARKET_LOT_NOT_FOUND.into()))
    }

    pub async fn update(
        &self,
        _granted: Granted<LotUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateLotRequest,
    ) -> Result<LotDetailResponse, AppError> {
        let Some(vendor_lot_id) = req.vendor_lot_id else {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        };
        let detail = match self
            .repo
            .set_vendor_lot(id, vendor_lot_id, &actor.audit_id())
            .await?
        {
            LotWrite::Done(detail) => detail,
            LotWrite::NotFound => return Err(AppError::NotFound(LOT_NOT_FOUND.into())),
            LotWrite::VendorLotNotFound => {
                return Err(AppError::Validation(VENDOR_LOT_MISSING.into()));
            }
            LotWrite::VendorLotOtherItem => {
                return Err(AppError::Validation(VENDOR_LOT_OTHER_ITEM.into()));
            }
            LotWrite::VendorLotOtherVendor => {
                return Err(AppError::Validation(VENDOR_LOT_OTHER_VENDOR.into()));
            }
            LotWrite::QcDone => return Err(AppError::Conflict(LOT_QC_DONE.into())),
            LotWrite::ProducedLot => {
                return Err(AppError::Conflict(PRODUCED_LOT_NO_VENDOR_LOT.into()));
            }
            LotWrite::ExpiryExtended => {
                return Err(AppError::Conflict(LOT_EXPIRY_EXTENDED.into()));
            }
        };
        tracing::info!(actor = %actor.audit_id(), lot_id = %id, ?vendor_lot_id, "đã đổi lô NCC của lô");
        Ok(detail.into())
    }

    pub async fn qc(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        action: QcAction,
        req: LotQcRequest,
    ) -> Result<LotDetailResponse, AppError> {
        let user_id = actor
            .user_id()
            .ok_or_else(|| AppError::Forbidden(QC_USER_REQUIRED.into()))?;
        let notes = req.notes.as_deref().and_then(normalize_optional_text);
        if notes.is_none() && action.notes_required() {
            return Err(AppError::Validation(QC_REASON_REQUIRED.into()));
        }
        if req.retest_date.is_some() && action != QcAction::Release {
            return Err(AppError::Validation(RETEST_ONLY_ON_RELEASE.into()));
        }
        let retest_date = req.retest_date.map(check_retest_date).transpose()?;
        let detail = match self
            .repo
            .change_status(id, action, user_id, notes, retest_date, &actor.audit_id())
            .await?
        {
            LotQcWrite::Done(detail) => detail,
            LotQcWrite::NotFound => return Err(AppError::NotFound(LOT_NOT_FOUND.into())),
            LotQcWrite::WrongStatus(status) => return Err(qc_wrong_status(action, status)),
            LotQcWrite::VendorLotMissing => {
                return Err(AppError::Conflict(QC_VENDOR_LOT_MISSING.into()));
            }
            LotQcWrite::CoaMissing => return Err(AppError::Conflict(QC_COA_MISSING.into())),
            LotQcWrite::GmpMissing(items) => return Err(release_blocked(&items)),
            LotQcWrite::Expired(expiry) => return Err(qc_expired(expiry)),
        };
        tracing::info!(
            actor = %actor.audit_id(), lot_id = %id, lot_code = %detail.lot.lot_code,
            status = detail.lot.status.as_str(), "QC đã đổi trạng thái lô"
        );
        Ok(detail.into())
    }

    pub async fn set_dates(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: LotDatesRequest,
    ) -> Result<LotDetailResponse, AppError> {
        if req.expiry_date.is_some_and(|e| e <= req.mfg_date) {
            return Err(AppError::Validation(LOT_EXPIRY_NOT_AFTER_MFG.into()));
        }
        let detail = edit_done(
            self.repo
                .set_dates(id, req.mfg_date, req.expiry_date, &actor.audit_id())
                .await?,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), lot_id = %id, mfg = %req.mfg_date,
            expiry = ?req.expiry_date, "đã sửa NSX / HSD của lô"
        );
        Ok(detail.into())
    }

    pub async fn set_market_lot_code(
        &self,
        _granted: Granted<LotUpdate>,
        actor: &Actor,
        id: Uuid,
        req: MarketLotCodeRequest,
    ) -> Result<LotDetailResponse, AppError> {
        let code = req
            .market_lot_code
            .as_deref()
            .map(normalize_market_lot_code)
            .transpose()?
            .flatten();
        let detail = edit_done(
            self.repo
                .set_market_lot_code(id, code.clone(), &actor.audit_id())
                .await?,
        )?;
        tracing::info!(actor = %actor.audit_id(), lot_id = %id, ?code, "đã đổi số lô thị trường của lô");
        Ok(detail.into())
    }

    pub async fn set_retest_date(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: RetestDateRequest,
    ) -> Result<LotDetailResponse, AppError> {
        let Some(retest_date) = req.retest_date else {
            return Err(AppError::Validation(RETEST_DATE_REQUIRED.into()));
        };
        let retest_date = retest_date.map(check_retest_date).transpose()?;
        let detail = match self
            .repo
            .set_retest_date(id, retest_date, &actor.audit_id())
            .await?
        {
            LotQcWrite::Done(detail) => detail,
            LotQcWrite::NotFound => return Err(AppError::NotFound(LOT_NOT_FOUND.into())),
            LotQcWrite::WrongStatus(_) => {
                return Err(AppError::Conflict(RETEST_LOT_NOT_RELEASED.into()));
            }
            other => {
                return Err(AppError::Internal(format!(
                    "kết quả không mong đợi: {other:?}"
                )));
            }
        };
        tracing::info!(actor = %actor.audit_id(), lot_id = %id, ?retest_date, "đã đổi ngày kiểm lại của lô");
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::{
            lot_trace::{LotTrace, TraceDirection},
            recall::LotRecall,
            stock::{LotDetail, LotRecord},
        },
        pagination::{PageRequest, Paged},
        repositories::{
            RepoError,
            stock::{LotFilter, LotRepo, LotWrite},
        },
    };

    use super::*;

    struct FakeLots {
        calls: Mutex<Vec<(Uuid, Option<Uuid>)>>,
        result: LotWrite<()>,
        qc_calls: Mutex<Vec<(QcAction, Option<String>)>>,
        retest_calls: Mutex<Vec<Option<NaiveDate>>>,
        qc_result: LotQcWrite<()>,
    }

    impl LotRepo for FakeLots {
        async fn list(&self, _: &LotFilter, _: PageRequest) -> Result<Paged<LotRecord>, RepoError> {
            unreachable!()
        }

        async fn find(&self, _: Uuid) -> Result<Option<LotDetail>, RepoError> {
            Ok(None)
        }

        async fn set_vendor_lot(
            &self,
            lot_id: Uuid,
            vendor_lot_id: Option<Uuid>,
            _: &str,
        ) -> Result<LotWrite<LotDetail>, RepoError> {
            self.calls.lock().unwrap().push((lot_id, vendor_lot_id));
            Ok(match &self.result {
                LotWrite::NotFound => LotWrite::NotFound,
                LotWrite::QcDone => LotWrite::QcDone,
                LotWrite::VendorLotOtherItem => LotWrite::VendorLotOtherItem,
                _ => LotWrite::VendorLotNotFound,
            })
        }

        async fn change_status(
            &self,
            _: Uuid,
            action: QcAction,
            _: Uuid,
            notes: Option<String>,
            retest_date: Option<NaiveDate>,
            _: &str,
        ) -> Result<LotQcWrite<LotDetail>, RepoError> {
            self.qc_calls.lock().unwrap().push((action, notes));
            self.retest_calls.lock().unwrap().push(retest_date);
            Ok(match self.qc_result.clone() {
                LotQcWrite::Done(()) => panic!("fake không dựng chi tiết lô"),
                LotQcWrite::NotFound => LotQcWrite::NotFound,
                LotQcWrite::WrongStatus(s) => LotQcWrite::WrongStatus(s),
                LotQcWrite::VendorLotMissing => LotQcWrite::VendorLotMissing,
                LotQcWrite::CoaMissing => LotQcWrite::CoaMissing,
                LotQcWrite::GmpMissing(items) => LotQcWrite::GmpMissing(items),
                LotQcWrite::Expired(d) => LotQcWrite::Expired(d),
            })
        }

        async fn set_retest_date(
            &self,
            _: Uuid,
            retest_date: Option<NaiveDate>,
            _: &str,
        ) -> Result<LotQcWrite<LotDetail>, RepoError> {
            self.retest_calls.lock().unwrap().push(retest_date);
            Ok(match self.qc_result.clone() {
                LotQcWrite::WrongStatus(s) => LotQcWrite::WrongStatus(s),
                _ => LotQcWrite::NotFound,
            })
        }

        async fn set_dates(
            &self,
            _: Uuid,
            _: NaiveDate,
            _: Option<NaiveDate>,
            _: &str,
        ) -> Result<LotEditWrite<LotDetail>, RepoError> {
            Ok(LotEditWrite::NotFound)
        }

        async fn set_market_lot_code(
            &self,
            _: Uuid,
            _: Option<String>,
            _: &str,
        ) -> Result<LotEditWrite<LotDetail>, RepoError> {
            Ok(LotEditWrite::NotFound)
        }

        async fn trace(&self, _: Uuid, _: TraceDirection) -> Result<Option<LotTrace>, RepoError> {
            Ok(None)
        }

        async fn market_lots(
            &self,
            _: &domain::repositories::stock::MarketLotFilter,
            _: PageRequest,
        ) -> Result<Paged<domain::entities::lot_trace::MarketLotSummary>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }

        async fn market_lot(
            &self,
            _: &str,
            _: Option<Uuid>,
        ) -> Result<Option<domain::entities::lot_trace::MarketLotDetail>, RepoError> {
            Ok(None)
        }

        async fn recall(&self, _: Uuid) -> Result<Option<LotRecall>, RepoError> {
            Ok(None)
        }

        async fn market_lot_recall(
            &self,
            _: &str,
            _: Option<Uuid>,
        ) -> Result<Option<LotRecall>, RepoError> {
            Ok(None)
        }
    }

    fn grant() -> Granted<LotUpdate> {
        Actor::System.require().unwrap()
    }

    fn service(result: LotWrite<()>) -> LotService<FakeLots> {
        qc_service(result, LotQcWrite::NotFound)
    }

    fn qc_service(result: LotWrite<()>, qc_result: LotQcWrite<()>) -> LotService<FakeLots> {
        LotService::new(FakeLots {
            calls: Mutex::new(Vec::new()),
            result,
            qc_calls: Mutex::new(Vec::new()),
            retest_calls: Mutex::new(Vec::new()),
            qc_result,
        })
    }

    fn with_qc(qc_result: LotQcWrite<()>) -> LotService<FakeLots> {
        qc_service(LotWrite::NotFound, qc_result)
    }

    fn qc_grant() -> Granted<LotQc> {
        Actor::System.require().unwrap()
    }

    fn notes(n: &str) -> LotQcRequest {
        LotQcRequest {
            notes: Some(n.into()),
            retest_date: None,
        }
    }

    fn conflict(err: AppError) -> String {
        match err {
            AppError::Conflict(m) => m,
            other => panic!("cần 409, nhận {other:?}"),
        }
    }

    #[tokio::test]
    async fn trace_of_missing_lot_is_404() {
        let err = service(LotWrite::NotFound)
            .trace(
                Actor::System.require().unwrap(),
                Uuid::now_v7(),
                LotTraceQuery {
                    direction: TraceDirection::Forward,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == LOT_NOT_FOUND));
    }

    #[tokio::test]
    async fn qc_needs_a_user_and_a_reason_to_reject_or_hold() {
        let svc = with_qc(LotQcWrite::NotFound);
        let user = Actor::user(Uuid::now_v7(), []);
        let id = Uuid::now_v7();
        let err = svc
            .qc(
                qc_grant(),
                &Actor::System,
                id,
                QcAction::Release,
                LotQcRequest::default(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Forbidden(m) if m == QC_USER_REQUIRED));
        for action in [QcAction::Reject, QcAction::Hold] {
            let err = svc
                .qc(qc_grant(), &user, id, action, notes("   "))
                .await
                .unwrap_err();
            assert!(matches!(err, AppError::Validation(m) if m == QC_REASON_REQUIRED));
        }
        assert!(svc.repo.qc_calls.lock().unwrap().is_empty());

        let err = svc
            .qc(
                qc_grant(),
                &user,
                id,
                QcAction::Release,
                LotQcRequest::default(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == LOT_NOT_FOUND));
        let _ = svc
            .qc(qc_grant(), &user, id, QcAction::Reject, notes("  sai màu "))
            .await;
        assert_eq!(
            *svc.repo.qc_calls.lock().unwrap(),
            [
                (QcAction::Release, None),
                (QcAction::Reject, Some("sai màu".into()))
            ]
        );
    }

    #[tokio::test]
    async fn qc_results_map_to_conflicts_with_guidance() {
        let user = Actor::user(Uuid::now_v7(), []);
        let id = Uuid::now_v7();
        let release = |svc: LotService<FakeLots>| {
            let user = user.clone();
            async move {
                svc.qc(
                    qc_grant(),
                    &user,
                    id,
                    QcAction::Release,
                    LotQcRequest::default(),
                )
                .await
                .unwrap_err()
            }
        };
        let m = conflict(release(with_qc(LotQcWrite::WrongStatus(LotStatus::Rejected))).await);
        assert!(
            m.starts_with("Không duyệt được lô đang ở trạng thái không đạt"),
            "{m}"
        );
        assert!(m.contains("hãy tạm giữ"), "{m}");
        let m = conflict(release(with_qc(LotQcWrite::WrongStatus(LotStatus::Released))).await);
        assert_eq!(m, "Không duyệt được lô đang ở trạng thái đã duyệt");
        assert_eq!(
            conflict(release(with_qc(LotQcWrite::VendorLotMissing)).await),
            QC_VENDOR_LOT_MISSING
        );
        assert_eq!(
            conflict(release(with_qc(LotQcWrite::CoaMissing)).await),
            QC_COA_MISSING
        );
        let expiry = PartialDate::parse("2026-10").unwrap();
        let m = conflict(release(with_qc(LotQcWrite::Expired(expiry))).await);
        assert!(m.contains("hạn dùng 2026-10"), "{m}");

        let err = with_qc(LotQcWrite::WrongStatus(LotStatus::Quarantine))
            .qc(qc_grant(), &user, id, QcAction::Hold, notes("khiếu nại"))
            .await
            .unwrap_err();
        assert_eq!(
            conflict(err),
            "Không tạm giữ được lô đang ở trạng thái chờ QC"
        );
    }

    #[tokio::test]
    async fn retest_needs_no_reason_and_explains_wrong_status() {
        let user = Actor::user(Uuid::now_v7(), Vec::new());
        let id = Uuid::now_v7();

        let svc = with_qc(LotQcWrite::NotFound);
        let err = svc
            .qc(
                qc_grant(),
                &user,
                id,
                QcAction::Retest,
                LotQcRequest::default(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == LOT_NOT_FOUND));
        let err = svc
            .qc(
                qc_grant(),
                &user,
                id,
                QcAction::Retest,
                LotQcRequest {
                    notes: None,
                    retest_date: Some(today_vn().succ_opt().unwrap()),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Validation(m) if m == RETEST_ONLY_ON_RELEASE));
        assert_eq!(
            *svc.repo.qc_calls.lock().unwrap(),
            [(QcAction::Retest, None)]
        );

        let err = with_qc(LotQcWrite::WrongStatus(LotStatus::Quarantine))
            .qc(
                qc_grant(),
                &user,
                id,
                QcAction::Retest,
                LotQcRequest::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(
            conflict(err),
            "Không kiểm lại được lô đang ở trạng thái chờ QC"
        );
        let err = with_qc(LotQcWrite::WrongStatus(LotStatus::Retest))
            .qc(qc_grant(), &user, id, QcAction::Hold, notes("khiếu nại"))
            .await
            .unwrap_err();
        assert_eq!(
            conflict(err),
            "Không tạm giữ được lô đang ở trạng thái chờ kiểm nghiệm lại; lô đang chờ QC — hãy \
             duyệt hoặc loại"
        );
    }

    #[tokio::test]
    async fn update_requires_a_change_and_maps_repo_results() {
        let id = Uuid::now_v7();
        let svc = service(LotWrite::QcDone);
        let empty = UpdateLotRequest {
            vendor_lot_id: None,
        };
        let err = svc
            .update(grant(), &Actor::System, id, empty)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Validation(m) if m == NOTHING_TO_UPDATE));
        assert!(svc.repo.calls.lock().unwrap().is_empty());

        let detach = || UpdateLotRequest {
            vendor_lot_id: Some(None),
        };
        let err = svc
            .update(grant(), &Actor::System, id, detach())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Conflict(m) if m == LOT_QC_DONE));
        assert_eq!(*svc.repo.calls.lock().unwrap(), [(id, None)]);

        let err = service(LotWrite::NotFound)
            .update(grant(), &Actor::System, id, detach())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == LOT_NOT_FOUND));
        let err = service(LotWrite::VendorLotOtherItem)
            .update(grant(), &Actor::System, id, detach())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Validation(m) if m == VENDOR_LOT_OTHER_ITEM));
    }

    #[tokio::test]
    async fn retest_date_only_on_release_and_must_be_in_the_future() {
        let user = Actor::user(Uuid::now_v7(), Vec::new());
        let id = Uuid::now_v7();
        let svc = with_qc(LotQcWrite::NotFound);
        let tomorrow = today_vn().succ_opt().unwrap();
        let req = |retest_date: NaiveDate| LotQcRequest {
            notes: Some("đạt".into()),
            retest_date: Some(retest_date),
        };

        for action in [QcAction::Reject, QcAction::Hold] {
            let err = svc
                .qc(qc_grant(), &user, id, action, req(tomorrow))
                .await
                .unwrap_err();
            assert!(matches!(err, AppError::Validation(m) if m == RETEST_ONLY_ON_RELEASE));
        }
        let err = svc
            .qc(qc_grant(), &user, id, QcAction::Release, req(today_vn()))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Validation(m) if m == RETEST_DATE_NOT_FUTURE));
        assert!(svc.repo.retest_calls.lock().unwrap().is_empty());

        let err = svc
            .qc(qc_grant(), &user, id, QcAction::Release, req(tomorrow))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)));
        assert_eq!(*svc.repo.retest_calls.lock().unwrap(), [Some(tomorrow)]);
    }

    #[tokio::test]
    async fn setting_retest_date_needs_the_field_and_a_released_lot() {
        let id = Uuid::now_v7();
        let body =
            |v: serde_json::Value| -> RetestDateRequest { serde_json::from_value(v).unwrap() };
        let svc = with_qc(LotQcWrite::WrongStatus(LotStatus::Quarantine));
        let err = svc
            .set_retest_date(qc_grant(), &Actor::System, id, body(serde_json::json!({})))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Validation(m) if m == RETEST_DATE_REQUIRED));
        let err = svc
            .set_retest_date(
                qc_grant(),
                &Actor::System,
                id,
                body(serde_json::json!({"retest_date": null})),
            )
            .await
            .unwrap_err();
        assert_eq!(conflict(err), RETEST_LOT_NOT_RELEASED);
        assert_eq!(*svc.repo.retest_calls.lock().unwrap(), [None]);
    }
}
