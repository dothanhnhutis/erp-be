use std::{collections::HashMap, str::FromStr};

use domain::{
    entities::{
        item::{ItemRecord, ItemType},
        purchase_order::{Currency, PoStatus, PurchaseOrderDetail},
        vendor::VendorRecord,
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::{
        RepoError,
        item::{ItemCreate, ItemDeletion, ItemPatch, ItemRepo, NewItem},
        purchasing::{
            CHK_PURCHASE_ORDERS_VND_RATE, LineRejection, NewPoLine, NewPurchaseOrder, NewVendor,
            PoLinePatch, PoWrite, PurchaseOrderFilter, PurchaseOrderPatch, PurchaseOrderRepo,
            PurchaseOrderSort, UQ_VENDOR_ITEMS_VENDOR_ITEM_CODE, UQ_VENDORS_CODE, VendorDeletion,
            VendorFilter, VendorItemFilter, VendorItemNames, VendorItemWrite, VendorPatch,
            VendorRepo, VendorSort,
        },
    },
};
use infrastructure::{
    persistence::error::map_sqlx_error,
    repositories::{
        catalog::item::PgItemRepo,
        purchasing::{purchase_order::PgPurchaseOrderRepo, vendor::PgVendorRepo},
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

async fn recall_jobs(pool: &PgPool, entity_id: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT payload->>'entity_type' FROM outbox_events \
         WHERE topic = 'notification.recall' AND payload->>'entity_id' = $1::TEXT",
    )
    .bind(entity_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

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

const ALL: PageRequest = PageRequest {
    page: 1,
    page_size: 100,
};

fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn done<T: std::fmt::Debug>(w: PoWrite<T>) -> T {
    match w {
        PoWrite::Done(v) => v,
        other => panic!("cần Done, nhận {other:?}"),
    }
}

struct Fx {
    pool: PgPool,
    vendors: PgVendorRepo,
    orders: PgPurchaseOrderRepo,
    items: PgItemRepo,
    uoms: HashMap<String, Uuid>,
    user: Uuid,
    approver: Uuid,
    v1: VendorRecord,
    v2: VendorRecord,
    gly: ItemRecord,
    eth: ItemRecord,
    chai: ItemRecord,
    heavy: ItemRecord,
    off: ItemRecord,
    unlisted: ItemRecord,
}

async fn user(pool: &PgPool, email: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO users (email, username, status, password_hash) \
         VALUES ($1, $1, 'ACTIVE', 'x') RETURNING id",
    )
    .bind(email)
    .fetch_one(pool)
    .await
    .unwrap()
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        sqlx::query("INSERT INTO uoms (code, name, dimension) VALUES ('THUNG', 'Thùng', 'PACK'), ('HOP', 'Hộp', 'PACK')")
            .execute(&pool)
            .await
            .unwrap();
        let uoms: HashMap<String, Uuid> =
            sqlx::query_as::<_, (String, Uuid)>("SELECT code, id FROM uoms")
                .fetch_all(&pool)
                .await
                .unwrap()
                .into_iter()
                .collect();
        let items = PgItemRepo::new(pool.clone());
        let item = async |code: &str, base: &str| -> ItemRecord {
            match items
                .create(
                    NewItem {
                        code: code.into(),
                        name: format!("Hàng {code}"),
                        alias: None,
                        item_type: ItemType::RawMaterial,
                        base_uom_id: uoms[base],
                        is_lot_managed: true,
                        requires_qc: true,
                        is_stock_tracked: true,
                        stock_levels: Default::default(),
                    },
                    "TEST",
                )
                .await
                .unwrap()
            {
                ItemCreate::Done(r) => *r,
                other => panic!("{other:?}"),
            }
        };
        let gly = item("GLY", "KG").await;
        let eth = item("ETH", "KG").await;
        let chai = item("CHAI", "PCS").await;
        let heavy = item("HEAVY", "T").await;
        let off = item("OFF", "KG").await;
        let unlisted = item("UNLISTED", "KG").await;
        for (it, uom, factor) in [(&eth, "L", "0.79"), (&chai, "THUNG", "200")] {
            items
                .put_conversion(it.id, uoms[uom], dec(factor), "TEST")
                .await
                .unwrap();
        }

        let vendors = PgVendorRepo::new(pool.clone());
        let vendor = async |code: &str| {
            vendors
                .create(
                    NewVendor {
                        code: code.into(),
                        name: format!("Nhà cung cấp {code}"),
                        ..Default::default()
                    },
                    "TEST",
                )
                .await
                .unwrap()
        };
        let v1 = vendor("V1").await;
        let v2 = vendor("V2").await;
        for it in [&gly, &eth, &chai, &heavy, &off] {
            vendors
                .put_item(v1.id, it.id, &VendorItemNames::default(), "TEST")
                .await
                .unwrap();
        }
        items
            .update(
                off.id,
                ItemPatch {
                    is_active: Some(false),
                    ..Default::default()
                },
                "TEST",
            )
            .await
            .unwrap();

        Fx {
            user: user(&pool, "buyer@erp.test").await,
            approver: user(&pool, "approver@erp.test").await,
            orders: PgPurchaseOrderRepo::new(pool.clone()),
            pool,
            vendors,
            items,
            uoms,
            v1,
            v2,
            gly,
            eth,
            chai,
            heavy,
            off,
            unlisted,
        }
    }

    fn actor(&self) -> String {
        self.user.to_string()
    }

    fn line(&self, item: &ItemRecord, uom: &str, qty: &str, price: &str, vat: &str) -> NewPoLine {
        NewPoLine {
            item_id: item.id,
            uom_id: self.uoms[uom],
            ordered_qty: dec(qty),
            unit_price: dec(price),
            vat_rate_pct: dec(vat),
            notes: None,
        }
    }

    fn order(&self, vendor: &VendorRecord, lines: Vec<NewPoLine>) -> NewPurchaseOrder {
        NewPurchaseOrder {
            vendor_id: vendor.id,
            order_date: None,
            expected_delivery_date: None,
            currency: Currency::Vnd,
            exchange_rate: Decimal::ONE,
            shipping_fee: Decimal::ZERO,
            discount_amount: Decimal::ZERO,
            notes: None,
            created_by: self.user,
            lines,
        }
    }

    async fn create(&self, order: NewPurchaseOrder) -> PurchaseOrderDetail {
        done(self.orders.create(order, &self.actor()).await.unwrap())
    }

    async fn draft(&self) -> PurchaseOrderDetail {
        self.create(self.order(
            &self.v1,
            vec![self.line(&self.gly, "KG", "10", "1000", "10")],
        ))
        .await
    }

    async fn period(&self) -> String {
        sqlx::query_scalar("SELECT to_char(now() AT TIME ZONE 'Asia/Ho_Chi_Minh', 'YYMM')")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn counter(&self) -> Option<i32> {
        sqlx::query_scalar("SELECT last_seq FROM document_number_counters WHERE doc_type = 'PO'")
            .fetch_optional(&self.pool)
            .await
            .unwrap()
    }
}

async fn sql_err(pool: &PgPool, sql: &'static str, id: Uuid) -> RepoError {
    map_sqlx_error(sqlx::query(sql).bind(id).execute(pool).await.unwrap_err())
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn vendors_items_and_delete_rules(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;

    let err = fx
        .vendors
        .create(
            NewVendor {
                code: "V1".into(),
                name: "Trùng".into(),
                ..Default::default()
            },
            "TEST",
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::UniqueViolation(c) if c == UQ_VENDORS_CODE),
        "{err:?}"
    );
    let updated = fx
        .vendors
        .update(
            fx.v2.id,
            VendorPatch {
                email: Some(Some("mua@v2.example".into())),
                tax_code: Some(Some("0312345678".into())),
                ..Default::default()
            },
            "TEST",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.email.as_deref(), Some("mua@v2.example"));
    let cleared = fx
        .vendors
        .update(
            fx.v2.id,
            VendorPatch {
                email: Some(None),
                ..Default::default()
            },
            "TEST",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cleared.email, None);
    assert_eq!(cleared.tax_code.as_deref(), Some("0312345678"));

    let filter = |q: Option<&str>, item_id: Option<Uuid>| VendorFilter {
        q: q.map(Into::into),
        is_active: None,
        item_id,
        sort: vec![SortKey::new(VendorSort::Code, SortOrder::Asc)],
    };
    let by_tax = fx
        .vendors
        .list(&filter(Some("0312"), None), ALL)
        .await
        .unwrap();
    assert_eq!(
        by_tax
            .items
            .iter()
            .map(|v| v.code.as_str())
            .collect::<Vec<_>>(),
        ["V2"]
    );
    let by_item = fx
        .vendors
        .list(&filter(None, Some(fx.gly.id)), ALL)
        .await
        .unwrap();
    assert_eq!(
        by_item
            .items
            .iter()
            .map(|v| v.code.as_str())
            .collect::<Vec<_>>(),
        ["V1"]
    );

    assert!(matches!(
        fx.vendors
            .put_item(fx.v2.id, fx.gly.id, &VendorItemNames::default(), "TEST")
            .await
            .unwrap(),
        VendorItemWrite::Done { created: true, .. }
    ));
    assert!(matches!(
        fx.vendors
            .put_item(fx.v2.id, fx.gly.id, &VendorItemNames::default(), "TEST")
            .await
            .unwrap(),
        VendorItemWrite::Done { created: false, .. }
    ));
    assert_eq!(
        fx.vendors
            .put_item(fx.v2.id, fx.off.id, &VendorItemNames::default(), "TEST")
            .await
            .unwrap(),
        VendorItemWrite::ItemInactive
    );
    assert!(matches!(
        fx.vendors
            .put_item(fx.v1.id, fx.off.id, &VendorItemNames::default(), "TEST")
            .await
            .unwrap(),
        VendorItemWrite::Done { created: false, .. }
    ));
    assert_eq!(
        fx.vendors
            .put_item(
                Uuid::now_v7(),
                fx.gly.id,
                &VendorItemNames::default(),
                "TEST"
            )
            .await
            .unwrap(),
        VendorItemWrite::VendorNotFound
    );
    assert_eq!(
        fx.vendors
            .put_item(
                fx.v2.id,
                Uuid::now_v7(),
                &VendorItemNames::default(),
                "TEST"
            )
            .await
            .unwrap(),
        VendorItemWrite::ItemNotFound
    );
    let ItemCreate::Done(ro) = fx
        .items
        .create(
            NewItem {
                code: "RO".into(),
                name: "Nước RO".into(),
                alias: None,
                item_type: ItemType::RawMaterial,
                base_uom_id: fx.uoms["KG"],
                is_lot_managed: false,
                requires_qc: false,
                is_stock_tracked: false,
                stock_levels: Default::default(),
            },
            "TEST",
        )
        .await
        .unwrap()
    else {
        panic!("tạo được hàng không quản lý tồn kho");
    };
    assert_eq!(
        fx.vendors
            .put_item(fx.v1.id, ro.id, &VendorItemNames::default(), "TEST")
            .await
            .unwrap(),
        VendorItemWrite::ItemNotStockTracked
    );
    let ro_listed: i64 = sqlx::query_scalar("SELECT count(*) FROM vendor_items WHERE item_id = $1")
        .bind(ro.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(ro_listed, 0);
    let listed = fx
        .vendors
        .list_items(fx.v1.id, &VendorItemFilter::default(), ALL)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        listed
            .items
            .iter()
            .map(|r| r.item.code.as_str())
            .collect::<Vec<_>>(),
        ["CHAI", "ETH", "GLY", "HEAVY", "OFF"]
    );
    assert_eq!(listed.items[0].item.base_uom_code, "PCS");
    let active_only = fx
        .vendors
        .list_items(
            fx.v1.id,
            &VendorItemFilter {
                q: None,
                is_active: Some(false),
            },
            ALL,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(active_only.total, 1);
    assert!(
        fx.vendors
            .list_items(Uuid::now_v7(), &VendorItemFilter::default(), ALL)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        fx.vendors
            .delete_item(fx.v2.id, fx.gly.id, "TEST")
            .await
            .unwrap()
    );
    assert!(
        !fx.vendors
            .delete_item(fx.v2.id, fx.gly.id, "TEST")
            .await
            .unwrap()
    );

    fx.vendors
        .put_item(fx.v2.id, fx.chai.id, &VendorItemNames::default(), "TEST")
        .await
        .unwrap();
    assert_eq!(
        fx.vendors.delete(fx.v2.id, "TEST").await.unwrap(),
        VendorDeletion::Deleted
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM vendor_items WHERE vendor_id = $1")
        .bind(fx.v2.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
    fx.draft().await;
    assert_eq!(
        fx.vendors.delete(fx.v1.id, "TEST").await.unwrap(),
        VendorDeletion::InUse(1)
    );
    assert_eq!(
        fx.vendors.delete(Uuid::now_v7(), "TEST").await.unwrap(),
        VendorDeletion::NotFound
    );

    assert_eq!(
        fx.items.delete(fx.eth.id, "TEST").await.unwrap(),
        ItemDeletion::Deleted
    );
    assert_eq!(
        fx.items.delete(fx.gly.id, "TEST").await.unwrap(),
        ItemDeletion::Referenced
    );
    let gly_listed: i64 =
        sqlx::query_scalar("SELECT count(*) FROM vendor_items WHERE item_id = $1")
            .bind(fx.gly.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(gly_listed, 1, "rollback cả việc xoá danh sách NCC");
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn vendor_item_code_and_name(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;
    let names = |code: &str, name: &str| VendorItemNames {
        vendor_item_code: Some(code.into()),
        vendor_item_name: Some(name.into()),
    };
    let record = |w: VendorItemWrite| match w {
        VendorItemWrite::Done { record, created } => (record, created),
        other => panic!("{other:?}"),
    };

    let (gly, created) = record(
        fx.vendors
            .put_item(
                fx.v1.id,
                fx.gly.id,
                &names("SUP-001", "Glycerin USP"),
                "TEST",
            )
            .await
            .unwrap(),
    );
    assert!(!created);
    assert_eq!(gly.vendor_item_code.as_deref(), Some("SUP-001"));
    assert_eq!(gly.vendor_item_name.as_deref(), Some("Glycerin USP"));

    let err = fx
        .vendors
        .put_item(fx.v1.id, fx.eth.id, &names("SUP-001", "Ethanol"), "TEST")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::UniqueViolation(c) if c == UQ_VENDOR_ITEMS_VENDOR_ITEM_CODE),
        "{err:?}"
    );
    let (other, created) = record(
        fx.vendors
            .put_item(fx.v2.id, fx.gly.id, &names("SUP-001", "Glycerin"), "TEST")
            .await
            .unwrap(),
    );
    assert!(created);
    assert_eq!(other.vendor_item_code.as_deref(), Some("SUP-001"));

    let by_code = fx
        .vendors
        .list_items(
            fx.v1.id,
            &VendorItemFilter {
                q: Some("sup-001".into()),
                is_active: None,
            },
            ALL,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(by_code.total, 1);
    assert_eq!(by_code.items[0].item.id, fx.gly.id);
    assert_eq!(
        by_code.items[0].vendor_item_name.as_deref(),
        Some("Glycerin USP")
    );

    let line = fx.draft().await.lines.remove(0);
    assert_eq!(line.vendor_item_code.as_deref(), Some("SUP-001"));
    assert_eq!(line.vendor_item_name.as_deref(), Some("Glycerin USP"));

    let (cleared, _) = record(
        fx.vendors
            .put_item(fx.v1.id, fx.gly.id, &VendorItemNames::default(), "TEST")
            .await
            .unwrap(),
    );
    assert_eq!(
        (cleared.vendor_item_code, cleared.vendor_item_name),
        (None, None)
    );
    record(
        fx.vendors
            .put_item(fx.v1.id, fx.eth.id, &names("SUP-001", "Ethanol"), "TEST")
            .await
            .unwrap(),
    );

    let err = sqlx::query("UPDATE vendor_items SET vendor_item_name = '  ' WHERE vendor_id = $1")
        .bind(fx.v1.id)
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("chk_vendor_items_vendor_item_name"),
        "{err}"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn documents_show_the_item_alias_when_there_is_one(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;
    let po = fx.draft().await;
    assert_eq!(po.lines[0].item.name, "Hàng GLY");
    for (alias, shown) in [
        (Some("Glycerol"), "Glycerol"),
        (Some("   "), "Hàng GLY"),
        (None, "Hàng GLY"),
    ] {
        sqlx::query("UPDATE items SET alias = $2 WHERE id = $1")
            .bind(fx.gly.id)
            .bind(alias)
            .execute(&pool)
            .await
            .unwrap();
        let line = fx.orders.find(po.order.id).await.unwrap().unwrap().lines[0].clone();
        assert_eq!(line.item.name, shown, "{alias:?}");
        assert_eq!(line.item.code, "GLY");
        let kept = fx.items.find(fx.gly.id).await.unwrap().unwrap();
        assert_eq!(kept.item.name, "Hàng GLY", "danh mục giữ tên gốc");
    }

    sqlx::query("UPDATE items SET alias = 'Glycerol' WHERE id = $1")
        .bind(fx.gly.id)
        .execute(&pool)
        .await
        .unwrap();
    for q in ["glycerol", "hàng gly"] {
        let found = fx
            .vendors
            .list_items(
                fx.v1.id,
                &VendorItemFilter {
                    q: Some(q.into()),
                    is_active: None,
                },
                ALL,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.total, 1, "{q}");
        assert_eq!(found.items[0].item.name, "Glycerol");
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn po_numbers_are_monthly_sequences_without_gaps_from_errors(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;
    let period = fx.period().await;

    let first = fx.draft().await;
    assert_eq!(first.order.po_number, format!("PO{period}-0001"));
    assert_eq!(first.order.status, PoStatus::Draft);
    assert_eq!(first.order.created_by.id, fx.user);
    assert_eq!(first.order.created_by.email, "buyer@erp.test");
    let today: chrono::NaiveDate =
        sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(first.order.order_date, today);

    let bad = fx.order(&fx.v1, vec![fx.line(&fx.unlisted, "KG", "1", "1", "0")]);
    assert_eq!(
        fx.orders.create(bad, &fx.actor()).await.unwrap(),
        PoWrite::LinesRejected(vec![(1, LineRejection::ItemNotSupplied)])
    );
    let mut ghost = fx.order(&fx.v1, vec![]);
    ghost.vendor_id = Uuid::now_v7();
    assert_eq!(
        fx.orders.create(ghost, &fx.actor()).await.unwrap(),
        PoWrite::VendorNotFound
    );
    fx.vendors
        .update(
            fx.v2.id,
            VendorPatch {
                is_active: Some(false),
                ..Default::default()
            },
            "TEST",
        )
        .await
        .unwrap();
    assert_eq!(
        fx.orders
            .create(fx.order(&fx.v2, vec![]), &fx.actor())
            .await
            .unwrap(),
        PoWrite::VendorInactive
    );
    assert_eq!(fx.counter().await, Some(1));

    let second = fx.create(fx.order(&fx.v1, vec![])).await;
    assert_eq!(second.order.po_number, format!("PO{period}-0002"));
    assert!(second.lines.is_empty());

    let counter_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE table_name = 'document_number_counters'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counter_audits, 0);
    let created_by: String = sqlx::query_scalar(
        "SELECT changed_by FROM audit_logs \
         WHERE table_name = 'purchase_orders' AND action = 'INSERT' AND record_id = $1",
    )
    .bind(first.order.id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(created_by, fx.actor());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn lines_snapshot_unit_and_factor_and_reject_bad_units(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;

    let bad = fx.order(
        &fx.v1,
        vec![
            fx.line(&fx.gly, "KG", "1", "1", "0"),
            fx.line(&fx.unlisted, "KG", "1", "1", "0"),
            fx.line(&fx.off, "KG", "1", "1", "0"),
            fx.line(&fx.gly, "MM", "1", "1", "0"),
            fx.line(&fx.gly, "HOP", "1", "1", "0"),
            fx.line(&fx.heavy, "MG", "1", "1", "0"),
            NewPoLine {
                item_id: Uuid::now_v7(),
                ..fx.line(&fx.gly, "KG", "1", "1", "0")
            },
        ],
    );
    assert_eq!(
        fx.orders.create(bad, &fx.actor()).await.unwrap(),
        PoWrite::LinesRejected(vec![
            (2, LineRejection::ItemNotSupplied),
            (3, LineRejection::ItemInactive),
            (4, LineRejection::UomNotUsable),
            (5, LineRejection::UomNotUsable),
            (6, LineRejection::FactorTooPrecise),
            (7, LineRejection::ItemNotFound),
        ])
    );

    let po = fx
        .create(fx.order(
            &fx.v1,
            vec![
                fx.line(&fx.gly, "G", "2500", "120", "0"),
                fx.line(&fx.eth, "L", "20", "32000", "10"),
                fx.line(&fx.chai, "THUNG", "5", "600000", "10"),
                fx.line(&fx.heavy, "KG", "1500", "20000", "8"),
            ],
        ))
        .await;
    let by_no: Vec<(i32, String, String, String)> = po
        .lines
        .iter()
        .map(|l| {
            (
                l.line_no,
                l.uom_code.clone(),
                l.conversion_factor.normalize().to_string(),
                l.ordered_qty_base.normalize().to_string(),
            )
        })
        .collect();
    assert_eq!(
        by_no,
        [
            (1, "G".into(), "0.001".into(), "2.5".into()),
            (2, "L".into(), "0.79".into(), "15.8".into()),
            (3, "THUNG".into(), "200".into(), "1000".into()),
            (4, "KG".into(), "0.001".into(), "1.5".into()),
        ]
    );
    assert_eq!(po.lines[0].item.base_uom_code, "KG");
    assert_eq!(
        po.lines[0].unit_price_base.normalize().to_string(),
        "120000"
    );

    fx.items
        .put_conversion(fx.chai.id, fx.uoms["THUNG"], dec("100"), "TEST")
        .await
        .unwrap();
    sqlx::query("UPDATE uoms SET name = 'Thùng carton', code = 'CARTON' WHERE code = 'THUNG'")
        .execute(&pool)
        .await
        .unwrap();
    let again = fx.orders.find(po.order.id).await.unwrap().unwrap();
    assert_eq!(
        again.lines[2].conversion_factor.normalize().to_string(),
        "200"
    );
    assert_eq!(again.lines[2].uom_code, "THUNG");
    assert_eq!(again.lines[2].uom_name, "Thùng");

    let changed = done(
        fx.orders
            .update_line(
                po.order.id,
                po.lines[0].id,
                PoLinePatch {
                    uom_id: Some(fx.uoms["KG"]),
                    ordered_qty: Some(dec("3")),
                    ..Default::default()
                },
                &fx.actor(),
            )
            .await
            .unwrap(),
    );
    assert_eq!(changed.lines[0].uom_code, "KG");
    assert_eq!(changed.lines[0].conversion_factor, Decimal::ONE);
    done(
        fx.orders
            .delete_line(po.order.id, po.lines[1].id, &fx.actor())
            .await
            .unwrap(),
    );
    let added = done(
        fx.orders
            .add_line(
                po.order.id,
                fx.line(&fx.gly, "T", "1", "1", "0"),
                &fx.actor(),
            )
            .await
            .unwrap(),
    );
    assert_eq!(
        added.lines.iter().map(|l| l.line_no).collect::<Vec<_>>(),
        [1, 3, 4, 5]
    );
    assert_eq!(
        fx.orders
            .add_line(
                po.order.id,
                fx.line(&fx.unlisted, "KG", "1", "1", "0"),
                &fx.actor()
            )
            .await
            .unwrap(),
        PoWrite::LinesRejected(vec![(6, LineRejection::ItemNotSupplied)])
    );
    assert_eq!(
        fx.orders
            .update_line(
                po.order.id,
                Uuid::now_v7(),
                PoLinePatch::default(),
                &fx.actor()
            )
            .await
            .unwrap(),
        PoWrite::LineNotFound
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn lines_can_be_reordered_while_draft(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;
    let po = fx
        .create(fx.order(
            &fx.v1,
            vec![
                fx.line(&fx.gly, "KG", "1", "100", "0"),
                fx.line(&fx.eth, "L", "2", "200", "0"),
                fx.line(&fx.gly, "KG", "3", "300", "0"),
                fx.line(&fx.eth, "L", "4", "400", "0"),
            ],
        ))
        .await;
    let id = po.order.id;
    let ids: Vec<Uuid> = po.lines.iter().map(|l| l.id).collect();
    let order = |d: &PurchaseOrderDetail| {
        d.lines
            .iter()
            .map(|l| (l.line_no, l.id))
            .collect::<Vec<_>>()
    };

    let moved = done(
        fx.orders
            .reorder_lines(id, vec![ids[3], ids[0], ids[1], ids[2]], &fx.actor())
            .await
            .unwrap(),
    );
    assert_eq!(
        order(&moved),
        [(1, ids[3]), (2, ids[0]), (3, ids[1]), (4, ids[2])]
    );
    assert_eq!(moved.order.total_amount, po.order.total_amount);
    assert_eq!(moved.lines[0].unit_price, po.lines[3].unit_price);

    done(
        fx.orders
            .delete_line(id, ids[0], &fx.actor())
            .await
            .unwrap(),
    );
    let packed = done(
        fx.orders
            .reorder_lines(id, vec![ids[3], ids[2], ids[1]], &fx.actor())
            .await
            .unwrap(),
    );
    assert_eq!(order(&packed), [(1, ids[3]), (2, ids[2]), (3, ids[1])]);

    for stale in [
        vec![ids[3], ids[2]],
        vec![ids[3], ids[2], ids[1], ids[0]],
        vec![ids[3], ids[3], ids[1]],
    ] {
        assert_eq!(
            fx.orders
                .reorder_lines(id, stale, &fx.actor())
                .await
                .unwrap(),
            PoWrite::LinesChanged
        );
    }
    assert_eq!(
        fx.orders
            .reorder_lines(Uuid::now_v7(), vec![ids[1]], &fx.actor())
            .await
            .unwrap(),
        PoWrite::NotFound
    );

    done(fx.orders.confirm(id, fx.approver, "TEST").await.unwrap());
    assert_eq!(
        fx.orders
            .reorder_lines(id, vec![ids[1], ids[2], ids[3]], &fx.actor())
            .await
            .unwrap(),
        PoWrite::WrongStatus(PoStatus::Confirmed)
    );
    assert_eq!(
        order(&fx.orders.find(id).await.unwrap().unwrap()),
        order(&packed)
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn totals_follow_lines_through_trigger(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;
    let mut order = fx.order(
        &fx.v1,
        vec![
            fx.line(&fx.gly, "KG", "3", "10.005", "10"),
            fx.line(&fx.eth, "KG", "2", "100", "8"),
        ],
    );
    order.currency = Currency::Usd;
    order.exchange_rate = dec("25000");
    order.shipping_fee = dec("5");
    order.discount_amount = dec("1.5");
    let po = fx.create(order).await;
    let l = &po.lines[0];
    assert_eq!(
        (l.line_amount, l.line_vat_amount, l.line_amount_with_vat),
        (dec("30.02"), dec("3.00"), dec("33.02"))
    );
    let tiny = fx
        .create(fx.order(&fx.v1, vec![fx.line(&fx.gly, "KG", "1", "0.124", "10")]))
        .await;
    assert_eq!(tiny.lines[0].line_amount_with_vat, dec("0.13"));
    assert_eq!(tiny.order.total_amount, dec("0.13"));
    let o = &po.order;
    assert_eq!((o.subtotal, o.tax_amount), (dec("230.02"), dec("19.00")));
    assert_eq!(o.total_amount, dec("252.52"));
    assert_eq!(o.total_amount_vnd, dec("6313000.00"));

    let updated = done(
        fx.orders
            .update_line(
                o.id,
                po.lines[1].id,
                PoLinePatch {
                    ordered_qty: Some(dec("1")),
                    vat_rate_pct: Some(dec("0")),
                    ..Default::default()
                },
                &fx.actor(),
            )
            .await
            .unwrap(),
    );
    assert_eq!(
        (updated.order.subtotal, updated.order.tax_amount),
        (dec("130.02"), dec("3.00"))
    );
    done(
        fx.orders
            .delete_line(o.id, po.lines[0].id, &fx.actor())
            .await
            .unwrap(),
    );
    let after = fx.orders.find(o.id).await.unwrap().unwrap();
    assert_eq!(
        (after.order.subtotal, after.order.tax_amount),
        (dec("100"), dec("0"))
    );

    let header_audits = async || -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs WHERE table_name = 'purchase_orders' AND record_id = $1",
        )
        .bind(o.id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let before = header_audits().await;
    sqlx::query("UPDATE purchase_order_lines SET received_qty = 1, notes = 'x' WHERE po_id = $1")
        .bind(o.id)
        .execute(&pool)
        .await
        .unwrap();
    done(
        fx.orders
            .update_line(
                o.id,
                po.lines[1].id,
                PoLinePatch {
                    notes: Some(Some("giao 2 đợt".into())),
                    ..Default::default()
                },
                &fx.actor(),
            )
            .await
            .unwrap(),
    );
    assert_eq!(header_audits().await, before);

    let counter = fx.counter().await;
    let huge = fx.order(
        &fx.v1,
        vec![fx.line(&fx.gly, "KG", "999999999999", "99999999999", "0")],
    );
    let err = fx.orders.create(huge, &fx.actor()).await.unwrap_err();
    assert!(matches!(err, RepoError::NumericOverflow), "{err:?}");
    assert_eq!(fx.counter().await, counter);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn status_transitions_and_db_checks(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;
    let empty = fx.create(fx.order(&fx.v1, vec![])).await;
    let id = empty.order.id;
    let confirm = async || {
        fx.orders
            .confirm(id, fx.approver, &fx.approver.to_string())
            .await
            .unwrap()
    };

    assert_eq!(confirm().await, PoWrite::NoLines);
    done(
        fx.orders
            .add_line(id, fx.line(&fx.gly, "KG", "10", "1000", "10"), &fx.actor())
            .await
            .unwrap(),
    );

    let set_vendor = async |active| {
        fx.vendors
            .update(
                fx.v1.id,
                VendorPatch {
                    is_active: Some(active),
                    ..Default::default()
                },
                "TEST",
            )
            .await
            .unwrap();
    };
    set_vendor(false).await;
    assert_eq!(confirm().await, PoWrite::VendorInactive);
    set_vendor(true).await;
    fx.vendors
        .delete_item(fx.v1.id, fx.gly.id, "TEST")
        .await
        .unwrap();
    assert_eq!(
        confirm().await,
        PoWrite::LinesRejected(vec![(1, LineRejection::ItemNotSupplied)])
    );
    fx.vendors
        .put_item(fx.v1.id, fx.gly.id, &VendorItemNames::default(), "TEST")
        .await
        .unwrap();

    let discount = |d: &str| PurchaseOrderPatch {
        discount_amount: Some(dec(d)),
        ..Default::default()
    };
    done(
        fx.orders
            .update(id, discount("20000"), &fx.actor())
            .await
            .unwrap(),
    );
    assert_eq!(confirm().await, PoWrite::NegativeTotal);
    done(
        fx.orders
            .update(id, discount("0"), &fx.actor())
            .await
            .unwrap(),
    );

    assert!(notification_jobs(&fx.pool, id).await.is_empty());
    let confirmed = done(confirm().await);
    assert_eq!(confirmed.order.status, PoStatus::Confirmed);
    assert_eq!(notification_jobs(&fx.pool, id).await, ["PO_CONFIRMED"]);
    assert_eq!(
        confirmed.order.confirmed_by.as_ref().map(|u| u.id),
        Some(fx.approver)
    );
    assert!(confirmed.order.confirmed_at.is_some());

    let status = PoWrite::WrongStatus(PoStatus::Confirmed);
    assert_eq!(
        fx.orders
            .add_line(id, fx.line(&fx.gly, "KG", "1", "1", "0"), &fx.actor())
            .await
            .unwrap(),
        status.clone()
    );
    assert_eq!(
        fx.orders
            .delete_line(id, confirmed.lines[0].id, &fx.actor())
            .await
            .unwrap(),
        PoWrite::WrongStatus(PoStatus::Confirmed)
    );
    assert_eq!(
        fx.orders
            .update(id, discount("1"), &fx.actor())
            .await
            .unwrap(),
        status.clone()
    );
    assert_eq!(
        fx.orders.delete(id, &fx.actor()).await.unwrap(),
        PoWrite::WrongStatus(PoStatus::Confirmed)
    );
    assert_eq!(confirm().await, status.clone());
    let delivery = confirmed.order.order_date + chrono::Days::new(7);
    let edited = done(
        fx.orders
            .update(
                id,
                PurchaseOrderPatch {
                    expected_delivery_date: Some(Some(delivery)),
                    notes: Some(Some("NCC hẹn giao tuần sau".into())),
                    ..Default::default()
                },
                &fx.actor(),
            )
            .await
            .unwrap(),
    );
    assert_eq!(edited.order.expected_delivery_date, Some(delivery));

    sqlx::query("UPDATE purchase_order_lines SET received_qty = 1 WHERE po_id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let cancel = async || {
        fx.orders
            .cancel(
                id,
                fx.approver,
                "NCC ngừng cung cấp".into(),
                &fx.approver.to_string(),
            )
            .await
            .unwrap()
    };
    assert_eq!(cancel().await, PoWrite::HasReceipts);
    sqlx::query("UPDATE purchase_order_lines SET received_qty = 0 WHERE po_id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(recall_jobs(&pool, id).await.is_empty());
    let cancelled = done(cancel().await);
    assert_eq!(cancelled.order.status, PoStatus::Cancelled);
    assert_eq!(recall_jobs(&pool, id).await, ["PURCHASE_ORDER"]);
    assert_eq!(
        cancelled.order.cancel_reason.as_deref(),
        Some("NCC ngừng cung cấp")
    );
    assert_eq!(
        cancelled.order.cancelled_by.as_ref().map(|u| u.id),
        Some(fx.approver)
    );
    assert!(
        cancelled.order.confirmed_at.is_some(),
        "giữ thông tin xác nhận"
    );
    assert_eq!(cancel().await, PoWrite::WrongStatus(PoStatus::Cancelled));
    assert_eq!(
        fx.orders
            .update(
                id,
                PurchaseOrderPatch {
                    notes: Some(None),
                    ..Default::default()
                },
                &fx.actor(),
            )
            .await
            .unwrap(),
        PoWrite::WrongStatus(PoStatus::Cancelled)
    );

    let draft = fx.draft().await;
    done(fx.orders.delete(draft.order.id, &fx.actor()).await.unwrap());
    assert!(fx.orders.find(draft.order.id).await.unwrap().is_none());
    let lines: i64 =
        sqlx::query_scalar("SELECT count(*) FROM purchase_order_lines WHERE po_id = $1")
            .bind(draft.order.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(lines, 0);
    assert_eq!(
        fx.orders.delete(draft.order.id, &fx.actor()).await.unwrap(),
        PoWrite::NotFound
    );

    let draft = fx.draft().await;
    let err = fx
        .orders
        .update(
            draft.order.id,
            PurchaseOrderPatch {
                exchange_rate: Some(dec("2")),
                ..Default::default()
            },
            &fx.actor(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::CheckViolation(c) if c == CHK_PURCHASE_ORDERS_VND_RATE),
        "{err:?}"
    );
    done(
        fx.orders
            .update(
                draft.order.id,
                PurchaseOrderPatch {
                    currency: Some(Currency::Usd),
                    exchange_rate: Some(dec("25400")),
                    ..Default::default()
                },
                &fx.actor(),
            )
            .await
            .unwrap(),
    );
    let back = done(
        fx.orders
            .update(
                draft.order.id,
                PurchaseOrderPatch {
                    currency: Some(Currency::Vnd),
                    ..Default::default()
                },
                &fx.actor(),
            )
            .await
            .unwrap(),
    );
    assert_eq!(
        (back.order.currency, back.order.exchange_rate),
        (Currency::Vnd, Decimal::ONE)
    );

    for (sql, constraint) in [
        (
            "UPDATE purchase_orders SET status = 'CONFIRMED' WHERE id = $1",
            "chk_purchase_orders_confirmed",
        ),
        (
            "UPDATE purchase_orders SET status = 'CANCELLED' WHERE id = $1",
            "chk_purchase_orders_cancelled",
        ),
        (
            "UPDATE purchase_orders SET expected_delivery_date = order_date - 1 WHERE id = $1",
            "chk_purchase_orders_expected_delivery_date",
        ),
        (
            "UPDATE purchase_order_lines SET unit_price = -1 WHERE po_id = $1",
            "chk_purchase_order_lines_unit_price",
        ),
    ] {
        let err = sql_err(&pool, sql, draft.order.id).await;
        assert!(
            matches!(&err, RepoError::CheckViolation(c) if c == constraint),
            "{sql}: {err:?}"
        );
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn list_filters_and_sorts(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;
    let small = fx.draft().await;
    let big = fx
        .create(fx.order(
            &fx.v1,
            vec![fx.line(&fx.chai, "THUNG", "10", "600000", "10")],
        ))
        .await;
    done(
        fx.orders
            .confirm(big.order.id, fx.approver, "TEST")
            .await
            .unwrap(),
    );

    let base = PurchaseOrderFilter {
        q: None,
        vendor_id: None,
        status: None,
        item_id: None,
        order_date_from: None,
        order_date_to: None,
        sort: vec![SortKey::new(
            PurchaseOrderSort::TotalAmountVnd,
            SortOrder::Desc,
        )],
    };
    let numbers = async |f: PurchaseOrderFilter| -> Vec<String> {
        fx.orders
            .list(&f, ALL)
            .await
            .unwrap()
            .items
            .into_iter()
            .map(|o| o.po_number)
            .collect()
    };
    assert_eq!(
        numbers(base.clone()).await,
        [big.order.po_number.as_str(), small.order.po_number.as_str()]
    );
    assert_eq!(
        numbers(PurchaseOrderFilter {
            status: Some(PoStatus::Draft),
            ..base.clone()
        })
        .await,
        [small.order.po_number.as_str()]
    );
    assert_eq!(
        numbers(PurchaseOrderFilter {
            item_id: Some(fx.chai.id),
            ..base.clone()
        })
        .await,
        [big.order.po_number.as_str()]
    );
    assert_eq!(
        numbers(PurchaseOrderFilter {
            q: Some(small.order.po_number.to_lowercase()),
            ..base.clone()
        })
        .await,
        [small.order.po_number.as_str()]
    );
    assert_eq!(
        numbers(PurchaseOrderFilter {
            q: Some("nhà cung cấp v1".into()),
            vendor_id: Some(fx.v1.id),
            order_date_from: Some(small.order.order_date),
            order_date_to: Some(small.order.order_date),
            ..base.clone()
        })
        .await
        .len(),
        2
    );
    assert!(
        numbers(PurchaseOrderFilter {
            order_date_from: Some(small.order.order_date + chrono::Days::new(1)),
            ..base.clone()
        })
        .await
        .is_empty()
    );
    assert_eq!(
        numbers(PurchaseOrderFilter {
            sort: vec![SortKey::new(PurchaseOrderSort::Status, SortOrder::Asc)],
            ..base.clone()
        })
        .await,
        [small.order.po_number.as_str(), big.order.po_number.as_str()]
    );
    let listed = fx.orders.list(&base, ALL).await.unwrap();
    assert_eq!(listed.total, 2);
    assert_eq!(listed.items[0].vendor.code, "V1");
    assert_eq!(
        listed.items[0]
            .confirmed_by
            .as_ref()
            .map(|u| u.email.as_str()),
        Some("approver@erp.test")
    );
}
