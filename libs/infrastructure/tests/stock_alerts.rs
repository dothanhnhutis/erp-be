//! Cảnh báo kho + lịch chạy hằng ngày: lô sắp / đã hết hạn (ngưỡng theo hàng, theo tham số,
//! theo kho), ngày kiểm lại, tồn dưới mức tối thiểu (tính lô chờ QC + PO đang về), số đếm, dữ
//! kiện thông báo hằng ngày, khoá lần chạy khi nhiều worker, dọn thông báo cũ.
//! Chạy: cargo test -p infrastructure --test stock_alerts  (cần DATABASE_URL)

use chrono::{Duration, NaiveDate, Utc};
use domain::{
    entities::{
        notification::{NotificationEntity, NotificationType},
        scheduled_job::ScheduledJob,
        stock::{LotStatus, QcAction},
        stock_alert::{AlertCounts, AlertSettings},
    },
    outbox::CreateNotificationJob,
    pagination::PageRequest,
    repositories::{
        notification::{NotificationDispatchRepo, NotificationFacts},
        scheduled_job::ScheduledJobRepo,
        stock::{LotQcWrite, LotRepo},
        stock_alert::{ExpiringFilter, LowStockFilter, RetestFilter, StockAlertRepo},
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        scheduled_job::PgScheduledJobRepo,
        stock::{alert::PgStockAlertRepo, lot::PgLotRepo, opening::PgStockOpeningRepo},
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
const SETTINGS: AlertSettings = AlertSettings {
    expiry_warning_days: 90,
    retest_warning_days: 30,
};

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Dòng tồn đầu: (hàng, vị trí, lượng kg, mã lô, lô NCC, trạng thái).
type OpeningSeed<'a> = (Uuid, &'a str, &'a str, &'a str, Option<Uuid>, LotStatus);

struct Fx {
    pool: PgPool,
    alerts: PgStockAlertRepo,
    lots: PgLotRepo,
    user: Uuid,
    actor: String,
    kg: Uuid,
    gly: Uuid,
    nia: Uuid,
    k2: Uuid,
    today: NaiveDate,
}

async fn id(pool: &PgPool, sql: &'static str, bind: &str) -> Uuid {
    sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_one(pool)
        .await
        .unwrap()
}

impl Fx {
    /// Kho K1 (A01 bảo quản, T01 tạm trữ, R01 hàng trả) và K2 (B01 bảo quản), khu nguyên liệu.
    /// GLY: tồn tối thiểu 100, đặt gợi ý 250. NIA: báo trước hạn 30 ngày, tối thiểu 3. BOT (bao
    /// bì): tối thiểu 1, chưa có tồn. OLD: tối thiểu nhưng đã tắt.
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let user: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('thukho@test.vn', 'thukho', 'ACTIVE', 'x') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let kg = id(&pool, "SELECT id FROM uoms WHERE code = $1", "KG").await;
        let pcs = id(&pool, "SELECT id FROM uoms WHERE code = $1", "PCS").await;
        // (mã, loại, đơn vị, tối thiểu, đặt gợi ý, ngày báo trước hạn, đang bật)
        type ItemSeed<'a> = (
            &'a str,
            &'a str,
            Uuid,
            Option<&'a str>,
            Option<&'a str>,
            Option<i32>,
            bool,
        );
        let item =
            async |(code, item_type, uom, min, reorder, warn, active): ItemSeed<'_>| -> Uuid {
                sqlx::query_scalar(
                "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, \
                 requires_qc, min_stock_qty_base, reorder_qty_base, expiry_warning_days, is_active) \
                 VALUES ($1, $1, $2, $3, FALSE, FALSE, $4::NUMERIC, $5::NUMERIC, $6, $7) \
                 RETURNING id",
            )
            .bind(code)
            .bind(item_type)
            .bind(uom)
            .bind(min)
            .bind(reorder)
            .bind(warn)
            .bind(active)
            .fetch_one(&pool)
            .await
            .unwrap()
            };
        let gly = item((
            "GLY",
            "RAW_MATERIAL",
            kg,
            Some("100"),
            Some("250"),
            None,
            true,
        ))
        .await;
        let nia = item(("NIA", "RAW_MATERIAL", kg, Some("3"), None, Some(30), true)).await;
        item(("BOT", "PACKAGING", pcs, Some("1"), None, None, true)).await;
        item(("OLD", "PACKAGING", pcs, Some("1"), None, None, false)).await;

        let mut locations = Vec::new();
        for (location, bins) in [
            (
                "K1",
                &[
                    ("A01", "PRESERVATION"),
                    ("T01", "TEMPORARY"),
                    ("R01", "RETURNS"),
                ][..],
            ),
            ("K2", &[("B01", "PRESERVATION")][..]),
        ] {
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
            for (code, bin_type) in bins {
                sqlx::query(
                    "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
                     VALUES ($1, $2, $2, $3)",
                )
                .bind(zone)
                .bind(code)
                .bind(bin_type)
                .execute(&pool)
                .await
                .unwrap();
            }
        }
        let today: NaiveDate =
            sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE")
                .fetch_one(&pool)
                .await
                .unwrap();
        Self {
            alerts: PgStockAlertRepo::new(pool.clone()),
            lots: PgLotRepo::new(pool.clone()),
            pool,
            actor: user.to_string(),
            user,
            kg,
            gly,
            nia,
            k2: locations[1],
            today,
        }
    }

    async fn bin(&self, code: &str) -> Uuid {
        id(
            &self.pool,
            "SELECT id FROM storage_bins WHERE code = $1",
            code,
        )
        .await
    }

    async fn lot(&self, code: &str) -> Uuid {
        id(&self.pool, "SELECT id FROM lots WHERE lot_code = $1", code).await
    }

    /// Lô NCC hạn `expiry_in` ngày nữa (âm = đã hết hạn).
    async fn vendor_lot(&self, item: Uuid, code: &str, expiry_in: i64) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO vendor_lots (item_id, vendor_lot_code, expiry_date, expiry_date_precision) \
             VALUES ($1, $2, $3, 'DAY') RETURNING id",
        )
        .bind(item)
        .bind(code)
        .bind(self.today + Duration::days(expiry_in))
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Ghi sổ một phiếu tồn đầu.
    async fn opening(&self, lines: &[OpeningSeed<'_>]) -> Uuid {
        let mut new_lines = Vec::new();
        for (item, bin, qty, lot_code, vendor_lot_id, status) in lines {
            new_lines.push(NewOpeningLine {
                item_id: *item,
                storage_bin_id: self.bin(bin).await,
                uom_id: self.kg,
                qty: dec(qty),
                lot_code: Some((*lot_code).to_owned()),
                vendor_lot_id: *vendor_lot_id,
                lot_status: *status,
                unit_cost_vnd: dec("1000"),
                package_count: None,
                notes: None,
            });
        }
        let repo = PgStockOpeningRepo::new(self.pool.clone());
        let id = match repo
            .create(
                NewStockOpening {
                    opening_date: self.today,
                    notes: None,
                    created_by: self.user,
                    lines: new_lines,
                },
                &self.actor,
            )
            .await
            .unwrap()
        {
            OpeningWrite::Done(d) => d.opening.id,
            other => panic!("tạo tồn đầu: {other:?}"),
        };
        match repo.post(id, self.user, &self.actor).await.unwrap() {
            OpeningWrite::Done(_) => id,
            other => panic!("ghi sổ tồn đầu: {other:?}"),
        }
    }

    /// PO trạng thái `status`, một dòng `item` đặt `ordered` kg, đã nhận `received` kg.
    async fn purchase_order(
        &self,
        number: &str,
        status: &str,
        item: Uuid,
        ordered: &str,
        received: &str,
    ) {
        let vendor: Uuid =
            sqlx::query_scalar("INSERT INTO vendors (code, name) VALUES ($1, $1) RETURNING id")
                .bind(format!("NCC-{number}"))
                .fetch_one(&self.pool)
                .await
                .unwrap();
        let po: Uuid = sqlx::query_scalar(
            "INSERT INTO purchase_orders (po_number, vendor_id, order_date, created_by) \
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(number)
        .bind(vendor)
        .bind(self.today)
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO purchase_order_lines \
             (po_id, line_no, item_id, uom_id, uom_code, uom_name, conversion_factor, \
              ordered_qty, unit_price) \
             VALUES ($1, 1, $2, $3, 'KG', 'Kilôgam', 1, $4::NUMERIC, 1000)",
        )
        .bind(po)
        .bind(item)
        .bind(self.kg)
        .bind(ordered)
        .execute(&self.pool)
        .await
        .unwrap();
        if status != "DRAFT" {
            sqlx::query(
                "UPDATE purchase_orders SET status = $2, confirmed_by = $3, confirmed_at = now(), \
                 cancelled_by = CASE WHEN $2 = 'CANCELLED' THEN $3 END, \
                 cancelled_at = CASE WHEN $2 = 'CANCELLED' THEN now() END, \
                 cancel_reason = CASE WHEN $2 = 'CANCELLED' THEN 'thử' END \
                 WHERE id = $1",
            )
            .bind(po)
            .bind(status)
            .bind(self.user)
            .execute(&self.pool)
            .await
            .unwrap();
        }
        sqlx::query("UPDATE purchase_order_lines SET received_qty = $2::NUMERIC WHERE po_id = $1")
            .bind(po)
            .bind(received)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// Dữ liệu chung:
    /// - L-1 GLY 10 kg đã duyệt, hết hạn 3 ngày trước.
    /// - L-2 GLY 20 kg (K1) + 5 kg (K2) đã duyệt, còn 60 ngày.
    /// - L-3 GLY 30 kg chờ QC, còn 200 ngày.
    /// - L-4 NIA 4 kg đã duyệt, còn 60 ngày (NIA báo trước 30 ngày).
    /// - L-5 GLY 7 kg bị loại, không có hạn.
    /// - L-6 GLY hết hạn nhưng phiếu tồn đầu đã huỷ → tồn 0.
    /// - PO: GLY đã xác nhận đặt 40 nhận 10; nháp 1000; huỷ 1000.
    async fn seed(&self) {
        let v1 = self.vendor_lot(self.gly, "V1", -3).await;
        let v2 = self.vendor_lot(self.gly, "V2", 60).await;
        let v3 = self.vendor_lot(self.gly, "V3", 200).await;
        let v4 = self.vendor_lot(self.nia, "V4", 60).await;
        let v6 = self.vendor_lot(self.gly, "V6", -1).await;
        use LotStatus::*;
        self.opening(&[
            (self.gly, "A01", "10", "L-1", Some(v1), Released),
            (self.gly, "A01", "20", "L-2", Some(v2), Released),
            (self.gly, "B01", "5", "L-2", Some(v2), Released),
            (self.gly, "T01", "30", "L-3", Some(v3), Quarantine),
            (self.nia, "A01", "4", "L-4", Some(v4), Released),
            (self.gly, "R01", "7", "L-5", None, Rejected),
        ])
        .await;
        let cancelled = self
            .opening(&[(self.gly, "A01", "9", "L-6", Some(v6), Released)])
            .await;
        match PgStockOpeningRepo::new(self.pool.clone())
            .cancel(cancelled, self.user, "nhập nhầm".into(), &self.actor)
            .await
            .unwrap()
        {
            OpeningWrite::Done(_) => {}
            other => panic!("huỷ tồn đầu: {other:?}"),
        }
        self.purchase_order("PO-1", "CONFIRMED", self.gly, "40", "10")
            .await;
        self.purchase_order("PO-2", "DRAFT", self.gly, "1000", "0")
            .await;
        self.purchase_order("PO-3", "CANCELLED", self.gly, "1000", "0")
            .await;
    }

    async fn expiring_codes(&self, filter: ExpiringFilter) -> Vec<String> {
        self.alerts
            .expiring(&filter, SETTINGS, PAGE)
            .await
            .unwrap()
            .items
            .into_iter()
            .map(|e| e.lot.lot_code)
            .collect()
    }

    async fn retest_codes(&self, within_days: Option<i32>) -> Vec<String> {
        self.alerts
            .retest_due(
                &RetestFilter {
                    within_days,
                    ..Default::default()
                },
                SETTINGS,
                PAGE,
            )
            .await
            .unwrap()
            .items
            .into_iter()
            .map(|r| r.lot.lot_code)
            .collect()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn expiring_lots_use_item_threshold_location_and_filters(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.seed().await;

    // Mặc định: GLY 90 ngày, NIA 30 ngày → L-1 (đã hết hạn) + L-2. Không có L-6 (tồn 0), L-5
    // (không có hạn), L-3 (200 ngày), L-4 (60 > 30).
    let page = fx
        .alerts
        .expiring(&ExpiringFilter::default(), SETTINGS, PAGE)
        .await
        .unwrap();
    assert_eq!(page.total, 2);
    let (l1, l2) = (&page.items[0], &page.items[1]);
    assert_eq!(l1.lot.lot_code, "L-1");
    assert!(l1.lot.is_expired);
    assert_eq!((l1.days_left, l1.warning_days), (-3, 90));
    assert_eq!(l1.qty_base, dec("10"));
    assert_eq!(l1.value_vnd, dec("10000"));
    assert_eq!(l2.lot.lot_code, "L-2");
    assert!(!l2.lot.is_expired && l2.days_left == 60);
    assert_eq!(l2.qty_base, dec("25"));
    let bins: Vec<_> = l2.balances.iter().map(|b| b.bin.code.as_str()).collect();
    assert_eq!(bins, ["A01", "B01"]);

    // Ngưỡng theo tham số áp cho mọi hàng: thêm L-4.
    assert_eq!(
        fx.expiring_codes(ExpiringFilter {
            within_days: Some(90),
            ..Default::default()
        })
        .await,
        ["L-1", "L-2", "L-4"]
    );
    // Theo kho: chỉ phần tồn ở K2.
    let k2 = fx
        .alerts
        .expiring(
            &ExpiringFilter {
                location_id: Some(fx.k2),
                ..Default::default()
            },
            SETTINGS,
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(k2.total, 1);
    assert_eq!(k2.items[0].qty_base, dec("5"));
    assert_eq!(k2.items[0].balances.len(), 1);
    // Trạng thái + chỉ đã / chưa hết hạn + theo hàng.
    assert_eq!(
        fx.expiring_codes(ExpiringFilter {
            within_days: Some(365),
            status: Some(LotStatus::Quarantine),
            ..Default::default()
        })
        .await,
        ["L-3"]
    );
    assert_eq!(
        fx.expiring_codes(ExpiringFilter {
            expired: Some(true),
            ..Default::default()
        })
        .await,
        ["L-1"]
    );
    assert_eq!(
        fx.expiring_codes(ExpiringFilter {
            expired: Some(false),
            within_days: Some(365),
            item_id: Some(fx.gly),
            ..Default::default()
        })
        .await,
        ["L-2", "L-3"]
    );
    // Phân trang: tổng vẫn đủ.
    let first = fx
        .alerts
        .expiring(
            &ExpiringFilter::default(),
            SETTINGS,
            PageRequest {
                page: 2,
                page_size: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (first.total, first.items[0].lot.lot_code.as_str()),
        (2, "L-2")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn low_stock_counts_quarantine_and_open_purchase_orders(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.seed().await;

    // GLY: đã duyệt còn hạn 25 (L-2) + chờ QC 30 (L-3) + PO đang về 30 = 85 < 100. Không tính
    // L-1 (hết hạn), L-5 (bị loại), PO nháp / huỷ. NIA: 4 ≥ 3 → đủ. BOT: chưa có tồn. OLD: tắt.
    let page = fx
        .alerts
        .low_stock(&LowStockFilter::default(), PAGE)
        .await
        .unwrap();
    let codes: Vec<_> = page.items.iter().map(|l| l.item.code.as_str()).collect();
    assert_eq!(codes, ["BOT", "GLY"]);
    let gly = &page.items[1];
    assert_eq!(
        (
            gly.released_qty_base,
            gly.quarantine_qty_base,
            gly.on_order_qty_base
        ),
        (dec("25"), dec("30"), dec("30"))
    );
    assert_eq!(gly.shortage_qty_base(), dec("15"));
    assert_eq!(gly.suggested_order_qty_base(), dec("250"));
    let bot = &page.items[0];
    assert_eq!(bot.available_qty_base(), Decimal::ZERO);
    assert_eq!(bot.suggested_order_qty_base(), dec("1"));

    // Theo kho K2: chỉ 5 kg của L-2; PO đang về vẫn tính.
    let k2 = fx
        .alerts
        .low_stock(
            &LowStockFilter {
                location_id: Some(fx.k2),
                item_type: Some(domain::entities::item::ItemType::RawMaterial),
            },
            PAGE,
        )
        .await
        .unwrap();
    let codes: Vec<_> = k2.items.iter().map(|l| l.item.code.as_str()).collect();
    assert_eq!(codes, ["GLY", "NIA"]);
    assert_eq!(k2.items[0].released_qty_base, dec("5"));
    assert_eq!(k2.items[0].on_order_qty_base, dec("30"));
    assert_eq!(k2.items[1].available_qty_base(), Decimal::ZERO);
}

#[sqlx::test(migrations = "./migrations")]
async fn retest_dates_follow_qc_and_drive_alerts_counts_and_digest(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let notifications = PgNotificationRepo::new(fx.pool.clone()).with_alert_settings(SETTINGS);
    let digest = async || {
        notifications
            .facts(
                NotificationType::StockAlertDigest,
                NotificationEntity::StockAlert,
                Uuid::now_v7(),
            )
            .await
            .unwrap()
    };
    // Chưa có gì để cảnh báo (BOT / GLY / NIA chưa có tồn nhưng có tồn tối thiểu → có cảnh báo
    // tồn thấp) → bỏ tồn tối thiểu thì không còn gì.
    sqlx::query("UPDATE items SET min_stock_qty_base = NULL, reorder_qty_base = NULL")
        .execute(&fx.pool)
        .await
        .unwrap();
    assert_eq!(digest().await, None);
    sqlx::query("UPDATE items SET min_stock_qty_base = 100 WHERE code = 'GLY'")
        .execute(&fx.pool)
        .await
        .unwrap();
    fx.seed().await;

    let (l2, l3, l4) = (
        fx.lot("L-2").await,
        fx.lot("L-3").await,
        fx.lot("L-4").await,
    );
    let set = async |lot: Uuid, days: Option<i64>| {
        fx.lots
            .set_retest_date(lot, days.map(|d| fx.today + Duration::days(d)), &fx.actor)
            .await
            .unwrap()
    };
    let LotQcWrite::Done(detail) = set(l2, Some(10)).await else {
        panic!("đặt ngày kiểm lại L-2");
    };
    assert_eq!(detail.lot.retest_date, Some(fx.today + Duration::days(10)));
    set(l4, Some(100)).await;
    // Lô chưa duyệt không có ngày kiểm lại.
    assert_eq!(
        set(l3, Some(10)).await,
        LotQcWrite::WrongStatus(LotStatus::Quarantine)
    );

    assert_eq!(fx.retest_codes(None).await, ["L-2"]);
    assert_eq!(fx.retest_codes(Some(120)).await, ["L-2", "L-4"]);
    let due = fx
        .alerts
        .retest_due(&RetestFilter::default(), SETTINGS, PAGE)
        .await
        .unwrap();
    assert_eq!(
        (due.items[0].days_left, due.items[0].qty_base),
        (10, dec("25"))
    );

    // Duyệt kèm ngày kiểm lại; tạm giữ giữ nguyên; duyệt lại không kèm → bỏ.
    let qc = async |action: QcAction, retest: Option<i64>| match fx
        .lots
        .change_status(
            l3,
            action,
            fx.user,
            Some("QC".into()),
            retest.map(|d| fx.today + Duration::days(d)),
            &fx.actor,
        )
        .await
        .unwrap()
    {
        LotQcWrite::Done(d) => d.lot.retest_date,
        other => panic!("QC {action:?}: {other:?}"),
    };
    assert_eq!(
        qc(QcAction::Release, Some(5)).await,
        Some(fx.today + Duration::days(5))
    );
    assert_eq!(fx.retest_codes(None).await, ["L-3", "L-2"]);
    assert_eq!(
        qc(QcAction::Hold, None).await,
        Some(fx.today + Duration::days(5))
    );
    // Đang chờ QC → không còn trong cảnh báo kiểm lại.
    assert_eq!(fx.retest_codes(None).await, ["L-2"]);
    assert_eq!(qc(QcAction::Release, None).await, None);
    // Bỏ ngày kiểm lại.
    set(l2, None).await;
    assert!(fx.retest_codes(None).await.is_empty());
    set(l2, Some(0)).await;

    // GLY: 25 + 30 (L-3 đã duyệt lại) + 30 PO = 85 < 100.
    let counts = fx.alerts.counts(SETTINGS).await.unwrap();
    assert_eq!(
        counts,
        AlertCounts {
            expired: 1,
            expiring: 1,
            retest_due: 1,
            low_stock: 1,
        }
    );

    let Some(NotificationFacts::StockAlertDigest(d)) = digest().await else {
        panic!("phải có dữ kiện cảnh báo");
    };
    assert_eq!(d.counts, counts);
    assert_eq!(d.date, fx.today);
    assert_eq!(d.expired[0].lot.lot_code, "L-1");
    assert_eq!(d.expiring[0].lot.lot_code, "L-2");
    assert_eq!(
        (
            d.retest_due[0].lot.lot_code.as_str(),
            d.retest_due[0].days_left
        ),
        ("L-2", 0)
    );
    assert_eq!(d.low_stock[0].item.code, "GLY");
}

#[sqlx::test(migrations = "./migrations")]
async fn daily_runs_are_claimed_once_and_old_notifications_purged(pool: PgPool) {
    sync_system(&pool).await.unwrap();
    let repo = PgScheduledJobRepo::new(pool.clone());
    let day = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();

    // Hai worker cùng lúc: chỉ một bên xếp được job.
    let (a, b) = tokio::join!(
        repo.start_stock_alert_digest(day),
        repo.start_stock_alert_digest(day)
    );
    assert_eq!([a.unwrap(), b.unwrap()].iter().filter(|x| **x).count(), 1);
    assert!(!repo.start_stock_alert_digest(day).await.unwrap());
    assert!(
        repo.start_stock_alert_digest(day.succ_opt().unwrap())
            .await
            .unwrap()
    );

    let payloads: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT payload FROM outbox_events WHERE topic = 'notification.create' ORDER BY created_at",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(payloads.len(), 2);
    let job: CreateNotificationJob = serde_json::from_value(payloads[0].clone()).unwrap();
    assert_eq!(job.kind, NotificationType::StockAlertDigest);
    assert_eq!(job.entity_type, NotificationEntity::StockAlert);
    assert_eq!(job.actor_id, None);

    // Việc dọn có khoá riêng.
    assert!(
        repo.claim(ScheduledJob::NotificationPurge, day)
            .await
            .unwrap()
    );
    assert!(
        !repo
            .claim(ScheduledJob::NotificationPurge, day)
            .await
            .unwrap()
    );

    // Dọn: chỉ thông báo cũ hơn mốc, người nhận xoá theo.
    let user: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, username, status, password_hash) \
         VALUES ('qc@test.vn', 'qc', 'ACTIVE', 'x') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for days_ago in [400, 200, 10] {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO notifications (id, type, severity, title, body, created_at) \
             VALUES ($1, 'STOCK_ALERT_DIGEST', 'WARNING', 't', 'b', \
                     now() - make_interval(days => $2)) \
             RETURNING id",
        )
        .bind(Uuid::now_v7())
        .bind(days_ago)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO notification_recipients (notification_id, user_id) VALUES ($1, $2)",
        )
        .bind(id)
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
    }
    let before = Utc::now() - Duration::days(180);
    assert_eq!(repo.purge_notifications(before, 1).await.unwrap(), 1);
    assert_eq!(repo.purge_notifications(before, 1000).await.unwrap(), 1);
    assert_eq!(repo.purge_notifications(before, 1000).await.unwrap(), 0);
    let left: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM notifications), (SELECT count(*) FROM notification_recipients)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, (1, 1));
}
