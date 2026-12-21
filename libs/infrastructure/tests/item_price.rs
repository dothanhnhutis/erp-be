use domain::{
    entities::{
        goods_receipt::{GoodsReceiptDetail, GrSourceType},
        item_price::ItemPrice,
    },
    pagination::PageRequest,
    repositories::{
        goods_receipt::{GoodsReceiptRepo, GrWrite, NewGoodsReceipt, PoPrefill},
        item_price::{ItemPriceFilter, ItemPriceRepo, PriceHistoryFilter},
    },
};
use infrastructure::{
    repositories::{purchasing::item_price::PgItemPriceRepo, stock::receipt::PgGoodsReceiptRepo},
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

const PAGE: PageRequest = PageRequest {
    page: 1,
    page_size: 100,
};

async fn id(pool: &PgPool, sql: &str) -> Uuid {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(pool)
        .await
        .unwrap()
}

struct Fx {
    pool: PgPool,
    repo: PgItemPriceRepo,
    receipts: PgGoodsReceiptRepo,
    user: Uuid,
    g: Uuid,
    kg: Uuid,
    pcs: Uuid,
    hl: Uuid,
    chai: Uuid,
    v1: Uuid,
    v2: Uuid,
    k1: Uuid,
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let user = id(
            &pool,
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('mua@test.vn', 'mua', 'ACTIVE', 'x') RETURNING id",
        )
        .await;
        let g = id(&pool, "SELECT id FROM uoms WHERE code = 'G'").await;
        let kg = id(&pool, "SELECT id FROM uoms WHERE code = 'KG'").await;
        let pcs = id(&pool, "SELECT id FROM uoms WHERE code = 'PCS'").await;
        let item = |code: &'static str, item_type: &'static str, base: Uuid| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, \
                     requires_qc) VALUES ($1, $1, $2, $3, true, false) RETURNING id",
                )
                .bind(code)
                .bind(item_type)
                .bind(base)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let hl = item("HL", "RAW_MATERIAL", g).await;
        let chai = item("CHAI", "PACKAGING", pcs).await;
        item("NOPRICE", "RAW_MATERIAL", kg).await;
        let v1 = id(
            &pool,
            "INSERT INTO vendors (code, name) VALUES ('V1', 'NCC 1') RETURNING id",
        )
        .await;
        let v2 = id(
            &pool,
            "INSERT INTO vendors (code, name) VALUES ('V2', 'NCC 2') RETURNING id",
        )
        .await;
        for (vendor, item) in [(v1, hl), (v1, chai), (v2, hl)] {
            sqlx::query("INSERT INTO vendor_items (vendor_id, item_id) VALUES ($1, $2)")
                .bind(vendor)
                .bind(item)
                .execute(&pool)
                .await
                .unwrap();
        }
        let k1 = id(
            &pool,
            "INSERT INTO locations (code, name) VALUES ('K1', 'K1') RETURNING id",
        )
        .await;
        for (zone, zone_type, bin) in [("NL", "RAW_MATERIAL", "TT"), ("BB", "PACKAGING", "BTT")] {
            let z: Uuid = sqlx::query_scalar(
                "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
                 VALUES ($1, $2, $2, $3) RETURNING id",
            )
            .bind(k1)
            .bind(zone)
            .bind(zone_type)
            .fetch_one(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
                 VALUES ($1, $2, $2, 'TEMPORARY')",
            )
            .bind(z)
            .bind(bin)
            .execute(&pool)
            .await
            .unwrap();
        }
        Self {
            repo: PgItemPriceRepo::new(pool.clone()),
            receipts: PgGoodsReceiptRepo::new(pool.clone(), 0),
            pool,
            user,
            g,
            kg,
            pcs,
            hl,
            chai,
            v1,
            v2,
            k1,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn po(
        &self,
        vendor: Uuid,
        currency: &str,
        rate: &str,
        item: Uuid,
        uom: Uuid,
        factor: &str,
        qty: &str,
        price: &str,
        vat: &str,
    ) -> Uuid {
        let po: Uuid = sqlx::query_scalar(
            "INSERT INTO purchase_orders (po_number, vendor_id, status, order_date, currency, \
             exchange_rate, created_by, confirmed_by, confirmed_at) \
             VALUES ('PO-' || left(gen_random_uuid()::TEXT, 8), $1, 'CONFIRMED', CURRENT_DATE, \
                     $2, $3::NUMERIC, $4, $4, now()) RETURNING id",
        )
        .bind(vendor)
        .bind(currency)
        .bind(rate)
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO purchase_order_lines (po_id, line_no, item_id, uom_id, uom_code, \
             uom_name, conversion_factor, ordered_qty, unit_price, vat_rate_pct) \
             SELECT $1, 1, $2, u.id, u.code, u.name, $4::NUMERIC, $5::NUMERIC, $6::NUMERIC, \
                    $7::NUMERIC FROM uoms u WHERE u.id = $3",
        )
        .bind(po)
        .bind(item)
        .bind(uom)
        .bind(factor)
        .bind(qty)
        .bind(price)
        .bind(vat)
        .execute(&self.pool)
        .await
        .unwrap();
        po
    }

    async fn receive(&self, vendor: Uuid, po: Uuid) -> GoodsReceiptDetail {
        let actor = self.user.to_string();
        let draft = match self
            .receipts
            .create(
                NewGoodsReceipt {
                    source_type: GrSourceType::PurchaseOrder,
                    vendor_id: Some(vendor),
                    seller_name: None,
                    invoice_no: None,
                    invoice_date: None,
                    delivery_note_no: None,
                    received_at: None,
                    currency: None,
                    exchange_rate: None,
                    extra_cost: Decimal::ZERO,
                    extra_cost_notes: None,
                    notes: None,
                    received_by: self.user,
                    prefill: Some(PoPrefill {
                        po_ids: vec![po],
                        location_id: self.k1,
                        receiving_bin_ids: Vec::new(),
                    }),
                    lines: Vec::new(),
                },
                &actor,
            )
            .await
            .unwrap()
        {
            GrWrite::Done(d) => d,
            other => panic!("tạo phiếu nhập: {other:?}"),
        };
        match self
            .receipts
            .post(draft.receipt.id, self.user, &actor)
            .await
            .unwrap()
        {
            GrWrite::Done(d) => d,
            other => panic!("ghi sổ phiếu nhập: {other:?}"),
        }
    }

    async fn seed_purchases(&self) {
        let po1 = self
            .po(self.v1, "VND", "1", self.hl, self.g, "1", "2000", "60", "8")
            .await;
        self.receive(self.v1, po1).await;
        let po2 = self
            .po(
                self.v2, "USD", "25000", self.hl, self.kg, "1000", "3", "2", "10",
            )
            .await;
        self.receive(self.v2, po2).await;
        let po3 = self
            .po(
                self.v1, "VND", "1", self.chai, self.pcs, "1", "100", "1500", "10",
            )
            .await;
        self.receive(self.v1, po3).await;
    }

    async fn list(&self, filter: ItemPriceFilter) -> Vec<ItemPrice> {
        self.repo.list(&filter, PAGE).await.unwrap().items
    }

    fn find(rows: &[ItemPrice], item: Uuid) -> &ItemPrice {
        rows.iter().find(|r| r.item.id == item).unwrap()
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn prices_are_shown_per_kg_and_per_piece(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.seed_purchases().await;
    let rows = fx.list(ItemPriceFilter::default()).await;
    assert_eq!(rows.len(), 3);

    let hl = Fx::find(&rows, fx.hl);
    assert_eq!(hl.unit.code, "KG");
    assert_eq!(hl.unit.base_per_unit.normalize(), dec("1000"));
    let last = hl.last.as_ref().unwrap();
    assert_eq!(last.vendor.as_ref().unwrap().id, fx.v2);
    assert_eq!(hl.unit.price(last.price_base).normalize(), dec("2"));
    assert_eq!(
        hl.unit.price(last.price_base_vnd()).normalize(),
        dec("50000")
    );
    assert_eq!(last.vat_rate_pct.normalize(), dec("10"));

    let stats = hl.stats.as_ref().unwrap();
    assert_eq!(stats.count, 2);
    assert_eq!(hl.unit.qty(stats.qty_base).normalize(), dec("5"));
    assert_eq!(hl.unit.price(stats.vnd.min).normalize(), dec("50000"));
    assert_eq!(hl.unit.price(stats.vnd.max).normalize(), dec("60000"));
    assert_eq!(
        hl.unit.price(stats.vnd.avg).round_dp(4).normalize(),
        dec("54000")
    );
    assert_eq!(
        hl.unit.price(stats.vnd_with_vat.min).normalize(),
        dec("55000")
    );
    assert_eq!(
        hl.unit.price(stats.vnd_with_vat.max).normalize(),
        dec("64800")
    );
    assert_eq!(
        hl.unit
            .price(stats.vnd_with_vat.avg)
            .round_dp(4)
            .normalize(),
        dec("58920")
    );

    assert_eq!(hl.stock.qty_base.normalize(), dec("5000"));
    assert_eq!(hl.stock.value_vnd.round_dp(4).normalize(), dec("270000"));
    assert_eq!(
        hl.stock.value_vnd_with_vat.round_dp(4).normalize(),
        dec("294600")
    );
    let (cost, cost_vat) = hl.stock.avg_cost_base().unwrap();
    assert_eq!(hl.unit.price(cost).round_dp(4).normalize(), dec("54000"));
    assert_eq!(
        hl.unit.price(cost_vat).round_dp(4).normalize(),
        dec("58920")
    );

    let chai = Fx::find(&rows, fx.chai);
    assert_eq!(chai.unit.code, "PCS");
    let last = chai.last.as_ref().unwrap();
    assert_eq!(
        chai.unit.price(last.price_base_vnd()).normalize(),
        dec("1500")
    );
    assert_eq!(chai.unit.qty(chai.stock.qty_base).normalize(), dec("100"));

    let none = rows.iter().find(|r| r.item.code == "NOPRICE").unwrap();
    assert_eq!(none.unit.code, "KG");
    assert!(none.last.is_none());
    assert!(none.stats.is_none());
    assert!(none.stock.avg_cost_base().is_none());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn list_filters_by_vendor_type_and_text(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.seed_purchases().await;

    let priced = fx
        .list(ItemPriceFilter {
            priced_only: true,
            ..Default::default()
        })
        .await;
    assert_eq!(priced.len(), 2);

    let v1 = fx
        .list(ItemPriceFilter {
            vendor_id: Some(fx.v1),
            ..Default::default()
        })
        .await;
    assert_eq!(v1.len(), 2);
    let hl = Fx::find(&v1, fx.hl);
    assert_eq!(hl.stats.as_ref().unwrap().count, 1);
    assert_eq!(hl.last.as_ref().unwrap().vendor.as_ref().unwrap().id, fx.v1);
    assert_eq!(
        hl.unit
            .price(hl.last.as_ref().unwrap().price_base_vnd())
            .normalize(),
        dec("60000")
    );

    let packaging = fx
        .list(ItemPriceFilter {
            item_type: Some(domain::entities::item::ItemType::Packaging),
            ..Default::default()
        })
        .await;
    assert_eq!(packaging.len(), 1);
    assert_eq!(packaging[0].item.id, fx.chai);

    let text = fx
        .list(ItemPriceFilter {
            q: Some("cha".into()),
            ..Default::default()
        })
        .await;
    assert_eq!(text.len(), 1);

    let tomorrow = chrono::Utc::now().date_naive() + chrono::Days::new(1);
    let future = fx
        .list(ItemPriceFilter {
            date_from: Some(tomorrow),
            priced_only: true,
            ..Default::default()
        })
        .await;
    assert!(future.is_empty());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn history_lists_each_receipt_with_lot_cost(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.seed_purchases().await;

    let history = fx
        .repo
        .history(fx.hl, &PriceHistoryFilter::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(history.unit.code, "KG");
    assert_eq!(history.entries.len(), 2);
    assert_eq!(history.entries[0].vendor.as_ref().unwrap().id, fx.v2);
    let lot = history.entries[1].lot.as_ref().unwrap();
    assert_eq!(
        history.unit.price(lot.unit_cost_vnd).normalize(),
        dec("60000")
    );
    assert!(history.entries[1].purchase_order.is_some());

    let only_v1 = fx
        .repo
        .history(
            fx.hl,
            &PriceHistoryFilter {
                vendor_id: Some(fx.v1),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(only_v1.entries.len(), 1);

    assert!(
        fx.repo
            .history(Uuid::nil(), &PriceHistoryFilter::default())
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn last_order_price_skips_draft_and_cancelled(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.seed_purchases().await;

    let last = fx
        .repo
        .last_order_price(fx.hl, fx.v1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(last.uom_code, "G");
    assert_eq!(last.unit_price.normalize(), dec("60"));
    assert_eq!(last.vat_rate_pct.normalize(), dec("8"));

    let draft = fx
        .po(fx.v1, "VND", "1", fx.hl, fx.g, "1", "10", "99", "8")
        .await;
    sqlx::query("UPDATE purchase_orders SET status = 'DRAFT', confirmed_by = NULL, confirmed_at = NULL WHERE id = $1")
        .bind(draft)
        .execute(&fx.pool)
        .await
        .unwrap();
    let last = fx
        .repo
        .last_order_price(fx.hl, fx.v1)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(last.po_id, draft);
    assert_eq!(last.unit_price.normalize(), dec("60"));

    assert!(
        fx.repo
            .last_order_price(fx.chai, fx.v2)
            .await
            .unwrap()
            .is_none()
    );
}
