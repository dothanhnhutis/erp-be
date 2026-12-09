//! Xuất kho (chọn lô FEFO, luật theo loại phiếu, ghi sổ / huỷ, gợi ý), điều chỉnh tồn (chiều
//! theo lý do, ghi sổ / huỷ) và kiểm kê (khoá vị trí, chụp tồn, đếm, thông báo, ghi sổ / huỷ).
//! Chạy: cargo test -p infrastructure --test stock_issue_count  (cần DATABASE_URL)

use chrono::Utc;
use domain::{
    entities::{
        notification::{NotificationEntity, NotificationType},
        stock::{LotStatus, MovementType, QcAction, StockDocStatus},
        stock_adjustment::{AdjustmentReason, StockAdjustmentDetail},
        stock_count::{CountStatus, StockCountDetail},
        stock_issue::{IssueType, StockIssueDetail},
        stock_opening::StockOpeningDetail,
    },
    repositories::{
        notification::{NotificationDispatchRepo, NotificationFacts},
        stock::{LotQcWrite, LotRepo},
        stock_adjustment::{
            AdjustmentLinePatch, AdjustmentLineRejection, AdjustmentWrite, NewAdjustmentLine,
            NewStockAdjustment, StockAdjustmentPatch, StockAdjustmentRepo,
        },
        stock_count::{
            CountLinePatch, CountLineRejection, CountScope, CountScopeRejection, CountWrite,
            NewCountLine, NewStockCount, StockCountRepo,
        },
        stock_issue::{
            IssueLineRejection, IssueWrite, NewIssueLine, NewStockIssue, StockIssueRepo,
        },
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        stock::{
            adjustment::PgStockAdjustmentRepo, count::PgStockCountRepo, issue::PgStockIssueRepo,
            lot::PgLotRepo, opening::PgStockOpeningRepo,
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

async fn scalar(pool: &PgPool, sql: &'static str) -> Uuid {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// Một dòng tồn đầu: hàng, vị trí, lượng (kg), trạng thái, hạn dùng (lô NCC) nếu có.
struct Seed<'a> {
    item: Uuid,
    bin: Uuid,
    qty: &'a str,
    status: LotStatus,
    expiry: Option<&'a str>,
}

struct Fx {
    pool: PgPool,
    issues: PgStockIssueRepo,
    adjustments: PgStockAdjustmentRepo,
    counts: PgStockCountRepo,
    user: Uuid,
    actor: String,
    g: Uuid,
    /// Hàng quản lý theo lô.
    gly: Uuid,
    /// Hàng không quản lý theo lô.
    eth: Uuid,
    k1: Uuid,
    nl: Uuid,
    k2: Uuid,
    tt: Uuid,
    a01: Uuid,
    a02: Uuid,
    tra: Uuid,
    x01: Uuid,
    p01: Uuid,
    k2a: Uuid,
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
        let mut ids = Vec::new();
        for (location, zones) in [
            (
                "K1",
                &[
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
            ids.push(loc);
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
                ids.push(zone);
                for (code, bin_type, active) in *list {
                    ids.push(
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
        // ids: [K1, NL, TT, A01, A02, TRA, X01, BB, P01, K2, K2/NL, K2/NL/A01]
        Self {
            issues: PgStockIssueRepo::new(pool.clone()),
            adjustments: PgStockAdjustmentRepo::new(pool.clone()),
            counts: PgStockCountRepo::new(pool.clone()),
            pool,
            user,
            actor: user.to_string(),
            g,
            gly: items[0],
            eth: items[1],
            k1: ids[0],
            nl: ids[1],
            k2: ids[9],
            tt: ids[2],
            a01: ids[3],
            a02: ids[4],
            tra: ids[5],
            x01: ids[6],
            p01: ids[8],
            k2a: ids[11],
        }
    }

    /// Ghi sổ tồn đầu kỳ ngày 01/11/2026, mỗi dòng một lô, giá vốn 10.000 / kg.
    async fn opening(&self, seeds: &[Seed<'_>]) -> Vec<Uuid> {
        let repo = PgStockOpeningRepo::new(self.pool.clone());
        let kg = scalar(&self.pool, "SELECT id FROM uoms WHERE code = 'KG'").await;
        let mut lines = Vec::new();
        for (i, s) in seeds.iter().enumerate() {
            let vendor_lot = match s.expiry {
                None => None,
                Some(expiry) => Some(
                    sqlx::query_scalar::<_, Uuid>(
                        "INSERT INTO vendor_lots (item_id, vendor_lot_code, expiry_date, \
                         expiry_date_precision) VALUES ($1, $2, $3::DATE, 'DAY') RETURNING id",
                    )
                    .bind(s.item)
                    .bind(format!("VL{i}-{}", Uuid::now_v7()))
                    .bind(expiry)
                    .fetch_one(&self.pool)
                    .await
                    .unwrap(),
                ),
            };
            lines.push(NewOpeningLine {
                item_id: s.item,
                storage_bin_id: s.bin,
                uom_id: kg,
                qty: dec(s.qty),
                lot_code: None,
                vendor_lot_id: vendor_lot,
                lot_status: s.status,
                unit_cost_vnd: dec("10000"),
                package_count: None,
                notes: None,
            });
        }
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
            other => panic!("tạo tồn đầu: {other:?}"),
        };
        let posted: StockOpeningDetail = match repo
            .post(draft.opening.id, self.user, &self.actor)
            .await
            .unwrap()
        {
            OpeningWrite::Done(d) => d,
            other => panic!("ghi sổ tồn đầu: {other:?}"),
        };
        posted
            .lines
            .iter()
            .map(|l| l.lot.as_ref().unwrap().id)
            .collect()
    }

    fn line(&self, item: Uuid, qty: &str) -> NewIssueLine {
        NewIssueLine {
            item_id: item,
            lot_id: None,
            storage_bin_id: None,
            location_id: None,
            uom_id: None,
            qty: dec(qty),
            material_id: None,
            notes: None,
        }
    }

    async fn create_issue(
        &self,
        issue_type: IssueType,
        lines: Vec<NewIssueLine>,
    ) -> IssueWrite<StockIssueDetail> {
        self.issues
            .create(
                NewStockIssue {
                    issue_type,
                    production_order_id: None,
                    vendor_id: None,
                    counterparty: (issue_type == IssueType::ReturnVendor)
                        .then(|| "NCC tiểu ngạch".into()),
                    issued_at: None,
                    reason: None,
                    notes: None,
                    created_by: self.user,
                    lines,
                },
                &self.actor,
            )
            .await
            .unwrap()
    }

    async fn issue_draft(
        &self,
        issue_type: IssueType,
        lines: Vec<NewIssueLine>,
    ) -> StockIssueDetail {
        match self.create_issue(issue_type, lines).await {
            IssueWrite::Done(d) => d,
            other => panic!("tạo phiếu xuất: {other:?}"),
        }
    }

    async fn post_issue(&self, id: Uuid) -> IssueWrite<StockIssueDetail> {
        self.issues.post(id, self.user, &self.actor).await.unwrap()
    }

    async fn adjustment(
        &self,
        reason: AdjustmentReason,
        lines: &[(Uuid, Uuid, &str)],
    ) -> AdjustmentWrite<StockAdjustmentDetail> {
        self.adjustments
            .create(
                NewStockAdjustment {
                    adjusted_at: None,
                    reason_code: reason,
                    reason: None,
                    notes: None,
                    created_by: self.user,
                    lines: lines
                        .iter()
                        .map(|(lot, bin, q)| NewAdjustmentLine {
                            lot_id: *lot,
                            storage_bin_id: *bin,
                            qty_delta_base: dec(q),
                            notes: None,
                        })
                        .collect(),
                },
                &self.actor,
            )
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

    async fn count_draft(&self, scope: CountScope) -> StockCountDetail {
        match self
            .counts
            .create(
                NewStockCount {
                    scope,
                    notes: None,
                    created_by: self.user,
                },
                &self.actor,
            )
            .await
            .unwrap()
        {
            CountWrite::Done(d) => d,
            other => panic!("tạo phiếu kiểm kê: {other:?}"),
        }
    }

    async fn count_line(&self, count: Uuid, line: Uuid, qty: &str) -> StockCountDetail {
        match self
            .counts
            .update_line(
                count,
                line,
                CountLinePatch {
                    counted_qty_base: Some(dec(qty)),
                    notes: None,
                },
                self.user,
                &self.actor,
            )
            .await
            .unwrap()
        {
            CountWrite::Done(d) => d,
            other => panic!("nhập số đếm: {other:?}"),
        }
    }
}

fn issue_rejected<T: std::fmt::Debug>(w: IssueWrite<T>) -> Vec<(i32, IssueLineRejection)> {
    match w {
        IssueWrite::LinesRejected(r) => r,
        other => panic!("cần LinesRejected, nhận {other:?}"),
    }
}

fn adj_rejected<T: std::fmt::Debug>(w: AdjustmentWrite<T>) -> Vec<(i32, AdjustmentLineRejection)> {
    match w {
        AdjustmentWrite::LinesRejected(r) => r,
        other => panic!("cần LinesRejected, nhận {other:?}"),
    }
}

/// Loại + lượng các bút toán của phiếu xuất (theo dòng).
async fn issue_movements(pool: &PgPool, issue: Uuid) -> Vec<(String, Decimal)> {
    sqlx::query_as(
        "SELECT m.movement_type, m.qty_base FROM inventory_movements m \
         JOIN stock_issue_lines l ON l.id = m.issue_line_id \
         WHERE l.issue_id = $1 ORDER BY l.line_no, m.id",
    )
    .bind(issue)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn issue_picks_fefo_splits_lines_and_cancel_restores(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let released = LotStatus::Released;
    let lots = fx
        .opening(&[
            // 0: hạn xa
            Seed {
                item: fx.eth,
                bin: fx.a01,
                qty: "30",
                status: released,
                expiry: Some("2099-06-01"),
            },
            // 1: hạn gần nhất → lấy trước
            Seed {
                item: fx.eth,
                bin: fx.a02,
                qty: "20",
                status: released,
                expiry: Some("2099-03-01"),
            },
            // 2: không hạn → xếp cuối
            Seed {
                item: fx.eth,
                bin: fx.a01,
                qty: "100",
                status: released,
                expiry: None,
            },
            // 3: đã hết hạn → không xuất bán
            Seed {
                item: fx.eth,
                bin: fx.a02,
                qty: "50",
                status: released,
                expiry: Some("2020-01-01"),
            },
            // 4: chờ QC → không xuất bán
            Seed {
                item: fx.eth,
                bin: fx.tt,
                qty: "70",
                status: LotStatus::Quarantine,
                expiry: Some("2099-01-01"),
            },
        ])
        .await;

    // 45 kg: lô 1 (20) rồi lô 0 (25). Dòng thứ hai (60 000 g = 60 kg) lấy tiếp phần còn lại:
    // lô 0 còn 5, rồi lô 2 (55) — không lấy trùng phần dòng trước đã xếp.
    let mut in_grams = fx.line(fx.eth, "60000");
    in_grams.uom_id = Some(fx.g);
    let draft = fx
        .issue_draft(IssueType::Sale, vec![fx.line(fx.eth, "45"), in_grams])
        .await;
    let got: Vec<(i32, Uuid, Uuid, String, Decimal)> = draft
        .lines
        .iter()
        .map(|l| {
            (
                l.line_no,
                l.lot.id,
                l.bin.id,
                l.uom_code.clone(),
                l.qty.normalize(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (1, lots[1], fx.a02, "KG".into(), dec("20")),
            (2, lots[0], fx.a01, "KG".into(), dec("25")),
            (3, lots[0], fx.a01, "G".into(), dec("5000")),
            (4, lots[2], fx.a01, "G".into(), dec("55000")),
        ]
    );
    assert!(draft.issue.issue_number.starts_with("GI"));

    // Thiếu tồn khi thêm dòng → từ chối, báo lượng còn xuất được (sau phần đã xếp).
    let short = fx
        .issues
        .add_line(draft.issue.id, fx.line(fx.eth, "51"), &fx.actor)
        .await
        .unwrap();
    assert_eq!(
        issue_rejected(short),
        [(
            5,
            IssueLineRejection::NotEnoughStock {
                available: dec("45")
            }
        )]
    );

    // Thêm nhiều dòng một lần: dòng sau thiếu tồn → không thêm dòng nào.
    let bulk = fx
        .issues
        .add_lines(
            draft.issue.id,
            vec![fx.line(fx.eth, "10"), fx.line(fx.eth, "40")],
            &fx.actor,
        )
        .await
        .unwrap();
    let rejected = issue_rejected(bulk);
    assert!(
        matches!(
            rejected.as_slice(),
            [(_, IssueLineRejection::NotEnoughStock { available })] if *available == dec("35")
        ),
        "{rejected:?}"
    );
    let lines: i64 =
        sqlx::query_scalar("SELECT count(*) FROM stock_issue_lines WHERE issue_id = $1")
            .bind(draft.issue.id)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    assert_eq!(lines, 4);

    let IssueWrite::Done(posted) = fx.post_issue(draft.issue.id).await else {
        panic!("ghi sổ phiếu xuất");
    };
    assert_eq!(posted.issue.status, StockDocStatus::Posted);
    assert_eq!(fx.balance(lots[1], fx.a02).await, Decimal::ZERO);
    assert_eq!(fx.balance(lots[0], fx.a01).await, Decimal::ZERO);
    assert_eq!(fx.balance(lots[2], fx.a01).await, dec("45"));
    let moves = issue_movements(&fx.pool, draft.issue.id).await;
    assert_eq!(
        moves,
        [
            ("ISSUE".into(), dec("-20")),
            ("ISSUE".into(), dec("-25")),
            ("ISSUE".into(), dec("-5")),
            ("ISSUE".into(), dec("-55")),
        ]
    );

    let IssueWrite::Done(cancelled) = fx
        .issues
        .cancel(draft.issue.id, fx.user, "xuất nhầm".into(), &fx.actor)
        .await
        .unwrap()
    else {
        panic!("huỷ phiếu xuất");
    };
    assert_eq!(cancelled.issue.status, StockDocStatus::Cancelled);
    assert_eq!(fx.balance(lots[1], fx.a02).await, dec("20"));
    assert_eq!(fx.balance(lots[0], fx.a01).await, dec("30"));
    assert_eq!(fx.balance(lots[2], fx.a01).await, dec("100"));

    // Gợi ý: không ghi gì, thiếu tồn trả phần thiếu.
    let s = fx
        .issues
        .suggest(IssueType::Sale, None, Utc::now(), &[fx.line(fx.eth, "200")])
        .await
        .unwrap();
    let o = s[0].as_ref().unwrap();
    assert_eq!(o.short_qty_base, dec("50"));
    let picked: Vec<(String, Decimal)> = o
        .picks
        .iter()
        .map(|p| (p.lot.lot_code.clone(), p.qty_base))
        .collect();
    assert_eq!(picked.len(), 3);
    assert_eq!(picked.iter().map(|p| p.1).sum::<Decimal>(), dec("150"));
    // Huỷ hàng lấy được lô đã hết hạn (hạn sớm nhất trước); mẫu QC lấy được lô chờ QC.
    let s = fx
        .issues
        .suggest(IssueType::Scrap, None, Utc::now(), &[fx.line(fx.eth, "10")])
        .await
        .unwrap();
    assert_eq!(s[0].as_ref().unwrap().picks[0].lot.id, lots[3]);
    let qc_lot = NewIssueLine {
        lot_id: Some(lots[4]),
        ..fx.line(fx.eth, "1")
    };
    let s = fx
        .issues
        .suggest(IssueType::QcSample, None, Utc::now(), &[qc_lot])
        .await
        .unwrap();
    assert_eq!(s[0].as_ref().unwrap().picks[0].bin.id, fx.tt);
    // Chỉ trong kho K2 → không có gì.
    let mut k2_only = fx.line(fx.eth, "1");
    k2_only.location_id = Some(fx.k2);
    let s = fx
        .issues
        .suggest(IssueType::Sale, None, Utc::now(), &[k2_only])
        .await
        .unwrap();
    assert!(s[0].as_ref().unwrap().picks.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn issue_lines_follow_the_issue_type(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let lots = fx
        .opening(&[
            Seed {
                item: fx.gly,
                bin: fx.a01,
                qty: "40",
                status: LotStatus::Released,
                expiry: Some("2099-01-01"),
            },
            Seed {
                item: fx.eth,
                bin: fx.tt,
                qty: "10",
                status: LotStatus::Quarantine,
                expiry: None,
            },
            Seed {
                item: fx.eth,
                bin: fx.a02,
                qty: "10",
                status: LotStatus::Released,
                expiry: Some("2020-01-01"),
            },
            Seed {
                item: fx.eth,
                bin: fx.tra,
                qty: "8",
                status: LotStatus::Rejected,
                expiry: None,
            },
        ])
        .await;
    let at = |lot: Uuid, bin: Option<Uuid>, item: Uuid, qty: &str| NewIssueLine {
        lot_id: Some(lot),
        storage_bin_id: bin,
        ..fx.line(item, qty)
    };

    let w = fx
        .create_issue(
            IssueType::Sale,
            vec![
                fx.line(fx.gly, "1"),
                at(lots[1], None, fx.eth, "1"),
                at(lots[2], None, fx.eth, "1"),
                at(lots[0], Some(fx.tt), fx.gly, "1"),
                at(lots[0], None, fx.eth, "1"),
                at(lots[3], Some(fx.tra), fx.eth, "1"),
                at(lots[0], None, fx.gly, "41"),
            ],
        )
        .await;
    assert_eq!(
        issue_rejected(w),
        [
            (1, IssueLineRejection::LotRequired),
            (
                2,
                IssueLineRejection::LotStatusNotAllowed(LotStatus::Quarantine)
            ),
            (3, IssueLineRejection::LotExpired),
            (4, IssueLineRejection::BinTypeNotAllowed),
            (5, IssueLineRejection::LotItemMismatch),
            (
                6,
                IssueLineRejection::LotStatusNotAllowed(LotStatus::Rejected)
            ),
            (
                7,
                IssueLineRejection::NotEnoughStock {
                    available: dec("40")
                }
            ),
        ]
    );
    // Gợi ý: hàng theo lô không cần gửi lô — chọn lô theo FEFO (thêm dòng thật vẫn phải có lô).
    let s = fx
        .issues
        .suggest(IssueType::Sale, None, Utc::now(), &[fx.line(fx.gly, "5")])
        .await
        .unwrap();
    let o = s[0].as_ref().unwrap();
    assert_eq!(o.short_qty_base, Decimal::ZERO);
    assert_eq!(o.picks.len(), 1);
    assert_eq!(o.picks[0].lot.id, lots[0]);
    // Không lấy số phiếu khi bị từ chối.
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM stock_issues")
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);

    // Trả NCC lô không đạt → RETURN_OUT; huỷ lô hết hạn → SCRAP; mẫu QC lô chờ QC → ISSUE.
    for (t, lot, bin, kind) in [
        (IssueType::ReturnVendor, lots[3], fx.tra, "RETURN_OUT"),
        (IssueType::Scrap, lots[2], fx.a02, "SCRAP"),
        (IssueType::QcSample, lots[1], fx.tt, "ISSUE"),
    ] {
        let d = fx
            .issue_draft(t, vec![at(lot, Some(bin), fx.eth, "2")])
            .await;
        let IssueWrite::Done(_) = fx.post_issue(d.issue.id).await else {
            panic!("ghi sổ {t:?}");
        };
        assert_eq!(
            issue_movements(&fx.pool, d.issue.id).await,
            [(kind.into(), dec("-2"))]
        );
    }

    // Ghi sổ kiểm lại theo trạng thái lô lúc đó: QC tạm giữ lô sau khi lập phiếu.
    let production = fx
        .issue_draft(IssueType::Sale, vec![at(lots[0], None, fx.gly, "5")])
        .await;
    let lots_repo = PgLotRepo::new(fx.pool.clone());
    let LotQcWrite::Done(_) = lots_repo
        .change_status(
            lots[0],
            QcAction::Hold,
            fx.user,
            Some("khiếu nại".into()),
            None,
            &fx.actor,
        )
        .await
        .unwrap()
    else {
        panic!("tạm giữ lô");
    };
    assert_eq!(
        issue_rejected(fx.post_issue(production.issue.id).await),
        [(
            1,
            IssueLineRejection::LotStatusNotAllowed(LotStatus::Quarantine)
        )]
    );
    // Phiếu nháp không có dòng → không ghi sổ được.
    let empty = fx.issue_draft(IssueType::Scrap, vec![]).await;
    assert_eq!(fx.post_issue(empty.issue.id).await, IssueWrite::NoLines);
}

#[sqlx::test(migrations = "./migrations")]
async fn concurrent_issues_cannot_oversell_a_lot(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let lots = fx
        .opening(&[Seed {
            item: fx.eth,
            bin: fx.a01,
            qty: "10",
            status: LotStatus::Released,
            expiry: None,
        }])
        .await;
    // Hai nháp cùng lấy 7 / 10 kg (nháp không giữ hàng).
    let a = fx
        .issue_draft(IssueType::Sale, vec![fx.line(fx.eth, "7")])
        .await;
    let b = fx
        .issue_draft(IssueType::Sale, vec![fx.line(fx.eth, "7")])
        .await;
    let (ra, rb) = tokio::join!(fx.post_issue(a.issue.id), fx.post_issue(b.issue.id));
    let done = [&ra, &rb]
        .iter()
        .filter(|r| matches!(r, IssueWrite::Done(_)))
        .count();
    assert_eq!(done, 1, "{ra:?} / {rb:?}");
    let short = [ra, rb]
        .into_iter()
        .find_map(|r| match r {
            IssueWrite::Shortfall(s) => Some(s),
            _ => None,
        })
        .expect("phiếu còn lại báo thiếu tồn");
    assert_eq!(short[0].needed_qty_base, dec("7"));
    assert_eq!(short[0].available_qty_base, dec("3"));
    assert_eq!(fx.balance(lots[0], fx.a01).await, dec("3"));
}

#[sqlx::test(migrations = "./migrations")]
async fn adjustments_follow_the_reason_and_reverse(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let lots = fx
        .opening(&[Seed {
            item: fx.eth,
            bin: fx.a01,
            qty: "10",
            status: LotStatus::Released,
            expiry: None,
        }])
        .await;
    let lot = lots[0];

    let w = fx
        .adjustment(
            AdjustmentReason::Found,
            &[
                (lot, fx.a01, "-1"),
                (lot, fx.x01, "1"),
                (lot, fx.p01, "1"),
                (Uuid::now_v7(), fx.a01, "1"),
            ],
        )
        .await;
    assert_eq!(
        adj_rejected(w),
        [
            (
                1,
                AdjustmentLineRejection::WrongDirection(AdjustmentReason::Found)
            ),
            (2, AdjustmentLineRejection::BinInactive),
            (3, AdjustmentLineRejection::BinZoneMismatch),
            (4, AdjustmentLineRejection::LotNotFound),
        ]
    );

    // Hỏng 4 kg ở A01; đổi lý do sang "tìm thấy" bị chặn vì dòng âm.
    let AdjustmentWrite::Done(damage) = fx
        .adjustment(AdjustmentReason::Damage, &[(lot, fx.a01, "-4")])
        .await
    else {
        panic!("tạo phiếu hỏng");
    };
    assert!(damage.adjustment.adjustment_number.starts_with("SA"));
    let w = fx
        .adjustments
        .update(
            damage.adjustment.id,
            StockAdjustmentPatch {
                reason_code: Some(AdjustmentReason::Found),
                ..Default::default()
            },
            &fx.actor,
        )
        .await
        .unwrap();
    assert_eq!(
        adj_rejected(w),
        [(
            1,
            AdjustmentLineRejection::WrongDirection(AdjustmentReason::Found)
        )]
    );
    // Sửa dòng thành giảm quá tồn → ghi sổ báo thiếu.
    fx.adjustments
        .update_line(
            damage.adjustment.id,
            damage.lines[0].id,
            AdjustmentLinePatch {
                qty_delta_base: Some(dec("-11")),
                notes: None,
            },
            &fx.actor,
        )
        .await
        .unwrap();
    let AdjustmentWrite::Shortfall(short) = fx
        .adjustments
        .post(damage.adjustment.id, fx.user, &fx.actor)
        .await
        .unwrap()
    else {
        panic!("cần thiếu tồn");
    };
    assert_eq!(short[0].needed_qty_base, dec("11"));
    fx.adjustments
        .update_line(
            damage.adjustment.id,
            damage.lines[0].id,
            AdjustmentLinePatch {
                qty_delta_base: Some(dec("-4")),
                notes: None,
            },
            &fx.actor,
        )
        .await
        .unwrap();
    let AdjustmentWrite::Done(posted) = fx
        .adjustments
        .post(damage.adjustment.id, fx.user, &fx.actor)
        .await
        .unwrap()
    else {
        panic!("ghi sổ phiếu hỏng");
    };
    assert_eq!(posted.adjustment.status, StockDocStatus::Posted);
    assert_eq!(fx.balance(lot, fx.a01).await, dec("6"));
    let (kind, value): (String, Decimal) = sqlx::query_as(
        "SELECT m.movement_type, m.value_vnd FROM inventory_movements m \
         WHERE m.adjustment_line_id = $1",
    )
    .bind(posted.lines[0].id)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(kind, MovementType::Adjustment.as_str());
    assert_eq!(value, dec("-40000"));

    // Tìm thấy 5 kg ở A02 rồi xuất hết → huỷ phiếu tìm thấy báo thiếu.
    let AdjustmentWrite::Done(found) = fx
        .adjustment(AdjustmentReason::Found, &[(lot, fx.a02, "5")])
        .await
    else {
        panic!("tạo phiếu tìm thấy");
    };
    let AdjustmentWrite::Done(_) = fx
        .adjustments
        .post(found.adjustment.id, fx.user, &fx.actor)
        .await
        .unwrap()
    else {
        panic!("ghi sổ phiếu tìm thấy");
    };
    let out = fx
        .issue_draft(
            IssueType::Sale,
            vec![NewIssueLine {
                lot_id: Some(lot),
                storage_bin_id: Some(fx.a02),
                ..fx.line(fx.eth, "5")
            }],
        )
        .await;
    assert!(matches!(
        fx.post_issue(out.issue.id).await,
        IssueWrite::Done(_)
    ));
    let w = fx
        .adjustments
        .cancel(found.adjustment.id, fx.user, "nhầm".into(), &fx.actor)
        .await
        .unwrap();
    assert!(matches!(w, AdjustmentWrite::Shortfall(_)), "{w:?}");

    // Huỷ phiếu hỏng → tồn về lại.
    let AdjustmentWrite::Done(c) = fx
        .adjustments
        .cancel(
            damage.adjustment.id,
            fx.user,
            "đếm lại thấy đủ".into(),
            &fx.actor,
        )
        .await
        .unwrap()
    else {
        panic!("huỷ phiếu hỏng");
    };
    assert_eq!(c.adjustment.status, StockDocStatus::Cancelled);
    assert_eq!(fx.balance(lot, fx.a01).await, dec("10"));
}

#[sqlx::test(migrations = "./migrations")]
async fn count_locks_bins_snapshots_and_posts_differences(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let lots = fx
        .opening(&[
            Seed {
                item: fx.eth,
                bin: fx.a02,
                qty: "10",
                status: LotStatus::Released,
                expiry: None,
            },
            Seed {
                item: fx.eth,
                bin: fx.a01,
                qty: "20",
                status: LotStatus::Released,
                expiry: None,
            },
            Seed {
                item: fx.gly,
                bin: fx.a01,
                qty: "5",
                status: LotStatus::Released,
                expiry: None,
            },
            Seed {
                item: fx.eth,
                bin: fx.k2a,
                qty: "3",
                status: LotStatus::Released,
                expiry: None,
            },
        ])
        .await;

    // Phạm vi sai.
    let bad = fx
        .counts
        .create(
            NewStockCount {
                scope: CountScope {
                    location_id: fx.k1,
                    zone_id: Some(fx.nl),
                    storage_bin_id: Some(fx.k2a),
                },
                notes: None,
                created_by: fx.user,
            },
            &fx.actor,
        )
        .await
        .unwrap();
    assert_eq!(
        bad,
        CountWrite::ScopeRejected(CountScopeRejection::BinNotInZone)
    );

    let zone_scope = CountScope {
        location_id: fx.k1,
        zone_id: Some(fx.nl),
        storage_bin_id: None,
    };
    let count = fx.count_draft(zone_scope).await;
    assert!(count.count.count_number.starts_with("SC"));
    // Một phiếu xuất nháp lập trước khi đếm.
    let pending = fx
        .issue_draft(IssueType::Sale, vec![fx.line(fx.eth, "1")])
        .await;

    let CountWrite::Done(started) = fx
        .counts
        .start(count.count.id, fx.user, &fx.actor)
        .await
        .unwrap()
    else {
        panic!("bắt đầu đếm");
    };
    assert_eq!(started.count.status, CountStatus::Counting);
    // Chụp tồn theo vị trí → mã hàng: A01/ETH, A01/GLY, A02/ETH; K2 ngoài phạm vi.
    let snap: Vec<(Uuid, Uuid, Decimal)> = started
        .lines
        .iter()
        .map(|l| (l.lot.id, l.bin.id, l.system_qty_base))
        .collect();
    assert_eq!(
        snap,
        [
            (lots[1], fx.a01, dec("20")),
            (lots[2], fx.a01, dec("5")),
            (lots[0], fx.a02, dec("10")),
        ]
    );

    // Đang đếm: ghi sổ chứng từ chạm vị trí trong phạm vi bị chặn; phiếu khác chồng phạm vi
    // không bắt đầu được.
    assert_eq!(
        issue_rejected(fx.post_issue(pending.issue.id).await),
        [(1, IssueLineRejection::BinCounting)]
    );
    let whole = fx
        .count_draft(CountScope {
            location_id: fx.k1,
            zone_id: None,
            storage_bin_id: None,
        })
        .await;
    let CountWrite::BinsCounting(paths) = fx
        .counts
        .start(whole.count.id, fx.user, &fx.actor)
        .await
        .unwrap()
    else {
        panic!("cần BinsCounting");
    };
    assert!(paths.contains(&"K1/NL/A01".to_owned()), "{paths:?}");

    // Ghi sổ khi chưa đếm đủ.
    assert_eq!(
        fx.counts
            .post(count.count.id, fx.user, &fx.actor)
            .await
            .unwrap(),
        CountWrite::Uncounted(3)
    );

    // Lô tìm thấy ngoài danh sách: lô ETH đầu tiên nằm ở A02, thấy thêm 2 kg ở A01.
    let add = |lot: Uuid, bin: Uuid| NewCountLine {
        lot_id: lot,
        storage_bin_id: bin,
        counted_qty_base: dec("2"),
        notes: None,
    };
    let w = fx
        .counts
        .add_line(count.count.id, add(lots[3], fx.k2a), fx.user, &fx.actor)
        .await
        .unwrap();
    assert_eq!(
        w,
        CountWrite::LineRejected(CountLineRejection::BinOutOfScope)
    );
    let w = fx
        .counts
        .add_line(count.count.id, add(lots[1], fx.a01), fx.user, &fx.actor)
        .await
        .unwrap();
    assert_eq!(
        w,
        CountWrite::LineRejected(CountLineRejection::Duplicate(1))
    );
    let CountWrite::Done(d) = fx
        .counts
        .add_line(count.count.id, add(lots[0], fx.a01), fx.user, &fx.actor)
        .await
        .unwrap()
    else {
        panic!("thêm lô tìm thấy");
    };
    let found = d.lines.last().unwrap();
    assert_eq!(
        (found.line_no, found.system_qty_base, found.diff_qty_base),
        (4, Decimal::ZERO, Some(dec("2")))
    );

    // Đếm: A01/ETH thiếu 1,5; A01/GLY đúng; A02/ETH thừa 0,25. Dòng cuối → thông báo một lần.
    let ids: Vec<Uuid> = started.lines.iter().map(|l| l.id).collect();
    fx.count_line(count.count.id, ids[0], "18.5").await;
    fx.count_line(count.count.id, ids[1], "5").await;
    let jobs = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM outbox_events WHERE topic = 'notification.create' \
             AND payload->>'type' = 'STOCK_COUNT_COUNTED'",
        )
        .fetch_one(&fx.pool)
        .await
        .unwrap()
    };
    assert_eq!(jobs().await, 0);
    fx.count_line(count.count.id, ids[2], "10.25").await;
    assert_eq!(jobs().await, 1);
    fx.count_line(count.count.id, ids[2], "10.25").await;
    assert_eq!(jobs().await, 1, "sửa lại số đã đếm không báo lại");

    let notifications = PgNotificationRepo::new(fx.pool.clone());
    let facts = notifications
        .facts(
            NotificationType::StockCountCounted,
            NotificationEntity::StockCount,
            count.count.id,
        )
        .await
        .unwrap();
    assert_eq!(
        facts,
        Some(NotificationFacts::StockCountCounted {
            count_number: count.count.count_number.clone(),
            scope: "K1/NL".into(),
            line_count: 4,
            diff_line_count: 3,
        })
    );

    let CountWrite::Done(posted) = fx
        .counts
        .post(count.count.id, fx.user, &fx.actor)
        .await
        .unwrap()
    else {
        panic!("ghi sổ kiểm kê");
    };
    assert_eq!(posted.count.status, CountStatus::Posted);
    assert_eq!(fx.balance(lots[1], fx.a01).await, dec("18.5"));
    assert_eq!(fx.balance(lots[2], fx.a01).await, dec("5"));
    assert_eq!(fx.balance(lots[0], fx.a02).await, dec("10.25"));
    assert_eq!(fx.balance(lots[0], fx.a01).await, dec("2"));
    let diffs: Vec<Decimal> = sqlx::query_scalar(
        "SELECT m.qty_base FROM inventory_movements m \
         JOIN stock_count_lines l ON l.id = m.count_line_id \
         WHERE l.count_id = $1 AND m.movement_type = 'ADJUSTMENT' ORDER BY l.line_no",
    )
    .bind(count.count.id)
    .fetch_all(&fx.pool)
    .await
    .unwrap();
    assert_eq!(diffs, [dec("-1.5"), dec("0.25"), dec("2")]);
    // Đã ghi sổ → hết báo, vị trí mở khoá: phiếu xuất chờ ghi sổ được.
    assert_eq!(
        notifications
            .facts(
                NotificationType::StockCountCounted,
                NotificationEntity::StockCount,
                count.count.id,
            )
            .await
            .unwrap(),
        None
    );
    assert!(matches!(
        fx.post_issue(pending.issue.id).await,
        IssueWrite::Done(_)
    ));

    // Huỷ kiểm kê đã ghi sổ → đảo chênh lệch (phần thừa ở A01 chưa bị xuất).
    let CountWrite::Done(c) = fx
        .counts
        .cancel(count.count.id, fx.user, "đếm nhầm khu".into(), &fx.actor)
        .await
        .unwrap()
    else {
        panic!("huỷ kiểm kê");
    };
    assert_eq!(c.count.status, CountStatus::Cancelled);
    // Phiếu xuất chờ đã lấy 1 kg của lô 0 ở A02 (cùng hạn, cùng ngày nhận → mã lô nhỏ trước).
    assert_eq!(fx.balance(lots[0], fx.a02).await, dec("9"));
    assert_eq!(fx.balance(lots[0], fx.a01).await, Decimal::ZERO);
    assert_eq!(fx.balance(lots[1], fx.a01).await, dec("20"));
    let eth_k1: Decimal = sqlx::query_scalar(
        "SELECT sum(b.qty_base) FROM stock_balances b JOIN storage_bins sb \
         ON sb.id = b.storage_bin_id WHERE b.item_id = $1 AND sb.zone_id = $2",
    )
    .bind(fx.eth)
    .bind(fx.nl)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(eth_k1, dec("29"));
}

#[sqlx::test(migrations = "./migrations")]
async fn count_start_waits_for_posting_documents_and_cancel_unlocks(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.opening(&[Seed {
        item: fx.eth,
        bin: fx.a01,
        qty: "10",
        status: LotStatus::Released,
        expiry: None,
    }])
    .await;
    let count = fx
        .count_draft(CountScope {
            location_id: fx.k1,
            zone_id: Some(fx.nl),
            storage_bin_id: Some(fx.a01),
        })
        .await;

    // Chứng từ đang ghi sổ giữ khoá `FOR SHARE` trên vị trí (như `ledger::lock_bins`).
    let mut posting = fx.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM storage_bins WHERE id = $1 FOR SHARE")
        .bind(fx.a01)
        .execute(&mut *posting)
        .await
        .unwrap();
    let counts = fx.counts.clone();
    let (id, user, actor) = (count.count.id, fx.user, fx.actor.clone());
    let start = tokio::spawn(async move { counts.start(id, user, &actor).await.unwrap() });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!start.is_finished(), "bắt đầu đếm phải chờ chứng từ commit");
    posting.commit().await.unwrap();
    let CountWrite::Done(started) = start.await.unwrap() else {
        panic!("bắt đầu đếm sau khi chứng từ xong");
    };
    assert_eq!(started.lines.len(), 1);

    // Huỷ khi đang đếm: không bút toán, vị trí mở khoá.
    let CountWrite::Done(c) = fx
        .counts
        .cancel(count.count.id, fx.user, "đổi lịch".into(), &fx.actor)
        .await
        .unwrap()
    else {
        panic!("huỷ khi đang đếm");
    };
    assert_eq!(c.count.status, CountStatus::Cancelled);
    let d = fx
        .issue_draft(IssueType::Sale, vec![fx.line(fx.eth, "1")])
        .await;
    assert!(matches!(
        fx.post_issue(d.issue.id).await,
        IssueWrite::Done(_)
    ));
    // Nháp đã xoá được; phiếu đã huỷ thì không.
    assert!(matches!(
        fx.counts.delete(count.count.id, &fx.actor).await.unwrap(),
        CountWrite::WrongStatus(CountStatus::Cancelled)
    ));
}
