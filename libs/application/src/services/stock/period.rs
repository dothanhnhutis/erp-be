//! Khoá sổ kho theo tháng: xem kỳ (`STOCK_VIEW`), khoá / mở lại (`INVENTORY_PERIOD_CLOSE`).
//!
//! - Khoá tuần tự từ tháng có phát sinh đầu tiên; chỉ khoá tháng đã kết thúc; còn phiếu kiểm kê
//!   đang đếm từ trước khi kỳ kết thúc thì chặn. Phiếu nháp có ngày trong kỳ chỉ cảnh báo.
//! - Chỉ mở lại kỳ khoá gần nhất, bắt buộc lý do; mở lại báo người có quyền khoá sổ.

use domain::{
    entities::inventory_period::{CloseBlocker, PeriodMonth, ReopenBlocker},
    permissions::{InventoryPeriodClose, StockView},
    repositories::inventory_period::{CloseWrite, InventoryPeriodRepo, ReopenWrite},
};

use crate::{
    authz::{Actor, Granted},
    dto::inventory_period::{
        InventoryPeriodDetailResponse, InventoryPeriodListResponse, ReopenPeriodRequest,
    },
    errors::AppError,
    services::master_data::normalize_optional_text,
};

pub const PERIOD_INVALID: &str = "Kỳ kho phải có dạng YYYY-MM (vd 2026-11)";
pub const REOPEN_REASON_REQUIRED: &str = "Vui lòng nhập lý do mở lại kỳ (tối đa 500 ký tự)";
pub const PERIOD_USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới khoá / mở lại kỳ kho";
pub const NO_MOVEMENTS: &str = "Sổ kho chưa có bút toán nào, chưa có kỳ để khoá";

/// Số phiếu kiểm kê liệt kê tối đa trong thông báo lỗi.
const MAX_LISTED_COUNTS: usize = 10;

fn parse_period(period: &str) -> Result<PeriodMonth, AppError> {
    period
        .parse()
        .map_err(|_| AppError::Validation(PERIOD_INVALID.into()))
}

/// Thông báo cho lý do không khoá được kỳ `period`.
pub(crate) fn close_blocker_message(period: PeriodMonth, blocker: &CloseBlocker) -> String {
    let p = period.label();
    match blocker {
        CloseBlocker::AlreadyClosed => format!("Kỳ {p} đã khoá sổ"),
        CloseBlocker::NotEnded => format!("Kỳ {p} chưa kết thúc; chỉ khoá được tháng đã qua"),
        CloseBlocker::NoMovements => NO_MOVEMENTS.to_owned(),
        CloseBlocker::OutOfOrder { expected } => format!(
            "Khoá sổ lần lượt từng tháng: kỳ cần khoá tiếp theo là {}",
            expected.label()
        ),
        CloseBlocker::Counting(counts) => {
            let mut numbers: Vec<&str> = counts
                .iter()
                .take(MAX_LISTED_COUNTS)
                .map(|c| c.count_number.as_str())
                .collect();
            let more = counts.len().saturating_sub(MAX_LISTED_COUNTS);
            let more = (more > 0).then(|| format!("và {more} phiếu khác"));
            numbers.extend(more.as_deref());
            format!(
                "Còn phiếu kiểm kê đang đếm: {}; ghi sổ hoặc huỷ trước khi khoá kỳ {p}",
                numbers.join(", ")
            )
        }
    }
}

fn reopen_blocker_message(period: PeriodMonth, blocker: ReopenBlocker) -> String {
    match blocker {
        ReopenBlocker::NotClosed => format!("Kỳ {} chưa khoá sổ", period.label()),
        ReopenBlocker::NotLatest { latest } => format!(
            "Chỉ mở lại được kỳ khoá gần nhất ({}); mở lại lần lượt từ kỳ đó",
            latest.label()
        ),
    }
}

pub struct InventoryPeriodService<R: InventoryPeriodRepo> {
    repo: R,
}

impl<R: InventoryPeriodRepo> InventoryPeriodService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    /// `GET /inventory-periods`
    pub async fn list(
        &self,
        _granted: Granted<StockView>,
    ) -> Result<InventoryPeriodListResponse, AppError> {
        Ok(self.repo.list().await?.into())
    }

    /// `GET /inventory-periods/{yyyy-mm}`: kỳ + kiểm tra trước khi khoá.
    pub async fn get(
        &self,
        _granted: Granted<StockView>,
        period: &str,
    ) -> Result<InventoryPeriodDetailResponse, AppError> {
        let period = parse_period(period)?;
        let detail = self.repo.find(period).await?;
        let blocked = detail
            .close_blocker()
            .map(|b| close_blocker_message(period, &b));
        Ok(InventoryPeriodDetailResponse::new(detail, blocked))
    }

    /// `POST /inventory-periods/{yyyy-mm}/close`
    pub async fn close(
        &self,
        _granted: Granted<InventoryPeriodClose>,
        actor: &Actor,
        period: &str,
    ) -> Result<InventoryPeriodDetailResponse, AppError> {
        let period = parse_period(period)?;
        let user_id = actor
            .user_id()
            .ok_or_else(|| AppError::Forbidden(PERIOD_USER_REQUIRED.into()))?;
        let detail = match self.repo.close(period, user_id, &actor.audit_id()).await? {
            CloseWrite::Done(detail) => *detail,
            CloseWrite::Blocked(b) => {
                return Err(AppError::Conflict(close_blocker_message(period, &b)));
            }
        };
        tracing::info!(
            actor = %actor.audit_id(), %period,
            balances = detail.record.as_ref().map_or(0, |r| r.balance_count),
            drafts = detail.draft_count, "đã khoá sổ kỳ kho"
        );
        Ok(InventoryPeriodDetailResponse::new(
            detail,
            Some(close_blocker_message(period, &CloseBlocker::AlreadyClosed)),
        ))
    }

    /// `POST /inventory-periods/{yyyy-mm}/reopen`
    pub async fn reopen(
        &self,
        _granted: Granted<InventoryPeriodClose>,
        actor: &Actor,
        period: &str,
        req: ReopenPeriodRequest,
    ) -> Result<InventoryPeriodDetailResponse, AppError> {
        let period = parse_period(period)?;
        let user_id = actor
            .user_id()
            .ok_or_else(|| AppError::Forbidden(PERIOD_USER_REQUIRED.into()))?;
        let reason = req
            .reason
            .as_deref()
            .and_then(normalize_optional_text)
            .ok_or_else(|| AppError::Validation(REOPEN_REASON_REQUIRED.into()))?;
        let detail = match self
            .repo
            .reopen(period, &reason, user_id, &actor.audit_id())
            .await?
        {
            ReopenWrite::Done(detail) => *detail,
            ReopenWrite::Blocked(b) => {
                return Err(AppError::Conflict(reopen_blocker_message(period, b)));
            }
        };
        tracing::info!(actor = %actor.audit_id(), %period, "đã mở lại kỳ kho");
        let blocked = detail
            .close_blocker()
            .map(|b| close_blocker_message(period, &b));
        Ok(InventoryPeriodDetailResponse::new(detail, blocked))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::Utc;
    use domain::{
        entities::inventory_period::{
            CountingCount, InventoryPeriodDetail, InventoryPeriodList, PeriodState, PeriodStatus,
        },
        permissions::codes,
        repositories::RepoError,
    };
    use uuid::Uuid;

    use super::*;

    fn m(s: &str) -> PeriodMonth {
        s.parse().unwrap()
    }

    fn detail(period: &str, latest: Option<&str>) -> InventoryPeriodDetail {
        InventoryPeriodDetail {
            period: m(period),
            record: None,
            events: Vec::new(),
            state: PeriodState {
                latest_closed: latest.map(m),
                first_movement: Some(m("2026-09")),
                current: m("2026-12"),
            },
            counting: Vec::new(),
            drafts: Vec::new(),
            draft_count: 0,
        }
    }

    struct FakePeriods {
        close: CloseWrite,
        reopen: ReopenWrite,
        reasons: Mutex<Vec<String>>,
    }

    impl InventoryPeriodRepo for FakePeriods {
        async fn list(&self) -> Result<InventoryPeriodList, RepoError> {
            unimplemented!()
        }
        async fn find(&self, period: PeriodMonth) -> Result<InventoryPeriodDetail, RepoError> {
            Ok(detail(&period.to_string(), Some("2026-10")))
        }
        async fn close(&self, _: PeriodMonth, _: Uuid, _: &str) -> Result<CloseWrite, RepoError> {
            Ok(self.close.clone())
        }
        async fn reopen(
            &self,
            _: PeriodMonth,
            reason: &str,
            _: Uuid,
            _: &str,
        ) -> Result<ReopenWrite, RepoError> {
            self.reasons.lock().unwrap().push(reason.to_owned());
            Ok(self.reopen.clone())
        }
    }

    fn service(close: CloseWrite, reopen: ReopenWrite) -> InventoryPeriodService<FakePeriods> {
        InventoryPeriodService::new(FakePeriods {
            close,
            reopen,
            reasons: Mutex::new(Vec::new()),
        })
    }

    fn user() -> Actor {
        Actor::user(
            Uuid::now_v7(),
            [codes::INVENTORY_PERIOD_CLOSE, codes::STOCK_VIEW].map(String::from),
        )
    }

    fn conflict(r: Result<InventoryPeriodDetailResponse, AppError>) -> String {
        match r {
            Err(AppError::Conflict(m)) => m,
            other => panic!("cần 409: {other:?}"),
        }
    }

    #[tokio::test]
    async fn close_maps_blockers_to_messages() {
        let actor = user();
        let g = Actor::System.require::<InventoryPeriodClose>().unwrap();
        let counts: Vec<CountingCount> = (1..=12)
            .map(|i| CountingCount {
                id: Uuid::now_v7(),
                count_number: format!("SC2611-{i:04}"),
                started_at: Utc::now(),
            })
            .collect();
        for (blocker, expected) in [
            (
                CloseBlocker::AlreadyClosed,
                "Kỳ 11/2026 đã khoá sổ".to_owned(),
            ),
            (
                CloseBlocker::NotEnded,
                "Kỳ 11/2026 chưa kết thúc; chỉ khoá được tháng đã qua".to_owned(),
            ),
            (CloseBlocker::NoMovements, NO_MOVEMENTS.to_owned()),
            (
                CloseBlocker::OutOfOrder {
                    expected: m("2026-10"),
                },
                "Khoá sổ lần lượt từng tháng: kỳ cần khoá tiếp theo là 10/2026".to_owned(),
            ),
            (
                CloseBlocker::Counting(counts.clone()),
                "Còn phiếu kiểm kê đang đếm: SC2611-0001, SC2611-0002, SC2611-0003, \
                 SC2611-0004, SC2611-0005, SC2611-0006, SC2611-0007, SC2611-0008, SC2611-0009, \
                 SC2611-0010, và 2 phiếu khác; ghi sổ hoặc huỷ trước khi khoá kỳ 11/2026"
                    .to_owned(),
            ),
        ] {
            let svc = service(
                CloseWrite::Blocked(blocker),
                ReopenWrite::Blocked(ReopenBlocker::NotClosed),
            );
            assert_eq!(conflict(svc.close(g, &actor, "2026-11").await), expected);
        }

        let svc = service(
            CloseWrite::Done(Box::new(detail("2026-11", Some("2026-11")))),
            ReopenWrite::Blocked(ReopenBlocker::NotClosed),
        );
        let res = svc.close(g, &actor, "2026-11").await.unwrap();
        assert_eq!(res.status, PeriodStatus::Closed);
        assert!(!res.can_close && res.can_reopen);
        assert!(matches!(
            svc.close(g, &actor, "2026-13").await,
            Err(AppError::Validation(m)) if m == PERIOD_INVALID
        ));
        assert!(matches!(
            svc.close(g, &Actor::System, "2026-11").await,
            Err(AppError::Forbidden(_))
        ));
    }

    #[tokio::test]
    async fn reopen_requires_reason_and_reports_blockers() {
        let actor = user();
        let g = Actor::System.require::<InventoryPeriodClose>().unwrap();
        let svc = service(
            CloseWrite::Blocked(CloseBlocker::NoMovements),
            ReopenWrite::Done(Box::new(detail("2026-11", Some("2026-10")))),
        );
        for reason in [None, Some("   ".to_owned())] {
            assert!(matches!(
                svc.reopen(g, &actor, "2026-11", ReopenPeriodRequest { reason }).await,
                Err(AppError::Validation(m)) if m == REOPEN_REASON_REQUIRED
            ));
        }
        let res = svc
            .reopen(
                g,
                &actor,
                "2026-11",
                ReopenPeriodRequest {
                    reason: Some("  Hoá đơn về muộn ".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(*svc.repo.reasons.lock().unwrap(), ["Hoá đơn về muộn"]);
        assert_eq!(res.status, PeriodStatus::Open);
        assert!(res.can_close && !res.can_reopen);

        let svc = service(
            CloseWrite::Blocked(CloseBlocker::NoMovements),
            ReopenWrite::Blocked(ReopenBlocker::NotLatest {
                latest: m("2026-11"),
            }),
        );
        let req = || ReopenPeriodRequest {
            reason: Some("x".into()),
        };
        assert_eq!(
            conflict(svc.reopen(g, &actor, "2026-10", req()).await),
            "Chỉ mở lại được kỳ khoá gần nhất (11/2026); mở lại lần lượt từ kỳ đó"
        );
    }

    #[tokio::test]
    async fn get_explains_why_a_period_cannot_be_closed() {
        let svc = service(
            CloseWrite::Blocked(CloseBlocker::NoMovements),
            ReopenWrite::Blocked(ReopenBlocker::NotClosed),
        );
        let g = Actor::System.require::<StockView>().unwrap();
        // Kỳ khoá gần nhất 10/2026 (fake): 11 khoá được, 12 chưa kết thúc, 09 đã khoá.
        let next = svc.get(g, "2026-11").await.unwrap();
        assert!(next.can_close && next.close_blocked_reason.is_none());
        let current = svc.get(g, "2026-12").await.unwrap();
        assert_eq!(
            current.close_blocked_reason.as_deref(),
            Some("Kỳ 12/2026 chưa kết thúc; chỉ khoá được tháng đã qua")
        );
        let old = svc.get(g, "2026-09").await.unwrap();
        assert_eq!(old.status, PeriodStatus::Closed);
        assert!(!old.can_reopen);
    }
}
