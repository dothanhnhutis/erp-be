//! Phiếu tồn đầu kỳ + bộ ghi sổ chung: kiểm tra dòng, ghi sổ (gộp lô, cấp mã lô, bút toán
//! OPENING), huỷ (đảo, thiếu tồn, kiểm kê), dùng lại mã lô của phiếu đã huỷ, ghi đồng thời.
//! Chạy: cargo test -p infrastructure --test stock_opening  (cần DATABASE_URL)

use chrono::NaiveDate;
use domain::{
    entities::{
        notification::{NotificationEntity, NotificationType},
        stock::{LotStatus, MovementType, StockDocKind, StockDocStatus},
        stock_opening::StockOpeningDetail,
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::{
        RepoError,
        notification::{NotificationDispatchRepo, NotificationFacts},
        stock::{LotRepo, MovementFilter, StockQueryRepo},
        stock_opening::{
            NewOpeningLine, NewStockOpening, OpeningLinePatch, OpeningLineRejection, OpeningWrite,
            StockOpeningFilter, StockOpeningPatch, StockOpeningRepo, StockOpeningSort,
            UQ_LOTS_LOT_CODE,
        },
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        stock::{lot::PgLotRepo, opening::PgStockOpeningRepo, query::PgStockQueryRepo},
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

/// Loại thông báo của các job `notification.create` đã xếp cho chứng từ `entity_id`.
async fn notification_jobs(pool: &PgPool, entity_id: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT payload->>'type' FROM outbox_events \
         WHERE topic = 'notification.create' AND payload->>'entity_id' = $1::TEXT \
         ORDER BY created_at",
    )
    .bind(entity_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn qc_facts(pool: &PgPool, opening_id: Uuid) -> Option<NotificationFacts> {
    PgNotificationRepo::new(pool.clone())
        .facts(
            NotificationType::LotQcPending,
            NotificationEntity::StockOpening,
            opening_id,
        )
        .await
        .unwrap()
}

const PAGE: PageRequest = PageRequest {
    page: 1,
    page_size: 50,
};

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn day(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}

struct Fx {
    pool: PgPool,
    repo: PgStockOpeningRepo,
    user: Uuid,
    actor: String,
    kg: Uuid,
    g: Uuid,
    l: Uuid,
    gly: Uuid,
    eth: Uuid,
    ro: Uuid,
    k1: Uuid,
    /// Khu NL (nguyên liệu) kho K1.
    tt: Uuid,
    a01: Uuid,
    a02: Uuid,
    tra: Uuid,
    /// Khu BB (bao bì) — sai loại cho nguyên liệu.
    p01: Uuid,
    /// Vị trí đang tắt.
    x01: Uuid,
    /// Lô NCC của GLY.
    vl_gly: Uuid,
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
        let kg = scalar(&pool, "SELECT id FROM uoms WHERE code = 'KG'").await;
        let g = scalar(&pool, "SELECT id FROM uoms WHERE code = 'G'").await;
        let l = scalar(&pool, "SELECT id FROM uoms WHERE code = 'L'").await;
        let mut items = Vec::new();
        for (code, tracked) in [("GLY", true), ("ETH", true), ("RO", false)] {
            items.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, \
                     requires_qc, is_stock_tracked) \
                     VALUES ($1, $1, 'RAW_MATERIAL', $2, $3, $3, $3) RETURNING id",
                )
                .bind(code)
                .bind(kg)
                .bind(tracked)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        let k1: Uuid = sqlx::query_scalar(
            "INSERT INTO locations (code, name) VALUES ('K1', 'K1') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut bins = Vec::new();
        for (zone, zone_type, list) in [
            (
                "NL",
                "RAW_MATERIAL",
                &[
                    ("TT", "TEMPORARY", true),
                    ("A01", "PRESERVATION", true),
                    ("A02", "PRESERVATION", true),
                    ("TRA", "RETURNS", true),
                    ("X01", "PRESERVATION", false),
                ][..],
            ),
            ("BB", "PACKAGING", &[("P01", "PRESERVATION", true)][..]),
        ] {
            let zone: Uuid = sqlx::query_scalar(
                "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
                 VALUES ($1, $2, $2, $3) RETURNING id",
            )
            .bind(k1)
            .bind(zone)
            .bind(zone_type)
            .fetch_one(&pool)
            .await
            .unwrap();
            for (code, bin_type, active) in list {
                bins.push(
                    sqlx::query_scalar::<_, Uuid>(
                        "INSERT INTO storage_bins (zone_id, code, name, bin_type, is_active) \
                         VALUES ($1, $2, $2, $3, $4) RETURNING id",
                    )
                    .bind(zone)
                    .bind(code)
                    .bind(bin_type)
                    .bind(active)
                    .fetch_one(&pool)
                    .await
                    .unwrap(),
                );
            }
        }
        let vl_gly = sqlx::query_scalar(
            "INSERT INTO vendor_lots (item_id, vendor_lot_code) VALUES ($1, 'NCC-77') RETURNING id",
        )
        .bind(items[0])
        .fetch_one(&pool)
        .await
        .unwrap();
        Self {
            repo: PgStockOpeningRepo::new(pool.clone()),
            pool,
            user,
            actor: user.to_string(),
            kg,
            g,
            l,
            gly: items[0],
            eth: items[1],
            ro: items[2],
            k1,
            tt: bins[0],
            a01: bins[1],
            a02: bins[2],
            tra: bins[3],
            x01: bins[4],
            p01: bins[5],
            vl_gly,
        }
    }

    /// Dòng GLY tính theo kg, đã duyệt.
    fn line(&self, bin: Uuid, qty: &str, code: Option<&str>, cost: &str) -> NewOpeningLine {
        NewOpeningLine {
            item_id: self.gly,
            storage_bin_id: bin,
            uom_id: self.kg,
            qty: dec(qty),
            lot_code: code.map(str::to_owned),
            vendor_lot_id: None,
            lot_status: LotStatus::Released,
            unit_cost_vnd: dec(cost),
            package_count: None,
            notes: None,
        }
    }

    async fn create(&self, lines: Vec<NewOpeningLine>) -> OpeningWrite<StockOpeningDetail> {
        self.repo
            .create(
                NewStockOpening {
                    opening_date: day(11, 1),
                    notes: Some("Chốt tồn kho cũ".into()),
                    created_by: self.user,
                    lines,
                },
                &self.actor,
            )
            .await
            .unwrap()
    }

    async fn draft(&self, lines: Vec<NewOpeningLine>) -> StockOpeningDetail {
        match self.create(lines).await {
            OpeningWrite::Done(d) => d,
            other => panic!("tạo phiếu: {other:?}"),
        }
    }

    async fn post(&self, id: Uuid) -> OpeningWrite<StockOpeningDetail> {
        self.repo.post(id, self.user, &self.actor).await.unwrap()
    }

    async fn posted(&self, lines: Vec<NewOpeningLine>) -> StockOpeningDetail {
        let draft = self.draft(lines).await;
        match self.post(draft.opening.id).await {
            OpeningWrite::Done(d) => d,
            other => panic!("ghi sổ: {other:?}"),
        }
    }

    async fn cancel(&self, id: Uuid) -> OpeningWrite<StockOpeningDetail> {
        self.repo
            .cancel(id, self.user, "nhập sai".into(), &self.actor)
            .await
            .unwrap()
    }

    async fn balance(&self, lot: Uuid, bin: Uuid) -> Decimal {
        sqlx::query_scalar(
            "SELECT COALESCE((SELECT qty_base FROM stock_balances \
             WHERE lot_id = $1 AND storage_bin_id = $2), 0)",
        )
        .bind(lot)
        .bind(bin)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Phiếu xuất (mẫu QC) đã ghi sổ: trừ `qty` của lô tại vị trí. Trả về id bút toán.
    async fn issue(&self, lot: Uuid, bin: Uuid, qty: &str) -> Uuid {
        let issue: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_issues (issue_number, issue_type, created_by) \
             VALUES ('GI-' || left(gen_random_uuid()::TEXT, 8), 'QC_SAMPLE', $1) RETURNING id",
        )
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let line: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_issue_lines (issue_id, line_no, item_id, lot_id, storage_bin_id, \
             uom_id, uom_code, uom_name, conversion_factor, qty, planned_qty) \
             VALUES ($1, 1, $2, $3, $4, $5, 'KG', 'Kilôgam', 1, $6::NUMERIC, $6::NUMERIC) RETURNING id",
        )
        .bind(issue)
        .bind(self.gly)
        .bind(lot)
        .bind(bin)
        .bind(self.kg)
        .bind(qty)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, \
             qty_base, unit_cost_vnd, issue_line_id, created_by) \
             SELECT 'ISSUE', $1, $2, $3, -$4::NUMERIC, l.unit_cost_vnd, $5, $6 \
             FROM lots l WHERE l.id = $2 RETURNING id",
        )
        .bind(self.gly)
        .bind(lot)
        .bind(bin)
        .bind(qty)
        .bind(line)
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

fn rejected<T: std::fmt::Debug>(w: OpeningWrite<T>) -> Vec<(i32, OpeningLineRejection)> {
    match w {
        OpeningWrite::LinesRejected(r) => r,
        other => panic!("cần LinesRejected, nhận {other:?}"),
    }
}

fn lot_of(d: &StockOpeningDetail, line_no: i32) -> (Uuid, String) {
    let lot = d.lines[(line_no - 1) as usize].lot.clone().unwrap();
    (lot.id, lot.lot_code)
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn create_validates_every_line_and_numbers_documents(pool: PgPool) {
    let fx = Fx::new(pool).await;
    sqlx::query("UPDATE items SET is_active = FALSE WHERE id = $1")
        .bind(fx.eth)
        .execute(&fx.pool)
        .await
        .unwrap();
    let mut untracked = fx.line(fx.a01, "1", None, "1");
    untracked.item_id = fx.ro;
    let mut inactive = fx.line(fx.a01, "1", None, "1");
    inactive.item_id = fx.eth;
    let mut quarantine_in_preservation = fx.line(fx.a01, "1", None, "1");
    quarantine_in_preservation.lot_status = LotStatus::Quarantine;
    let mut litres = fx.line(fx.a01, "1", None, "1");
    litres.uom_id = fx.l;
    let mut other_vendor_lot = fx.line(fx.a01, "1", None, "1");
    other_vendor_lot.vendor_lot_id = Some(Uuid::now_v7());
    let ok = fx.line(fx.a01, "1", None, "1");

    let r = rejected(
        fx.create(vec![
            ok.clone(),
            untracked,
            inactive,
            fx.line(fx.x01, "1", None, "1"),
            fx.line(fx.p01, "1", None, "1"),
            quarantine_in_preservation,
            litres,
            other_vendor_lot,
            fx.line(Uuid::now_v7(), "1", None, "1"),
        ])
        .await,
    );
    assert_eq!(
        r,
        [
            (2, OpeningLineRejection::ItemUntracked),
            (3, OpeningLineRejection::ItemInactive),
            (4, OpeningLineRejection::BinInactive),
            (5, OpeningLineRejection::BinZoneMismatch),
            (6, OpeningLineRejection::BinTypeMismatch),
            (7, OpeningLineRejection::UomNotUsable),
            (8, OpeningLineRejection::VendorLotNotFound),
            (9, OpeningLineRejection::BinNotFound),
        ]
    );
    // Lỗi → không tốn số phiếu.
    let first = fx.draft(vec![ok.clone()]).await;
    assert!(first.opening.opening_number.starts_with("OB"));
    assert!(first.opening.opening_number.ends_with("-0001"));
    assert_eq!(first.opening.status, StockDocStatus::Draft);
    assert_eq!(first.opening.line_count, 1);

    // Đơn vị cùng nhóm: 500 g = 0,5 kg, giá trị theo đơn vị chính.
    let mut grams = fx.line(fx.a01, "500", None, "30000");
    grams.uom_id = fx.g;
    grams.vendor_lot_id = Some(fx.vl_gly);
    let d = fx
        .draft(vec![grams, fx.line(fx.a02, "2", None, "100.5")])
        .await;
    assert!(d.opening.opening_number.ends_with("-0002"));
    assert_eq!(d.lines[0].uom_code, "G");
    assert_eq!(d.lines[0].qty_base.normalize(), dec("0.5"));
    assert_eq!(d.lines[0].value_vnd, dec("15000"));
    assert_eq!(
        d.lines[0].vendor_lot.as_ref().unwrap().vendor_lot_code,
        "NCC-77"
    );
    assert_eq!(d.opening.total_value_vnd, dec("15201"));
    assert_eq!(d.lines[1].bin.code, "A02");

    // Danh sách: lọc theo hàng, trạng thái; sắp theo số phiếu.
    let page = fx
        .repo
        .list(
            &StockOpeningFilter {
                q: Some("ob".into()),
                status: Some(StockDocStatus::Draft),
                item_id: Some(fx.gly),
                date_from: Some(day(11, 1)),
                date_to: Some(day(11, 1)),
                sort: vec![SortKey::new(
                    StockOpeningSort::OpeningNumber,
                    SortOrder::Asc,
                )],
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.items[0].id, first.opening.id);
    assert_eq!(page.items[1].total_value_vnd, dec("15201"));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn post_merges_lot_codes_assigns_new_codes_and_writes_opening_movements(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let mut quarantine = fx.line(fx.tt, "500", None, "30000");
    quarantine.uom_id = fx.g;
    quarantine.lot_status = LotStatus::Quarantine;
    let mut rejected_lot = fx.line(fx.tra, "5", Some("OLD-2"), "0");
    rejected_lot.lot_status = LotStatus::Rejected;
    let mut a = fx.line(fx.a01, "60", Some("OLD-1"), "25000");
    a.vendor_lot_id = Some(fx.vl_gly);
    let mut b = fx.line(fx.a02, "40", Some("OLD-1"), "25000");
    b.vendor_lot_id = Some(fx.vl_gly);
    let d = fx.posted(vec![a, b, quarantine, rejected_lot]).await;

    assert_eq!(d.opening.status, StockDocStatus::Posted);
    assert_eq!(d.opening.posted_by.as_ref().unwrap().id, fx.user);
    let (old1, code1) = lot_of(&d, 1);
    assert_eq!((lot_of(&d, 2).0, code1.as_str()), (old1, "OLD-1"));
    let (auto, auto_code) = lot_of(&d, 3);
    assert!(
        auto_code.starts_with("LOT") && auto_code.ends_with("-0001"),
        "{auto_code}"
    );
    let (old2, _) = lot_of(&d, 4);

    assert_eq!(fx.balance(old1, fx.a01).await, dec("60"));
    assert_eq!(fx.balance(old1, fx.a02).await, dec("40"));
    assert_eq!(fx.balance(auto, fx.tt).await.normalize(), dec("0.5"));
    assert_eq!(fx.balance(old2, fx.tra).await, dec("5"));

    // Lô: trạng thái theo dòng; lô đã duyệt / loại ghi người ghi sổ là người duyệt.
    let lots = PgLotRepo::new(fx.pool.clone());
    let lot = lots.find(old1).await.unwrap().unwrap().lot;
    assert_eq!(lot.status, LotStatus::Released);
    assert_eq!(lot.released_by.unwrap().id, fx.user);
    assert_eq!(
        lot.qc_notes.as_deref(),
        Some(format!("Tồn đầu kỳ {}", d.opening.opening_number).as_str())
    );
    assert_eq!(lot.vendor_lot.unwrap().id, fx.vl_gly);
    assert_eq!(lot.qty_base, dec("100"));
    let source = lot.source.unwrap();
    assert_eq!(
        (source.kind, source.id),
        (StockDocKind::Opening, d.opening.id)
    );
    let q = lots.find(auto).await.unwrap().unwrap().lot;
    assert_eq!(
        (q.status, q.released_by, q.qc_notes),
        (LotStatus::Quarantine, None, None)
    );
    assert_eq!(q.unit_cost_vnd, dec("30000"));
    // Lô chờ QC → một job thông báo; dữ kiện chỉ có lô QUARANTINE.
    assert_eq!(
        notification_jobs(&fx.pool, d.opening.id).await,
        ["LOT_QC_PENDING"]
    );
    let Some(NotificationFacts::LotQcPending {
        doc_number,
        lots: pending,
    }) = qc_facts(&fx.pool, d.opening.id).await
    else {
        panic!("thiếu dữ kiện lô chờ QC");
    };
    assert_eq!(doc_number, d.opening.opening_number);
    let codes: Vec<_> = pending.iter().map(|l| l.lot_code.as_str()).collect();
    assert_eq!(codes, [auto_code.as_str()]);
    let r = lots.find(old2).await.unwrap().unwrap().lot;
    assert_eq!(r.status, LotStatus::Rejected);
    assert_eq!(r.rejected_by.unwrap().id, fx.user);

    // Bút toán OPENING ở đầu ngày chốt (giờ Việt Nam), giá vốn của lô.
    let movements = PgStockQueryRepo::new(fx.pool.clone())
        .movements(
            &MovementFilter {
                item_id: Some(fx.gly),
                ..Default::default()
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(movements.total, 4);
    for m in &movements.items {
        assert_eq!(m.movement_type, MovementType::Opening);
        assert_eq!(m.movement_at.to_rfc3339(), "2026-10-31T17:00:00+00:00");
        assert_eq!(m.document.kind, StockDocKind::Opening);
        assert_eq!(m.document.number, d.opening.opening_number);
    }
    assert!(movements.items.iter().any(|m| m.value_vnd == dec("15000")));

    // Ghi sổ lần 2 / sửa phiếu đã ghi sổ → sai trạng thái.
    assert_eq!(
        fx.post(d.opening.id).await,
        OpeningWrite::WrongStatus(StockDocStatus::Posted)
    );
    let patch = StockOpeningPatch {
        notes: Some(None),
        ..Default::default()
    };
    assert!(matches!(
        fx.repo
            .update(d.opening.id, patch, &fx.actor)
            .await
            .unwrap(),
        OpeningWrite::WrongStatus(StockDocStatus::Posted)
    ));
    assert!(matches!(
        fx.repo.delete(d.opening.id, &fx.actor).await.unwrap(),
        OpeningWrite::WrongStatus(StockDocStatus::Posted)
    ));

    // Mã lô đang dùng → phiếu khác không lấy được (lúc tạo lẫn lúc ghi sổ).
    let r = rejected(
        fx.create(vec![fx.line(fx.a01, "1", Some("OLD-1"), "1")])
            .await,
    );
    assert_eq!(r, [(1, OpeningLineRejection::LotCodeTaken)]);
    let mut eth = fx.line(fx.a01, "1", Some("OLD-1"), "1");
    eth.item_id = fx.eth;
    let r = rejected(fx.create(vec![eth]).await);
    assert_eq!(r, [(1, OpeningLineRejection::LotCodeOtherItem)]);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn post_checks_lot_groups_counting_bins_and_changed_master_data(pool: PgPool) {
    let fx = Fx::new(pool).await;
    // Cùng mã lô: khác giá / khác hàng → báo từng dòng sau dòng đầu.
    let mut eth = fx.line(fx.a02, "1", Some("NEW-1"), "100");
    eth.item_id = fx.eth;
    let mut other_status = fx.line(fx.tt, "1", Some("NEW-1"), "100");
    other_status.lot_status = LotStatus::Quarantine;
    let d = fx
        .draft(vec![
            fx.line(fx.a01, "1", Some("NEW-1"), "100"),
            fx.line(fx.a02, "1", Some("NEW-1"), "100.5"),
            eth,
            other_status,
            fx.line(fx.a01, "1", Some("NEW-2"), "1"),
        ])
        .await;
    let r = rejected(fx.post(d.opening.id).await);
    assert_eq!(
        r,
        [
            (2, OpeningLineRejection::LotMismatch(1)),
            (3, OpeningLineRejection::LotCodeOtherItem),
            (4, OpeningLineRejection::LotMismatch(1)),
        ]
    );
    // Không ghi gì: không tạo lô, không tốn mã.
    let lots: i64 = sqlx::query_scalar("SELECT count(*) FROM lots")
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(lots, 0);

    // Kho đang kiểm kê + hàng vừa bị tắt → không ghi sổ được.
    let d = fx.draft(vec![fx.line(fx.a01, "1", None, "1")]).await;
    let count: Uuid = sqlx::query_scalar(
        "INSERT INTO stock_counts (count_number, location_id, status, started_at, started_by, \
         created_by) VALUES ('SC-T1', $1, 'COUNTING', now(), $2, $2) RETURNING id",
    )
    .bind(fx.k1)
    .bind(fx.user)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(
        rejected(fx.post(d.opening.id).await),
        [(1, OpeningLineRejection::BinCounting)]
    );
    sqlx::query(
        "UPDATE stock_counts SET status = 'CANCELLED', cancelled_at = now(), \
                 cancelled_by = $2, cancel_reason = 'x' WHERE id = $1",
    )
    .bind(count)
    .bind(fx.user)
    .execute(&fx.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE items SET is_active = FALSE WHERE id = $1")
        .bind(fx.gly)
        .execute(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        rejected(fx.post(d.opening.id).await),
        [(1, OpeningLineRejection::ItemInactive)]
    );

    // Phiếu rỗng.
    let empty = fx.draft(vec![]).await;
    assert_eq!(fx.post(empty.opening.id).await, OpeningWrite::NoLines);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn cancel_reverses_movements_unless_stock_was_used(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let d = fx
        .posted(vec![
            fx.line(fx.a01, "60", Some("OLD-1"), "25000"),
            fx.line(fx.a02, "40", Some("OLD-1"), "25000"),
        ])
        .await;
    let (lot, _) = lot_of(&d, 1);

    // Đã xuất 10 kg tại A01 → không huỷ được, báo đúng chỗ thiếu.
    let issued = fx.issue(lot, fx.a01, "10").await;
    match fx.cancel(d.opening.id).await {
        OpeningWrite::Shortfall(short) => {
            assert_eq!(short.len(), 1);
            assert_eq!(short[0].item_code, "GLY");
            assert_eq!(short[0].lot_code, "OLD-1");
            assert_eq!(short[0].bin_path, "K1/NL/A01");
            assert_eq!(short[0].needed_qty_base, dec("60"));
            assert_eq!(short[0].available_qty_base, dec("50"));
        }
        other => panic!("cần Shortfall, nhận {other:?}"),
    }
    assert_eq!(fx.balance(lot, fx.a01).await, dec("50"));

    // Kho đang kiểm kê → không huỷ được.
    sqlx::query(
        "INSERT INTO stock_counts (count_number, location_id, status, started_at, started_by, \
         created_by) VALUES ('SC-T2', $1, 'COUNTING', now(), $2, $2)",
    )
    .bind(fx.k1)
    .bind(fx.user)
    .execute(&fx.pool)
    .await
    .unwrap();
    // Trả lại 10 kg (đảo phiếu xuất) rồi thử huỷ khi đang kiểm kê.
    sqlx::query(
        "INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, \
         qty_base, unit_cost_vnd, issue_line_id, reverses_movement_id, created_by) \
         SELECT movement_type, item_id, lot_id, storage_bin_id, -qty_base, unit_cost_vnd, \
         issue_line_id, id, created_by FROM inventory_movements WHERE id = $1",
    )
    .bind(issued)
    .execute(&fx.pool)
    .await
    .unwrap();
    assert_eq!(
        fx.cancel(d.opening.id).await,
        OpeningWrite::BinsCounting(vec!["K1/NL/A01".into(), "K1/NL/A02".into()])
    );
    sqlx::query("DELETE FROM stock_counts")
        .execute(&fx.pool)
        .await
        .unwrap();

    let cancelled = match fx.cancel(d.opening.id).await {
        OpeningWrite::Done(d) => d,
        other => panic!("huỷ: {other:?}"),
    };
    assert_eq!(cancelled.opening.status, StockDocStatus::Cancelled);
    assert_eq!(cancelled.opening.cancel_reason.as_deref(), Some("nhập sai"));
    assert_eq!(fx.balance(lot, fx.a01).await, Decimal::ZERO);
    assert_eq!(fx.balance(lot, fx.a02).await, Decimal::ZERO);
    let (reversals, notes): (i64, Option<String>) = sqlx::query_as(
        "SELECT count(*), max(notes) FROM inventory_movements \
         WHERE opening_line_id IS NOT NULL AND reverses_movement_id IS NOT NULL",
    )
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(reversals, 2);
    assert_eq!(
        notes,
        Some(format!("Huỷ phiếu {}", d.opening.opening_number))
    );
    // Lô còn trong hệ thống (tồn 0); huỷ lần 2 → sai trạng thái.
    assert_eq!(
        fx.cancel(d.opening.id).await,
        OpeningWrite::WrongStatus(StockDocStatus::Cancelled)
    );
    // Lô từng xuất / trả thật → mã lô không được dùng lại.
    let r = rejected(
        fx.create(vec![fx.line(fx.a01, "1", Some("OLD-1"), "1")])
            .await,
    );
    assert_eq!(r, [(1, OpeningLineRejection::LotCodeTaken)]);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn lot_code_of_a_cancelled_opening_is_reused(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let mut wrong = fx.line(fx.tt, "10", Some("OLD-9"), "10000");
    wrong.lot_status = LotStatus::Quarantine;
    let first = fx.posted(vec![wrong]).await;
    let (lot, _) = lot_of(&first, 1);
    assert_eq!(notification_jobs(&fx.pool, first.opening.id).await.len(), 1);
    assert!(matches!(
        fx.cancel(first.opening.id).await,
        OpeningWrite::Done(_)
    ));
    // Worker chạy sau khi huỷ → không còn gì để báo.
    assert_eq!(qc_facts(&fx.pool, first.opening.id).await, None);

    let mut right = fx.line(fx.a01, "12", Some("OLD-9"), "12000");
    right.vendor_lot_id = Some(fx.vl_gly);
    let second = fx.posted(vec![right]).await;
    assert_eq!(lot_of(&second, 1).0, lot, "dùng lại lô cũ");
    // Lô đã duyệt sẵn → không báo QC.
    assert!(
        notification_jobs(&fx.pool, second.opening.id)
            .await
            .is_empty()
    );

    let detail = PgLotRepo::new(fx.pool.clone())
        .find(lot)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.lot.status, LotStatus::Released);
    assert_eq!(detail.lot.unit_cost_vnd, dec("12000"));
    assert_eq!(detail.lot.released_by.unwrap().id, fx.user);
    assert_eq!(detail.lot.vendor_lot.unwrap().id, fx.vl_gly);
    assert_eq!(detail.lot.qty_base, dec("12"));
    assert_eq!(detail.lot.source.unwrap().id, second.opening.id);
    assert_eq!(detail.balances.len(), 1);
    assert_eq!(detail.balances[0].bin.code, "A01");
    assert_eq!(detail.balances[0].value_vnd, dec("144000"));

    // Phiếu thứ hai còn hiệu lực → mã lại bị chiếm.
    let r = rejected(
        fx.create(vec![fx.line(fx.a01, "1", Some("OLD-9"), "1")])
            .await,
    );
    assert_eq!(r, [(1, OpeningLineRejection::LotCodeTaken)]);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn draft_lines_are_rechecked_after_each_edit(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let d = fx
        .draft(vec![fx.line(fx.a01, "5", Some("A-1"), "100")])
        .await;
    let id = d.opening.id;
    let line_id = d.lines[0].id;
    let edit = |patch: OpeningLinePatch| fx.repo.update_line(id, line_id, patch, &fx.actor);

    // Chờ QC mà vẫn ở vị trí bảo quản → sai; đổi cả vị trí cùng lúc → được.
    let to_quarantine = OpeningLinePatch {
        lot_status: Some(LotStatus::Quarantine),
        ..Default::default()
    };
    assert_eq!(
        rejected(edit(to_quarantine.clone()).await.unwrap()),
        [(1, OpeningLineRejection::BinTypeMismatch)]
    );
    let d = match edit(OpeningLinePatch {
        storage_bin_id: Some(fx.tt),
        uom_id: Some(fx.g),
        qty: Some(dec("2500")),
        lot_code: Some(None),
        vendor_lot_id: Some(Some(fx.vl_gly)),
        unit_cost_vnd: Some(dec("0")),
        notes: Some(Some("hàng mẫu".into())),
        ..to_quarantine
    })
    .await
    .unwrap()
    {
        OpeningWrite::Done(d) => d,
        other => panic!("sửa dòng: {other:?}"),
    };
    let l = &d.lines[0];
    assert_eq!(l.bin.code, "TT");
    assert_eq!(
        (l.uom_code.as_str(), l.qty_base.normalize()),
        ("G", dec("2.5"))
    );
    assert_eq!(l.lot_code, None);
    assert_eq!(l.lot_status, LotStatus::Quarantine);
    assert_eq!(l.notes.as_deref(), Some("hàng mẫu"));
    assert_eq!(l.vendor_lot.as_ref().unwrap().id, fx.vl_gly);
    assert_eq!(
        rejected(
            edit(OpeningLinePatch {
                uom_id: Some(fx.l),
                ..Default::default()
            })
            .await
            .unwrap()
        ),
        [(1, OpeningLineRejection::UomNotUsable)]
    );

    // Thêm dòng: số dòng tiếp theo; xoá dòng không đánh lại số.
    let added = match fx
        .repo
        .add_line(id, fx.line(fx.a02, "1", None, "1"), &fx.actor)
        .await
        .unwrap()
    {
        OpeningWrite::Done(d) => d,
        other => panic!("thêm dòng: {other:?}"),
    };
    assert_eq!(added.lines[1].line_no, 2);
    assert_eq!(
        rejected(
            fx.repo
                .add_line(id, fx.line(fx.x01, "1", None, "1"), &fx.actor)
                .await
                .unwrap()
        ),
        [(3, OpeningLineRejection::BinInactive)]
    );
    assert_eq!(
        fx.repo.delete_line(id, line_id, &fx.actor).await.unwrap(),
        OpeningWrite::Done(())
    );
    assert_eq!(
        fx.repo.delete_line(id, line_id, &fx.actor).await.unwrap(),
        OpeningWrite::LineNotFound
    );
    let patch = StockOpeningPatch {
        opening_date: Some(day(10, 31)),
        notes: Some(None),
    };
    let d = match fx.repo.update(id, patch, &fx.actor).await.unwrap() {
        OpeningWrite::Done(d) => d,
        other => panic!("sửa phiếu: {other:?}"),
    };
    assert_eq!(
        (d.opening.opening_date, d.opening.notes),
        (day(10, 31), None)
    );
    assert_eq!(d.lines.len(), 1);
    assert_eq!(d.lines[0].line_no, 2);

    // Xoá phiếu nháp kèm dòng.
    assert_eq!(
        fx.repo.delete(id, &fx.actor).await.unwrap(),
        OpeningWrite::Done(())
    );
    assert!(fx.repo.find(id).await.unwrap().is_none());
    assert_eq!(
        fx.repo.delete(id, &fx.actor).await.unwrap(),
        OpeningWrite::NotFound
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn concurrent_posts_cannot_create_the_same_lot_code_twice(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let a = fx
        .draft(vec![fx.line(fx.a01, "1", Some("RACE-1"), "1")])
        .await;
    let b = fx
        .draft(vec![fx.line(fx.a02, "1", Some("RACE-1"), "1")])
        .await;
    let (ra, rb) = tokio::join!(
        fx.repo.post(a.opening.id, fx.user, &fx.actor),
        fx.repo.post(b.opening.id, fx.user, &fx.actor)
    );
    let outcomes = [ra, rb];
    let done = outcomes
        .iter()
        .filter(|r| matches!(r, Ok(OpeningWrite::Done(_))))
        .count();
    assert_eq!(done, 1, "{outcomes:?}");
    assert!(
        outcomes.iter().any(|r| match r {
            Err(RepoError::UniqueViolation(c)) => c == UQ_LOTS_LOT_CODE,
            Ok(OpeningWrite::LinesRejected(r)) => {
                r == &[(1, OpeningLineRejection::LotCodeTaken)]
            }
            _ => false,
        }),
        "{outcomes:?}"
    );
    let total: Decimal = sqlx::query_scalar("SELECT sum(qty_base) FROM stock_balances")
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(total, dec("1"));
}
