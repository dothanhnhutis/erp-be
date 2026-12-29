use chrono::NaiveDate;
use domain::{
    entities::stock::{DatePrecision, LotStatus, MovementType, PartialDate, StockDocKind},
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::{
        RepoError,
        stock::{
            BalanceFilter, BalanceSort, CHK_VENDOR_LOTS_EXPIRY_AFTER_MFG, LotFilter, LotRepo,
            LotSort, LotWrite, MovementFilter, NewCoaFile, NewVendorLot, StockCardQuery,
            StockQueryRepo, StockScope, StockSummaryFilter, UQ_VENDOR_LOTS_ITEM_VENDOR_CODE_DATES,
            VendorLotFilter, VendorLotPatch, VendorLotRepo, VendorLotSort, VendorLotWrite,
        },
    },
};
use infrastructure::{
    repositories::stock::{lot::PgLotRepo, query::PgStockQueryRepo, vendor_lot::PgVendorLotRepo},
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

fn day(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}

struct Fx {
    pool: PgPool,
    user: Uuid,
    kg: Uuid,
    gly: Uuid,
    eth: Uuid,
    ro: Uuid,
    v1: Uuid,
    v2: Uuid,
    k1: Uuid,
    k2: Uuid,
    tt: Uuid,
    a01: Uuid,
    b01: Uuid,
    l1: Uuid,
    l2: Uuid,
    gr1: String,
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
        let (gly, eth, ro) = (items[0], items[1], items[2]);
        let v1 = scalar(
            &pool,
            "INSERT INTO vendors (code, name) VALUES ('V1', 'NCC 1') RETURNING id",
        )
        .await;
        let v2 = scalar(
            &pool,
            "INSERT INTO vendors (code, name) VALUES ('V2', 'NCC 2') RETURNING id",
        )
        .await;
        sqlx::query("INSERT INTO vendor_items (vendor_id, item_id) VALUES ($1, $2), ($1, $3)")
            .bind(v1)
            .bind(gly)
            .bind(eth)
            .execute(&pool)
            .await
            .unwrap();

        let mut bins = Vec::new();
        let mut locations = Vec::new();
        for (loc, bin_list) in [
            ("K1", &[("TT", "TEMPORARY"), ("A01", "PRESERVATION")][..]),
            ("K2", &[("B01", "PRESERVATION")][..]),
        ] {
            let location: Uuid = sqlx::query_scalar(
                "INSERT INTO locations (code, name) VALUES ($1, $1) RETURNING id",
            )
            .bind(loc)
            .fetch_one(&pool)
            .await
            .unwrap();
            let zone: Uuid = sqlx::query_scalar(
                "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
                 VALUES ($1, 'NL', 'Nguyên liệu', 'RAW_MATERIAL') RETURNING id",
            )
            .bind(location)
            .fetch_one(&pool)
            .await
            .unwrap();
            locations.push(location);
            for (code, bin_type) in bin_list {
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
        }
        let mut fx = Self {
            pool,
            user,
            kg,
            gly,
            eth,
            ro,
            v1,
            v2,
            k1: locations[0],
            k2: locations[1],
            tt: bins[0],
            a01: bins[1],
            b01: bins[2],
            l1: Uuid::nil(),
            l2: Uuid::nil(),
            gr1: String::new(),
        };
        fx.scenario().await;
        fx
    }

    async fn lot(&self, code: &str, unit_cost: &str, received: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO lots (lot_code, item_id, unit_cost_vnd, received_at) \
             VALUES ($1, $2, $3::NUMERIC, $4::TIMESTAMPTZ) RETURNING id",
        )
        .bind(code)
        .bind(self.gly)
        .bind(unit_cost)
        .bind(received)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn receipt(&self, lot: Uuid, bin: Uuid, qty: &str) -> (String, Uuid) {
        let (gr, number): (Uuid, String) = sqlx::query_as(
            "INSERT INTO goods_receipts (gr_number, source_type, vendor_id, invoice_no, \
             invoice_date, received_by, status, posted_at, posted_by) \
             VALUES ('GR-' || left(gen_random_uuid()::TEXT, 8), 'DIRECT', $1, 'HD01', \
             CURRENT_DATE, $2, 'POSTED', NOW(), $2) RETURNING id, gr_number",
        )
        .bind(self.v1)
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let line = sqlx::query_scalar(
            "INSERT INTO goods_receipt_lines (gr_id, line_no, item_id, uom_id, uom_code, \
             uom_name, conversion_factor, received_qty, invoice_qty, storage_bin_id, lot_id, \
             unit_cost, exchange_rate) \
             VALUES ($1, 1, $2, $3, 'KG', 'Kilôgam', 1, $4::NUMERIC, $4::NUMERIC, $5, $6, 0, 1) \
             RETURNING id",
        )
        .bind(gr)
        .bind(self.gly)
        .bind(self.kg)
        .bind(qty)
        .bind(bin)
        .bind(lot)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        (number, line)
    }

    async fn transfer_line(&self, lot: Uuid, from: Uuid, to: Uuid, qty: &str) -> Uuid {
        let transfer: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_transfers (transfer_number, created_by) \
             VALUES ('ST-' || left(gen_random_uuid()::TEXT, 8), $1) RETURNING id",
        )
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO stock_transfer_lines (transfer_id, line_no, item_id, lot_id, from_bin_id, \
             to_bin_id, uom_id, uom_code, uom_name, conversion_factor, qty) \
             VALUES ($1, 1, $2, $3, $4, $5, $6, 'KG', 'Kilôgam', 1, $7::NUMERIC) RETURNING id",
        )
        .bind(transfer)
        .bind(self.gly)
        .bind(lot)
        .bind(from)
        .bind(to)
        .bind(self.kg)
        .bind(qty)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn issue_line(&self, lot: Uuid, bin: Uuid) -> Uuid {
        let issue: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_issues (issue_number, issue_type, created_by) \
             VALUES ('GI-' || left(gen_random_uuid()::TEXT, 8), 'QC_SAMPLE', $1) RETURNING id",
        )
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO stock_issue_lines (issue_id, line_no, item_id, lot_id, storage_bin_id, \
             uom_id, uom_code, uom_name, conversion_factor, qty, planned_qty) \
             VALUES ($1, 1, $2, $3, $4, $5, 'KG', 'Kilôgam', 1, 20, 20) RETURNING id",
        )
        .bind(issue)
        .bind(self.gly)
        .bind(lot)
        .bind(bin)
        .bind(self.kg)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn adjustment_line(&self, lot: Uuid, bin: Uuid, delta: &str) -> Uuid {
        let adj: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_adjustments (adjustment_number, reason_code, created_by) \
             VALUES ('SA-' || left(gen_random_uuid()::TEXT, 8), 'LOSS', $1) RETURNING id",
        )
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO stock_adjustment_lines (adjustment_id, line_no, item_id, lot_id, \
             storage_bin_id, qty_delta_base) VALUES ($1, 1, $2, $3, $4, $5::NUMERIC) RETURNING id",
        )
        .bind(adj)
        .bind(self.gly)
        .bind(lot)
        .bind(bin)
        .bind(delta)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    #[allow(clippy::too_many_arguments)]
    async fn post(
        &self,
        at: &str,
        movement_type: &str,
        lot: Uuid,
        bin: Uuid,
        qty: &str,
        cost: &str,
        source: (&str, Uuid),
        reverses: Option<Uuid>,
    ) -> Uuid {
        let sql = format!(
            "INSERT INTO inventory_movements (movement_at, movement_type, item_id, lot_id, \
             storage_bin_id, qty_base, unit_cost_vnd, {}, reverses_movement_id, created_by) \
             VALUES ($1::TIMESTAMPTZ, $2, $3, $4, $5, $6::NUMERIC, $7::NUMERIC, $8, $9, $10) \
             RETURNING id",
            source.0
        );
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .bind(at)
            .bind(movement_type)
            .bind(self.gly)
            .bind(lot)
            .bind(bin)
            .bind(qty)
            .bind(cost)
            .bind(source.1)
            .bind(reverses)
            .bind(self.user)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn scenario(&mut self) {
        let (tt, a01, b01) = (self.tt, self.a01, self.b01);
        self.l1 = self
            .lot("LOT2610-0001", "25000", "2026-10-05 09:00+07")
            .await;
        self.l2 = self
            .lot("LOT2611-0001", "30000", "2026-11-12 09:00+07")
            .await;
        let l1 = self.l1;
        let (gr1, line) = self.receipt(l1, tt, "100").await;
        self.gr1 = gr1;
        self.post(
            "2026-10-05 09:00+07",
            "RECEIPT",
            l1,
            tt,
            "100",
            "25000",
            ("gr_line_id", line),
            None,
        )
        .await;

        let t = self.transfer_line(l1, tt, a01, "100").await;
        for (bin, qty, kind) in [(tt, "-100", "TRANSFER_OUT"), (a01, "100", "TRANSFER_IN")] {
            self.post(
                "2026-11-03 08:00+07",
                kind,
                l1,
                bin,
                qty,
                "25000",
                ("transfer_line_id", t),
                None,
            )
            .await;
        }
        let t = self.transfer_line(l1, a01, b01, "30").await;
        for (bin, qty, kind) in [(a01, "-30", "TRANSFER_OUT"), (b01, "30", "TRANSFER_IN")] {
            self.post(
                "2026-11-10 08:00+07",
                kind,
                l1,
                bin,
                qty,
                "25000",
                ("transfer_line_id", t),
                None,
            )
            .await;
        }

        let l2 = self.l2;
        let (_, line) = self.receipt(l2, a01, "50").await;
        self.post(
            "2026-11-12 09:00+07",
            "RECEIPT",
            l2,
            a01,
            "50",
            "30000",
            ("gr_line_id", line),
            None,
        )
        .await;

        let issue = self.issue_line(l1, a01).await;
        let out = self
            .post(
                "2026-11-15 10:00+07",
                "ISSUE",
                l1,
                a01,
                "-20",
                "25000",
                ("issue_line_id", issue),
                None,
            )
            .await;
        self.post(
            "2026-11-16 10:00+07",
            "ISSUE",
            l1,
            a01,
            "20",
            "25000",
            ("issue_line_id", issue),
            Some(out),
        )
        .await;

        let adj = self.adjustment_line(l1, b01, "-2").await;
        self.post(
            "2026-11-20 23:59+07",
            "ADJUSTMENT",
            l1,
            b01,
            "-2",
            "25000",
            ("adjustment_line_id", adj),
            None,
        )
        .await;
    }

    fn card(&self, scope: StockScope) -> StockCardQuery {
        StockCardQuery {
            item_id: self.gly,
            from: day(11, 1),
            to: day(11, 30),
            scope,
        }
    }

    fn balances(&self) -> BalanceFilter {
        BalanceFilter {
            q: None,
            item_id: None,
            lot_id: None,
            location_id: None,
            zone_id: None,
            storage_bin_id: None,
            item_type: None,
            lot_status: None,
            bin_type: None,
            expires_before: None,
            include_zero: false,
            sort: vec![
                SortKey::new(BalanceSort::ItemCode, SortOrder::Asc),
                SortKey::new(BalanceSort::ExpiryDate, SortOrder::Asc),
                SortKey::new(BalanceSort::ReceivedAt, SortOrder::Asc),
            ],
        }
    }

    fn lots(&self) -> LotFilter {
        LotFilter {
            q: None,
            item_id: None,
            status: None,
            vendor_lot_id: None,
            has_stock: None,
            bin_type: None,
            location_id: None,
            expired: None,
            pending: None,
            sort: vec![SortKey::new(LotSort::ReceivedAt, SortOrder::Desc)],
        }
    }

    fn vendor_lot(&self, item: Uuid, vendor: Option<Uuid>, code: &str) -> NewVendorLot {
        NewVendorLot {
            item_id: item,
            vendor_id: vendor,
            vendor_lot_code: code.into(),
            coa_name: None,
            manufacturer: None,
            mfg: None,
            expiry: None,
            notes: None,
            origin: None,
        }
    }
}

fn done<T: std::fmt::Debug>(w: VendorLotWrite<T>) -> T {
    match w {
        VendorLotWrite::Done(v) => v,
        other => panic!("mong đợi Done, nhận {other:?}"),
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn stock_card_classifies_reversals_and_skips_internal_transfers(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let repo = PgStockQueryRepo::new(fx.pool.clone());

    let card = repo
        .stock_card(fx.card(StockScope::default()), PAGE)
        .await
        .unwrap()
        .unwrap();
    let t = card.totals;
    assert_eq!(
        (t.opening_qty, t.opening_value),
        (dec("100"), dec("2500000"))
    );
    assert_eq!((t.in_qty, t.in_value), (dec("50"), dec("1500000")));
    assert_eq!((t.out_qty, t.out_value), (dec("2"), dec("50000")));
    assert_eq!(
        (t.closing_qty, t.closing_value),
        (dec("148"), dec("3950000"))
    );
    assert_eq!(card.entry_count, 4);
    let rows: Vec<_> = card
        .entries
        .iter()
        .map(|e| {
            (
                e.movement.movement_type,
                e.in_qty,
                e.out_qty,
                e.balance_qty,
                e.movement.reverses_movement_id.is_some(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                MovementType::Receipt,
                dec("50"),
                dec("0"),
                dec("150"),
                false
            ),
            (MovementType::Issue, dec("0"), dec("20"), dec("130"), false),
            (MovementType::Issue, dec("0"), dec("-20"), dec("150"), true),
            (
                MovementType::Adjustment,
                dec("0"),
                dec("2"),
                dec("148"),
                false
            ),
        ]
    );
    let last = card.entries.last().unwrap();
    assert_eq!(last.movement.document.kind, StockDocKind::Adjustment);
    assert_eq!(last.balance_value, dec("3950000"));
    assert_eq!(card.entries[0].movement.bin.location.code, "K1");

    let page2 = repo
        .stock_card(
            fx.card(StockScope::default()),
            PageRequest {
                page: 2,
                page_size: 2,
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(page2.entries.len(), 2);
    assert_eq!(page2.entries[0].balance_qty, dec("150"));
    assert_eq!(page2.entry_count, 4);

    let k1 = repo
        .stock_card(
            fx.card(StockScope {
                location_id: Some(fx.k1),
                ..Default::default()
            }),
            PAGE,
        )
        .await
        .unwrap()
        .unwrap()
        .totals;
    assert_eq!(
        (k1.opening_qty, k1.in_qty, k1.out_qty, k1.closing_qty),
        (dec("100"), dec("50"), dec("30"), dec("120"))
    );

    let a01 = repo
        .stock_card(
            fx.card(StockScope {
                storage_bin_id: Some(fx.a01),
                ..Default::default()
            }),
            PAGE,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            a01.totals.opening_qty,
            a01.totals.in_qty,
            a01.totals.out_qty,
            a01.totals.closing_qty
        ),
        (dec("0"), dec("150"), dec("30"), dec("120"))
    );
    assert_eq!(a01.entry_count, 5);

    let l1_k2 = repo
        .stock_card(
            fx.card(StockScope {
                location_id: Some(fx.k2),
                lot_id: Some(fx.l1),
                storage_bin_id: None,
            }),
            PAGE,
        )
        .await
        .unwrap()
        .unwrap()
        .totals;
    assert_eq!(
        (l1_k2.in_qty, l1_k2.out_qty, l1_k2.closing_qty),
        (dec("30"), dec("2"), dec("28"))
    );

    let one_day = repo
        .stock_card(
            StockCardQuery {
                from: day(11, 20),
                to: day(11, 20),
                ..fx.card(StockScope::default())
            },
            PAGE,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(one_day.entry_count, 1);
    assert_eq!(one_day.totals.opening_qty, dec("150"));

    assert!(
        repo.stock_card(
            StockCardQuery {
                item_id: Uuid::now_v7(),
                ..fx.card(StockScope::default())
            },
            PAGE
        )
        .await
        .unwrap()
        .is_none()
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn summary_balances_and_movements_follow_the_ledger(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let repo = PgStockQueryRepo::new(fx.pool.clone());
    let summary = |location_id: Option<Uuid>| StockSummaryFilter {
        from: day(11, 1),
        to: day(11, 30),
        location_id,
        item_type: None,
        q: None,
    };

    let all = repo.summary(&summary(None), PAGE).await.unwrap();
    assert_eq!(all.total, 1, "ETH / RO không có tồn đầu lẫn phát sinh");
    let t = all.items[0].totals;
    assert_eq!(all.items[0].item.code, "GLY");
    assert_eq!(
        (t.opening_qty, t.in_qty, t.out_qty, t.closing_qty),
        (dec("100"), dec("50"), dec("2"), dec("148"))
    );
    let k2 = repo
        .summary(&summary(Some(fx.k2)), PAGE)
        .await
        .unwrap()
        .items[0]
        .totals;
    assert_eq!(
        (k2.opening_qty, k2.in_qty, k2.out_qty, k2.closing_qty),
        (dec("0"), dec("30"), dec("2"), dec("28"))
    );
    let none = repo
        .summary(
            &StockSummaryFilter {
                q: Some("%eth".into()),
                ..summary(None)
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(none.total, 0);
    let before = repo
        .summary(
            &StockSummaryFilter {
                from: day(9, 1),
                to: day(9, 30),
                ..summary(None)
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(before.total, 0);

    let vendor_lots = PgVendorLotRepo::new(fx.pool.clone());
    let vl = done(
        vendor_lots
            .create(
                NewVendorLot {
                    expiry: Some(PartialDate::parse("2027-06").unwrap()),
                    ..fx.vendor_lot(fx.gly, Some(fx.v1), "VL-A")
                },
                "test",
            )
            .await
            .unwrap(),
    );
    PgLotRepo::new(fx.pool.clone())
        .set_vendor_lot(fx.l1, Some(vl.id), "test")
        .await
        .unwrap();
    let rows = repo.balances(&fx.balances(), PAGE).await.unwrap();
    let got: Vec<_> = rows
        .items
        .iter()
        .map(|b| {
            (
                b.lot.lot_code.as_str(),
                b.bin.code.as_str(),
                b.qty_base.normalize(),
            )
        })
        .collect();
    assert_eq!(rows.total, 3);
    assert_eq!(got[2], ("LOT2611-0001", "A01", dec("50")));
    assert_eq!(got[0].0, "LOT2610-0001");
    assert_eq!(rows.items[0].lot.expiry.unwrap().to_string(), "2027-06");
    assert_eq!(rows.items[2].value_vnd, dec("1500000.00"));

    let with_zero = BalanceFilter {
        include_zero: true,
        ..fx.balances()
    };
    assert_eq!(repo.balances(&with_zero, PAGE).await.unwrap().total, 4);
    let k2_rows = BalanceFilter {
        location_id: Some(fx.k2),
        ..fx.balances()
    };
    let k2_rows = repo.balances(&k2_rows, PAGE).await.unwrap();
    assert_eq!(k2_rows.total, 1);
    assert_eq!(k2_rows.items[0].qty_base.normalize(), dec("28"));
    let expiring = BalanceFilter {
        expires_before: Some(NaiveDate::from_ymd_opt(2027, 7, 1).unwrap()),
        ..fx.balances()
    };
    assert_eq!(repo.balances(&expiring, PAGE).await.unwrap().total, 2);
    let by_vendor_lot = BalanceFilter {
        q: Some("vl-a".into()),
        ..fx.balances()
    };
    assert_eq!(repo.balances(&by_vendor_lot, PAGE).await.unwrap().total, 2);

    let l1 = MovementFilter {
        lot_id: Some(fx.l1),
        ..Default::default()
    };
    let moves = repo.movements(&l1, PAGE).await.unwrap();
    assert_eq!(moves.total, 8);
    assert_eq!(moves.items[0].movement_type, MovementType::Adjustment);
    let receipt = moves.items.last().unwrap();
    assert_eq!(receipt.document.kind, StockDocKind::GoodsReceipt);
    assert_eq!(receipt.document.number, fx.gr1);
    assert_eq!(receipt.created_by.email, "kho@test.vn");
    let issues = MovementFilter {
        movement_type: Some(MovementType::Issue),
        ..Default::default()
    };
    assert_eq!(repo.movements(&issues, PAGE).await.unwrap().total, 2);
    let one_day = MovementFilter {
        from: Some(day(11, 15)),
        to: Some(day(11, 15)),
        ..Default::default()
    };
    assert_eq!(repo.movements(&one_day, PAGE).await.unwrap().total, 1);
    let k2_moves = MovementFilter {
        location_id: Some(fx.k2),
        ..Default::default()
    };
    assert_eq!(repo.movements(&k2_moves, PAGE).await.unwrap().total, 2);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn lots_show_stock_source_and_guard_vendor_lot_changes(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let lots = PgLotRepo::new(fx.pool.clone());
    let vendor_lots = PgVendorLotRepo::new(fx.pool.clone());

    let list = lots.list(&fx.lots(), PAGE).await.unwrap();
    assert_eq!(list.total, 2);
    assert_eq!(list.items[0].lot_code, "LOT2611-0001", "mới nhận trước");
    let detail = lots.find(fx.l1).await.unwrap().unwrap();
    assert_eq!(detail.lot.qty_base, dec("98"));
    assert_eq!(detail.lot.status, LotStatus::Quarantine);
    let source = detail.lot.source.unwrap();
    assert_eq!(
        (source.kind, source.number),
        (StockDocKind::GoodsReceipt, fx.gr1.clone())
    );
    let bins: Vec<_> = detail
        .balances
        .iter()
        .map(|b| (b.bin.code.as_str(), b.qty_base.normalize(), b.value_vnd))
        .collect();
    assert_eq!(
        bins,
        [
            ("A01", dec("70"), dec("1750000.00")),
            ("B01", dec("28"), dec("700000.00"))
        ]
    );
    assert!(lots.find(Uuid::now_v7()).await.unwrap().is_none());

    let filtered = |f: LotFilter| {
        let lots = lots.clone();
        async move { lots.list(&f, PAGE).await.unwrap().total }
    };
    assert_eq!(
        filtered(LotFilter {
            bin_type: Some(domain::entities::warehouse::BinType::Temporary),
            ..fx.lots()
        })
        .await,
        0,
        "L1 ở TT đã về 0"
    );
    for (location, item, total) in [
        (fx.k1, fx.gly, 2),
        (fx.k2, fx.gly, 1),
        (Uuid::now_v7(), fx.gly, 0),
    ] {
        assert_eq!(
            filtered(LotFilter {
                item_id: Some(item),
                location_id: Some(location),
                ..fx.lots()
            })
            .await,
            total
        );
    }
    assert_eq!(
        filtered(LotFilter {
            q: Some("2610".into()),
            ..fx.lots()
        })
        .await,
        1
    );
    assert_eq!(
        filtered(LotFilter {
            has_stock: Some(false),
            ..fx.lots()
        })
        .await,
        0
    );

    let vl1 = done(
        vendor_lots
            .create(fx.vendor_lot(fx.gly, Some(fx.v1), "A1"), "test")
            .await
            .unwrap(),
    );
    sqlx::query("INSERT INTO vendor_items (vendor_id, item_id) VALUES ($1, $2)")
        .bind(fx.v2)
        .bind(fx.gly)
        .execute(&fx.pool)
        .await
        .unwrap();
    let other_vendor = done(
        vendor_lots
            .create(fx.vendor_lot(fx.gly, Some(fx.v2), "B1"), "test")
            .await
            .unwrap(),
    );
    let other_item = done(
        vendor_lots
            .create(fx.vendor_lot(fx.eth, None, "E1"), "test")
            .await
            .unwrap(),
    );
    let set = |lot: Uuid, vl: Option<Uuid>| {
        let lots = lots.clone();
        async move { lots.set_vendor_lot(lot, vl, "test").await.unwrap() }
    };
    assert_eq!(
        set(fx.l1, Some(other_item.id)).await,
        LotWrite::VendorLotOtherItem
    );
    assert_eq!(
        set(fx.l1, Some(other_vendor.id)).await,
        LotWrite::VendorLotOtherVendor
    );
    assert_eq!(
        set(fx.l1, Some(Uuid::now_v7())).await,
        LotWrite::VendorLotNotFound
    );
    assert_eq!(set(Uuid::now_v7(), None).await, LotWrite::NotFound);
    let LotWrite::Done(attached) = set(fx.l1, Some(vl1.id)).await else {
        panic!("gắn lô NCC")
    };
    assert_eq!(attached.lot.vendor_lot.unwrap().vendor_lot_code, "A1");

    sqlx::query(
        "UPDATE lots SET status = 'RELEASED', released_at = NOW(), released_by = $2 WHERE id = $1",
    )
    .bind(fx.l1)
    .bind(fx.user)
    .execute(&fx.pool)
    .await
    .unwrap();
    let vl1b = done(
        vendor_lots
            .create(fx.vendor_lot(fx.gly, Some(fx.v1), "A2"), "test")
            .await
            .unwrap(),
    );
    assert_eq!(set(fx.l1, Some(vl1b.id)).await, LotWrite::QcDone);
    assert_eq!(set(fx.l1, None).await, LotWrite::QcDone);
    assert!(matches!(set(fx.l1, Some(vl1.id)).await, LotWrite::Done(_)));
    let released = lots.find(fx.l1).await.unwrap().unwrap().lot;
    assert_eq!(released.status, LotStatus::Released);
    assert_eq!(released.released_by.unwrap().id, fx.user);
    sqlx::query(
        "UPDATE lots SET status = 'RELEASED', released_at = NOW(), released_by = $2 WHERE id = $1",
    )
    .bind(fx.l2)
    .bind(fx.user)
    .execute(&fx.pool)
    .await
    .unwrap();
    assert!(matches!(set(fx.l2, Some(vl1b.id)).await, LotWrite::Done(_)));
    assert_eq!(
        filtered(LotFilter {
            vendor_lot_id: Some(vl1.id),
            ..fx.lots()
        })
        .await,
        1
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn coa_name_is_saved_cleared_and_suggested(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let repo = PgVendorLotRepo::new(fx.pool.clone());
    let create = async |vendor, code: &str, coa_name: Option<&str>| {
        let lot = NewVendorLot {
            coa_name: coa_name.map(Into::into),
            ..fx.vendor_lot(fx.gly, vendor, code)
        };
        done(repo.create(lot, "test").await.unwrap())
    };
    let suggest = async |vendor| repo.suggest_coa_name(fx.gly, vendor).await.unwrap();

    assert_eq!(suggest(Some(fx.v1)).await, None);
    sqlx::query(
        "UPDATE vendor_items SET vendor_item_name = 'Tên NCC gọi' \
         WHERE vendor_id = $1 AND item_id = $2",
    )
    .bind(fx.v1)
    .bind(fx.gly)
    .execute(&fx.pool)
    .await
    .unwrap();
    assert_eq!(suggest(Some(fx.v1)).await.as_deref(), Some("Tên NCC gọi"));

    let old = create(Some(fx.v1), "T-1", Some("Glycerine USP")).await;
    assert_eq!(old.coa_name.as_deref(), Some("Glycerine USP"));
    let latest = create(Some(fx.v1), "T-2", Some("Glycerine 99%")).await;
    create(Some(fx.v1), "T-3", None).await;
    assert_eq!(suggest(Some(fx.v1)).await.as_deref(), Some("Glycerine 99%"));
    assert_eq!(suggest(None).await, None);
    create(None, "T-4", Some("Glycerine không rõ NCC")).await;
    assert_eq!(
        suggest(None).await.as_deref(),
        Some("Glycerine không rõ NCC")
    );

    let patch = async |coa_name| {
        let patch = VendorLotPatch {
            coa_name,
            ..Default::default()
        };
        done(repo.update(latest.id, patch, "test").await.unwrap()).coa_name
    };
    assert_eq!(patch(None).await.as_deref(), Some("Glycerine 99%"));
    assert_eq!(
        patch(Some(Some("Glycerine 99,5%".into()))).await.as_deref(),
        Some("Glycerine 99,5%")
    );
    assert_eq!(patch(Some(None)).await, None);
    assert_eq!(suggest(Some(fx.v1)).await.as_deref(), Some("Glycerine USP"));

    let korean = done(
        repo.create(
            NewVendorLot {
                origin: Some("Hàn Quốc".into()),
                ..fx.vendor_lot(fx.gly, Some(fx.v1), "T-5")
            },
            "test",
        )
        .await
        .unwrap(),
    );
    assert_eq!(korean.origin.as_deref(), Some("Hàn Quốc"));
    let origin = async |origin| {
        let patch = VendorLotPatch {
            origin,
            ..Default::default()
        };
        done(repo.update(korean.id, patch, "test").await.unwrap()).origin
    };
    assert_eq!(
        origin(Some(Some("Nhật Bản".into()))).await.as_deref(),
        Some("Nhật Bản")
    );
    assert_eq!(origin(Some(None)).await, None);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn vendor_lots_validate_master_data_dates_and_coa(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let repo = PgVendorLotRepo::new(fx.pool.clone());
    let create = |lot: NewVendorLot| {
        let repo = repo.clone();
        async move { repo.create(lot, "test").await }
    };

    assert_eq!(
        create(fx.vendor_lot(fx.ro, None, "X")).await.unwrap(),
        VendorLotWrite::ItemUntracked
    );
    assert_eq!(
        create(fx.vendor_lot(Uuid::now_v7(), None, "X"))
            .await
            .unwrap(),
        VendorLotWrite::ItemNotFound
    );
    assert_eq!(
        create(fx.vendor_lot(fx.gly, Some(fx.v2), "X"))
            .await
            .unwrap(),
        VendorLotWrite::ItemNotSupplied
    );
    assert_eq!(
        create(fx.vendor_lot(fx.gly, Some(Uuid::now_v7()), "X"))
            .await
            .unwrap(),
        VendorLotWrite::VendorNotFound
    );
    sqlx::query("UPDATE vendors SET is_active = FALSE WHERE id = $1")
        .bind(fx.v2)
        .execute(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        create(fx.vendor_lot(fx.gly, Some(fx.v2), "X"))
            .await
            .unwrap(),
        VendorLotWrite::VendorInactive
    );

    let month = |s: &str| PartialDate::parse(s).unwrap();
    let alcohol = done(
        create(NewVendorLot {
            manufacturer: Some("Nhà máy cồn".into()),
            mfg: Some(month("2019-01")),
            expiry: Some(month("2020-01")),
            ..fx.vendor_lot(fx.eth, None, "C-01")
        })
        .await
        .unwrap(),
    );
    assert!(alcohol.vendor.is_none() && alcohol.is_expired);
    assert_eq!(alcohol.mfg.unwrap().precision(), DatePrecision::Month);
    let dup = create(NewVendorLot {
        mfg: Some(month("2019-01")),
        expiry: Some(month("2020-01")),
        ..fx.vendor_lot(fx.eth, None, "C-01")
    })
    .await
    .unwrap_err();
    assert!(
        matches!(dup, RepoError::UniqueViolation(c) if c == UQ_VENDOR_LOTS_ITEM_VENDOR_CODE_DATES)
    );
    assert!(matches!(
        create(fx.vendor_lot(fx.eth, Some(fx.v1), "C-01"))
            .await
            .unwrap(),
        VendorLotWrite::Done(_)
    ));

    let updated = done(
        repo.update(
            alcohol.id,
            VendorLotPatch {
                vendor_lot_code: Some("C-01B".into()),
                expiry: Some(None),
                mfg: Some(Some(PartialDate::parse("2026-03-15").unwrap())),
                manufacturer: Some(None),
                ..Default::default()
            },
            "test",
        )
        .await
        .unwrap(),
    );
    assert_eq!(updated.vendor_lot_code, "C-01B");
    assert!(updated.expiry.is_none() && !updated.is_expired && updated.manufacturer.is_none());
    assert_eq!(updated.mfg.unwrap().to_string(), "2026-03-15");
    let bad = repo
        .update(
            alcohol.id,
            VendorLotPatch {
                expiry: Some(Some(month("2026-03"))),
                ..Default::default()
            },
            "test",
        )
        .await
        .unwrap_err();
    assert!(matches!(bad, RepoError::CheckViolation(c) if c == CHK_VENDOR_LOTS_EXPIRY_AFTER_MFG));
    assert_eq!(
        repo.update(Uuid::now_v7(), VendorLotPatch::default(), "test")
            .await
            .unwrap(),
        VendorLotWrite::NotFound
    );

    let coa = |name: &str| NewCoaFile {
        file_id: Uuid::now_v7(),
        destination: format!("vendor-lots/{}/coa", alcohol.id),
        file_name: format!("{name}.pdf"),
        original_name: format!("{name}.pdf"),
        mime_type: "application/pdf",
        size: 10,
    };
    let first = coa("coa-1");
    let with_coa = done(
        repo.attach_coa(alcohol.id, first.clone(), fx.user)
            .await
            .unwrap(),
    );
    let file = with_coa.coa.unwrap();
    assert_eq!(
        file.key,
        format!("vendor-lots/{}/coa/coa-1.pdf", alcohol.id)
    );
    assert_eq!(file.uploaded_by.id, fx.user);
    let replaced = done(
        repo.attach_coa(alcohol.id, coa("coa-2"), fx.user)
            .await
            .unwrap(),
    );
    assert_eq!(replaced.coa.unwrap().original_name, "coa-2.pdf");
    let old_deleted: bool =
        sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM files WHERE id = $1")
            .bind(first.file_id)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    assert!(old_deleted);
    let jobs: Vec<String> = sqlx::query_scalar(
        "SELECT payload::TEXT FROM outbox_events WHERE topic = 'storage.delete_private'",
    )
    .fetch_all(&fx.pool)
    .await
    .unwrap();
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].contains("coa-1.pdf"));
    assert!(
        done(repo.remove_coa(alcohol.id, "test").await.unwrap())
            .coa
            .is_none()
    );
    assert_eq!(
        repo.remove_coa(alcohol.id, "test").await.unwrap(),
        VendorLotWrite::NoCoa
    );

    let filter = VendorLotFilter {
        q: None,
        item_id: Some(fx.eth),
        vendor_id: None,
        has_coa: None,
        expired: None,
        sort: vec![SortKey::new(VendorLotSort::VendorLotCode, SortOrder::Asc)],
    };
    let list = repo.list(&filter, PAGE).await.unwrap();
    assert_eq!(list.total, 2);
    assert_eq!(list.items[0].vendor_lot_code, "C-01");
    let no_coa = VendorLotFilter {
        has_coa: Some(true),
        ..filter.clone()
    };
    assert_eq!(repo.list(&no_coa, PAGE).await.unwrap().total, 0);

    let in_use = done(
        create(fx.vendor_lot(fx.gly, Some(fx.v1), "G-1"))
            .await
            .unwrap(),
    );
    PgLotRepo::new(fx.pool.clone())
        .set_vendor_lot(fx.l1, Some(in_use.id), "test")
        .await
        .unwrap();
    assert_eq!(
        repo.delete(in_use.id, "test").await.unwrap(),
        VendorLotWrite::InUse
    );
    assert_eq!(repo.find(in_use.id).await.unwrap().unwrap().lot_count, 1);
    assert_eq!(
        repo.delete(alcohol.id, "test").await.unwrap(),
        VendorLotWrite::Done(())
    );
    assert!(repo.find(alcohol.id).await.unwrap().is_none());
    assert_eq!(
        repo.delete(alcohol.id, "test").await.unwrap(),
        VendorLotWrite::NotFound
    );
}
