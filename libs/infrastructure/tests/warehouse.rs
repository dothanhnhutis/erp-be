//! Kho 3 cấp: mã duy nhất theo cấp cha, cấp cha đang tắt, "dùng được" (is_usable),
//! xoá thật chỉ khi chưa dùng, danh sách lọc / sắp xếp, audit.
//! Chạy: cargo test -p infrastructure --test warehouse  (cần DATABASE_URL)

use std::time::Duration;

use domain::{
    entities::warehouse::{BinRecord, BinType, LocationRecord, ZoneRecord, ZoneType},
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::{
        RepoError,
        warehouse::{
            BinFilter, BinPatch, BinRepo, BinSort, ChildWrite, LocationFilter, LocationPatch,
            LocationRepo, LocationSort, NewBin, NewLocation, NewZone, UQ_BINS_ZONE_CODE,
            UQ_LOCATIONS_CODE, UQ_ZONES_LOCATION_CODE, WarehouseDeletion, ZoneFilter, ZonePatch,
            ZoneRepo, ZoneSort,
        },
    },
};
use infrastructure::{
    persistence::error::map_sqlx_error,
    repositories::warehouse::{bin::PgBinRepo, location::PgLocationRepo, zone::PgZoneRepo},
};
use sqlx::PgPool;
use uuid::Uuid;

const ALL: PageRequest = PageRequest {
    page: 1,
    page_size: 100,
};

struct Repos {
    locations: PgLocationRepo,
    zones: PgZoneRepo,
    bins: PgBinRepo,
}

fn repos(pool: &PgPool) -> Repos {
    Repos {
        locations: PgLocationRepo::new(pool.clone()),
        zones: PgZoneRepo::new(pool.clone()),
        bins: PgBinRepo::new(pool.clone()),
    }
}

impl Repos {
    async fn location(&self, code: &str) -> LocationRecord {
        self.locations
            .create(
                NewLocation {
                    code: code.into(),
                    name: format!("Kho {code}"),
                    address: Some("KCN".into()),
                },
                "TEST",
            )
            .await
            .unwrap()
    }

    async fn zone(
        &self,
        location: Uuid,
        code: &str,
        zone_type: ZoneType,
    ) -> ChildWrite<ZoneRecord> {
        self.zones
            .create(
                NewZone {
                    location_id: location,
                    code: code.into(),
                    name: format!("Khu {code}"),
                    zone_type,
                },
                "TEST",
            )
            .await
            .unwrap()
    }

    async fn bin(&self, zone: Uuid, code: &str) -> ChildWrite<BinRecord> {
        self.bins
            .create(
                NewBin {
                    zone_id: zone,
                    code: code.into(),
                    name: format!("Kệ {code}"),
                    bin_type: BinType::Preservation,
                },
                "TEST",
            )
            .await
            .unwrap()
    }

    async fn set_location_active(&self, id: Uuid, active: bool) {
        let patch = LocationPatch {
            is_active: Some(active),
            ..Default::default()
        };
        self.locations
            .update(id, patch, "TEST")
            .await
            .unwrap()
            .unwrap();
    }
}

fn done<T: std::fmt::Debug>(w: ChildWrite<T>) -> T {
    match w {
        ChildWrite::Done(t) => t,
        other => panic!("cần Done, nhận {other:?}"),
    }
}

fn location_filter() -> LocationFilter {
    LocationFilter {
        q: None,
        is_active: None,
        usable: None,
        sort: vec![SortKey::new(LocationSort::Code, SortOrder::Asc)],
    }
}

fn zone_filter() -> ZoneFilter {
    ZoneFilter {
        q: None,
        location_id: None,
        zone_type: None,
        is_active: None,
        usable: None,
        sort: vec![SortKey::new(ZoneSort::Code, SortOrder::Asc)],
    }
}

fn bin_filter() -> BinFilter {
    BinFilter {
        q: None,
        location_id: None,
        zone_id: None,
        bin_type: None,
        is_active: None,
        usable: None,
        sort: vec![SortKey::new(BinSort::Code, SortOrder::Asc)],
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn codes_are_unique_within_parent_and_checked_by_db(pool: PgPool) {
    let r = repos(&pool);
    let (k1, k2) = (r.location("KHO01").await, r.location("KHO02").await);
    let err = r
        .locations
        .create(
            NewLocation {
                code: "KHO01".into(),
                name: "Trùng".into(),
                address: None,
            },
            "TEST",
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::UniqueViolation(c) if c == UQ_LOCATIONS_CODE),
        "{err:?}"
    );

    // Cùng mã khu vực ở 2 kho khác nhau: được; trùng trong một kho: không.
    let z1 = done(r.zone(k1.id, "TP", ZoneType::FinishedGood).await);
    let z2 = done(r.zone(k2.id, "TP", ZoneType::FinishedGood).await);
    let err = r
        .zones
        .create(
            NewZone {
                location_id: k1.id,
                code: "TP".into(),
                name: "Trùng".into(),
                zone_type: ZoneType::Solvent,
            },
            "TEST",
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::UniqueViolation(c) if c == UQ_ZONES_LOCATION_CODE),
        "{err:?}"
    );

    done(r.bin(z1.id, "A-01").await);
    done(r.bin(z2.id, "A-01").await);
    let err = r
        .bins
        .update(
            done(r.bin(z1.id, "A-02").await).id,
            BinPatch {
                code: Some("A-01".into()),
                ..Default::default()
            },
            "TEST",
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::UniqueViolation(c) if c == UQ_BINS_ZONE_CODE),
        "{err:?}"
    );

    // Lớp chặn cuối ở DB: mã chữ thường / rỗng, loại không hợp lệ.
    for sql in [
        "INSERT INTO locations (code, name) VALUES ('kho03', 'x')",
        "INSERT INTO locations (code, name) VALUES ('', 'x')",
        "INSERT INTO locations (code, name) VALUES ('-K', 'x')",
    ] {
        let err = sqlx::query(sql)
            .execute(&pool)
            .await
            .map_err(map_sqlx_error)
            .unwrap_err();
        assert!(
            matches!(&err, RepoError::CheckViolation(c) if c == "chk_locations_code"),
            "{sql}: {err:?}"
        );
    }
    // Tên cũ FINISHED_GOODS cũng bị chặn: zone_type dùng đúng bộ giá trị của item_type.
    for bad in ["KHAC", "FINISHED_GOODS"] {
        let err = sqlx::query("UPDATE warehouse_zones SET zone_type = $1 WHERE id = $2")
            .bind(bad)
            .bind(z1.id)
            .execute(&pool)
            .await
            .map_err(map_sqlx_error)
            .unwrap_err();
        assert!(
            matches!(&err, RepoError::CheckViolation(c) if c == "chk_warehouse_zones_zone_type"),
            "{bad}: {err:?}"
        );
    }

    // Mọi giá trị của enum Rust đều qua CHECK (bắt lệch giữa ZoneType và migration).
    for t in [
        ZoneType::RawMaterial,
        ZoneType::Packaging,
        ZoneType::FinishedGood,
        ZoneType::SemiFinished,
        ZoneType::Solvent,
    ] {
        let z = done(r.zone(k1.id, t.as_str(), t).await);
        assert_eq!(z.zone_type, t);
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn children_require_active_parents(pool: PgPool) {
    let r = repos(&pool);
    assert_eq!(
        r.zone(Uuid::now_v7(), "X", ZoneType::Packaging).await,
        ChildWrite::ParentNotFound
    );
    assert_eq!(r.bin(Uuid::now_v7(), "X").await, ChildWrite::ParentNotFound);

    let kho = r.location("KHO01").await;
    let zone = done(r.zone(kho.id, "NL", ZoneType::RawMaterial).await);
    let bin = done(r.bin(zone.id, "A-01").await);

    // Kho tắt → không tạo được khu vực, cũng không tạo được vị trí trong khu vực của nó.
    r.set_location_active(kho.id, false).await;
    assert_eq!(
        r.zone(kho.id, "BB", ZoneType::Packaging).await,
        ChildWrite::ParentInactive
    );
    assert_eq!(r.bin(zone.id, "A-02").await, ChildWrite::ParentInactive);

    // Tắt khu vực rồi bật lại khi kho đang tắt → bị chặn; khu vực đang bật vẫn đổi tên được.
    let off = ZonePatch {
        is_active: Some(false),
        ..Default::default()
    };
    let on = ZonePatch {
        is_active: Some(true),
        ..Default::default()
    };
    let renamed = done(
        r.zones
            .update(
                zone.id,
                ZonePatch {
                    name: Some("Nguyên liệu".into()),
                    ..Default::default()
                },
                "TEST",
            )
            .await
            .unwrap(),
    );
    assert_eq!(renamed.name, "Nguyên liệu");
    done(r.zones.update(zone.id, off.clone(), "TEST").await.unwrap());
    assert_eq!(
        r.zones.update(zone.id, on.clone(), "TEST").await.unwrap(),
        ChildWrite::ParentInactive
    );
    // Vị trí đang tắt + cấp trên đang tắt → không bật lại được.
    done(
        r.bins
            .update(
                bin.id,
                BinPatch {
                    is_active: Some(false),
                    ..Default::default()
                },
                "TEST",
            )
            .await
            .unwrap(),
    );
    assert_eq!(
        r.bins
            .update(
                bin.id,
                BinPatch {
                    is_active: Some(true),
                    ..Default::default()
                },
                "TEST"
            )
            .await
            .unwrap(),
        ChildWrite::ParentInactive
    );

    // Bật kho → bật được khu vực → bật được vị trí, tạo được con.
    r.set_location_active(kho.id, true).await;
    assert!(done(r.zones.update(zone.id, on, "TEST").await.unwrap()).is_active);
    done(
        r.bins
            .update(
                bin.id,
                BinPatch {
                    is_active: Some(true),
                    ..Default::default()
                },
                "TEST",
            )
            .await
            .unwrap(),
    );
    done(r.bin(zone.id, "A-02").await);

    assert_eq!(
        r.zones.update(Uuid::now_v7(), off, "TEST").await.unwrap(),
        ChildWrite::NotFound
    );
    assert!(
        r.locations
            .update(Uuid::now_v7(), LocationPatch::default(), "TEST")
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn usable_follows_parents_without_touching_child_flags(pool: PgPool) {
    let r = repos(&pool);
    let kho = r.location("KHO01").await;
    let other = r.location("KHO02").await;
    let zone = done(r.zone(kho.id, "NL", ZoneType::RawMaterial).await);
    let other_zone = done(r.zone(other.id, "NL", ZoneType::RawMaterial).await);
    let b1 = done(r.bin(zone.id, "A-01").await);
    let b2 = done(r.bin(zone.id, "A-02").await);
    done(r.bin(other_zone.id, "A-01").await);
    // A-02 bị tắt riêng (vd kệ hỏng).
    done(
        r.bins
            .update(
                b2.id,
                BinPatch {
                    is_active: Some(false),
                    ..Default::default()
                },
                "TEST",
            )
            .await
            .unwrap(),
    );

    let bins = &r.bins;
    let usable_codes = |f: BinFilter| async move {
        bins.list(
            &BinFilter {
                usable: Some(true),
                ..f
            },
            ALL,
        )
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|b| format!("{}/{}", b.location.code, b.code))
        .collect::<Vec<_>>()
    };
    assert_eq!(
        usable_codes(bin_filter()).await,
        ["KHO01/A-01", "KHO02/A-01"]
    );

    // Tắt kho: cờ của con giữ nguyên, nhưng không còn dùng được.
    r.set_location_active(kho.id, false).await;
    let z = r.zones.find(zone.id).await.unwrap().unwrap();
    assert_eq!(
        (z.is_active, z.is_usable, z.location.is_active),
        (true, false, false)
    );
    let b = r.bins.find(b1.id).await.unwrap().unwrap();
    assert_eq!(
        (b.is_active, b.is_usable, b.zone.is_active),
        (true, false, true)
    );
    assert_eq!(usable_codes(bin_filter()).await, ["KHO02/A-01"]);
    let zones_usable = r
        .zones
        .list(
            &ZoneFilter {
                usable: Some(true),
                ..zone_filter()
            },
            ALL,
        )
        .await
        .unwrap();
    assert_eq!(
        zones_usable
            .items
            .iter()
            .map(|z| z.location.code.as_str())
            .collect::<Vec<_>>(),
        ["KHO02"]
    );
    let off = r
        .locations
        .list(
            &LocationFilter {
                usable: Some(false),
                ..location_filter()
            },
            ALL,
        )
        .await
        .unwrap();
    assert_eq!(
        off.items
            .iter()
            .map(|l| l.code.as_str())
            .collect::<Vec<_>>(),
        ["KHO01"]
    );

    // Bật lại kho: A-01 dùng lại được, A-02 (tắt riêng) vẫn tắt.
    r.set_location_active(kho.id, true).await;
    assert_eq!(
        usable_codes(bin_filter()).await,
        ["KHO01/A-01", "KHO02/A-01"]
    );
    assert!(!r.bins.find(b2.id).await.unwrap().unwrap().is_usable);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn delete_only_when_empty_and_unreferenced(pool: PgPool) {
    let r = repos(&pool);
    let kho = r.location("KHO01").await;
    let zone = done(r.zone(kho.id, "NL", ZoneType::RawMaterial).await);
    let b1 = done(r.bin(zone.id, "A-01").await);
    let b2 = done(r.bin(zone.id, "A-02").await);
    let k = r.locations.find(kho.id).await.unwrap().unwrap();
    assert_eq!((k.zone_count, k.bin_count), (1, 2));

    assert_eq!(
        r.locations.delete(kho.id, "TEST").await.unwrap(),
        WarehouseDeletion::HasChildren(1)
    );
    assert_eq!(
        r.zones.delete(zone.id, "TEST").await.unwrap(),
        WarehouseDeletion::HasChildren(2)
    );

    // Giả lập bảng tồn kho sau này: khoá ngoại RESTRICT trỏ tới vị trí.
    sqlx::query(
        "CREATE TABLE demo_stock (id uuid PRIMARY KEY DEFAULT uuidv7(), \
         bin_id uuid NOT NULL REFERENCES storage_bins (id) ON DELETE RESTRICT)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO demo_stock (bin_id) VALUES ($1)")
        .bind(b1.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        r.bins.delete(b1.id, "TEST").await.unwrap(),
        WarehouseDeletion::Referenced
    );
    assert!(
        r.bins.find(b1.id).await.unwrap().is_some(),
        "bị tham chiếu → vẫn còn"
    );

    assert_eq!(
        r.bins.delete(b2.id, "TEST").await.unwrap(),
        WarehouseDeletion::Deleted
    );
    assert_eq!(
        r.bins.delete(b2.id, "TEST").await.unwrap(),
        WarehouseDeletion::NotFound
    );
    sqlx::query("DROP TABLE demo_stock")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        r.bins.delete(b1.id, "TEST").await.unwrap(),
        WarehouseDeletion::Deleted
    );
    assert_eq!(
        r.zones.delete(zone.id, "TEST").await.unwrap(),
        WarehouseDeletion::Deleted
    );
    assert_eq!(
        r.locations.delete(kho.id, "TEST").await.unwrap(),
        WarehouseDeletion::Deleted
    );
    assert!(r.locations.find(kho.id).await.unwrap().is_none());
    assert_eq!(
        r.zones.delete(zone.id, "TEST").await.unwrap(),
        WarehouseDeletion::NotFound
    );

    // Mã kho dùng lại được (bản cũ chưa từng được dùng nên không có gì để truy xuất).
    r.location("KHO01").await;
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn update_touches_updated_at_and_audits_actor(pool: PgPool) {
    let r = repos(&pool);
    let kho = r.location("KHO01").await;
    assert_eq!(kho.address.as_deref(), Some("KCN"));
    tokio::time::sleep(Duration::from_millis(20)).await;

    let actor = Uuid::now_v7().to_string();
    let patch = LocationPatch {
        code: Some("KHO09".into()),
        address: Some(None),
        ..Default::default()
    };
    let updated = r
        .locations
        .update(kho.id, patch, &actor)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((updated.code.as_str(), updated.address), ("KHO09", None));
    assert_eq!(updated.name, kho.name, "trường không gửi giữ nguyên");
    assert!(
        updated.updated_at > kho.updated_at,
        "trigger set_updated_at phải chạy"
    );

    let (changed_by, new_code): (String, String) = sqlx::query_as(
        "SELECT changed_by, new_data->>'code' FROM audit_logs \
         WHERE table_name = 'locations' AND action = 'UPDATE' AND record_id = $1",
    )
    .bind(kho.id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (changed_by.as_str(), new_code.as_str()),
        (actor.as_str(), "KHO09")
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn lists_filter_search_and_sort(pool: PgPool) {
    let r = repos(&pool);
    let k2 = r.location("KHO02").await;
    let k1 = r.location("KHO01").await;
    let tp1 = done(r.zone(k1.id, "TP", ZoneType::FinishedGood).await);
    let nl1 = done(r.zone(k1.id, "NL", ZoneType::RawMaterial).await);
    let tp2 = done(r.zone(k2.id, "TP", ZoneType::FinishedGood).await);
    for code in ["A-01", "A-02", "A-03"] {
        done(r.bin(tp1.id, code).await);
    }
    done(r.bin(nl1.id, "B-01").await);
    done(r.bin(tp2.id, "A-01").await);

    let codes = |zones: Vec<ZoneRecord>| {
        zones
            .into_iter()
            .map(|z| format!("{}/{}", z.location.code, z.code))
            .collect::<Vec<_>>()
    };
    let sorted = |keys: &[(ZoneSort, SortOrder)]| ZoneFilter {
        sort: keys.iter().map(|&(f, o)| SortKey::new(f, o)).collect(),
        ..zone_filter()
    };
    let zones = &r.zones;
    let list = |f: ZoneFilter| async move { zones.list(&f, ALL).await.unwrap() };

    let all = list(sorted(&[
        (ZoneSort::LocationCode, SortOrder::Asc),
        (ZoneSort::Code, SortOrder::Asc),
    ]))
    .await;
    assert_eq!(all.total, 3);
    assert_eq!(codes(all.items), ["KHO01/NL", "KHO01/TP", "KHO02/TP"]);
    let by_bins = list(sorted(&[(ZoneSort::BinCount, SortOrder::Desc)])).await;
    assert_eq!(
        by_bins
            .items
            .iter()
            .map(|z| z.bin_count)
            .collect::<Vec<_>>(),
        [3, 1, 1]
    );

    let only_k1 = list(ZoneFilter {
        location_id: Some(k1.id),
        ..zone_filter()
    })
    .await;
    assert_eq!(codes(only_k1.items), ["KHO01/NL", "KHO01/TP"]);
    let raw = list(ZoneFilter {
        zone_type: Some(ZoneType::RawMaterial),
        ..zone_filter()
    })
    .await;
    assert_eq!(codes(raw.items), ["KHO01/NL"]);
    // Tìm theo tên, không phân biệt hoa thường.
    let found = list(ZoneFilter {
        q: Some("khu tp".into()),
        ..zone_filter()
    })
    .await;
    assert_eq!(found.total, 2);

    // Vị trí: lọc theo kho / khu vực, sắp theo mã kho rồi mã vị trí, phân trang.
    let bins = r
        .bins
        .list(
            &BinFilter {
                sort: vec![
                    SortKey::new(BinSort::LocationCode, SortOrder::Desc),
                    SortKey::new(BinSort::ZoneCode, SortOrder::Asc),
                    SortKey::new(BinSort::Code, SortOrder::Asc),
                ],
                ..bin_filter()
            },
            PageRequest {
                page: 1,
                page_size: 2,
            },
        )
        .await
        .unwrap();
    assert_eq!(bins.total, 5);
    assert_eq!(
        bins.items
            .iter()
            .map(|b| format!("{}/{}/{}", b.location.code, b.zone.code, b.code))
            .collect::<Vec<_>>(),
        ["KHO02/TP/A-01", "KHO01/NL/B-01"]
    );
    let in_k1 = r
        .bins
        .list(
            &BinFilter {
                location_id: Some(k1.id),
                ..bin_filter()
            },
            ALL,
        )
        .await
        .unwrap();
    assert_eq!(in_k1.total, 4);
    let in_tp1 = r
        .bins
        .list(
            &BinFilter {
                zone_id: Some(tp1.id),
                q: Some("a-0".into()),
                ..bin_filter()
            },
            ALL,
        )
        .await
        .unwrap();
    assert_eq!(in_tp1.total, 3);

    let locations = r
        .locations
        .list(
            &LocationFilter {
                sort: vec![SortKey::new(LocationSort::ZoneCount, SortOrder::Desc)],
                ..location_filter()
            },
            ALL,
        )
        .await
        .unwrap();
    assert_eq!(
        locations
            .items
            .iter()
            .map(|l| (l.code.as_str(), l.zone_count, l.bin_count))
            .collect::<Vec<_>>(),
        [("KHO01", 2, 4), ("KHO02", 1, 1)]
    );
}
