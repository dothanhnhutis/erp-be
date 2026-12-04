//! QC lô (duyệt / loại / tạm giữ + hồ sơ QC + thông báo) và phiếu chuyển kho (kiểm dòng theo
//! trạng thái lô, ghi sổ TRANSFER_OUT / TRANSFER_IN, thiếu tồn, dòng nối tiếp, huỷ, kiểm kê).
//! Chạy: cargo test -p infrastructure --test lot_qc_transfer  (cần DATABASE_URL)

use chrono::{DateTime, TimeZone, Utc};
use domain::{
    entities::{
        notification::{NotificationEntity, NotificationType},
        stock::{LotStatus, MovementType, PartialDate, QcAction, StockDocStatus},
        stock_opening::StockOpeningDetail,
        stock_transfer::StockTransferDetail,
        warehouse::BinType,
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::{
        notification::{NotificationDispatchRepo, NotificationFacts},
        stock::{LotQcWrite, LotRepo, MovementFilter, NewCoaFile, StockQueryRepo, VendorLotRepo},
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
        stock_transfer::{
            NewStockTransfer, NewTransferLine, StockTransferFilter, StockTransferPatch,
            StockTransferRepo, StockTransferSort, TransferLinePatch, TransferLineRejection,
            TransferWrite,
        },
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        stock::{
            lot::PgLotRepo, opening::PgStockOpeningRepo, query::PgStockQueryRepo,
            transfer::PgStockTransferRepo, vendor_lot::PgVendorLotRepo,
        },
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

const PAGE: PageRequest = PageRequest {
    page: 1,
    page_size: 50,
};

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Loại thông báo của các job `notification.create` đã xếp cho `entity_id`.
async fn notification_jobs(pool: &PgPool, entity_id: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT payload->>'type' FROM outbox_events \
         WHERE topic = 'notification.create' AND payload->>'entity_id' = $1::TEXT \
         ORDER BY created_at, id",
    )
    .bind(entity_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

struct Fx {
    pool: PgPool,
    lots: PgLotRepo,
    transfers: PgStockTransferRepo,
    /// Thủ kho.
    user: Uuid,
    actor: String,
    /// Nhân viên QC.
    qc: Uuid,
    kg: Uuid,
    g: Uuid,
    /// Hàng quản lý theo lô (cần lô NCC + COA để duyệt).
    gly: Uuid,
    /// Hàng không quản lý theo lô.
    eth: Uuid,
    k2: Uuid,
    tt: Uuid,
    tt2: Uuid,
    a01: Uuid,
    a02: Uuid,
    tra: Uuid,
    huy: Uuid,
    x01: Uuid,
    p01: Uuid,
    /// Vị trí bảo quản ở kho K2.
    k2a: Uuid,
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
        let g = scalar(&pool, "SELECT id FROM uoms WHERE code = 'G'").await;
        let mut items = Vec::new();
        for (code, lot_managed) in [("GLY", true), ("ETH", false)] {
            items.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, \
                     requires_qc) VALUES ($1, $1, 'RAW_MATERIAL', $2, $3, TRUE) RETURNING id",
                )
                .bind(code)
                .bind(kg)
                .bind(lot_managed)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        let mut bins = Vec::new();
        for (location, zones) in [
            (
                "K1",
                &[
                    (
                        "NL",
                        "RAW_MATERIAL",
                        &[
                            ("TT", "TEMPORARY", true),
                            ("TT2", "TEMPORARY", true),
                            ("A01", "PRESERVATION", true),
                            ("A02", "PRESERVATION", true),
                            ("TRA", "RETURNS", true),
                            ("HUY", "DISPOSAL", true),
                            ("X01", "PRESERVATION", false),
                        ][..],
                    ),
                    ("BB", "PACKAGING", &[("P01", "PRESERVATION", true)][..]),
                ][..],
            ),
            (
                "K2",
                &[("NL", "RAW_MATERIAL", &[("A01", "PRESERVATION", true)][..])][..],
            ),
        ] {
            let loc: Uuid = sqlx::query_scalar(
                "INSERT INTO locations (code, name) VALUES ($1, $1) RETURNING id",
            )
            .bind(location)
            .fetch_one(&pool)
            .await
            .unwrap();
            bins.push(loc);
            for (zone, zone_type, list) in zones {
                let zone: Uuid = sqlx::query_scalar(
                    "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
                     VALUES ($1, $2, $2, $3) RETURNING id",
                )
                .bind(loc)
                .bind(zone)
                .bind(zone_type)
                .fetch_one(&pool)
                .await
                .unwrap();
                for (code, bin_type, active) in *list {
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
        }
        // bins: [K1, TT, TT2, A01, A02, TRA, HUY, X01, P01, K2, K2/A01]
        Self {
            lots: PgLotRepo::new(pool.clone()),
            transfers: PgStockTransferRepo::new(pool.clone()),
            pool,
            user,
            actor: user.to_string(),
            qc,
            kg,
            g,
            gly: items[0],
            eth: items[1],
            tt: bins[1],
            tt2: bins[2],
            a01: bins[3],
            a02: bins[4],
            tra: bins[5],
            huy: bins[6],
            x01: bins[7],
            p01: bins[8],
            k2: bins[9],
            k2a: bins[10],
        }
    }

    /// Phiếu tồn đầu kỳ ngày 01/11/2026, mỗi hàng một dòng chờ QC ở TT, giá vốn 25.000.
    async fn opening(&self, lines: &[(Uuid, &str)]) -> StockOpeningDetail {
        let repo = PgStockOpeningRepo::new(self.pool.clone());
        let lines = lines
            .iter()
            .map(|(item, qty)| NewOpeningLine {
                item_id: *item,
                storage_bin_id: self.tt,
                uom_id: self.kg,
                qty: dec(qty),
                lot_code: None,
                vendor_lot_id: None,
                lot_status: LotStatus::Quarantine,
                unit_cost_vnd: dec("25000"),
                package_count: None,
                notes: None,
            })
            .collect();
        let draft = match repo
            .create(
                NewStockOpening {
                    opening_date: chrono::NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
                    notes: None,
                    created_by: self.user,
                    lines,
                },
                &self.actor,
            )
            .await
            .unwrap()
        {
            OpeningWrite::Done(d) => d,
            other => panic!("tạo phiếu tồn đầu: {other:?}"),
        };
        match repo
            .post(draft.opening.id, self.user, &self.actor)
            .await
            .unwrap()
        {
            OpeningWrite::Done(d) => d,
            other => panic!("ghi sổ tồn đầu: {other:?}"),
        }
    }

    async fn qc(&self, lot: Uuid, action: QcAction, notes: Option<&str>) -> LotQcWrite<LotStatus> {
        match self
            .lots
            .change_status(
                lot,
                action,
                self.qc,
                notes.map(str::to_owned),
                None,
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

    fn line(&self, lot: Uuid, from: Uuid, to: Uuid, qty: &str) -> NewTransferLine {
        NewTransferLine {
            lot_id: lot,
            from_bin_id: from,
            to_bin_id: to,
            uom_id: None,
            qty: dec(qty),
            notes: None,
        }
    }

    async fn create(
        &self,
        at: Option<DateTime<Utc>>,
        lines: Vec<NewTransferLine>,
    ) -> TransferWrite<StockTransferDetail> {
        self.transfers
            .create(
                NewStockTransfer {
                    transferred_at: at,
                    reason: Some("Cất hàng sau QC".into()),
                    notes: None,
                    created_by: self.user,
                    lines,
                },
                &self.actor,
            )
            .await
            .unwrap()
    }

    async fn draft(&self, lines: Vec<NewTransferLine>) -> StockTransferDetail {
        match self.create(None, lines).await {
            TransferWrite::Done(d) => d,
            other => panic!("tạo phiếu chuyển: {other:?}"),
        }
    }

    async fn post(&self, id: Uuid) -> TransferWrite<StockTransferDetail> {
        self.transfers
            .post(id, self.user, &self.actor)
            .await
            .unwrap()
    }

    async fn posted(&self, lines: Vec<NewTransferLine>) -> StockTransferDetail {
        let draft = self.draft(lines).await;
        match self.post(draft.transfer.id).await {
            TransferWrite::Done(d) => d,
            other => panic!("ghi sổ phiếu chuyển: {other:?}"),
        }
    }

    async fn cancel(&self, id: Uuid) -> TransferWrite<StockTransferDetail> {
        self.transfers
            .cancel(id, self.user, "chuyển nhầm".into(), &self.actor)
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
}

fn lot_of(d: &StockOpeningDetail, i: usize) -> Uuid {
    d.lines[i].lot.as_ref().unwrap().id
}

fn rejected<T: std::fmt::Debug>(w: TransferWrite<T>) -> Vec<(i32, TransferLineRejection)> {
    match w {
        TransferWrite::LinesRejected(r) => r,
        other => panic!("cần LinesRejected, nhận {other:?}"),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn qc_follows_rules_and_keeps_an_append_only_history(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let ob = fx.opening(&[(fx.gly, "100"), (fx.eth, "50")]).await;
    let (gly, eth) = (lot_of(&ob, 0), lot_of(&ob, 1));

    // Lô mới có một dòng "tạo lô" trong hồ sơ QC.
    let detail = fx.lots.find(gly).await.unwrap().unwrap();
    assert_eq!(detail.qc_events.len(), 1);
    let created = &detail.qc_events[0];
    assert_eq!(created.from_status, None);
    assert_eq!(created.to_status, LotStatus::Quarantine);
    assert_eq!(created.created_by.as_ref().unwrap().id, fx.user);
    assert_eq!(
        created.notes.as_deref(),
        Some(format!("Tồn đầu kỳ {}", ob.opening.opening_number).as_str())
    );

    // Hàng quản lý theo lô: thiếu lô NCC → thiếu COA → hết hạn → duyệt được.
    assert_eq!(
        fx.qc(gly, QcAction::Release, None).await,
        LotQcWrite::VendorLotMissing
    );
    let vendor_lots = PgVendorLotRepo::new(fx.pool.clone());
    let vl: Uuid = sqlx::query_scalar(
        "INSERT INTO vendor_lots (item_id, vendor_lot_code, expiry_date, expiry_date_precision) \
         VALUES ($1, 'NCC-1', '2026-10-01', 'MONTH') RETURNING id",
    )
    .bind(fx.gly)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    fx.lots
        .set_vendor_lot(gly, Some(vl), &fx.actor)
        .await
        .unwrap();
    assert_eq!(
        fx.qc(gly, QcAction::Release, None).await,
        LotQcWrite::CoaMissing
    );
    vendor_lots
        .attach_coa(
            vl,
            NewCoaFile {
                file_id: Uuid::now_v7(),
                destination: format!("vendor-lots/{vl}/coa"),
                file_name: "coa.pdf".into(),
                original_name: "coa.pdf".into(),
                mime_type: "application/pdf",
                size: 10,
            },
            fx.user,
        )
        .await
        .unwrap();
    assert_eq!(
        fx.qc(gly, QcAction::Release, None).await,
        LotQcWrite::Expired(PartialDate::parse("2026-10").unwrap())
    );
    sqlx::query("UPDATE vendor_lots SET expiry_date = '2028-06-01' WHERE id = $1")
        .bind(vl)
        .execute(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        fx.qc(gly, QcAction::Release, Some("Đạt theo COA")).await,
        LotQcWrite::Done(LotStatus::Released)
    );
    let lot = fx.lots.find(gly).await.unwrap().unwrap().lot;
    assert_eq!(lot.released_by.unwrap().id, fx.qc);
    assert_eq!(lot.qc_notes.as_deref(), Some("Đạt theo COA"));
    let released_at = lot.released_at.unwrap();

    // Đồ thị trạng thái: không duyệt lại; tạm giữ giữ thông tin lần duyệt trước.
    assert_eq!(
        fx.qc(gly, QcAction::Release, None).await,
        LotQcWrite::WrongStatus(LotStatus::Released)
    );
    assert_eq!(
        fx.qc(gly, QcAction::Hold, Some("Khiếu nại màu")).await,
        LotQcWrite::Done(LotStatus::Quarantine)
    );
    let lot = fx.lots.find(gly).await.unwrap().unwrap().lot;
    assert_eq!(lot.released_at, Some(released_at));
    assert_eq!(
        fx.qc(gly, QcAction::Hold, Some("x")).await,
        LotQcWrite::WrongStatus(LotStatus::Quarantine)
    );
    assert_eq!(
        fx.qc(gly, QcAction::Reject, Some("Sai màu")).await,
        LotQcWrite::Done(LotStatus::Rejected)
    );
    assert_eq!(
        fx.qc(gly, QcAction::Release, None).await,
        LotQcWrite::WrongStatus(LotStatus::Rejected)
    );
    let lot = fx.lots.find(gly).await.unwrap().unwrap();
    assert_eq!(lot.lot.rejected_by.unwrap().id, fx.qc);
    let history: Vec<_> = lot
        .qc_events
        .iter()
        .map(|e| (e.from_status, e.to_status, e.notes.as_deref()))
        .collect();
    assert_eq!(
        history[1..],
        [
            (
                Some(LotStatus::Quarantine),
                LotStatus::Released,
                Some("Đạt theo COA")
            ),
            (
                Some(LotStatus::Released),
                LotStatus::Quarantine,
                Some("Khiếu nại màu")
            ),
            (
                Some(LotStatus::Quarantine),
                LotStatus::Rejected,
                Some("Sai màu")
            ),
        ]
    );
    assert!(
        lot.qc_events[1..]
            .iter()
            .all(|e| e.created_by.as_ref().is_some_and(|u| u.id == fx.qc))
    );
    assert_eq!(
        notification_jobs(&fx.pool, gly).await,
        ["LOT_RELEASED", "LOT_QC_PENDING", "LOT_REJECTED"]
    );

    // Hàng không quản lý theo lô: duyệt không cần lô NCC / COA.
    assert_eq!(
        fx.qc(eth, QcAction::Release, None).await,
        LotQcWrite::Done(LotStatus::Released)
    );
    assert_eq!(
        fx.qc(Uuid::now_v7(), QcAction::Release, None).await,
        LotQcWrite::NotFound
    );

    // Hồ sơ QC chỉ ghi thêm.
    for sql in [
        "UPDATE lot_status_events SET notes = 'sửa' WHERE lot_id = $1",
        "DELETE FROM lot_status_events WHERE lot_id = $1",
    ] {
        let err = sqlx::query(sql)
            .bind(gly)
            .execute(&fx.pool)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("chỉ được ghi thêm"),
            "{sql}: {err}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn lot_notifications_read_the_current_status(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let ob = fx.opening(&[(fx.eth, "50")]).await;
    let eth = lot_of(&ob, 0);
    let notifications = PgNotificationRepo::new(fx.pool.clone());
    let facts = |kind| notifications.facts(kind, NotificationEntity::Lot, eth);

    fx.qc(eth, QcAction::Release, Some("Đạt")).await;
    let Some(NotificationFacts::LotQc {
        lot_code,
        item_code,
        qty_base,
        base_uom_code,
        bins,
        vendor,
        source_number,
        notes,
        ..
    }) = facts(NotificationType::LotReleased).await.unwrap()
    else {
        panic!("cần dữ kiện lô đã duyệt");
    };
    assert_eq!(lot_code, ob.lines[0].lot.as_ref().unwrap().lot_code);
    assert_eq!(item_code, "ETH");
    assert_eq!((qty_base, base_uom_code.as_str()), (dec("50"), "KG"));
    assert_eq!(bins, [("K1/NL/TT".to_owned(), BinType::Temporary)]);
    assert_eq!(vendor, None);
    assert_eq!(
        source_number.as_deref(),
        Some(ob.opening.opening_number.as_str())
    );
    assert_eq!(notes.as_deref(), Some("Đạt"));

    // Trạng thái đã đổi tiếp → thông báo cũ bị bỏ (không báo sai).
    fx.qc(eth, QcAction::Reject, Some("Kiểm lại không đạt"))
        .await;
    assert_eq!(facts(NotificationType::LotReleased).await.unwrap(), None);
    assert!(
        facts(NotificationType::LotRejected)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(facts(NotificationType::LotQcPending).await.unwrap(), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn transfer_lines_must_fit_the_lot_status(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let ob = fx.opening(&[(fx.eth, "100")]).await;
    let lot = lot_of(&ob, 0);

    // Lô chờ QC: chỉ sang tạm trữ.
    let lines = vec![
        fx.line(lot, fx.tt, fx.a01, "1"),
        fx.line(lot, fx.tt, fx.tt, "1"),
        fx.line(lot, fx.tt, fx.x01, "1"),
        fx.line(lot, fx.tt, fx.p01, "1"),
        fx.line(Uuid::now_v7(), fx.tt, fx.tt2, "1"),
        fx.line(lot, Uuid::now_v7(), fx.tt2, "1"),
        fx.line(lot, fx.tt, Uuid::now_v7(), "1"),
        fx.line(lot, fx.tt, fx.tt2, "1"),
    ];
    use TransferLineRejection::*;
    assert_eq!(
        rejected(fx.create(None, lines).await),
        [
            (1, ToBinTypeMismatch(LotStatus::Quarantine)),
            (2, SameBin),
            (3, ToBinInactive),
            (4, ToBinZoneMismatch),
            (5, LotNotFound),
            (6, FromBinNotFound),
            (7, ToBinNotFound),
        ]
    );
    // Không có dòng nào được ghi, không lấy số phiếu.
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM stock_transfers")
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);

    // Đơn vị: vắng → đơn vị chính; gam được quy đổi.
    let mut grams = fx.line(lot, fx.tt, fx.tt2, "2500");
    grams.uom_id = Some(fx.g);
    let draft = fx
        .draft(vec![fx.line(lot, fx.tt, fx.tt2, "1.5"), grams])
        .await;
    assert_eq!(draft.transfer.status, StockDocStatus::Draft);
    assert!(draft.transfer.transfer_number.starts_with("ST"));
    assert_eq!(draft.lines[0].uom_code, "KG");
    assert_eq!(draft.lines[1].qty_base, dec("2.5"));
    assert_eq!(draft.lines[1].from_bin.code, "TT");
    assert_eq!(draft.lines[1].to_bin.code, "TT2");
    assert_eq!(draft.lines[1].lot.status, LotStatus::Quarantine);

    // Đã duyệt → bảo quản; không đạt → hàng trả về / loại bỏ.
    fx.qc(lot, QcAction::Release, None).await;
    let id = draft.transfer.id;
    let r = fx
        .transfers
        .add_line(id, fx.line(lot, fx.tt, fx.tt2, "1"), &fx.actor)
        .await
        .unwrap();
    assert_eq!(rejected(r), [(3, ToBinTypeMismatch(LotStatus::Released))]);
    for ok in [fx.a01, fx.k2a] {
        let r = fx
            .transfers
            .add_line(id, fx.line(lot, fx.tt, ok, "1"), &fx.actor)
            .await
            .unwrap();
        assert!(matches!(r, TransferWrite::Done(_)), "{r:?}");
    }
    // Dòng cũ (tạm trữ → tạm trữ) không còn hợp → ghi sổ báo theo trạng thái lúc ghi sổ.
    assert_eq!(
        rejected(fx.post(id).await),
        [
            (1, ToBinTypeMismatch(LotStatus::Released)),
            (2, ToBinTypeMismatch(LotStatus::Released)),
        ]
    );
    fx.qc(lot, QcAction::Reject, Some("Không đạt")).await;
    let r = fx
        .transfers
        .update_line(
            id,
            draft.lines[0].id,
            TransferLinePatch {
                to_bin_id: Some(fx.tra),
                ..Default::default()
            },
            &fx.actor,
        )
        .await
        .unwrap();
    let TransferWrite::Done(d) = r else {
        panic!("sửa dòng: {r:?}")
    };
    assert_eq!(d.lines[0].to_bin.code, "TRA");
    let r = fx
        .transfers
        .update_line(
            id,
            draft.lines[0].id,
            TransferLinePatch {
                to_bin_id: Some(fx.huy),
                uom_id: Some(fx.g),
                qty: Some(dec("500")),
                ..Default::default()
            },
            &fx.actor,
        )
        .await
        .unwrap();
    let TransferWrite::Done(d) = r else {
        panic!("sửa dòng: {r:?}")
    };
    assert_eq!(
        (d.lines[0].uom_code.as_str(), d.lines[0].qty_base),
        ("G", dec("0.5"))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn posting_moves_stock_at_the_same_cost_and_cancel_reverses_it(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let ob = fx.opening(&[(fx.eth, "100")]).await;
    let lot = lot_of(&ob, 0);
    fx.qc(lot, QcAction::Release, None).await;

    // Cất hàng: tạm trữ → 2 vị trí bảo quản, một ở kho khác.
    let st = fx
        .posted(vec![
            fx.line(lot, fx.tt, fx.a01, "60"),
            fx.line(lot, fx.tt, fx.k2a, "40"),
        ])
        .await;
    assert_eq!(st.transfer.status, StockDocStatus::Posted);
    assert_eq!(st.transfer.posted_by.as_ref().unwrap().id, fx.user);
    assert_eq!(fx.balance(lot, fx.tt).await, Decimal::ZERO);
    assert_eq!(fx.balance(lot, fx.a01).await, dec("60"));
    assert_eq!(fx.balance(lot, fx.k2a).await, dec("40"));

    let query = PgStockQueryRepo::new(fx.pool.clone());
    let moves = query
        .movements(
            &MovementFilter {
                lot_id: Some(lot),
                ..Default::default()
            },
            PAGE,
        )
        .await
        .unwrap();
    let transfer_moves: Vec<_> = moves
        .items
        .iter()
        .filter(|m| m.document.id == st.transfer.id)
        .collect();
    assert_eq!(transfer_moves.len(), 4);
    assert!(transfer_moves.iter().all(|m| {
        m.unit_cost_vnd == dec("25000") && m.movement_at == st.transfer.transferred_at
    }));
    let net: Decimal = transfer_moves.iter().map(|m| m.qty_base).sum();
    assert_eq!(net, Decimal::ZERO);
    assert_eq!(
        transfer_moves
            .iter()
            .filter(|m| m.movement_type == MovementType::TransferOut)
            .count(),
        2
    );

    // Dòng nối tiếp (A01 → A02 → K2/A01) ghi được dù thứ tự dòng ngược.
    let chain = fx
        .posted(vec![
            fx.line(lot, fx.a02, fx.k2a, "60"),
            fx.line(lot, fx.a01, fx.a02, "60"),
        ])
        .await;
    assert_eq!(fx.balance(lot, fx.a01).await, Decimal::ZERO);
    assert_eq!(fx.balance(lot, fx.a02).await, Decimal::ZERO);
    assert_eq!(fx.balance(lot, fx.k2a).await, dec("100"));

    // Phiếu đầu không huỷ được: hàng ở A01 đã chuyển tiếp.
    let TransferWrite::Shortfall(short) = fx.cancel(st.transfer.id).await else {
        panic!("cần Shortfall");
    };
    assert_eq!(short[0].bin_path, "K1/NL/A01");
    assert_eq!(
        (short[0].needed_qty_base, short[0].available_qty_base),
        (dec("60"), Decimal::ZERO)
    );
    // Tồn đầu kỳ cũng không huỷ được: hàng đã rời vị trí nhận.
    let ob_cancel = PgStockOpeningRepo::new(fx.pool.clone())
        .cancel(ob.opening.id, fx.user, "x".into(), &fx.actor)
        .await
        .unwrap();
    assert!(
        matches!(ob_cancel, OpeningWrite::Shortfall(_)),
        "{ob_cancel:?}"
    );

    // Huỷ phiếu sau → hàng về lại; rồi huỷ được phiếu đầu.
    let TransferWrite::Done(c) = fx.cancel(chain.transfer.id).await else {
        panic!("huỷ phiếu nối tiếp");
    };
    assert_eq!(c.transfer.status, StockDocStatus::Cancelled);
    assert_eq!(c.transfer.cancel_reason.as_deref(), Some("chuyển nhầm"));
    assert_eq!(fx.balance(lot, fx.a01).await, dec("60"));
    assert_eq!(fx.balance(lot, fx.k2a).await, dec("40"));
    assert!(matches!(
        fx.cancel(st.transfer.id).await,
        TransferWrite::Done(_)
    ));
    assert_eq!(fx.balance(lot, fx.tt).await, dec("100"));
    assert!(matches!(
        fx.cancel(st.transfer.id).await,
        TransferWrite::WrongStatus(StockDocStatus::Cancelled)
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn posting_checks_stock_time_and_counting(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let ob = fx.opening(&[(fx.eth, "100")]).await;
    let lot = lot_of(&ob, 0);

    // Gộp hai dòng cùng (lô, vị trí đi) mới thấy thiếu.
    let draft = fx
        .draft(vec![
            fx.line(lot, fx.tt, fx.tt2, "70"),
            fx.line(lot, fx.tt, fx.tt2, "40"),
        ])
        .await;
    let TransferWrite::Shortfall(short) = fx.post(draft.transfer.id).await else {
        panic!("cần Shortfall");
    };
    assert_eq!(
        (
            short[0].bin_path.as_str(),
            short[0].needed_qty_base,
            short[0].available_qty_base
        ),
        ("K1/NL/TT", dec("110"), dec("100"))
    );
    assert_eq!(fx.balance(lot, fx.tt).await, dec("100"));

    // Thời điểm chuyển trước lúc nhận lô (01/11/2026).
    let early = Utc.with_ymd_and_hms(2026, 10, 20, 3, 0, 0).unwrap();
    let TransferWrite::Done(d) = fx
        .create(Some(early), vec![fx.line(lot, fx.tt, fx.tt2, "1")])
        .await
    else {
        panic!("tạo phiếu");
    };
    assert_eq!(
        rejected(fx.post(d.transfer.id).await),
        [(1, TransferLineRejection::BeforeLotReceived)]
    );
    let r = fx
        .transfers
        .update(
            d.transfer.id,
            StockTransferPatch {
                transferred_at: Some(Utc.with_ymd_and_hms(2026, 11, 2, 3, 0, 0).unwrap()),
                reason: Some(None),
                ..Default::default()
            },
            &fx.actor,
        )
        .await
        .unwrap();
    let TransferWrite::Done(updated) = r else {
        panic!("sửa phiếu: {r:?}");
    };
    assert_eq!(updated.transfer.reason, None);

    // Kho K1 đang kiểm kê → không ghi sổ được.
    let k1: Uuid = sqlx::query_scalar("SELECT id FROM locations WHERE code = 'K1'")
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    let count: Uuid = sqlx::query_scalar(
        "INSERT INTO stock_counts (count_number, location_id, status, started_at, started_by, \
         created_by) VALUES ('SC-1', $1, 'COUNTING', now(), $2, $2) RETURNING id",
    )
    .bind(k1)
    .bind(fx.user)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(
        rejected(fx.post(d.transfer.id).await),
        [(1, TransferLineRejection::BinCounting)]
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
    let TransferWrite::Done(posted) = fx.post(d.transfer.id).await else {
        panic!("ghi sổ");
    };
    assert_eq!(
        posted.transfer.transferred_at,
        Utc.with_ymd_and_hms(2026, 11, 2, 3, 0, 0).unwrap()
    );
    // Phiếu đã ghi sổ: không sửa / xoá / thêm dòng.
    let id = posted.transfer.id;
    assert!(matches!(
        fx.transfers.delete(id, &fx.actor).await.unwrap(),
        TransferWrite::WrongStatus(StockDocStatus::Posted)
    ));
    assert!(matches!(
        fx.transfers
            .add_line(id, fx.line(lot, fx.tt, fx.tt2, "1"), &fx.actor)
            .await
            .unwrap(),
        TransferWrite::WrongStatus(StockDocStatus::Posted)
    ));
    assert!(matches!(
        fx.post(id).await,
        TransferWrite::WrongStatus(StockDocStatus::Posted)
    ));
    // Phiếu rỗng không ghi sổ được.
    let empty = fx.draft(vec![]).await;
    assert!(matches!(
        fx.post(empty.transfer.id).await,
        TransferWrite::NoLines
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn drafts_are_editable_and_listable(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let ob = fx.opening(&[(fx.eth, "100"), (fx.gly, "10")]).await;
    let (eth, gly) = (lot_of(&ob, 0), lot_of(&ob, 1));
    fx.qc(eth, QcAction::Release, None).await;

    let to_k2 = fx.posted(vec![fx.line(eth, fx.tt, fx.k2a, "5")]).await;
    let draft = fx
        .draft(vec![
            fx.line(gly, fx.tt, fx.tt2, "1"),
            fx.line(eth, fx.tt, fx.a01, "1"),
        ])
        .await;
    let id = draft.transfer.id;
    match fx
        .transfers
        .delete_line(id, draft.lines[0].id, &fx.actor)
        .await
        .unwrap()
    {
        TransferWrite::Done(()) => {}
        other => panic!("xoá dòng: {other:?}"),
    }
    assert!(matches!(
        fx.transfers
            .delete_line(id, draft.lines[0].id, &fx.actor)
            .await
            .unwrap(),
        TransferWrite::LineNotFound
    ));
    let TransferWrite::Done(d) = fx
        .transfers
        .add_line(id, fx.line(gly, fx.tt, fx.tt2, "2"), &fx.actor)
        .await
        .unwrap()
    else {
        panic!("thêm dòng");
    };
    // `line_no` không đánh lại.
    assert_eq!(
        d.lines.iter().map(|l| l.line_no).collect::<Vec<_>>(),
        [2, 3]
    );

    let list = |filter: StockTransferFilter| {
        let repo = fx.transfers.clone();
        async move {
            repo.list(&filter, PAGE)
                .await
                .unwrap()
                .items
                .into_iter()
                .map(|t| t.transfer_number)
                .collect::<Vec<_>>()
        }
    };
    let all = StockTransferFilter {
        q: None,
        status: None,
        item_id: None,
        lot_id: None,
        location_id: None,
        date_from: None,
        date_to: None,
        sort: vec![SortKey::new(
            StockTransferSort::TransferNumber,
            SortOrder::Asc,
        )],
    };
    let (n1, n2) = (
        to_k2.transfer.transfer_number.clone(),
        d.transfer.transfer_number.clone(),
    );
    assert_eq!(list(all.clone()).await, [n1.as_str(), n2.as_str()]);
    assert_eq!(
        list(StockTransferFilter {
            status: Some(StockDocStatus::Draft),
            ..all.clone()
        })
        .await,
        [n2.as_str()]
    );
    assert_eq!(
        list(StockTransferFilter {
            lot_id: Some(gly),
            ..all.clone()
        })
        .await,
        [n2.as_str()]
    );
    assert_eq!(
        list(StockTransferFilter {
            location_id: Some(fx.k2),
            ..all.clone()
        })
        .await,
        [n1.as_str()]
    );
    assert_eq!(
        list(StockTransferFilter {
            q: Some(n2[n2.len() - 4..].to_owned()),
            item_id: Some(fx.gly),
            ..all.clone()
        })
        .await,
        [n2.as_str()]
    );

    // Xoá phiếu nháp kèm dòng.
    assert!(matches!(
        fx.transfers.delete(id, &fx.actor).await.unwrap(),
        TransferWrite::Done(())
    ));
    assert!(fx.transfers.find(id).await.unwrap().is_none());
    assert!(matches!(
        fx.transfers
            .update(id, StockTransferPatch::default(), &fx.actor)
            .await
            .unwrap(),
        TransferWrite::NotFound
    ));
    // Phiếu khác không bị đụng.
    let kept = fx.transfers.find(to_k2.transfer.id).await.unwrap().unwrap();
    assert_eq!(kept.lines.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn qc_waits_for_a_transfer_that_is_posting(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let ob = fx.opening(&[(fx.eth, "10")]).await;
    let lot = lot_of(&ob, 0);
    fx.qc(lot, QcAction::Release, None).await;

    // Phiếu chuyển đang ghi sổ giữ khoá `FOR SHARE` trên lô (như `check_lines` lúc ghi sổ).
    let mut posting = fx.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM lots WHERE id = $1 FOR SHARE")
        .bind(lot)
        .execute(&mut *posting)
        .await
        .unwrap();
    let lots = fx.lots.clone();
    let qc = fx.qc;
    let hold = tokio::spawn(async move {
        lots.change_status(lot, QcAction::Hold, qc, Some("kiểm lại".into()), None, "qc")
            .await
            .unwrap()
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!hold.is_finished(), "QC phải chờ phiếu chuyển commit");
    posting.commit().await.unwrap();
    let LotQcWrite::Done(d) = hold.await.unwrap() else {
        panic!("tạm giữ sau khi phiếu chuyển xong");
    };
    assert_eq!(d.lot.status, LotStatus::Quarantine);
}
