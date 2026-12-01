//! Đơn vị tính + hàng hoá: seed đơn vị chuẩn, trigger bảo vệ đơn vị hệ thống, CHECK của bảng,
//! luật quy đổi theo nhóm, danh sách đơn vị dùng được, xoá khi chưa dùng, audit.
//! Chạy: cargo test -p infrastructure --test item  (cần DATABASE_URL)

use std::{str::FromStr, time::Duration};

use domain::{
    entities::item::{
        ConversionRejection, ItemRecord, ItemType, UnitSource, UomDimension, UomRecord,
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::{
        RepoError,
        item::{
            CHK_ITEMS_UNTRACKED_NO_LOT_QC, CHK_UOMS_SYSTEM_PROTECTED, ConversionWrite, ItemCreate,
            ItemDeletion, ItemFilter, ItemPatch, ItemRepo, ItemSort, NewItem, NewUom,
            UQ_ITEMS_CODE, UQ_UOMS_CODE, UomDeletion, UomFilter, UomPatch, UomRepo, UomSort,
        },
    },
};
use infrastructure::{
    persistence::error::map_sqlx_error,
    repositories::catalog::{item::PgItemRepo, uom::PgUomRepo},
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

const ALL: PageRequest = PageRequest {
    page: 1,
    page_size: 100,
};

fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

struct Repos {
    uoms: PgUomRepo,
    items: PgItemRepo,
}

fn repos(pool: &PgPool) -> Repos {
    Repos {
        uoms: PgUomRepo::new(pool.clone()),
        items: PgItemRepo::new(pool.clone()),
    }
}

impl Repos {
    async fn uom(&self, code: &str, dimension: UomDimension, ratio: Option<&str>) -> UomRecord {
        self.uoms
            .create(
                NewUom {
                    code: code.into(),
                    name: format!("Đơn vị {code}"),
                    dimension,
                    ratio_to_anchor: ratio.map(dec),
                },
                "TEST",
            )
            .await
            .unwrap()
    }

    async fn uom_by_code(&self, code: &str) -> UomRecord {
        let page = self.uoms.list(&uom_filter(Some(code)), ALL).await.unwrap();
        page.items
            .into_iter()
            .find(|u| u.code == code)
            .unwrap_or_else(|| panic!("không có đơn vị {code}"))
    }

    async fn item(&self, code: &str, base_uom_id: Uuid) -> ItemCreate {
        self.items
            .create(
                NewItem {
                    code: code.into(),
                    name: format!("Hàng {code}"),
                    alias: None,
                    item_type: ItemType::RawMaterial,
                    base_uom_id,
                    is_lot_managed: true,
                    requires_qc: true,
                    is_stock_tracked: true,
                    stock_levels: Default::default(),
                },
                "TEST",
            )
            .await
            .unwrap()
    }

    async fn set_uom_active(&self, id: Uuid, active: bool) {
        let patch = UomPatch {
            is_active: Some(active),
            ..Default::default()
        };
        self.uoms.update(id, patch, "TEST").await.unwrap().unwrap();
    }

    async fn put(&self, item: Uuid, uom: Uuid, factor: &str) -> ConversionWrite {
        self.items
            .put_conversion(item, uom, dec(factor), "TEST")
            .await
            .unwrap()
    }
}

fn done_item(c: ItemCreate) -> ItemRecord {
    match c {
        ItemCreate::Done(item) => *item,
        other => panic!("cần Done, nhận {other:?}"),
    }
}

fn uom_filter(q: Option<&str>) -> UomFilter {
    UomFilter {
        q: q.map(str::to_owned),
        dimension: None,
        is_system: None,
        is_active: None,
        sort: vec![SortKey::new(UomSort::Code, SortOrder::Asc)],
    }
}

fn item_filter() -> ItemFilter {
    ItemFilter {
        q: None,
        item_type: None,
        base_uom_id: None,
        is_lot_managed: None,
        requires_qc: None,
        is_stock_tracked: None,
        is_active: None,
        sort: vec![SortKey::new(ItemSort::Code, SortOrder::Asc)],
    }
}

/// Lỗi ràng buộc của một câu SQL thô (tên constraint).
async fn sql_violation(pool: &PgPool, sql: &'static str) -> RepoError {
    map_sqlx_error(sqlx::query(sql).execute(pool).await.unwrap_err())
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn standard_uoms_seed_is_idempotent_and_never_overwrites(pool: PgPool) {
    let r = repos(&pool);
    // Ai đó tạo tay `T` trước lần seed đầu → không bị chiếm thành đơn vị hệ thống.
    r.uom("T", UomDimension::Mass, Some("1000000")).await;

    let first = sync_system(&pool).await.unwrap();
    assert_eq!(first.uoms_created, 9);
    assert_eq!(first.uoms_conflicting, ["T"]);
    assert!(first.orphan_uoms.is_empty());
    assert!(!r.uom_by_code("T").await.is_system);
    let kg = r.uom_by_code("KG").await;
    assert!(kg.is_system && kg.is_active);
    assert_eq!(
        (kg.dimension, kg.ratio_to_anchor),
        (UomDimension::Mass, Some(dec("1000")))
    );
    let seeded_by: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT changed_by FROM audit_logs WHERE table_name = 'uoms' AND record_id = $1",
    )
    .bind(kg.id.to_string())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(seeded_by, ["SEEDER"]);

    // Admin đổi tên KG, tắt G → lần seed sau giữ nguyên.
    let patch = UomPatch {
        name: Some("Ký".into()),
        ..Default::default()
    };
    r.uoms.update(kg.id, patch, "TEST").await.unwrap().unwrap();
    let g = r.uom_by_code("G").await;
    r.set_uom_active(g.id, false).await;
    // Đơn vị hệ thống không còn trong code.
    sqlx::query(
        "INSERT INTO uoms (code, name, dimension, ratio_to_anchor, is_system) \
         VALUES ('OZ', 'Ounce', 'MASS', 28.349523, TRUE)",
    )
    .execute(&pool)
    .await
    .unwrap();

    let second = sync_system(&pool).await.unwrap();
    assert_eq!(second.uoms_created, 0);
    assert_eq!(second.uoms_conflicting, ["T"]);
    assert_eq!(second.orphan_uoms, ["OZ"]);
    assert_eq!(r.uom_by_code("KG").await.name, "Ký");
    assert!(!r.uom_by_code("G").await.is_active);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn system_uoms_are_protected_by_trigger(pool: PgPool) {
    sync_system(&pool).await.unwrap();
    let r = repos(&pool);
    let kg = r.uom_by_code("KG").await;

    let patch = UomPatch {
        code: Some("KGS".into()),
        ..Default::default()
    };
    let err = r.uoms.update(kg.id, patch, "TEST").await.unwrap_err();
    assert!(
        matches!(&err, RepoError::CheckViolation(c) if c == CHK_UOMS_SYSTEM_PROTECTED),
        "{err:?}"
    );
    for sql in [
        "UPDATE uoms SET ratio_to_anchor = 1 WHERE code = 'KG'",
        "UPDATE uoms SET dimension = 'VOLUME' WHERE code = 'KG'",
        "UPDATE uoms SET is_system = FALSE WHERE code = 'KG'",
        "DELETE FROM uoms WHERE code = 'KG'",
    ] {
        let err = sql_violation(&pool, sql).await;
        assert!(
            matches!(&err, RepoError::CheckViolation(c) if c == CHK_UOMS_SYSTEM_PROTECTED),
            "{sql}: {err:?}"
        );
    }
    assert_eq!(
        r.uoms.delete(kg.id, "TEST").await.unwrap(),
        UomDeletion::System
    );

    // Đổi tên, tắt / bật được; gửi lại đúng mã cũ không bị chặn.
    let patch = UomPatch {
        code: Some("KG".into()),
        name: Some("Ki-lô-gam".into()),
        is_active: Some(false),
    };
    let updated = r.uoms.update(kg.id, patch, "TEST").await.unwrap().unwrap();
    assert_eq!(
        (updated.name.as_str(), updated.is_active),
        ("Ki-lô-gam", false)
    );
    r.set_uom_active(kg.id, true).await;

    // Đơn vị người dùng tạo không tự nâng thành đơn vị hệ thống được.
    r.uom("THUNG", UomDimension::Pack, None).await;
    let err = sql_violation(
        &pool,
        "UPDATE uoms SET is_system = TRUE WHERE code = 'THUNG'",
    )
    .await;
    assert!(
        matches!(&err, RepoError::CheckViolation(c) if c == CHK_UOMS_SYSTEM_PROTECTED),
        "{err:?}"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn uom_and_item_checks_reject_bad_rows(pool: PgPool) {
    let r = repos(&pool);
    for (sql, constraint) in [
        (
            "INSERT INTO uoms (code, name, dimension, ratio_to_anchor) VALUES ('THUNG', 'x', 'PACK', 24)",
            "chk_uoms_ratio_to_anchor",
        ),
        (
            "INSERT INTO uoms (code, name, dimension) VALUES ('LANG', 'x', 'MASS')",
            "chk_uoms_ratio_to_anchor",
        ),
        (
            "INSERT INTO uoms (code, name, dimension, ratio_to_anchor) VALUES ('X', 'x', 'MASS', 0)",
            "chk_uoms_ratio_to_anchor",
        ),
        (
            "INSERT INTO uoms (code, name, dimension) VALUES ('kg', 'x', 'PACK')",
            "chk_uoms_code",
        ),
        (
            "INSERT INTO uoms (code, name, dimension) VALUES ('X', 'x', 'WEIGHT')",
            "chk_uoms_dimension",
        ),
    ] {
        let err = sql_violation(&pool, sql).await;
        assert!(
            matches!(&err, RepoError::CheckViolation(c) if c == constraint),
            "{sql}: {err:?}"
        );
    }

    let thung = r.uom("THUNG", UomDimension::Pack, None).await;
    let err = r
        .uoms
        .create(
            NewUom {
                code: "THUNG".into(),
                name: "Trùng".into(),
                dimension: UomDimension::Pack,
                ratio_to_anchor: None,
            },
            "TEST",
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::UniqueViolation(c) if c == UQ_UOMS_CODE),
        "{err:?}"
    );

    let item = done_item(r.item("NL-01", thung.id).await);
    let err = map_sqlx_error(
        sqlx::query("UPDATE items SET item_type = 'KHAC' WHERE id = $1")
            .bind(item.id)
            .execute(&pool)
            .await
            .unwrap_err(),
    );
    assert!(
        matches!(&err, RepoError::CheckViolation(c) if c == "chk_items_item_type"),
        "{err:?}"
    );
    let err = map_sqlx_error(
        sqlx::query(
            "INSERT INTO item_uom_conversions (item_id, uom_id, factor_to_base) VALUES ($1, $2, 0)",
        )
        .bind(item.id)
        .bind(thung.id)
        .execute(&pool)
        .await
        .unwrap_err(),
    );
    assert!(
        matches!(&err, RepoError::CheckViolation(c) if c == "chk_item_uom_conversions_factor_to_base"),
        "{err:?}"
    );
    let ItemCreate::Done(_) = r.item("NL-02", thung.id).await else {
        panic!("mã khác → tạo được");
    };
    let err = r
        .items
        .create(
            NewItem {
                code: "NL-01".into(),
                name: "Trùng".into(),
                alias: None,
                item_type: ItemType::Solvent,
                base_uom_id: thung.id,
                is_lot_managed: false,
                requires_qc: false,
                is_stock_tracked: true,
                stock_levels: Default::default(),
            },
            "TEST",
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::UniqueViolation(c) if c == UQ_ITEMS_CODE),
        "{err:?}"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn conversions_follow_dimension_rules_and_units_list(pool: PgPool) {
    sync_system(&pool).await.unwrap();
    let r = repos(&pool);
    let kg = r.uom_by_code("KG").await;
    let g = r.uom_by_code("G").await;
    let l = r.uom_by_code("L").await;
    let thung = r.uom("THUNG", UomDimension::Pack, None).await;
    let chai = r.uom("CHAI", UomDimension::Pack, None).await;
    let item = done_item(r.item("DM-ETH", kg.id).await);

    assert_eq!(
        r.put(item.id, g.id, "0.001").await,
        ConversionWrite::Rejected(ConversionRejection::SameDimension)
    );
    assert_eq!(
        r.put(item.id, kg.id, "1").await,
        ConversionWrite::Rejected(ConversionRejection::SameAsBase)
    );
    let ConversionWrite::Done { record, created } = r.put(item.id, l.id, "0.79").await else {
        panic!("khác nhóm → khai báo được");
    };
    assert!(created);
    assert_eq!(
        (record.uom.code.as_str(), record.factor_to_base),
        ("L", dec("0.79"))
    );
    let ConversionWrite::Done { record, created } = r.put(item.id, l.id, "0.8").await else {
        panic!("sửa hệ số");
    };
    assert!(!created, "dòng đã có → sửa");
    assert_eq!(record.factor_to_base, dec("0.8"));
    assert!(matches!(
        r.put(item.id, thung.id, "180").await,
        ConversionWrite::Done { created: true, .. }
    ));

    // Đơn vị đang tắt: không thêm mới được, nhưng sửa dòng đã có thì được.
    r.set_uom_active(chai.id, false).await;
    assert_eq!(
        r.put(item.id, chai.id, "1").await,
        ConversionWrite::UomInactive
    );
    r.set_uom_active(thung.id, false).await;
    assert!(matches!(
        r.put(item.id, thung.id, "200").await,
        ConversionWrite::Done { created: false, .. }
    ));
    assert_eq!(
        r.put(Uuid::now_v7(), l.id, "1").await,
        ConversionWrite::ItemNotFound
    );
    assert_eq!(
        r.put(item.id, Uuid::now_v7(), "1").await,
        ConversionWrite::UomNotFound
    );

    // Đơn vị dùng được: chính → cùng nhóm (theo hệ số) → quy đổi; đơn vị tắt bị loại.
    r.set_uom_active(r.uom_by_code("MG").await.id, false).await;
    let detail = r.items.find(item.id).await.unwrap().unwrap();
    let units: Vec<(String, String, UnitSource)> = detail
        .units
        .iter()
        .map(|u| {
            (
                u.uom.code.clone(),
                u.factor_to_base.normalize().to_string(),
                u.source,
            )
        })
        .collect();
    let expected = [
        ("KG", "1", UnitSource::Base),
        ("G", "0.001", UnitSource::Standard),
        ("T", "1000", UnitSource::Standard),
        ("L", "0.8", UnitSource::Conversion),
    ];
    assert_eq!(
        units,
        expected.map(|(c, f, s)| (c.to_owned(), f.to_owned(), s)),
        "MG và THUNG đang tắt"
    );

    // Đơn vị chính là PACK: không có đơn vị cùng nhóm tự quy đổi; PACK → PACK khai báo được.
    r.set_uom_active(chai.id, true).await;
    r.set_uom_active(thung.id, true).await;
    let serum = done_item(r.item("TP-SERUM", chai.id).await);
    assert!(matches!(
        r.put(serum.id, thung.id, "48").await,
        ConversionWrite::Done { created: true, .. }
    ));
    let units: Vec<(String, UnitSource)> = r
        .items
        .find(serum.id)
        .await
        .unwrap()
        .unwrap()
        .units
        .into_iter()
        .map(|u| (u.uom.code, u.source))
        .collect();
    assert_eq!(
        units,
        [
            ("CHAI".to_owned(), UnitSource::Base),
            ("THUNG".to_owned(), UnitSource::Conversion)
        ]
    );

    assert!(
        r.items
            .delete_conversion(item.id, l.id, "TEST")
            .await
            .unwrap()
    );
    assert!(
        !r.items
            .delete_conversion(item.id, l.id, "TEST")
            .await
            .unwrap()
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn delete_only_when_unused(pool: PgPool) {
    let r = repos(&pool);
    let kg = r.uom("KG", UomDimension::Mass, Some("1000")).await;
    let thung = r.uom("THUNG", UomDimension::Pack, None).await;
    let off = r.uom("OFF", UomDimension::Pack, None).await;
    r.set_uom_active(off.id, false).await;

    assert_eq!(r.item("X", Uuid::now_v7()).await, ItemCreate::UomNotFound);
    assert_eq!(r.item("X", off.id).await, ItemCreate::UomInactive);
    let item = done_item(r.item("NL-01", kg.id).await);
    assert!(matches!(
        r.put(item.id, thung.id, "25").await,
        ConversionWrite::Done { .. }
    ));

    assert_eq!(
        r.uoms.delete(kg.id, "TEST").await.unwrap(),
        UomDeletion::InUse(1)
    );
    assert_eq!(
        r.uoms.delete(thung.id, "TEST").await.unwrap(),
        UomDeletion::InUse(1),
        "nằm trong bảng quy đổi cũng tính là đang dùng"
    );

    // Giả lập bảng tồn kho sau này: khoá ngoại RESTRICT trỏ tới hàng hoá.
    sqlx::query(
        "CREATE TABLE demo_stock (id uuid PRIMARY KEY DEFAULT uuidv7(), \
         item_id uuid NOT NULL REFERENCES items (id) ON DELETE RESTRICT)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO demo_stock (item_id) VALUES ($1)")
        .bind(item.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        r.items.delete(item.id, "TEST").await.unwrap(),
        ItemDeletion::Referenced
    );
    let conversions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM item_uom_conversions WHERE item_id = $1")
            .bind(item.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(conversions, 1, "bị chặn → rollback cả việc xoá quy đổi");
    sqlx::query("DROP TABLE demo_stock")
        .execute(&pool)
        .await
        .unwrap();

    let actor = Uuid::now_v7().to_string();
    assert_eq!(
        r.items.delete(item.id, &actor).await.unwrap(),
        ItemDeletion::Deleted
    );
    assert_eq!(
        r.items.delete(item.id, &actor).await.unwrap(),
        ItemDeletion::NotFound
    );
    let audited: Vec<(String, String)> = sqlx::query_as(
        "SELECT table_name::text, changed_by FROM audit_logs \
         WHERE action = 'DELETE' AND table_name IN ('items', 'item_uom_conversions') \
         ORDER BY table_name COLLATE \"C\"",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        audited,
        [
            ("item_uom_conversions".to_owned(), actor.clone()),
            ("items".to_owned(), actor.clone())
        ]
    );

    for id in [kg.id, thung.id, off.id] {
        assert_eq!(
            r.uoms.delete(id, "TEST").await.unwrap(),
            UomDeletion::Deleted
        );
    }
    assert_eq!(
        r.uoms.delete(kg.id, "TEST").await.unwrap(),
        UomDeletion::NotFound
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn update_audits_actor_and_lists_filter_and_sort(pool: PgPool) {
    sync_system(&pool).await.unwrap();
    let r = repos(&pool);
    let kg = r.uom_by_code("KG").await;
    let pcs = r.uom_by_code("PCS").await;
    let item = done_item(r.item("NL-GLY", kg.id).await);
    tokio::time::sleep(Duration::from_millis(20)).await;

    let actor = Uuid::now_v7().to_string();
    let patch = ItemPatch {
        alias: Some(Some("Glycerol".into())),
        item_type: Some(ItemType::Solvent),
        requires_qc: Some(false),
        ..Default::default()
    };
    let updated = r
        .items
        .update(item.id, patch, &actor)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            updated.alias.as_deref(),
            updated.item_type,
            updated.requires_qc
        ),
        (Some("Glycerol"), ItemType::Solvent, false)
    );
    assert_eq!(updated.name, item.name, "trường không gửi giữ nguyên");
    assert!(
        updated.updated_at > item.updated_at,
        "trigger set_updated_at phải chạy"
    );
    let changed_by: String = sqlx::query_scalar(
        "SELECT changed_by FROM audit_logs \
         WHERE table_name = 'items' AND action = 'UPDATE' AND record_id = $1",
    )
    .bind(item.id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(changed_by, actor);
    let cleared = ItemPatch {
        alias: Some(None),
        ..Default::default()
    };
    let cleared = r
        .items
        .update(item.id, cleared, "TEST")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cleared.alias, None);
    let restored = ItemPatch {
        alias: Some(Some("Glycerol".into())),
        ..Default::default()
    };
    r.items.update(item.id, restored, "TEST").await.unwrap();
    assert!(
        r.items
            .update(Uuid::now_v7(), ItemPatch::default(), "TEST")
            .await
            .unwrap()
            .is_none()
    );

    done_item(r.item("BB-CHAI", pcs.id).await);
    done_item(r.item("AA-NIA", kg.id).await);

    let codes = |items: Vec<ItemRecord>| items.into_iter().map(|i| i.code).collect::<Vec<_>>();
    let items = &r.items;
    let list = |f: ItemFilter| async move { items.list(&f, ALL).await.unwrap() };

    let page = list(ItemFilter {
        q: Some("glyCEROL".into()),
        ..item_filter()
    })
    .await;
    assert_eq!(
        (codes(page.items), page.total),
        (vec!["NL-GLY".to_owned()], 1),
        "tìm theo alias, không phân biệt hoa thường"
    );
    let page = list(ItemFilter {
        base_uom_id: Some(kg.id),
        ..item_filter()
    })
    .await;
    assert_eq!(codes(page.items), ["AA-NIA", "NL-GLY"]);
    let page = list(ItemFilter {
        item_type: Some(ItemType::Solvent),
        requires_qc: Some(false),
        ..item_filter()
    })
    .await;
    assert_eq!(codes(page.items), ["NL-GLY"]);
    let page = list(ItemFilter {
        sort: vec![
            SortKey::new(ItemSort::BaseUomCode, SortOrder::Desc),
            SortKey::new(ItemSort::Code, SortOrder::Asc),
        ],
        ..item_filter()
    })
    .await;
    assert_eq!(codes(page.items), ["BB-CHAI", "AA-NIA", "NL-GLY"]);
    assert_eq!(
        r.items
            .find(item.id)
            .await
            .unwrap()
            .unwrap()
            .item
            .base_uom
            .code,
        "KG"
    );

    let page = r
        .uoms
        .list(
            &UomFilter {
                dimension: Some(UomDimension::Volume),
                is_system: Some(true),
                sort: vec![SortKey::new(UomSort::Code, SortOrder::Desc)],
                ..uom_filter(None)
            },
            ALL,
        )
        .await
        .unwrap();
    let uom_codes: Vec<String> = page.items.into_iter().map(|u| u.code).collect();
    assert_eq!((uom_codes, page.total), (vec!["ML".into(), "L".into()], 2));
    let page = r.uoms.list(&uom_filter(Some("lít")), ALL).await.unwrap();
    let uom_codes: Vec<String> = page.items.into_iter().map(|u| u.code).collect();
    assert_eq!(uom_codes, ["L", "ML"], "tìm theo tên");
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn untracked_items_have_no_lot_or_qc(pool: PgPool) {
    sync_system(&pool).await.unwrap();
    let r = repos(&pool);
    let kg = r.uom_by_code("KG").await;
    let new = |code: &str, lot: bool, qc: bool| NewItem {
        code: code.into(),
        name: format!("Hàng {code}"),
        alias: None,
        item_type: ItemType::RawMaterial,
        base_uom_id: kg.id,
        is_lot_managed: lot,
        requires_qc: qc,
        is_stock_tracked: false,
        stock_levels: Default::default(),
    };
    let ro = done_item(
        r.items
            .create(new("NL-RO", false, false), "TEST")
            .await
            .unwrap(),
    );
    assert!(!ro.is_stock_tracked && !ro.is_lot_managed && !ro.requires_qc);
    done_item(r.item("NL-GLY", kg.id).await);

    // Lớp chặn cuối ở DB: không quản lý tồn kho thì không theo lô, không kiểm nhập.
    let check = |err: RepoError| {
        assert!(
            matches!(&err, RepoError::CheckViolation(c) if c == CHK_ITEMS_UNTRACKED_NO_LOT_QC),
            "{err:?}"
        );
    };
    check(
        r.items
            .create(new("NL-RO2", true, false), "TEST")
            .await
            .unwrap_err(),
    );
    check(
        r.items
            .update(
                ro.id,
                ItemPatch {
                    requires_qc: Some(true),
                    ..Default::default()
                },
                "TEST",
            )
            .await
            .unwrap_err(),
    );
    check(
        sql_violation(
            &pool,
            "UPDATE items SET is_lot_managed = TRUE WHERE code = 'NL-RO'",
        )
        .await,
    );

    let only = |tracked| ItemFilter {
        is_stock_tracked: Some(tracked),
        ..item_filter()
    };
    let untracked = r.items.list(&only(false), ALL).await.unwrap();
    assert_eq!(
        untracked
            .items
            .iter()
            .map(|i| i.code.as_str())
            .collect::<Vec<_>>(),
        ["NL-RO"]
    );
    let tracked = r.items.list(&only(true), ALL).await.unwrap();
    assert_eq!(
        tracked
            .items
            .iter()
            .map(|i| i.code.as_str())
            .collect::<Vec<_>>(),
        ["NL-GLY"]
    );
}
