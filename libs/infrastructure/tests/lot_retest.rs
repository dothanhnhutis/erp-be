//! Lô chờ kiểm nghiệm lại (RETEST): worker tự chuyển lô tới ngày kiểm lại (một lần mỗi ngày, hồ
//! sơ QC người = hệ thống, thông báo gộp), QC bấm kiểm lại, khoá bằng trạng thái (không xuất bán /
//! sản xuất, xuất mẫu QC được, nằm nguyên vị trí), chốt theo ngày khi worker chưa chạy.
//! Chạy: cargo test -p infrastructure --test lot_retest  (cần DATABASE_URL)

use chrono::{Duration, NaiveDate, Utc};
use domain::{
    entities::{
        notification::{NotificationEntity, NotificationType},
        scheduled_job::vn_date,
        stock::{LotStatus, QcAction},
        stock_alert::AlertSettings,
        stock_issue::IssueType,
        stock_opening::StockOpeningDetail,
    },
    pagination::PageRequest,
    repositories::{
        notification::{NotificationDispatchRepo, NotificationFacts},
        scheduled_job::ScheduledJobRepo,
        stock::{LotQcWrite, LotRepo},
        stock_alert::{RetestFilter, StockAlertRepo},
        stock_issue::{
            IssueLineRejection, IssueWrite, NewIssueLine, NewStockIssue, StockIssueRepo,
        },
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
        stock_transfer::{NewStockTransfer, NewTransferLine, StockTransferRepo, TransferWrite},
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        scheduled_job::PgScheduledJobRepo,
        stock::{
            alert::PgStockAlertRepo, issue::PgStockIssueRepo, lot::PgLotRepo,
            opening::PgStockOpeningRepo, transfer::PgStockTransferRepo,
        },
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

struct Fx {
    pool: PgPool,
    lots: PgLotRepo,
    issues: PgStockIssueRepo,
    user: Uuid,
    actor: String,
    qc: Uuid,
    kg: Uuid,
    eth: Uuid,
    tt: Uuid,
    a01: Uuid,
    a02: Uuid,
    today: NaiveDate,
}

async fn scalar(pool: &PgPool, sql: &'static str) -> Uuid {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let user = scalar(
            &pool,
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('kho@test.vn', 'kho', 'ACTIVE', 'x') RETURNING id",
        )
        .await;
        let qc = scalar(
            &pool,
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('qc@test.vn', 'qc', 'ACTIVE', 'x') RETURNING id",
        )
        .await;
        let kg = scalar(&pool, "SELECT id FROM uoms WHERE code = 'KG'").await;
        let eth: Uuid = sqlx::query_scalar(
            "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, requires_qc) \
             VALUES ('ETH', 'Ethanol', 'RAW_MATERIAL', $1, FALSE, TRUE) RETURNING id",
        )
        .bind(kg)
        .fetch_one(&pool)
        .await
        .unwrap();
        let loc = scalar(
            &pool,
            "INSERT INTO locations (code, name) VALUES ('K1', 'K1') RETURNING id",
        )
        .await;
        let zone: Uuid = sqlx::query_scalar(
            "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
             VALUES ($1, 'NL', 'NL', 'RAW_MATERIAL') RETURNING id",
        )
        .bind(loc)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut bins = Vec::new();
        for (code, bin_type) in [
            ("TT", "TEMPORARY"),
            ("A01", "PRESERVATION"),
            ("A02", "PRESERVATION"),
        ] {
            bins.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
                     VALUES ($1, $2, $2, $3) RETURNING id",
                )
                .bind(zone)
                .bind(code)
                .bind(bin_type)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        Self {
            lots: PgLotRepo::new(pool.clone()),
            issues: PgStockIssueRepo::new(pool.clone()),
            pool,
            user,
            actor: user.to_string(),
            qc,
            kg,
            eth,
            tt: bins[0],
            a01: bins[1],
            a02: bins[2],
            today: vn_date(Utc::now()),
        }
    }

    /// Tồn đầu kỳ (01/11/2026) ETH đã duyệt ở A01, mỗi số lượng một lô; trả id lô theo thứ tự.
    async fn released_lots(&self, codes: &[&str]) -> Vec<Uuid> {
        let repo = PgStockOpeningRepo::new(self.pool.clone());
        let lines = codes
            .iter()
            .map(|code| NewOpeningLine {
                item_id: self.eth,
                storage_bin_id: self.a01,
                uom_id: self.kg,
                qty: dec("10"),
                lot_code: Some((*code).to_owned()),
                vendor_lot_id: None,
                lot_status: LotStatus::Released,
                unit_cost_vnd: dec("25000"),
                package_count: None,
                notes: None,
            })
            .collect();
        let OpeningWrite::Done(draft) = repo
            .create(
                NewStockOpening {
                    opening_date: NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
                    notes: None,
                    created_by: self.user,
                    lines,
                },
                &self.actor,
            )
            .await
            .unwrap()
        else {
            panic!("tạo phiếu tồn đầu");
        };
        let OpeningWrite::Done(posted): OpeningWrite<StockOpeningDetail> = repo
            .post(draft.opening.id, self.user, &self.actor)
            .await
            .unwrap()
        else {
            panic!("ghi sổ tồn đầu");
        };
        posted
            .lines
            .iter()
            .map(|l| l.lot.as_ref().unwrap().id)
            .collect()
    }

    async fn set_retest(&self, lot: Uuid, date: Option<NaiveDate>) {
        sqlx::query("UPDATE lots SET retest_date = $2 WHERE id = $1")
            .bind(lot)
            .bind(date)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn status(&self, lot: Uuid) -> LotStatus {
        self.lots.find(lot).await.unwrap().unwrap().lot.status
    }

    async fn qc(
        &self,
        lot: Uuid,
        action: QcAction,
        retest_date: Option<NaiveDate>,
    ) -> LotQcWrite<LotStatus> {
        match self
            .lots
            .change_status(
                lot,
                action,
                self.qc,
                Some("Kết quả kiểm".into()),
                retest_date,
                &self.qc.to_string(),
            )
            .await
            .unwrap()
        {
            LotQcWrite::Done(d) => LotQcWrite::Done(d.lot.status),
            LotQcWrite::NotFound => LotQcWrite::NotFound,
            LotQcWrite::WrongStatus(s) => LotQcWrite::WrongStatus(s),
            LotQcWrite::VendorLotMissing => LotQcWrite::VendorLotMissing,
            LotQcWrite::CoaMissing => LotQcWrite::CoaMissing,
            LotQcWrite::Expired(d) => LotQcWrite::Expired(d),
        }
    }

    fn line(&self, lot: Option<Uuid>, qty: &str) -> NewIssueLine {
        NewIssueLine {
            item_id: self.eth,
            lot_id: lot,
            storage_bin_id: None,
            location_id: None,
            uom_id: None,
            qty: dec(qty),
            material_id: None,
            notes: None,
        }
    }

    async fn issue(&self, issue_type: IssueType, lines: Vec<NewIssueLine>) -> IssueWrite<Uuid> {
        match self
            .issues
            .create(
                NewStockIssue {
                    issue_type,
                    production_order_id: None,
                    vendor_id: None,
                    counterparty: (issue_type == IssueType::Sale).then(|| "Khách lẻ".into()),
                    issued_at: None,
                    reason: (issue_type == IssueType::QcSample).then(|| "Kiểm lại".into()),
                    notes: None,
                    created_by: self.user,
                    lines,
                },
                &self.actor,
            )
            .await
            .unwrap()
        {
            IssueWrite::Done(d) => IssueWrite::Done(d.issue.id),
            IssueWrite::LinesRejected(r) => IssueWrite::LinesRejected(r),
            other => panic!("tạo phiếu xuất: {other:?}"),
        }
    }

    /// Job `notification.create` LOT_RETEST_DUE đã xếp: (loại chứng từ, id).
    async fn retest_jobs(&self) -> Vec<(String, Uuid)> {
        sqlx::query_as(
            "SELECT payload->>'entity_type', (payload->>'entity_id')::UUID FROM outbox_events \
             WHERE topic = 'notification.create' AND payload->>'type' = 'LOT_RETEST_DUE' \
             ORDER BY created_at, id",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn due_lots_move_to_retest_once_a_day_with_one_digest(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let [overdue, due_today, later, none] = fx
        .released_lots(&["L-QUA", "L-NAY", "L-SAU", "L-KHONG"])
        .await[..]
    else {
        panic!("4 lô");
    };
    fx.set_retest(overdue, Some(fx.today - Duration::days(3)))
        .await;
    fx.set_retest(due_today, Some(fx.today)).await;
    fx.set_retest(later, Some(fx.today + Duration::days(1)))
        .await;
    let jobs = PgScheduledJobRepo::new(fx.pool.clone());

    // Lần đầu trong ngày: chuyển mọi lô tới / quá ngày (bù cả ngày worker tắt).
    assert_eq!(jobs.start_due_retests(fx.today).await.unwrap(), Some(2));
    assert_eq!(fx.status(overdue).await, LotStatus::Retest);
    assert_eq!(fx.status(due_today).await, LotStatus::Retest);
    assert_eq!(fx.status(later).await, LotStatus::Released);
    assert_eq!(fx.status(none).await, LotStatus::Released);
    // Cùng ngày (worker khác / khởi động lại): không chạy lại.
    assert_eq!(jobs.start_due_retests(fx.today).await.unwrap(), None);

    // Hồ sơ QC: người = hệ thống, ghi ngày kiểm lại; ngày kiểm lại giữ nguyên trên lô.
    let detail = fx.lots.find(overdue).await.unwrap().unwrap();
    let last = detail.qc_events.last().unwrap();
    assert_eq!(
        (last.from_status, last.to_status),
        (Some(LotStatus::Released), LotStatus::Retest)
    );
    assert!(last.created_by.is_none());
    let expected = format!(
        "Tới ngày kiểm lại {}",
        (fx.today - Duration::days(3)).format("%d/%m/%Y")
    );
    assert_eq!(last.notes.as_deref(), Some(expected.as_str()));
    assert_eq!(detail.lot.qc_notes.as_deref(), Some(expected.as_str()));
    assert_eq!(detail.lot.retest_date, Some(fx.today - Duration::days(3)));

    // Một thông báo gộp cho cả lần chạy, liệt kê theo ngày kiểm lại.
    let queued = fx.retest_jobs().await;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].0, "STOCK_ALERT");
    let notifications = PgNotificationRepo::new(fx.pool.clone());
    let facts = || {
        notifications.facts(
            NotificationType::LotRetestDue,
            NotificationEntity::StockAlert,
            queued[0].1,
        )
    };
    let Some(NotificationFacts::LotRetestDue { lots }) = facts().await.unwrap() else {
        panic!("cần dữ kiện lô chờ kiểm lại");
    };
    let codes: Vec<&str> = lots.iter().map(|l| l.lot_code.as_str()).collect();
    assert_eq!(codes, ["L-QUA", "L-NAY"]);

    // Cảnh báo "cần kiểm lại" vẫn nhắc lô đang chờ kiểm nghiệm lại (tới khi QC kết luận).
    let due = PgStockAlertRepo::new(fx.pool.clone())
        .retest_due(
            &RetestFilter::default(),
            AlertSettings::default(),
            PageRequest {
                page: 1,
                page_size: 20,
            },
        )
        .await
        .unwrap();
    let listed: Vec<(&str, LotStatus)> = due
        .items
        .iter()
        .map(|l| (l.lot.lot_code.as_str(), l.lot.status))
        .collect();
    assert_eq!(
        listed,
        [
            ("L-QUA", LotStatus::Retest),
            ("L-NAY", LotStatus::Retest),
            ("L-SAU", LotStatus::Released),
        ]
    );

    // QC duyệt lại (kèm ngày kiểm lại mới) → lô rời danh sách; hết lô → không báo.
    let next = Some(fx.today + Duration::days(180));
    assert!(matches!(
        fx.qc(overdue, QcAction::Release, next).await,
        LotQcWrite::Done(LotStatus::Released)
    ));
    assert_eq!(
        fx.lots
            .find(overdue)
            .await
            .unwrap()
            .unwrap()
            .lot
            .retest_date,
        next
    );
    assert!(matches!(
        fx.qc(due_today, QcAction::Reject, None).await,
        LotQcWrite::Done(LotStatus::Rejected)
    ));
    assert_eq!(facts().await.unwrap(), None);

    // Hôm sau: lô `later` tới ngày; không có lô nào → không xếp thông báo.
    let tomorrow = fx.today + Duration::days(1);
    assert_eq!(jobs.start_due_retests(tomorrow).await.unwrap(), Some(1));
    assert_eq!(fx.status(later).await, LotStatus::Retest);
    assert_eq!(fx.retest_jobs().await.len(), 2);
    let day_after = fx.today + Duration::days(2);
    assert_eq!(jobs.start_due_retests(day_after).await.unwrap(), Some(0));
    assert_eq!(fx.retest_jobs().await.len(), 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn retest_lot_is_locked_by_status_and_stays_in_place(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let [lot] = fx.released_lots(&["L-1"]).await[..] else {
        panic!("1 lô");
    };

    // QC bấm kiểm lại (chưa tới ngày): một thông báo cho lô.
    assert!(matches!(
        fx.qc(lot, QcAction::Retest, None).await,
        LotQcWrite::Done(LotStatus::Retest)
    ));
    assert_eq!(fx.retest_jobs().await, [("LOT".to_owned(), lot)]);
    let notifications = PgNotificationRepo::new(fx.pool.clone());
    assert!(matches!(
        notifications
            .facts(NotificationType::LotRetestDue, NotificationEntity::Lot, lot)
            .await
            .unwrap(),
        Some(NotificationFacts::LotQc { .. })
    ));
    let detail = fx.lots.find(lot).await.unwrap().unwrap();
    assert_eq!(
        detail
            .qc_events
            .last()
            .unwrap()
            .created_by
            .as_ref()
            .unwrap()
            .id,
        fx.qc
    );
    // Đang chờ QC: không tạm giữ / kiểm lại lần nữa.
    for action in [QcAction::Hold, QcAction::Retest] {
        assert!(matches!(
            fx.qc(lot, action, None).await,
            LotQcWrite::WrongStatus(LotStatus::Retest)
        ));
    }

    // Không xuất bán; xuất mẫu QC được (từ vị trí bảo quản).
    assert_eq!(
        fx.issue(IssueType::Sale, vec![fx.line(Some(lot), "1")])
            .await,
        IssueWrite::LinesRejected(vec![(
            1,
            IssueLineRejection::LotStatusNotAllowed(LotStatus::Retest)
        )])
    );
    let IssueWrite::Done(sample) = fx
        .issue(IssueType::QcSample, vec![fx.line(Some(lot), "0.2")])
        .await
    else {
        panic!("xuất mẫu QC");
    };
    assert!(matches!(
        fx.issues
            .post(sample, fx.qc, &fx.qc.to_string())
            .await
            .unwrap(),
        IssueWrite::Done(_)
    ));

    // Nằm nguyên chỗ; chuyển được sang bảo quản khác hoặc tạm trữ.
    let transfers = PgStockTransferRepo::new(fx.pool.clone());
    for to in [fx.a02, fx.tt] {
        let created = transfers
            .create(
                NewStockTransfer {
                    transferred_at: None,
                    reason: None,
                    notes: None,
                    created_by: fx.user,
                    lines: vec![NewTransferLine {
                        lot_id: lot,
                        from_bin_id: fx.a01,
                        to_bin_id: to,
                        uom_id: None,
                        qty: dec("1"),
                        notes: None,
                    }],
                },
                &fx.actor,
            )
            .await
            .unwrap();
        assert!(matches!(created, TransferWrite::Done(_)), "{created:?}");
    }

    // Duyệt lại → xuất bán được.
    assert!(matches!(
        fx.qc(lot, QcAction::Release, Some(fx.today + Duration::days(90)))
            .await,
        LotQcWrite::Done(LotStatus::Released)
    ));
    assert!(matches!(
        fx.issue(IssueType::Sale, vec![fx.line(Some(lot), "1")])
            .await,
        IssueWrite::Done(_)
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn released_lot_past_retest_date_is_blocked_before_the_job_runs(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let [due, ok] = fx.released_lots(&["L-DEN", "L-CON"]).await[..] else {
        panic!("2 lô");
    };
    fx.set_retest(due, Some(fx.today)).await;
    fx.set_retest(ok, Some(fx.today + Duration::days(1))).await;

    // Chỉ định lô: bị từ chối dù trạng thái vẫn là đã duyệt.
    assert_eq!(fx.status(due).await, LotStatus::Released);
    assert_eq!(
        fx.issue(IssueType::Sale, vec![fx.line(Some(due), "1")])
            .await,
        IssueWrite::LinesRejected(vec![(1, IssueLineRejection::LotRetestDue)])
    );
    // FEFO: chỉ lấy lô chưa tới ngày.
    let picks = fx
        .issues
        .suggest(IssueType::Sale, None, Utc::now(), &[fx.line(None, "15")])
        .await
        .unwrap();
    let outcome = picks[0].as_ref().unwrap();
    assert!(outcome.picks.iter().all(|p| p.lot.id == ok), "{outcome:?}");
    assert_eq!(outcome.short_qty_base, dec("5"));
    // Xuất mẫu QC vẫn lấy được.
    assert!(matches!(
        fx.issue(IssueType::QcSample, vec![fx.line(Some(due), "0.1")])
            .await,
        IssueWrite::Done(_)
    ));

    // Phiếu nháp lập trước khi tới ngày: ghi sổ cũng bị chặn.
    fx.set_retest(due, Some(fx.today + Duration::days(1))).await;
    let IssueWrite::Done(draft) = fx
        .issue(IssueType::Sale, vec![fx.line(Some(due), "1")])
        .await
    else {
        panic!("phiếu nháp");
    };
    fx.set_retest(due, Some(fx.today)).await;
    assert_eq!(
        match fx.issues.post(draft, fx.user, &fx.actor).await.unwrap() {
            IssueWrite::LinesRejected(r) => r,
            other => panic!("cần LinesRejected, nhận {other:?}"),
        },
        [(1, IssueLineRejection::LotRetestDue)]
    );
}
