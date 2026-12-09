//! Truy vết lô: nguyên liệu (tồn đầu kỳ + phiếu nhập mua) → bán thành phẩm (pha chế, có trả vật
//! tư + phiếu xuất đã huỷ) → 3 lệnh chiết rót (2 hoàn thành, 1 đang chạy) → xuất bán (1 phiếu
//! huỷ). Kiểm hai chiều, lượng tiêu hao ròng, nguồn gốc, phân phối, tồn còn lại, lịch sử lô.
//! Chạy: cargo test -p infrastructure --test lot_trace  (cần DATABASE_URL)

use chrono::{Duration, NaiveDate};
use domain::{
    entities::{
        goods_receipt::GrSourceType,
        lot_trace::{LotTrace, TraceDirection},
        production::ProductionType,
        stock::{LotStatus, StockDocKind},
        stock_issue::IssueType,
    },
    pagination::PageRequest,
    repositories::{
        bom::{BomContent, BomRepo, BomWrite, NewBom, NewBomLine, NewBomPhase},
        goods_receipt::{GoodsReceiptRepo, GrLineTarget, GrWrite, NewGoodsReceipt, NewGrLine},
        production::{
            CompletionInput, MaterialUsage, NewProductionOrder, NewProductionReturn, NewReturnLine,
            OrderWrite, ProductionOrderRepo, ReservationRequest,
        },
        stock::{
            LotEditWrite, LotRepo, MarketLotFilter, StockCardQuery, StockQueryRepo, StockScope,
        },
        stock_issue::{IssueWrite, NewIssueLine, NewStockIssue, StockIssueRepo},
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
    },
};
use infrastructure::{
    repositories::{
        production::{bom::PgBomRepo, order::PgProductionOrderRepo},
        stock::{
            issue::PgStockIssueRepo, lot::PgLotRepo, opening::PgStockOpeningRepo,
            query::PgStockQueryRepo, receipt::PgGoodsReceiptRepo,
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
    boms: PgBomRepo,
    orders: PgProductionOrderRepo,
    issues: PgStockIssueRepo,
    lots: PgLotRepo,
    /// Người lập lệnh / kiểm cân, thủ kho, người duyệt công thức.
    maker: Uuid,
    keeper: Uuid,
    checker: Uuid,
    kg: Uuid,
    pcs: Uuid,
    nia: Uuid,
    gly: Uuid,
    semi: Uuid,
    bottle: Uuid,
    carton: Uuid,
    fg: Uuid,
    today: NaiveDate,
}

async fn scalar_id(pool: &PgPool, sql: &'static str, bind: &str) -> Uuid {
    sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_one(pool)
        .await
        .unwrap()
}

impl Fx {
    /// Kho K1: mỗi loại hàng một khu `R/S/P/F`, mỗi khu có vị trí bảo quản `{X}P`. Hàng không cần
    /// QC (lô ra được duyệt ngay, nhập thẳng vị trí bảo quản).
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let mut users = Vec::new();
        for name in ["maker", "keeper", "checker"] {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO users (email, username, status, password_hash) \
                 VALUES ($1 || '@test.vn', $1, 'ACTIVE', 'x') RETURNING id",
            )
            .bind(name)
            .fetch_one(&pool)
            .await
            .unwrap();
            users.push(id);
        }
        let kg = scalar_id(&pool, "SELECT id FROM uoms WHERE code = $1", "KG").await;
        let pcs = scalar_id(&pool, "SELECT id FROM uoms WHERE code = $1", "PCS").await;
        let item = async |code: &str, t: &str, uom: Uuid, lot: bool, shelf: Option<i32>| -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, \
                 requires_qc, is_stock_tracked, shelf_life_months) \
                 VALUES ($1, $1, $2, $3, $4, FALSE, TRUE, $5) RETURNING id",
            )
            .bind(code)
            .bind(t)
            .bind(uom)
            .bind(lot)
            .bind(shelf)
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        let nia = item("NIA", "RAW_MATERIAL", kg, true, None).await;
        let gly = item("GLY", "RAW_MATERIAL", kg, false, None).await;
        let semi = item("SEMI", "SEMI_FINISHED", kg, true, Some(12)).await;
        let bottle = item("BOT", "PACKAGING", pcs, false, None).await;
        let carton = item("BOX", "PACKAGING", pcs, false, None).await;
        let fg = item("FG", "FINISHED_GOOD", pcs, true, Some(24)).await;

        let loc: Uuid = sqlx::query_scalar(
            "INSERT INTO locations (code, name) VALUES ('K1', 'K1') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        for (prefix, zone_type) in [
            ("R", "RAW_MATERIAL"),
            ("S", "SEMI_FINISHED"),
            ("P", "PACKAGING"),
            ("F", "FINISHED_GOOD"),
        ] {
            sqlx::query(
                "WITH z AS (INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
                 VALUES ($1, $2, $2, $3) RETURNING id) \
                 INSERT INTO storage_bins (zone_id, code, name, bin_type) \
                 SELECT id, $2 || 'P', $2 || 'P', 'PRESERVATION' FROM z",
            )
            .bind(loc)
            .bind(prefix)
            .bind(zone_type)
            .execute(&pool)
            .await
            .unwrap();
        }
        let today: NaiveDate =
            sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE")
                .fetch_one(&pool)
                .await
                .unwrap();
        Self {
            boms: PgBomRepo::new(pool.clone()),
            orders: PgProductionOrderRepo::new(pool.clone()),
            issues: PgStockIssueRepo::new(pool.clone()),
            lots: PgLotRepo::new(pool.clone()),
            pool,
            maker: users[0],
            keeper: users[1],
            checker: users[2],
            kg,
            pcs,
            nia,
            gly,
            semi,
            bottle,
            carton,
            fg,
            today,
        }
    }

    fn actor(user: Uuid) -> String {
        user.to_string()
    }

    async fn bin(&self, code: &str) -> Uuid {
        scalar_id(
            &self.pool,
            "SELECT id FROM storage_bins WHERE code = $1",
            code,
        )
        .await
    }

    async fn lot(&self, code: &str) -> Uuid {
        scalar_id(&self.pool, "SELECT id FROM lots WHERE lot_code = $1", code).await
    }

    /// Tồn đầu đã duyệt: (hàng, đơn vị, vị trí, lượng, mã lô, giá vốn).
    async fn opening(&self, lines: &[(Uuid, Uuid, &str, &str, &str, &str)]) {
        let mut new_lines = Vec::new();
        for (item, uom, bin, qty, lot_code, cost) in lines {
            new_lines.push(NewOpeningLine {
                item_id: *item,
                storage_bin_id: self.bin(bin).await,
                uom_id: *uom,
                qty: dec(qty),
                lot_code: Some((*lot_code).to_owned()),
                vendor_lot_id: None,
                lot_status: LotStatus::Released,
                unit_cost_vnd: dec(cost),
                package_count: None,
                notes: None,
            });
        }
        let repo = PgStockOpeningRepo::new(self.pool.clone());
        let actor = Self::actor(self.keeper);
        let OpeningWrite::Done(d) = repo
            .create(
                NewStockOpening {
                    opening_date: self.today,
                    notes: None,
                    created_by: self.keeper,
                    lines: new_lines,
                },
                &actor,
            )
            .await
            .unwrap()
        else {
            panic!("tạo tồn đầu");
        };
        let OpeningWrite::Done(_) = repo.post(d.opening.id, self.keeper, &actor).await.unwrap()
        else {
            panic!("ghi sổ tồn đầu");
        };
    }

    /// Phiếu nhập mua trực tiếp (không NCC) đã ghi sổ → id lô.
    async fn direct_receipt(&self, item: Uuid, uom: Uuid, qty: &str, bin: &str) -> Uuid {
        let repo = PgGoodsReceiptRepo::new(self.pool.clone(), 0);
        let actor = Self::actor(self.keeper);
        let GrWrite::Done(d) = repo
            .create(
                NewGoodsReceipt {
                    source_type: GrSourceType::Direct,
                    vendor_id: None,
                    seller_name: Some("Chợ Kim Biên".into()),
                    invoice_no: Some("HD-9".into()),
                    invoice_date: Some(self.today),
                    delivery_note_no: None,
                    received_at: None,
                    currency: None,
                    exchange_rate: None,
                    extra_cost: Decimal::ZERO,
                    extra_cost_notes: None,
                    notes: None,
                    received_by: self.keeper,
                    prefill: None,
                    lines: vec![NewGrLine {
                        target: GrLineTarget::Item {
                            item_id: item,
                            uom_id: uom,
                        },
                        received_qty: dec(qty),
                        invoice_qty: None,
                        storage_bin_id: self.bin(bin).await,
                        vendor_lot: None,
                        unit_cost: Some(dec("30000")),
                        package_count: None,
                        notes: None,
                    }],
                },
                &actor,
            )
            .await
            .unwrap()
        else {
            panic!("tạo phiếu nhập");
        };
        let GrWrite::Done(d) = repo.post(d.receipt.id, self.keeper, &actor).await.unwrap() else {
            panic!("ghi sổ phiếu nhập");
        };
        d.lines[0].lot.as_ref().unwrap().id
    }

    async fn active_bom(
        &self,
        item: Uuid,
        t: ProductionType,
        output: &str,
        phases: Vec<NewBomPhase>,
        lines: Vec<NewBomLine>,
    ) {
        let BomWrite::Done(d) = self
            .boms
            .create(
                NewBom {
                    item_id: item,
                    production_type: t,
                    output_qty: dec(output),
                    uom_id: None,
                    yield_rate: Decimal::ONE,
                    effective_from: self.today,
                    effective_to: None,
                    notes: None,
                    created_by: self.maker,
                    content: BomContent { phases, lines },
                },
                &Self::actor(self.maker),
            )
            .await
            .unwrap()
        else {
            panic!("tạo công thức");
        };
        let id = d.bom.id;
        let BomWrite::Done(_) = self
            .boms
            .submit(id, self.maker, &Self::actor(self.maker))
            .await
            .unwrap()
        else {
            panic!("gửi duyệt");
        };
        let BomWrite::Done(_) = self
            .boms
            .approve(id, self.checker, &Self::actor(self.checker))
            .await
            .unwrap()
        else {
            panic!("duyệt công thức");
        };
    }

    fn bom_line(phase: Option<&str>, item: Uuid, qty: &str) -> NewBomLine {
        NewBomLine {
            phase_code: phase.map(str::to_owned),
            component_item_id: item,
            uom_id: None,
            qty: dec(qty),
            scrap_rate: Decimal::ZERO,
            notes: None,
        }
    }

    /// Tạo + phát lệnh (giữ các lô `reserve`: (lô, vị trí, lượng)) → id lệnh.
    async fn released_order(
        &self,
        item: Uuid,
        qty: &str,
        batch_no: &str,
        reserve: Vec<(Uuid, Uuid, &str)>,
    ) -> Uuid {
        let maker = Self::actor(self.maker);
        let OrderWrite::Done(d) = self
            .orders
            .create(
                NewProductionOrder {
                    bom_id: None,
                    item_id: Some(item),
                    batch_no: Some(batch_no.into()),
                    market_lot_code: None,
                    planned_qty: dec(qty),
                    uom_id: None,
                    planned_start: self.today,
                    planned_end: self.today + Duration::days(2),
                    notes: None,
                    created_by: self.maker,
                },
                &maker,
            )
            .await
            .unwrap()
        else {
            panic!("tạo lệnh {batch_no}");
        };
        let reservations = reserve
            .into_iter()
            .map(|(lot_id, storage_bin_id, q)| ReservationRequest {
                lot_id,
                storage_bin_id,
                qty_base: dec(q),
            })
            .collect();
        let OrderWrite::Done(_) = self
            .orders
            .release(d.order.id, self.maker, reservations, &maker)
            .await
            .unwrap()
        else {
            panic!("phát lệnh {batch_no}");
        };
        d.order.id
    }

    fn issue_line(item: Uuid, lot: Option<Uuid>, qty: &str) -> NewIssueLine {
        NewIssueLine {
            item_id: item,
            lot_id: lot,
            storage_bin_id: None,
            location_id: None,
            uom_id: None,
            qty: dec(qty),
            material_id: None,
            notes: None,
        }
    }

    /// Phiếu xuất đã ghi sổ (lệnh pha chế: cân đúng số rồi xác nhận từng dòng trước) → id phiếu.
    async fn posted_issue(
        &self,
        issue_type: IssueType,
        order: Option<Uuid>,
        counterparty: Option<&str>,
        lines: Vec<NewIssueLine>,
        verify: bool,
    ) -> Uuid {
        let keeper = Self::actor(self.keeper);
        let IssueWrite::Done(d) = self
            .issues
            .create(
                NewStockIssue {
                    issue_type,
                    production_order_id: order,
                    vendor_id: None,
                    counterparty: counterparty.map(str::to_owned),
                    issued_at: None,
                    reason: None,
                    notes: None,
                    created_by: self.keeper,
                    lines,
                },
                &keeper,
            )
            .await
            .unwrap()
        else {
            panic!("tạo phiếu xuất");
        };
        if verify {
            for line in &d.lines {
                let IssueWrite::Done(_) = self
                    .issues
                    .weigh_line(
                        d.issue.id,
                        line.id,
                        self.checker,
                        line.qty,
                        &Self::actor(self.checker),
                    )
                    .await
                    .unwrap()
                else {
                    panic!("cân");
                };
                let IssueWrite::Done(_) = self
                    .issues
                    .verify_line(d.issue.id, line.id, self.maker, &Self::actor(self.maker))
                    .await
                    .unwrap()
                else {
                    panic!("kiểm cân");
                };
            }
        }
        let IssueWrite::Done(_) = self
            .issues
            .post(d.issue.id, self.keeper, &keeper)
            .await
            .unwrap()
        else {
            panic!("ghi sổ phiếu xuất");
        };
        d.issue.id
    }

    async fn complete(&self, order: Uuid, qty: &str, bin: &str, materials: Vec<MaterialUsage>) {
        let OrderWrite::Done(_) = self
            .orders
            .complete(
                order,
                CompletionInput {
                    produced_qty: dec(qty),
                    uom_id: None,
                    storage_bin_id: self.bin(bin).await,
                    completed_at: None,
                    mfg_date: None,
                    expiry_date: None,
                    market_lot_code: None,
                    package_count: None,
                    materials,
                    notes: None,
                    user_id: self.maker,
                },
                &Self::actor(self.maker),
            )
            .await
            .unwrap()
        else {
            panic!("hoàn thành lệnh");
        };
    }

    /// Đối chiếu bao bì: dùng hết lượng đã xuất, không hỏng.
    async fn bottle_usage(&self, order: Uuid, used: &str) -> Vec<MaterialUsage> {
        let materials = self.orders.find(order).await.unwrap().unwrap().materials;
        let bot = materials.iter().find(|m| m.item.id == self.bottle).unwrap();
        vec![MaterialUsage {
            material_id: bot.id,
            used_qty_base: Some(dec(used)),
            damaged_qty_base: Some(Decimal::ZERO),
            notes: None,
        }]
    }

    async fn trace(&self, lot: Uuid, direction: TraceDirection) -> LotTrace {
        self.lots.trace(lot, direction).await.unwrap().unwrap()
    }
}

fn codes(t: &LotTrace) -> Vec<(String, u32)> {
    t.lots
        .iter()
        .map(|l| (l.lot.lot_code.clone(), l.depth))
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn trace_follows_lots_through_production(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let keeper = Fx::actor(fx.keeper);
    fx.opening(&[
        (fx.nia, fx.kg, "RP", "20", "N1", "500000"),
        (fx.bottle, fx.pcs, "PP", "1000", "B1", "1500"),
        (fx.carton, fx.pcs, "PP", "100", "C1", "800"),
    ])
    .await;
    let g1 = fx.direct_receipt(fx.gly, fx.kg, "100", "RP").await;
    let n1 = fx.lot("N1").await;
    let b1 = fx.lot("B1").await;
    let rp = fx.bin("RP").await;
    let sp = fx.bin("SP").await;

    // Bán thành phẩm 100 kg: pha A = NIA 10 + GLY 90. Thành phẩm 1 chai = 0,05 kg + 1 chai.
    fx.active_bom(
        fx.semi,
        ProductionType::Compounding,
        "100",
        vec![NewBomPhase {
            code: "A".into(),
            name: "Pha A".into(),
            instructions: None,
        }],
        vec![
            Fx::bom_line(Some("A"), fx.nia, "10"),
            Fx::bom_line(Some("A"), fx.gly, "90"),
        ],
    )
    .await;
    fx.active_bom(
        fx.fg,
        ProductionType::Packaging,
        "1",
        vec![],
        vec![
            Fx::bom_line(None, fx.semi, "0.05"),
            Fx::bom_line(None, fx.bottle, "1"),
        ],
    )
    .await;

    // ---- pha chế: xuất NIA 10 + GLY 90; phiếu xuất thêm NIA 1 rồi huỷ; trả GLY 5.
    let mo1 = fx
        .released_order(fx.semi, "100", "BTP-1", vec![(n1, rp, "10")])
        .await;
    fx.posted_issue(
        IssueType::Production,
        Some(mo1),
        None,
        vec![
            Fx::issue_line(fx.nia, Some(n1), "10"),
            Fx::issue_line(fx.gly, None, "90"),
        ],
        true,
    )
    .await;
    let extra = fx
        .posted_issue(
            IssueType::Production,
            Some(mo1),
            None,
            vec![Fx::issue_line(fx.nia, Some(n1), "1")],
            true,
        )
        .await;
    let IssueWrite::Done(_) = fx
        .issues
        .cancel(extra, fx.keeper, "cân nhầm".into(), &keeper)
        .await
        .unwrap()
    else {
        panic!("huỷ phiếu xuất thêm");
    };
    let OrderWrite::Done(_) = fx
        .orders
        .create_return(
            mo1,
            NewProductionReturn {
                returned_at: None,
                notes: None,
                lines: vec![NewReturnLine {
                    material_id: None,
                    lot_id: g1,
                    storage_bin_id: rp,
                    uom_id: None,
                    qty: dec("5"),
                    notes: None,
                }],
                user_id: fx.keeper,
            },
            &keeper,
        )
        .await
        .unwrap()
    else {
        panic!("trả vật tư");
    };
    fx.complete(mo1, "95", "SP", vec![]).await;
    let btp = fx.lot("BTP-1").await;

    // ---- chiết rót: TP-1 (100 chai), TP-2 (50 chai) hoàn thành; TP-3 (20 chai) đang chạy.
    let mut packaging = Vec::new();
    for (qty, batch, semi_qty) in [
        ("100", "TP-1", "5"),
        ("50", "TP-2", "2.5"),
        ("20", "TP-3", "1"),
    ] {
        let mo = fx
            .released_order(fx.fg, qty, batch, vec![(btp, sp, semi_qty)])
            .await;
        fx.posted_issue(
            IssueType::Production,
            Some(mo),
            None,
            vec![
                Fx::issue_line(fx.semi, Some(btp), semi_qty),
                Fx::issue_line(fx.bottle, None, qty),
            ],
            false,
        )
        .await;
        if batch != "TP-3" {
            let usage = fx.bottle_usage(mo, qty).await;
            fx.complete(mo, qty, "FP", usage).await;
        }
        packaging.push(mo);
    }
    let (mo2, mo3, mo4) = (packaging[0], packaging[1], packaging[2]);
    let tp1 = fx.lot("TP-1").await;
    let tp2 = fx.lot("TP-2").await;
    // Hai mẻ dùng chung một số lô thị trường.
    for lot in [tp1, tp2] {
        let LotEditWrite::Done(_) = fx
            .lots
            .set_market_lot_code(lot, Some("MKT-2612".into()), &Fx::actor(fx.maker))
            .await
            .unwrap()
        else {
            panic!("đặt số lô thị trường");
        };
    }

    // ---- bán TP-1: 30 chai cho Đại lý A; phiếu bán 10 chai đã huỷ không tính.
    let sale = fx
        .posted_issue(
            IssueType::Sale,
            None,
            Some("Đại lý A"),
            vec![Fx::issue_line(fx.fg, Some(tp1), "30")],
            false,
        )
        .await;
    let cancelled_sale = fx
        .posted_issue(
            IssueType::Sale,
            None,
            Some("Đại lý B"),
            vec![Fx::issue_line(fx.fg, Some(tp1), "10")],
            false,
        )
        .await;
    let IssueWrite::Done(_) = fx
        .issues
        .cancel(cancelled_sale, fx.keeper, "khách huỷ".into(), &keeper)
        .await
        .unwrap()
    else {
        panic!("huỷ phiếu bán");
    };

    // ================================================================ xuôi từ NIA
    let fwd = fx.trace(n1, TraceDirection::Forward).await;
    assert_eq!(fwd.direction, TraceDirection::Forward);
    assert!(!fwd.truncated);
    assert_eq!(
        codes(&fwd),
        [
            ("N1".to_owned(), 0),
            ("BTP-1".into(), 1),
            ("TP-1".into(), 2),
            ("TP-2".into(), 2),
        ]
    );
    let links: Vec<(Uuid, Uuid, Option<Uuid>, Decimal)> = fwd
        .links
        .iter()
        .map(|l| (l.input_lot_id, l.order_id, l.output_lot_id, l.qty_base))
        .collect();
    // NIA: 10 (phiếu thêm 1 kg đã huỷ). Lệnh TP-3 đang chạy: chưa có lô ra.
    assert_eq!(
        links,
        [
            (n1, mo1, Some(btp), dec("10")),
            (btp, mo2, Some(tp1), dec("5")),
            (btp, mo3, Some(tp2), dec("2.5")),
            (btp, mo4, None, dec("1")),
        ]
    );
    let order_numbers: Vec<Uuid> = fwd.orders.iter().map(|o| o.id).collect();
    assert_eq!(order_numbers, [mo1, mo2, mo3, mo4]);

    let lot = |t: &LotTrace, id: Uuid| t.lots.iter().find(|l| l.lot.id == id).unwrap().clone();
    let tp1_fwd = lot(&fwd, tp1);
    assert_eq!(tp1_fwd.production_order_id, Some(mo2));
    assert!(tp1_fwd.receipt.is_none());
    assert_eq!(tp1_fwd.distributions.len(), 1);
    let d = &tp1_fwd.distributions[0];
    assert_eq!(d.issue.id, sale);
    assert_eq!(d.issue.kind, StockDocKind::Issue);
    assert_eq!(d.issue_type, IssueType::Sale);
    assert_eq!(d.counterparty.as_deref(), Some("Đại lý A"));
    assert_eq!(d.qty_base, dec("30"));
    let bal: Vec<(String, Decimal)> = tp1_fwd
        .balances
        .iter()
        .map(|b| (b.bin.code.clone(), b.qty_base))
        .collect();
    assert_eq!(bal, [("FP".to_owned(), dec("70"))]);
    // BTP-1: 95 − 5 − 2,5 − 1; không còn giữ cho lệnh nào. Xuất cho sản xuất không phải phân phối.
    let btp_fwd = lot(&fwd, btp);
    assert!(btp_fwd.distributions.is_empty());
    assert_eq!(btp_fwd.balances[0].qty_base, dec("86.5"));
    assert_eq!(btp_fwd.balances[0].reserved_qty_base, Decimal::ZERO);
    // NIA còn 10 kg ở RP.
    assert_eq!(lot(&fwd, n1).balances[0].qty_base, dec("10"));

    // ================================================================ ngược từ TP-1
    let back = fx.trace(tp1, TraceDirection::Backward).await;
    assert!(!back.truncated);
    let g1_code: String = sqlx::query_scalar("SELECT lot_code FROM lots WHERE id = $1")
        .bind(g1)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        codes(&back),
        [
            ("TP-1".to_owned(), 0),
            ("B1".into(), 1),
            ("BTP-1".into(), 1),
            (g1_code.clone(), 2),
            ("N1".into(), 2),
        ]
    );
    let mut links: Vec<(Uuid, Uuid, Option<Uuid>, Decimal)> = back
        .links
        .iter()
        .map(|l| (l.input_lot_id, l.order_id, l.output_lot_id, l.qty_base))
        .collect();
    links.sort();
    let mut expected = vec![
        (btp, mo2, Some(tp1), dec("5")),
        (b1, mo2, Some(tp1), dec("100")),
        // GLY: 90 − trả 5.
        (g1, mo1, Some(btp), dec("85")),
        (n1, mo1, Some(btp), dec("10")),
    ];
    expected.sort();
    assert_eq!(links, expected);
    let ids: Vec<Uuid> = back.orders.iter().map(|o| o.id).collect();
    assert_eq!(ids, [mo1, mo2]);
    // Nguồn gốc: phiếu nhập mua (người bán, hoá đơn), tồn đầu kỳ, nhập thành phẩm.
    let g1_back = lot(&back, g1);
    assert_eq!(
        g1_back.lot.source.as_ref().unwrap().kind,
        StockDocKind::GoodsReceipt
    );
    let origin = g1_back.receipt.unwrap();
    assert_eq!(origin.seller_name.as_deref(), Some("Chợ Kim Biên"));
    assert_eq!(origin.invoice_no.as_deref(), Some("HD-9"));
    assert!(origin.vendor.is_none() && origin.purchase_order.is_none());
    assert!(!origin.has_invoice_file);
    let n1_back = lot(&back, n1);
    assert!(n1_back.receipt.is_none());
    assert_eq!(
        n1_back.lot.source.as_ref().unwrap().kind,
        StockDocKind::Opening
    );
    assert_eq!(
        lot(&back, btp).lot.source.as_ref().unwrap().kind,
        StockDocKind::ProductionReceipt
    );
    // Chiều ngược không có phân phối / tồn.
    assert!(
        back.lots
            .iter()
            .all(|l| l.distributions.is_empty() && l.balances.is_empty())
    );

    // ================================================================ số lô thị trường
    let page = PageRequest {
        page: 1,
        page_size: 20,
    };
    let list = fx
        .lots
        .market_lots(&MarketLotFilter::default(), page)
        .await
        .unwrap();
    assert_eq!(list.total, 1);
    let s = &list.items[0];
    assert_eq!(
        (
            s.market_lot_code.as_str(),
            s.item.id,
            s.batch_count,
            s.produced_qty_base,
            s.on_hand_qty_base,
            s.sold_qty_base,
            s.first_mfg_date,
            s.last_mfg_date,
        ),
        (
            "MKT-2612",
            fx.fg,
            2,
            dec("150"),
            dec("120"),
            dec("30"),
            Some(fx.today),
            Some(fx.today)
        )
    );
    for filter in [
        MarketLotFilter {
            q: Some("khong-co".into()),
            ..Default::default()
        },
        MarketLotFilter {
            item_id: Some(fx.semi),
            ..Default::default()
        },
        MarketLotFilter {
            from: Some(fx.today + Duration::days(1)),
            ..Default::default()
        },
    ] {
        assert_eq!(fx.lots.market_lots(&filter, page).await.unwrap().total, 0);
    }
    let market = fx.lots.market_lot("MKT-2612", None).await.unwrap().unwrap();
    assert_eq!(market.summaries, list.items);
    let t = &market.trace;
    assert_eq!(t.direction, TraceDirection::Backward);
    assert_eq!(
        codes(t),
        [
            ("TP-1".to_owned(), 0),
            ("TP-2".into(), 0),
            ("B1".into(), 1),
            ("BTP-1".into(), 1),
            (g1_code.clone(), 2),
            ("N1".into(), 2),
        ]
    );
    let ids: Vec<Uuid> = t.orders.iter().map(|o| o.id).collect();
    assert_eq!(ids, [mo1, mo2, mo3]);
    // Các mẻ (lô gốc) có nơi đã bán + tồn; lô nguồn thì không.
    let tp1_m = lot(t, tp1);
    assert_eq!(tp1_m.distributions.len(), 1);
    assert_eq!(
        tp1_m.distributions[0].counterparty.as_deref(),
        Some("Đại lý A")
    );
    assert_eq!(tp1_m.balances[0].qty_base, dec("70"));
    let tp2_m = lot(t, tp2);
    assert!(tp2_m.distributions.is_empty());
    assert_eq!(tp2_m.balances[0].qty_base, dec("50"));
    assert!(
        t.lots
            .iter()
            .filter(|l| l.depth > 0)
            .all(|l| l.distributions.is_empty() && l.balances.is_empty())
    );
    assert!(
        fx.lots
            .market_lot("KHONG-CO", None)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        fx.lots
            .market_lot("MKT-2612", Some(fx.semi))
            .await
            .unwrap()
            .is_none()
    );

    // ---- lô không qua sản xuất: chỉ có chính nó; lô không tồn tại → None.
    let c1 = fx.lot("C1").await;
    for direction in [TraceDirection::Forward, TraceDirection::Backward] {
        let alone = fx.trace(c1, direction).await;
        assert_eq!(codes(&alone), [("C1".to_owned(), 0)]);
        assert!(alone.links.is_empty() && alone.orders.is_empty() && !alone.truncated);
    }
    assert!(
        fx.lots
            .trace(Uuid::now_v7(), TraceDirection::Forward)
            .await
            .unwrap()
            .is_none()
    );

    // ================================================================ lịch sử lô TP-1
    let query = PgStockQueryRepo::new(fx.pool.clone());
    let span = query.lot_span(tp1).await.unwrap().unwrap();
    assert_eq!(span.item_id, fx.fg);
    assert_eq!(span.first_date, fx.today);
    assert!(query.lot_span(Uuid::now_v7()).await.unwrap().is_none());
    let card = query
        .stock_card(
            StockCardQuery {
                item_id: span.item_id,
                from: span.first_date,
                to: fx.today,
                scope: StockScope {
                    lot_id: Some(tp1),
                    ..StockScope::default()
                },
            },
            PageRequest {
                page: 1,
                page_size: 50,
            },
        )
        .await
        .unwrap()
        .unwrap();
    // Nhập thành phẩm, bán 30, bán 10 + bút toán đảo.
    assert_eq!(card.entry_count, 4);
    assert_eq!(card.totals.opening_qty, Decimal::ZERO);
    assert_eq!(card.totals.closing_qty, dec("70"));
    assert_eq!(card.entries.last().unwrap().balance_qty, dec("70"));
}
