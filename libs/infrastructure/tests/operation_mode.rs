use chrono::{Duration, NaiveDate};
use domain::{
    entities::{
        goods_receipt::{GrSourceType, ReceiptCheck, ReceiptCheckMethod},
        operation_mode::{OperationMode, ReleaseBasis},
        production::ProductionType,
        stock::{
            LotDetail, LotRecord, LotStatus, LotTestStatus, QcAction, ReevaluationMethod,
            ReevaluationResult,
        },
        stock_issue::{IssueType, StockIssueDetail},
    },
    pagination::PageRequest,
    repositories::{
        bom::{BomContent, BomRepo, BomWrite, NewBom, NewBomLine, NewBomPhase},
        goods_receipt::{
            GoodsReceiptRepo, GrLinePatch, GrLineRejection, GrLineTarget, GrWrite, NewGoodsReceipt,
            NewGrLine, VendorLotInput,
        },
        operation_mode::OperationModeRepo,
        production::{
            CompletionInput, MaterialUsage, NewProductionOrder, OrderWrite, ProductionOrderRepo,
            ReservationRequest,
        },
        stock::{
            LotFilter, LotPending, LotQcWrite, LotReevaluationRepo, LotRepo, LotTestRepo,
            LotTestWrite, NewCoaFile, NewLotTest, NewReevaluation, ReevaluationWrite,
        },
        stock_issue::{
            IssueLineRejection, IssueWrite, NewIssueLine, NewStockIssue, StockIssueRepo,
        },
    },
};
use infrastructure::{
    repositories::{
        operation_mode::PgOperationModeRepo,
        production::{bom::PgBomRepo, order::PgProductionOrderRepo},
        stock::{issue::PgStockIssueRepo, lot::PgLotRepo, receipt::PgGoodsReceiptRepo},
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

async fn sale_customer(pool: &PgPool, issue_type: IssueType) -> Option<Uuid> {
    if issue_type != IssueType::Sale {
        return None;
    }
    let id = sqlx::query_scalar(
        "INSERT INTO customers (code, name) VALUES ('KH01', 'Khách 01') \
         ON CONFLICT (code) DO UPDATE SET name = EXCLUDED.name RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    Some(id)
}

struct Fx {
    pool: PgPool,
    boms: PgBomRepo,
    orders: PgProductionOrderRepo,
    issues: PgStockIssueRepo,
    lots: PgLotRepo,
    receipts: PgGoodsReceiptRepo,
    modes: PgOperationModeRepo,
    maker: Uuid,
    keeper: Uuid,
    checker: Uuid,
    kg: Uuid,
    nia: Uuid,
    semi: Uuid,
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
                 VALUES ($1, $1, $2, $3, $4, TRUE, TRUE, $5) RETURNING id",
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
        let semi = item("SEMI", "SEMI_FINISHED", kg, true, Some(12)).await;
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
                 SELECT id, $2 || b.s, $2 || b.s, b.t FROM z CROSS JOIN \
                 (VALUES ('P', 'PRESERVATION'), ('T', 'TEMPORARY')) b (s, t)",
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
            receipts: PgGoodsReceiptRepo::new(pool.clone(), 0),
            modes: PgOperationModeRepo::new(pool.clone()),
            pool,
            maker: users[0],
            keeper: users[1],
            checker: users[2],
            kg,
            nia,
            semi,
            fg,
            today,
        }
    }

    async fn revision(&self, bom: Uuid) -> i32 {
        self.boms.find(bom).await.unwrap().unwrap().bom.revision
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
                    content: BomContent {
                        phases,
                        lines,
                        process_doc: None,
                    },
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
            .approve(
                id,
                self.revision(id).await,
                self.checker,
                &Self::actor(self.checker),
            )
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
            sales_order_line_id: None,
            item_id: item,
            lot_id: lot,
            storage_bin_id: None,
            location_id: None,
            uom_id: None,
            qty: dec(qty),
            material_id: None,
            notes: None,
            substitute: None,
        }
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

    async fn switch(&self, mode: OperationMode) -> bool {
        self.modes
            .change(mode, "Theo kế hoạch nhà máy".into(), self.maker)
            .await
            .unwrap()
    }

    async fn vendor_lot(&self, code: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO vendor_lots (item_id, vendor_lot_code) VALUES ($1, $2) RETURNING id",
        )
        .bind(self.nia)
        .bind(code)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn receipt(&self, bin: &str, vendor_lot: Option<Uuid>, check: ReceiptCheck) -> Uuid {
        let GrWrite::Done(d) = self
            .receipts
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
                            item_id: self.nia,
                            uom_id: self.kg,
                        },
                        received_qty: dec("20"),
                        invoice_qty: None,
                        storage_bin_id: self.bin(bin).await,
                        vendor_lot: vendor_lot.map(VendorLotInput::Existing),
                        unit_cost: Some(dec("30000")),
                        package_count: None,
                        notes: None,
                        delivery_note_no: None,
                        check,
                    }],
                },
                &Self::actor(self.keeper),
            )
            .await
            .unwrap()
        else {
            panic!("tạo phiếu nhập");
        };
        d.receipt.id
    }

    async fn post_receipt(&self, id: Uuid) -> Result<LotRecord, GrLineRejection> {
        match self
            .receipts
            .post(id, self.keeper, &Self::actor(self.keeper))
            .await
            .unwrap()
        {
            GrWrite::Done(d) => Ok(self.record(d.lines[0].lot.as_ref().unwrap().id).await),
            GrWrite::LinesRejected(mut r) => Err(r.remove(0).1),
            other => panic!("ghi sổ phiếu nhập: {other:?}"),
        }
    }

    async fn received(&self, code: &str) -> LotRecord {
        let vendor_lot = self.vendor_lot(code).await;
        let id = self.receipt("RP", Some(vendor_lot), checked()).await;
        self.post_receipt(id).await.unwrap()
    }

    async fn record(&self, lot: Uuid) -> LotRecord {
        self.lots.find(lot).await.unwrap().unwrap().lot
    }

    async fn qc(&self, lot: Uuid, action: QcAction) -> LotQcWrite<LotDetail> {
        self.lots
            .change_status(lot, action, self.checker, None, None, "SYSTEM")
            .await
            .unwrap()
    }

    async fn expire(&self, lot: Uuid) {
        sqlx::query(
            "UPDATE vendor_lots SET expiry_date = $2, expiry_date_precision = 'DAY' \
             WHERE id = (SELECT vendor_lot_id FROM lots WHERE id = $1)",
        )
        .bind(lot)
        .bind(self.today - Duration::days(10))
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn issue(
        &self,
        issue_type: IssueType,
        order: Option<Uuid>,
        line: NewIssueLine,
    ) -> Result<StockIssueDetail, IssueLineRejection> {
        match self
            .issues
            .create(
                NewStockIssue {
                    customer_id: sale_customer(&self.pool, issue_type).await,
                    sales_order_id: None,
                    ship_address: None,
                    issue_type,
                    production_order_id: order,
                    vendor_id: None,
                    counterparty: None,
                    issued_at: None,
                    reason: None,
                    notes: None,
                    created_by: self.keeper,
                    lines: vec![line],
                },
                &Self::actor(self.keeper),
            )
            .await
            .unwrap()
        {
            IssueWrite::Done(d) => Ok(d),
            IssueWrite::LinesRejected(mut r) => Err(r.remove(0).1),
            other => panic!("tạo phiếu xuất: {other:?}"),
        }
    }

    async fn weigh(&self, d: &StockIssueDetail) {
        for line in &d.lines {
            let weighed = self
                .issues
                .weigh_line(d.issue.id, line.id, self.checker, None, line.qty, "SYSTEM")
                .await
                .unwrap();
            assert!(matches!(weighed, IssueWrite::Done(_)));
            let verified = self
                .issues
                .verify_line(d.issue.id, line.id, self.maker, "SYSTEM")
                .await
                .unwrap();
            assert!(matches!(verified, IssueWrite::Done(_)));
        }
    }

    async fn post_issue(&self, id: Uuid) -> Result<StockIssueDetail, IssueLineRejection> {
        one_line(
            self.issues
                .post(id, self.keeper, &Self::actor(self.keeper))
                .await
                .unwrap(),
        )
    }

    async fn allow(&self, d: &StockIssueDetail) -> Result<StockIssueDetail, IssueLineRejection> {
        one_line(
            self.issues
                .allow_expired_line(
                    d.issue.id,
                    d.lines[0].id,
                    self.checker,
                    "Thiếu hàng, cảm quan còn tốt".into(),
                    &Self::actor(self.checker),
                )
                .await
                .unwrap(),
        )
    }

    async fn test_lot(&self, lot: Uuid, result: ReevaluationResult) -> LotTestWrite<LotDetail> {
        self.lots
            .record_test(
                NewLotTest {
                    lot_id: lot,
                    result,
                    lab_name: Some("Viện Kiểm nghiệm".into()),
                    report_no: Some("KN-1".into()),
                    tested_on: self.today,
                    notes: Some("Vi sinh".into()),
                },
                file(),
                self.checker,
            )
            .await
            .unwrap()
    }

    async fn pack(&self, semi: Uuid, batch_no: &str) -> Uuid {
        let order = self.released_order(self.fg, "100", batch_no, vec![]).await;
        let d = self
            .issue(
                IssueType::Production,
                Some(order),
                Self::issue_line(self.semi, Some(semi), "5"),
            )
            .await
            .unwrap();
        self.post_issue(d.issue.id).await.unwrap();
        self.complete(order, "100", "FP", vec![]).await;
        scalar_id(
            &self.pool,
            "SELECT l.id FROM lots l JOIN production_orders o ON o.id = l.production_order_id \
             WHERE o.batch_no = $1",
            batch_no,
        )
        .await
    }

    async fn formulas(&self) {
        self.active_bom(
            self.semi,
            ProductionType::Compounding,
            "100",
            vec![NewBomPhase { code: "A".into() }],
            vec![Self::bom_line(Some("A"), self.nia, "10")],
        )
        .await;
        self.active_bom(
            self.fg,
            ProductionType::Packaging,
            "1",
            vec![],
            vec![Self::bom_line(None, self.semi, "0.05")],
        )
        .await;
    }
}

fn one_line(w: IssueWrite<StockIssueDetail>) -> Result<StockIssueDetail, IssueLineRejection> {
    match w {
        IssueWrite::Done(d) => Ok(d),
        IssueWrite::LinesRejected(mut r) => Err(r.remove(0).1),
        other => panic!("phiếu xuất: {other:?}"),
    }
}

fn checked() -> ReceiptCheck {
    ReceiptCheck {
        method: Some(ReceiptCheckMethod::Label),
        matched: true,
        notes: None,
    }
}

fn mismatched() -> ReceiptCheck {
    ReceiptCheck {
        method: Some(ReceiptCheckMethod::CoaEmail),
        matched: false,
        notes: Some("Sai hạn dùng".into()),
    }
}

fn file() -> NewCoaFile {
    let file_id = Uuid::now_v7();
    NewCoaFile {
        file_id,
        destination: "lots/x/tests".into(),
        file_name: format!("{file_id}.pdf"),
        original_name: "ket-qua.pdf".into(),
        mime_type: "application/pdf",
        size: 1234,
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn basic_mode_accepts_checked_goods_without_qc(pool: PgPool) {
    let fx = Fx::new(pool).await;
    assert_eq!(fx.modes.current().await.unwrap(), OperationMode::Gmp);
    assert!(!fx.switch(OperationMode::Gmp).await);
    assert!(fx.switch(OperationMode::Basic).await);
    assert!(!fx.switch(OperationMode::Basic).await);

    let no_lot = fx.receipt("RP", None, checked()).await;
    assert_eq!(
        fx.post_receipt(no_lot).await.unwrap_err(),
        GrLineRejection::VendorLotRequired
    );
    let ncc1 = fx.vendor_lot("NCC-1").await;
    let unchecked = fx.receipt("RP", Some(ncc1), ReceiptCheck::default()).await;
    assert_eq!(
        fx.post_receipt(unchecked).await.unwrap_err(),
        GrLineRejection::CheckRequired
    );
    let GrWrite::LinesRejected(refused) = fx
        .receipts
        .update_line(
            unchecked,
            fx.receipts.find(unchecked).await.unwrap().unwrap().lines[0].id,
            GrLinePatch {
                check: Some(mismatched()),
                ..Default::default()
            },
            "SYSTEM",
        )
        .await
        .unwrap()
    else {
        panic!("hàng không khớp không được vào vị trí bảo quản");
    };
    assert_eq!(
        refused[0].1,
        GrLineRejection::BinTypeMismatch { requires_qc: true }
    );

    let lot = fx.received("NCC-2").await;
    assert_eq!(lot.status, LotStatus::Released);
    assert_eq!(lot.release_basis, Some(ReleaseBasis::Warehouse));
    assert!(lot.missing_coa);
    assert!(
        lot.qc_notes
            .unwrap()
            .starts_with("Kho tiếp nhận, đối chiếu nhãn phụ")
    );
    assert_eq!(lot.test_status, None);

    let ncc3 = fx.vendor_lot("NCC-3").await;
    let held = fx.receipt("RT", Some(ncc3), mismatched()).await;
    let held = fx.post_receipt(held).await.unwrap();
    assert_eq!(held.status, LotStatus::Quarantine);
    assert_eq!(held.release_basis, None);
    assert!(held.qc_notes.unwrap().contains("Sai hạn dùng"));
    let LotQcWrite::Done(released) = fx.qc(held.id, QcAction::Release).await else {
        panic!("chế độ Cơ bản mở lô không cần COA");
    };
    assert_eq!(released.lot.release_basis, Some(ReleaseBasis::Warehouse));

    let ready = fx.modes.readiness().await.unwrap();
    assert_eq!((ready.missing_coa, ready.warehouse_accepted), (2, 2));
    let page = PageRequest {
        page: 1,
        page_size: 10,
    };
    let filter = LotFilter {
        q: None,
        item_id: None,
        status: None,
        vendor_lot_id: None,
        has_stock: None,
        bin_type: None,
        location_id: None,
        expired: None,
        pending: Some(LotPending::MissingCoa),
        sort: vec![],
    };
    assert_eq!(fx.lots.list(&filter, page).await.unwrap().total, 2);

    assert!(fx.switch(OperationMode::Gmp).await);
    let ncc4 = fx.vendor_lot("NCC-4").await;
    let strict = fx.receipt("RT", Some(ncc4), ReceiptCheck::default()).await;
    let strict = fx.post_receipt(strict).await.unwrap();
    assert_eq!(strict.status, LotStatus::Quarantine);
    assert!(matches!(
        fx.qc(strict.id, QcAction::Release).await,
        LotQcWrite::CoaMissing
    ));
    let history = fx.modes.history().await.unwrap();
    let modes: Vec<_> = history.iter().map(|c| c.mode).collect();
    assert_eq!(modes, [OperationMode::Gmp, OperationMode::Basic]);
    assert!(
        sqlx::query("DELETE FROM operation_mode_changes")
            .execute(&fx.pool)
            .await
            .is_err()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn expired_input_needs_approval_and_blocks_sale_until_tested(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.switch(OperationMode::Basic).await;
    let old = fx.received("NCC-1").await.id;
    let fresh = fx.received("NCC-2").await.id;
    fx.formulas().await;
    fx.expire(old).await;
    assert!(matches!(
        fx.qc(old, QcAction::Retest).await,
        LotQcWrite::Done(_)
    ));
    let rp = fx.bin("RP").await;

    let mo = fx
        .released_order(fx.semi, "100", "BTP-1", vec![(fresh, rp, "10")])
        .await;
    let ok = fx
        .issue(
            IssueType::Production,
            Some(mo),
            Fx::issue_line(fx.nia, Some(fresh), "2"),
        )
        .await
        .unwrap();
    assert!(!ok.lines[0].needs_expired_use);
    assert_eq!(
        fx.allow(&ok).await.unwrap_err(),
        IssueLineRejection::ExpiredUseNotNeeded
    );
    fx.weigh(&ok).await;
    fx.post_issue(ok.issue.id).await.unwrap();

    let line = || Fx::issue_line(fx.nia, Some(old), "8");
    let d = fx
        .issue(IssueType::Production, Some(mo), line())
        .await
        .unwrap();
    assert!(d.lines[0].needs_expired_use);
    fx.weigh(&d).await;
    assert_eq!(
        fx.post_issue(d.issue.id).await.unwrap_err(),
        IssueLineRejection::ExpiredUseNotApproved
    );
    fx.switch(OperationMode::Gmp).await;
    assert_eq!(
        fx.issue(IssueType::Production, Some(mo), line())
            .await
            .unwrap_err(),
        IssueLineRejection::LotStatusNotAllowed(LotStatus::Retest)
    );
    assert_eq!(
        fx.allow(&d).await.unwrap_err(),
        IssueLineRejection::ExpiredUseNotAllowed
    );
    fx.switch(OperationMode::Basic).await;
    let allowed = fx.allow(&d).await.unwrap();
    let approval = allowed.lines[0].expired_use.as_ref().unwrap();
    assert_eq!(approval.allowed_by.id, fx.checker);
    assert_eq!(approval.expiry_date, Some(fx.today - Duration::days(10)));
    fx.post_issue(d.issue.id).await.unwrap();
    let old_code = fx.record(old).await.lot_code;
    assert_eq!(
        fx.orders
            .find(mo)
            .await
            .unwrap()
            .unwrap()
            .order
            .used_expired_lots,
        [old_code]
    );
    fx.complete(mo, "100", "SP", vec![]).await;
    let semi: Uuid = sqlx::query_scalar("SELECT id FROM lots WHERE production_order_id = $1")
        .bind(mo)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    let semi_lot = fx.record(semi).await;
    assert_eq!(semi_lot.status, LotStatus::Released);
    assert!(semi_lot.sale_blocked && !semi_lot.missing_coa);

    let good = fx.pack(semi, "TP-1").await;
    let bad = fx.pack(semi, "TP-2").await;
    let lot = fx.record(good).await;
    assert_eq!(lot.test_status, Some(LotTestStatus::Pending));
    assert!(lot.open_expired_input && lot.sale_blocked);
    let sell = |lot| Fx::issue_line(fx.fg, lot, "10");
    assert_eq!(
        fx.issue(IssueType::Sale, None, sell(Some(good)))
            .await
            .unwrap_err(),
        IssueLineRejection::ExpiredInputUntested
    );

    let LotTestWrite::Done(tested) = fx.test_lot(good, ReevaluationResult::Pass).await else {
        panic!("nhập kết quả đạt");
    };
    assert_eq!(tested.lot.test_status, Some(LotTestStatus::Pass));
    assert!(!tested.lot.sale_blocked && tested.lot.open_expired_input);
    assert_eq!(tested.tests.len(), 1);
    let sale = fx
        .issue(IssueType::Sale, None, sell(Some(good)))
        .await
        .unwrap();
    fx.post_issue(sale.issue.id).await.unwrap();

    let ready = fx.modes.readiness().await.unwrap();
    assert_eq!(
        (ready.expired_in_stock, ready.expired_in_use, ready.untested),
        (1, 1, 1)
    );
    assert_eq!(ready.sale_blocked, 2);

    let passed = fx
        .lots
        .reevaluate(
            NewReevaluation {
                lot_ids: vec![old],
                method: ReevaluationMethod::InHouse,
                lab_name: None,
                report_no: None,
                tested_on: fx.today,
                result: ReevaluationResult::Pass,
                new_expiry_date: Some(fx.today + Duration::days(90)),
                new_retest_date: None,
                notes: None,
            },
            file(),
            fx.checker,
        )
        .await
        .unwrap();
    let ReevaluationWrite::Done(passed) = passed else {
        panic!("đánh giá lại đạt: {passed:?}");
    };
    assert_eq!(passed.lot.release_basis, Some(ReleaseBasis::Qc));
    let freed = fx.record(bad).await;
    assert!(!freed.open_expired_input && !freed.sale_blocked);

    let LotTestWrite::Done(failed) = fx.test_lot(bad, ReevaluationResult::Fail).await else {
        panic!("nhập kết quả không đạt");
    };
    assert_eq!(failed.lot.status, LotStatus::Rejected);
    assert!(matches!(
        fx.test_lot(bad, ReevaluationResult::Pass).await,
        LotTestWrite::Rejected
    ));
    assert!(matches!(
        fx.test_lot(fresh, ReevaluationResult::Pass).await,
        LotTestWrite::NotProduced
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn finished_goods_sell_before_testing_in_basic_mode(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.switch(OperationMode::Basic).await;
    let raw = fx.received("NCC-1").await.id;
    fx.formulas().await;
    let mo = fx.released_order(fx.semi, "100", "BTP-1", vec![]).await;
    let d = fx
        .issue(
            IssueType::Production,
            Some(mo),
            Fx::issue_line(fx.nia, Some(raw), "10"),
        )
        .await
        .unwrap();
    fx.weigh(&d).await;
    fx.post_issue(d.issue.id).await.unwrap();
    fx.complete(mo, "100", "SP", vec![]).await;
    let semi: Uuid = sqlx::query_scalar("SELECT id FROM lots WHERE production_order_id = $1")
        .bind(mo)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    let fg = fx.pack(semi, "TP-1").await;
    let lot = fx.record(fg).await;
    assert_eq!(lot.status, LotStatus::Released);
    assert_eq!(lot.release_basis, Some(ReleaseBasis::Warehouse));
    assert_eq!(lot.test_status, Some(LotTestStatus::Pending));
    assert!(!lot.sale_blocked);
    let sale = fx
        .issue(IssueType::Sale, None, Fx::issue_line(fx.fg, Some(fg), "10"))
        .await
        .unwrap();
    fx.post_issue(sale.issue.id).await.unwrap();
}
