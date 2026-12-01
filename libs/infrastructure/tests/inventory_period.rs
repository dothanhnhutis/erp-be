//! Khoá sổ kho theo tháng: luật khoá / mở lại, chặn bút toán vào kỳ đã khoá, ảnh chụp tồn cuối
//! kỳ, báo cáo lấy tồn đầu từ ảnh chụp, khoá kỳ chờ chứng từ đang ghi sổ.
//! Chạy: cargo test -p infrastructure --test inventory_period  (cần DATABASE_URL)
//!
//! Tháng tính theo đồng hồ thật: kỳ dùng trong test là 1–3 tháng trước tháng hiện tại.

use std::time::Duration;

use chrono::{Datelike, NaiveDate};
use domain::{
    entities::{
        inventory_period::{
            CloseBlocker, InventoryPeriodDetail, PeriodAction, PeriodMonth, PeriodStatus,
            ReopenBlocker,
        },
        notification::{NotificationEntity, NotificationType},
        stock::{LotStatus, StockDocKind, StockTotals},
        stock_opening::StockOpeningDetail,
    },
    pagination::PageRequest,
    repositories::{
        RepoError,
        inventory_period::{
            CHK_INVENTORY_MOVEMENTS_PERIOD_CLOSED, CloseWrite, InventoryPeriodRepo, ReopenWrite,
        },
        notification::{NotificationDispatchRepo, NotificationFacts},
        stock::{StockCardQuery, StockQueryRepo, StockScope, StockSummaryFilter},
        stock_count::{CountScope, CountWrite, NewStockCount, StockCountRepo},
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
        stock_transfer::{NewStockTransfer, NewTransferLine, StockTransferRepo, TransferWrite},
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        stock::{
            count::PgStockCountRepo, opening::PgStockOpeningRepo, period::PgInventoryPeriodRepo,
            query::PgStockQueryRepo, transfer::PgStockTransferRepo,
        },
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

const PAGE: PageRequest = PageRequest {
    page: 1,
    page_size: 100,
};

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn day(p: PeriodMonth, d: u32) -> NaiveDate {
    p.first_day().with_day(d).unwrap()
}

struct Fx {
    pool: PgPool,
    periods: PgInventoryPeriodRepo,
    openings: PgStockOpeningRepo,
    user: Uuid,
    actor: String,
    kg: Uuid,
    gly: Uuid,
    k1: Uuid,
    a01: Uuid,
    a02: Uuid,
    k2a: Uuid,
    /// Tháng hiện tại (giờ Việt Nam) và 1, 2, 3 tháng trước.
    cur: PeriodMonth,
    m1: PeriodMonth,
    m2: PeriodMonth,
    m3: PeriodMonth,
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
             VALUES ('ketoan@test.vn', 'ketoan', 'ACTIVE', 'x') RETURNING id",
        )
        .await;
        let kg = scalar(&pool, "SELECT id FROM uoms WHERE code = 'KG'").await;
        let gly: Uuid = sqlx::query_scalar(
            "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, requires_qc) \
             VALUES ('GLY', 'Glycerin', 'RAW_MATERIAL', $1, FALSE, FALSE) RETURNING id",
        )
        .bind(kg)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut bins = Vec::new();
        let mut locations = Vec::new();
        for (location, codes) in [("K1", &["A01", "A02"][..]), ("K2", &["A01"][..])] {
            let loc: Uuid = sqlx::query_scalar(
                "INSERT INTO locations (code, name) VALUES ($1, $1) RETURNING id",
            )
            .bind(location)
            .fetch_one(&pool)
            .await
            .unwrap();
            locations.push(loc);
            let zone: Uuid = sqlx::query_scalar(
                "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
                 VALUES ($1, 'NL', 'NL', 'RAW_MATERIAL') RETURNING id",
            )
            .bind(loc)
            .fetch_one(&pool)
            .await
            .unwrap();
            for code in codes {
                bins.push(
                    sqlx::query_scalar::<_, Uuid>(
                        "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
                         VALUES ($1, $2, $2, 'PRESERVATION') RETURNING id",
                    )
                    .bind(zone)
                    .bind(code)
                    .fetch_one(&pool)
                    .await
                    .unwrap(),
                );
            }
        }
        let cur: NaiveDate = sqlx::query_scalar(
            "SELECT date_trunc('month', now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let cur = PeriodMonth::of(cur);
        Self {
            periods: PgInventoryPeriodRepo::new(pool.clone()),
            openings: PgStockOpeningRepo::new(pool.clone()),
            pool,
            actor: user.to_string(),
            user,
            kg,
            gly,
            k1: locations[0],
            a01: bins[0],
            a02: bins[1],
            k2a: bins[2],
            cur,
            m1: cur.prev(),
            m2: cur.prev().prev(),
            m3: cur.prev().prev().prev(),
        }
    }

    /// Phiếu tồn đầu nháp: GLY `qty` kg ở `bin`, giá vốn 10.000 / kg, lô đã duyệt.
    async fn draft_opening(&self, date: NaiveDate, bin: Uuid, qty: &str) -> Uuid {
        match self
            .openings
            .create(
                NewStockOpening {
                    opening_date: date,
                    notes: None,
                    created_by: self.user,
                    lines: vec![NewOpeningLine {
                        item_id: self.gly,
                        storage_bin_id: bin,
                        uom_id: self.kg,
                        qty: dec(qty),
                        lot_code: None,
                        vendor_lot_id: None,
                        lot_status: LotStatus::Released,
                        unit_cost_vnd: dec("10000"),
                        package_count: None,
                        notes: None,
                    }],
                },
                &self.actor,
            )
            .await
            .unwrap()
        {
            OpeningWrite::Done(d) => d.opening.id,
            other => panic!("tạo tồn đầu: {other:?}"),
        }
    }

    async fn post_opening(&self, id: Uuid) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
        self.openings.post(id, self.user, &self.actor).await
    }

    /// Ghi sổ tồn đầu → (phiếu, lô).
    async fn opening(&self, date: NaiveDate, bin: Uuid, qty: &str) -> (Uuid, Uuid) {
        let id = self.draft_opening(date, bin, qty).await;
        match self.post_opening(id).await.unwrap() {
            OpeningWrite::Done(d) => (id, d.lines[0].lot.as_ref().unwrap().id),
            other => panic!("ghi sổ tồn đầu: {other:?}"),
        }
    }

    async fn close(&self, p: PeriodMonth) -> CloseWrite {
        self.periods.close(p, self.user, &self.actor).await.unwrap()
    }

    async fn closed(&self, p: PeriodMonth) -> InventoryPeriodDetail {
        match self.close(p).await {
            CloseWrite::Done(d) => *d,
            other => panic!("khoá kỳ {p}: {other:?}"),
        }
    }

    /// Tồn cuối kỳ đã chụp: (lô, vị trí, lượng, giá trị), theo lô rồi vị trí.
    async fn snapshot(&self, p: PeriodMonth) -> Vec<(Uuid, Uuid, Decimal, Decimal)> {
        sqlx::query_as(
            "SELECT lot_id, storage_bin_id, qty_base, value_vnd FROM inventory_period_balances \
             WHERE period = $1 ORDER BY lot_id, storage_bin_id",
        )
        .bind(p.first_day())
        .fetch_all(&self.pool)
        .await
        .unwrap()
        .into_iter()
        .map(|(lot, bin, q, v): (Uuid, Uuid, Decimal, Decimal)| {
            (lot, bin, q.normalize(), v.normalize())
        })
        .collect()
    }

    async fn transfer(&self, date: NaiveDate, lot: Uuid, from: Uuid, to: Uuid, qty: &str) {
        let repo = PgStockTransferRepo::new(self.pool.clone());
        let draft = match repo
            .create(
                NewStockTransfer {
                    transferred_at: Some(date.and_hms_opt(5, 0, 0).unwrap().and_utc()),
                    reason: None,
                    notes: None,
                    created_by: self.user,
                    lines: vec![NewTransferLine {
                        lot_id: lot,
                        from_bin_id: from,
                        to_bin_id: to,
                        uom_id: None,
                        qty: dec(qty),
                        notes: None,
                    }],
                },
                &self.actor,
            )
            .await
            .unwrap()
        {
            TransferWrite::Done(d) => d,
            other => panic!("tạo phiếu chuyển: {other:?}"),
        };
        match repo
            .post(draft.transfer.id, self.user, &self.actor)
            .await
            .unwrap()
        {
            TransferWrite::Done(_) => {}
            other => panic!("ghi sổ phiếu chuyển: {other:?}"),
        }
    }
}

fn period_closed(r: Result<OpeningWrite<StockOpeningDetail>, RepoError>) -> bool {
    matches!(r, Err(RepoError::CheckViolation(c)) if c == CHK_INVENTORY_MOVEMENTS_PERIOD_CLOSED)
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn close_in_order_block_closed_dates_and_reopen(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let (m1, m2, m3, cur) = (fx.m1, fx.m2, fx.m3, fx.cur);

    // Sổ trống: chưa có kỳ để khoá.
    let list = fx.periods.list().await.unwrap();
    assert!(list.items.is_empty() && list.state.latest_closed.is_none());
    assert_eq!(list.state.current, cur);
    assert_eq!(
        fx.close(m2).await,
        CloseWrite::Blocked(CloseBlocker::NoMovements)
    );

    let (_, l1) = fx.opening(day(m3, 10), fx.a01, "10").await;
    let (ob2, l2) = fx.opening(day(m2, 5), fx.a02, "5").await;
    fx.opening(day(m1, 1), fx.a01, "2").await;

    // Tuần tự từ tháng có phát sinh đầu tiên; chỉ tháng đã qua.
    assert_eq!(
        fx.close(m2).await,
        CloseWrite::Blocked(CloseBlocker::OutOfOrder { expected: m3 })
    );
    assert_eq!(
        fx.close(cur).await,
        CloseWrite::Blocked(CloseBlocker::NotEnded)
    );
    let d = fx.closed(m3).await;
    assert_eq!(d.status(), PeriodStatus::Closed);
    let rec = d.record.as_ref().unwrap();
    assert_eq!(
        (rec.status, rec.balance_count, rec.closed_by.id),
        (PeriodStatus::Closed, 1, fx.user)
    );
    assert_eq!(
        d.events.iter().map(|e| e.action).collect::<Vec<_>>(),
        [PeriodAction::Close]
    );
    assert_eq!(
        fx.snapshot(m3).await,
        [(l1, fx.a01, dec("10"), dec("100000"))]
    );
    assert_eq!(
        fx.close(m3).await,
        CloseWrite::Blocked(CloseBlocker::AlreadyClosed)
    );

    // Ghi sổ vào kỳ đã khoá (và tháng trước đó) bị trigger chặn; kỳ sau vẫn ghi được.
    for date in [day(m3, 28), day(m3.prev(), 1)] {
        let id = fx.draft_opening(date, fx.a01, "1").await;
        assert!(period_closed(fx.post_opening(id).await), "{date}");
    }
    // Phiếu nháp ngày trong kỳ m2 → cảnh báo khi xem / khoá m2.
    let late = fx.draft_opening(day(m2, 20), fx.a01, "3").await;
    let d = fx.periods.find(m2).await.unwrap();
    assert_eq!(d.status(), PeriodStatus::Open);
    assert_eq!(d.close_blocker(), None);
    assert_eq!(
        d.draft_count, 3,
        "2 phiếu ngày trong kỳ m3 + 1 phiếu của m2"
    );
    assert!(d.drafts.iter().all(|x| x.kind == StockDocKind::Opening));
    assert!(
        d.drafts
            .iter()
            .any(|x| x.id == late && x.doc_date == day(m2, 20))
    );

    // Kiểm kê đang đếm, bắt đầu trước cuối kỳ → chặn; bắt đầu sau cuối kỳ → không chặn.
    let counts = PgStockCountRepo::new(fx.pool.clone());
    let count = match counts
        .create(
            NewStockCount {
                scope: CountScope {
                    location_id: fx.k1,
                    zone_id: None,
                    storage_bin_id: None,
                },
                notes: None,
                created_by: fx.user,
            },
            &fx.actor,
        )
        .await
        .unwrap()
    {
        CountWrite::Done(c) => c.count.id,
        other => panic!("tạo kiểm kê: {other:?}"),
    };
    assert!(matches!(
        counts.start(count, fx.user, &fx.actor).await.unwrap(),
        CountWrite::Done(_)
    ));
    assert_eq!(fx.periods.find(m2).await.unwrap().close_blocker(), None);
    sqlx::query("UPDATE stock_counts SET started_at = $2 WHERE id = $1")
        .bind(count)
        .bind(day(m2, 15).and_hms_opt(3, 0, 0).unwrap().and_utc())
        .execute(&fx.pool)
        .await
        .unwrap();
    match fx.close(m2).await {
        CloseWrite::Blocked(CloseBlocker::Counting(c)) => assert_eq!(c[0].id, count),
        other => panic!("cần chặn vì kiểm kê: {other:?}"),
    }
    assert!(matches!(
        counts
            .cancel(count, fx.user, "test".into(), &fx.actor)
            .await
            .unwrap(),
        CountWrite::Done(_)
    ));

    let d = fx.closed(m2).await;
    assert_eq!(
        d.draft_count, 3,
        "khoá vẫn trả danh sách phiếu nháp để cảnh báo"
    );
    assert_eq!(fx.snapshot(m2).await.len(), 2);

    // Huỷ phiếu đã ghi sổ trong kỳ đã khoá: bút toán đảo đặt hôm nay → được; ảnh chụp giữ nguyên.
    assert!(matches!(
        fx.openings
            .cancel(ob2, fx.user, "nhập nhầm".into(), &fx.actor)
            .await
            .unwrap(),
        OpeningWrite::Done(_)
    ));
    assert!(
        fx.snapshot(m2)
            .await
            .contains(&(l2, fx.a02, dec("5"), dec("50000")))
    );

    // Chỉ mở lại kỳ khoá gần nhất.
    assert_eq!(
        fx.periods
            .reopen(m3, "x", fx.user, &fx.actor)
            .await
            .unwrap(),
        ReopenWrite::Blocked(ReopenBlocker::NotLatest { latest: m2 })
    );
    assert_eq!(
        fx.periods
            .reopen(m1, "x", fx.user, &fx.actor)
            .await
            .unwrap(),
        ReopenWrite::Blocked(ReopenBlocker::NotClosed)
    );
    let d = match fx
        .periods
        .reopen(m2, "Hoá đơn về muộn", fx.user, &fx.actor)
        .await
        .unwrap()
    {
        ReopenWrite::Done(d) => *d,
        other => panic!("mở lại: {other:?}"),
    };
    let rec = d.record.as_ref().unwrap();
    assert_eq!(
        (
            rec.status,
            rec.balance_count,
            rec.reopen_reason.as_deref(),
            rec.reopened_by.as_ref().map(|u| u.id)
        ),
        (
            PeriodStatus::Open,
            0,
            Some("Hoá đơn về muộn"),
            Some(fx.user)
        )
    );
    assert!(fx.snapshot(m2).await.is_empty());
    assert_eq!(d.state.latest_closed, Some(m3));

    // Thông báo: một job, dữ kiện đọc từ dòng lịch sử mở lại.
    let event = d.events.last().unwrap();
    assert_eq!(event.action, PeriodAction::Reopen);
    let jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_events WHERE topic = 'notification.create' \
         AND payload->>'type' = 'INVENTORY_PERIOD_REOPENED' AND payload->>'entity_id' = $1",
    )
    .bind(event.id.to_string())
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(jobs, 1);
    let notifications = PgNotificationRepo::new(fx.pool.clone());
    let facts = || async {
        notifications
            .facts(
                NotificationType::InventoryPeriodReopened,
                NotificationEntity::InventoryPeriod,
                event.id,
            )
            .await
            .unwrap()
    };
    assert_eq!(
        facts().await,
        Some(NotificationFacts::InventoryPeriodReopened {
            period: m2,
            reason: "Hoá đơn về muộn".into(),
            still_open: true,
        })
    );

    // Kỳ mở lại: ghi được phiếu ngày trong kỳ; khoá lại chụp cả bút toán mới.
    assert!(matches!(
        fx.post_opening(late).await.unwrap(),
        OpeningWrite::Done(_)
    ));
    let d = fx.closed(m2).await;
    let rec = d.record.as_ref().unwrap();
    assert!(rec.reopened_at.is_none() && rec.reopen_reason.is_none());
    assert_eq!(
        d.events.iter().map(|e| e.action).collect::<Vec<_>>(),
        [
            PeriodAction::Close,
            PeriodAction::Reopen,
            PeriodAction::Close
        ]
    );
    assert_eq!(d.events[1].reason.as_deref(), Some("Hoá đơn về muộn"));
    // l1@A01 10 + l2@A02 5 + lô mới @A01 3 (bút toán huỷ phiếu nằm ở tháng hiện tại).
    assert_eq!(fx.snapshot(m2).await.len(), 3);
    match facts().await {
        Some(NotificationFacts::InventoryPeriodReopened { still_open, .. }) => {
            assert!(!still_open)
        }
        other => panic!("{other:?}"),
    }

    let list = fx.periods.list().await.unwrap();
    assert_eq!(
        list.items.iter().map(|r| r.period).collect::<Vec<_>>(),
        [m2, m3]
    );
    assert_eq!(
        (list.state.latest_closed, list.state.next_to_close()),
        (Some(m2), Some(m1))
    );
    // Lịch sử khoá sổ chỉ ghi thêm.
    assert!(
        sqlx::query("DELETE FROM inventory_period_events")
            .execute(&fx.pool)
            .await
            .is_err()
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn reports_start_from_latest_snapshot(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let (m1, m2, m3) = (fx.m1, fx.m2, fx.m3);
    let query = PgStockQueryRepo::new(fx.pool.clone());

    let (_, l1) = fx.opening(day(m3, 10), fx.a01, "10").await;
    fx.opening(day(m2, 5), fx.k2a, "4").await;
    // Chuyển nội bộ K1 (m2) rồi chuyển sang K2 (m1); thêm một lô ở m1.
    fx.transfer(day(m2, 20), l1, fx.a01, fx.a02, "3").await;
    fx.transfer(day(m1, 3), l1, fx.a02, fx.k2a, "2").await;
    fx.opening(day(m1, 10), fx.a01, "1").await;

    let today: NaiveDate =
        sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE")
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    let scopes = [
        StockScope::default(),
        StockScope {
            location_id: Some(fx.k1),
            ..Default::default()
        },
        StockScope {
            storage_bin_id: Some(fx.a02),
            ..Default::default()
        },
        StockScope {
            lot_id: Some(l1),
            ..Default::default()
        },
    ];
    let froms = [day(m1, 1), day(m1, 5), day(m2, 10), day(m3, 1)];
    let report = || async {
        let mut out: Vec<(StockTotals, Vec<(Decimal, Decimal)>)> = Vec::new();
        for from in froms {
            for scope in scopes {
                let card = query
                    .stock_card(
                        StockCardQuery {
                            item_id: fx.gly,
                            from,
                            to: today,
                            scope,
                        },
                        PAGE,
                    )
                    .await
                    .unwrap()
                    .unwrap();
                out.push((
                    card.totals,
                    card.entries
                        .iter()
                        .map(|e| (e.balance_qty, e.balance_value))
                        .collect(),
                ));
            }
            for location_id in [None, Some(fx.k1)] {
                let rows = query
                    .summary(
                        &StockSummaryFilter {
                            from,
                            to: today,
                            location_id,
                            item_type: None,
                            q: None,
                        },
                        PAGE,
                    )
                    .await
                    .unwrap();
                for row in rows.items {
                    out.push((row.totals, Vec::new()));
                }
            }
        }
        out
    };

    let before = report().await;
    fx.closed(m3).await;
    fx.closed(m2).await;
    assert_eq!(report().await, before, "khoá sổ không đổi số liệu báo cáo");

    // Báo cáo từ m1 đọc tồn đầu từ ảnh chụp m2 (sửa tay ảnh chụp → số đổi); báo cáo từ giữa m2
    // đọc ảnh chụp m3 + bút toán đầu m2 (không đổi).
    sqlx::query(
        "UPDATE inventory_period_balances SET qty_base = qty_base + 1000 \
         WHERE period = $1 AND lot_id = $2 AND storage_bin_id = $3",
    )
    .bind(m2.first_day())
    .bind(l1)
    .bind(fx.a01)
    .execute(&fx.pool)
    .await
    .unwrap();
    let card = |from| {
        let query = &query;
        let fx = &fx;
        async move {
            query
                .stock_card(
                    StockCardQuery {
                        item_id: fx.gly,
                        from,
                        to: today,
                        scope: StockScope::default(),
                    },
                    PAGE,
                )
                .await
                .unwrap()
                .unwrap()
                .totals
        }
    };
    assert_eq!(
        card(day(m1, 1)).await.opening_qty,
        before[0].0.opening_qty + dec("1000")
    );
    assert_eq!(card(day(m2, 10)).await, before[2 * 6].0);

    // Mở lại m2: báo cáo quay về ảnh chụp m3 + bút toán, đúng như trước.
    assert!(matches!(
        fx.periods
            .reopen(m2, "kiểm tra", fx.user, &fx.actor)
            .await
            .unwrap(),
        ReopenWrite::Done(_)
    ));
    assert_eq!(report().await, before);
    assert_eq!(
        before[0].0.opening_qty,
        dec("14"),
        "tồn đầu m1: 10 + 4 (chuyển kho không đổi tổng)"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn close_waits_for_postings_in_flight(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let m3 = fx.m3;
    let (ob, l1) = fx.opening(day(m3, 10), fx.a01, "10").await;
    let line: Uuid = sqlx::query_scalar("SELECT id FROM stock_opening_lines WHERE opening_id = $1")
        .bind(ob)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    let insert = "INSERT INTO inventory_movements (movement_type, movement_at, item_id, lot_id, \
         storage_bin_id, qty_base, unit_cost_vnd, opening_line_id, created_by) \
         VALUES ('ADJUSTMENT', $1, $2, $3, $4, 1, 10000, $5, $6)";
    let at = day(m3, 20).and_hms_opt(3, 0, 0).unwrap().and_utc();

    // Chứng từ đang ghi sổ vào m3 (chưa commit) → khoá m3 phải chờ nó.
    let mut posting = fx.pool.begin().await.unwrap();
    sqlx::query(insert)
        .bind(at)
        .bind(fx.gly)
        .bind(l1)
        .bind(fx.a01)
        .bind(line)
        .bind(fx.user)
        .execute(&mut *posting)
        .await
        .unwrap();
    let closing = {
        let periods = fx.periods.clone();
        let (user, actor) = (fx.user, fx.actor.clone());
        tokio::spawn(async move { periods.close(m3, user, &actor).await.unwrap() })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !closing.is_finished(),
        "khoá kỳ phải chờ chứng từ đang ghi sổ"
    );
    posting.commit().await.unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(10), closing)
            .await
            .unwrap()
            .unwrap(),
        CloseWrite::Done(_)
    ));
    assert_eq!(
        fx.snapshot(m3).await,
        [(l1, fx.a01, dec("11"), dec("110000"))],
        "ảnh chụp có cả bút toán vừa commit"
    );

    // Ghi sau khi khoá → bị chặn, kể cả khi transaction bắt đầu trước lúc khoá.
    let err = sqlx::query(insert)
        .bind(at)
        .bind(fx.gly)
        .bind(l1)
        .bind(fx.a01)
        .bind(line)
        .bind(fx.user)
        .execute(&fx.pool)
        .await
        .unwrap_err();
    assert_eq!(
        err.as_database_error().and_then(|e| e.constraint()),
        Some(CHK_INVENTORY_MOVEMENTS_PERIOD_CLOSED)
    );
    // Ngày ngay sau kỳ (00:00 giờ Việt Nam ngày 01 tháng sau) vẫn ghi được.
    let next_start = m3
        .next()
        .first_day()
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        - chrono::Duration::hours(7);
    sqlx::query(insert)
        .bind(next_start)
        .bind(fx.gly)
        .bind(l1)
        .bind(fx.a01)
        .bind(line)
        .bind(fx.user)
        .execute(&fx.pool)
        .await
        .unwrap();
    assert!(
        sqlx::query(insert)
            .bind(next_start - chrono::Duration::milliseconds(1))
            .bind(fx.gly)
            .bind(l1)
            .bind(fx.a01)
            .bind(line)
            .bind(fx.user)
            .execute(&fx.pool)
            .await
            .is_err(),
        "23:59:59.999 ngày cuối kỳ vẫn thuộc kỳ đã khoá"
    );
}
