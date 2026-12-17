use chrono::{DateTime, Datelike, Duration, TimeZone, Utc};
use domain::{
    entities::audit_log::{AUDIT_TABLES, AuditAction, SEEDER_ACTOR, SYSTEM_ACTOR},
    repositories::audit_log::{AuditActorFilter, AuditCursor, AuditLogFilter, AuditLogRepo},
};
use infrastructure::{
    postgres::tx::begin_as,
    repositories::audit_log::{PgAuditLogRepo, push_page_query},
};
use sqlx::{PgPool, Postgres, QueryBuilder};
use uuid::Uuid;

fn filter() -> AuditLogFilter {
    AuditLogFilter {
        table_name: None,
        record_id: None,
        action: None,
        changed_by: None,
        transaction_id: None,
        from: Utc::now() - Duration::days(7),
        until: Utc::now() + Duration::days(1),
    }
}

fn on(table: &str) -> AuditLogFilter {
    AuditLogFilter {
        table_name: Some(table.into()),
        ..filter()
    }
}

fn month_start() -> DateTime<Utc> {
    let today = Utc::now();
    Utc.with_ymd_and_hms(today.year(), today.month(), 1, 0, 0, 0)
        .unwrap()
}

async fn clear(pool: &PgPool) {
    sqlx::query("DELETE FROM audit_logs")
        .execute(pool)
        .await
        .unwrap();
}

async fn user(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO users (email, username, status, password_hash) \
         VALUES ($1 || '@test.vn', $1, 'ACTIVE', 'bi-mat') RETURNING id",
    )
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn log_at(pool: &PgPool, at: DateTime<Utc>, rows: i32) {
    sqlx::query(
        "INSERT INTO audit_logs (table_name, record_id, action, new_data, changed_by, \
                                 transaction_id, changed_at) \
         SELECT 'demo', n::TEXT, 'UPDATE', '{\"qty\": 1}', 'SYSTEM', 'tx-demo', $1 \
         FROM generate_series(1, $2) n",
    )
    .bind(at)
    .bind(rows)
    .execute(pool)
    .await
    .unwrap();
}

async fn walk(repo: &PgAuditLogRepo, filter: &AuditLogFilter, limit: u32) -> Vec<AuditCursor> {
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let page = repo.list(filter, after, limit).await.unwrap();
        assert!(page.items.len() <= limit as usize);
        seen.extend(page.items.iter().map(|r| AuditCursor {
            changed_at: r.changed_at,
            id: r.id,
        }));
        match page.next {
            Some(next) => {
                assert_eq!(page.items.len(), limit as usize);
                assert_eq!(seen.last(), Some(&next));
                after = Some(next);
            }
            None => return seen,
        }
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn filters_by_table_record_action_actor_and_time(pool: PgPool) {
    let an = user(&pool, "an").await;
    let binh = user(&pool, "binh").await;
    clear(&pool).await;

    let mut tx = begin_as(&pool, &an.to_string()).await.unwrap();
    let vendor: Uuid = sqlx::query_scalar(
        "INSERT INTO vendors (code, name) VALUES ('V1', 'Hoá chất Á Châu') RETURNING id",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut tx = begin_as(&pool, &binh.to_string()).await.unwrap();
    sqlx::query("UPDATE vendors SET phone = '0901', notes = 'x' WHERE id = $1")
        .bind(vendor)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO locations (code, name) VALUES ('K1', 'Kho 1')")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let repo = PgAuditLogRepo::new(pool.clone());
    let list = async |f: AuditLogFilter| repo.list(&f, None, 100).await.unwrap().items;

    assert_eq!(list(filter()).await.len(), 3);
    let vendors = list(on("vendors")).await;
    assert_eq!(vendors.len(), 2);
    let update = &vendors[0];
    assert_eq!(update.action, AuditAction::Update);
    assert_eq!(update.record_id, vendor.to_string());
    assert_eq!(update.record_label.as_deref(), Some("V1 · Hoá chất Á Châu"));
    assert_eq!(update.changed_by.as_ref().unwrap().id, binh);
    assert!(!update.is_system);
    assert!(update.changed_fields.contains(&"phone".to_owned()));
    assert!(!update.changed_fields.contains(&"code".to_owned()));
    assert_eq!(vendors[1].action, AuditAction::Insert);

    let by_an = list(AuditLogFilter {
        changed_by: Some(AuditActorFilter::User(an)),
        ..filter()
    })
    .await;
    assert_eq!(by_an.len(), 1);
    assert_eq!(by_an[0].id, vendors[1].id);

    let updates = list(AuditLogFilter {
        action: Some(AuditAction::Update),
        record_id: Some(vendor.to_string()),
        ..filter()
    })
    .await;
    assert_eq!(updates.len(), 1);

    let same_transaction = list(AuditLogFilter {
        transaction_id: update.transaction_id.clone(),
        ..filter()
    })
    .await;
    let mut tables: Vec<&str> = same_transaction
        .iter()
        .map(|r| r.table_name.as_str())
        .collect();
    tables.sort_unstable();
    assert_eq!(tables, ["locations", "vendors"]);

    let past = list(AuditLogFilter {
        until: Utc::now() - Duration::hours(1),
        ..filter()
    })
    .await;
    assert!(past.is_empty());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn cursor_neither_repeats_nor_skips_rows_of_the_same_moment(pool: PgPool) {
    clear(&pool).await;
    let start = month_start();
    let last_month = start - Duration::milliseconds(1);
    log_at(&pool, start, 7).await;
    log_at(&pool, last_month, 6).await;
    log_at(&pool, last_month - Duration::days(1), 1).await;
    log_at(&pool, start + Duration::milliseconds(1), 2).await;

    let partitions: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT tableoid) FROM audit_logs WHERE table_name = 'demo'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(partitions, 2);

    let filter = AuditLogFilter {
        from: start - Duration::days(5),
        until: start + Duration::days(5),
        ..on("demo")
    };
    let expected: Vec<(Uuid, DateTime<Utc>)> = sqlx::query_as(
        "SELECT id, changed_at FROM audit_logs WHERE table_name = 'demo' \
         ORDER BY changed_at DESC, id DESC",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(expected.len(), 16);
    let repo = PgAuditLogRepo::new(pool);
    for limit in [1, 2, 3, 4, 8, 15, 16, 100] {
        let seen: Vec<(Uuid, DateTime<Utc>)> = walk(&repo, &filter, limit)
            .await
            .into_iter()
            .map(|c| (c.id, c.changed_at))
            .collect();
        assert_eq!(seen, expected, "limit {limit}");
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn page_query_only_touches_partitions_inside_the_period(pool: PgPool) {
    let start = month_start();
    let filter = AuditLogFilter {
        from: start + Duration::days(2),
        until: start + Duration::days(3),
        ..filter()
    };
    let mut qb = QueryBuilder::<Postgres>::new("EXPLAIN ");
    push_page_query(&mut qb, &filter, None, 51);
    let plan: Vec<String> = qb.build_query_scalar().fetch_all(&pool).await.unwrap();
    let plan = plan.join("\n");
    let current = format!("audit_logs_p{}", start.format("%Y%m%d"));
    assert!(plan.contains(&current), "{plan}");
    assert!(
        !plan.contains("audit_logs_default") && !plan.contains("Append"),
        "{plan}"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn system_actions_are_marked_and_can_be_filtered(pool: PgPool) {
    let an = user(&pool, "an").await;
    clear(&pool).await;
    let unknown = Uuid::now_v7();
    for (code, actor) in [
        ("K1", SYSTEM_ACTOR.to_owned()),
        ("K2", SEEDER_ACTOR.to_owned()),
        ("K3", an.to_string()),
        ("K4", unknown.to_string()),
    ] {
        let mut tx = begin_as(&pool, &actor).await.unwrap();
        sqlx::query("INSERT INTO locations (code, name) VALUES ($1, 'Kho')")
            .bind(code)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let repo = PgAuditLogRepo::new(pool);
    let all = repo.list(&filter(), None, 100).await.unwrap().items;
    let mut marks: Vec<(String, bool, Option<Uuid>)> = all
        .into_iter()
        .map(|r| {
            (
                r.record_label.unwrap(),
                r.is_system,
                r.changed_by.map(|u| u.id),
            )
        })
        .collect();
    marks.sort();
    assert_eq!(
        marks,
        [
            ("K1 · Kho".to_owned(), true, None),
            ("K2 · Kho".to_owned(), true, None),
            ("K3 · Kho".to_owned(), false, Some(an)),
            ("K4 · Kho".to_owned(), false, None),
        ]
    );

    let system = repo
        .list(
            &AuditLogFilter {
                changed_by: Some(AuditActorFilter::System),
                ..filter()
            },
            None,
            100,
        )
        .await
        .unwrap()
        .items;
    assert_eq!(system.len(), 2);
    assert!(system.iter().all(|r| r.is_system && r.changed_by.is_none()));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn labels_follow_parents_and_survive_deletion(pool: PgPool) {
    let an = user(&pool, "an").await;
    let (vendor, item): (Uuid, Uuid) = sqlx::query_as(
        "WITH u AS (INSERT INTO uoms (code, name, dimension) VALUES ('DV', 'Đơn vị', 'PACK') \
                    RETURNING id), \
              v AS (INSERT INTO vendors (code, name) VALUES ('V1', 'NCC 1') RETURNING id), \
              i AS (INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, \
                                       requires_qc, is_stock_tracked) \
                    SELECT 'GLY', 'Glycerin', 'RAW_MATERIAL', u.id, TRUE, TRUE, TRUE \
                    FROM u RETURNING id) \
         SELECT v.id, i.id FROM v, i",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO vendor_items (vendor_id, item_id) VALUES ($1, $2)")
        .bind(vendor)
        .bind(item)
        .execute(&pool)
        .await
        .unwrap();
    let order: Uuid = sqlx::query_scalar(
        "INSERT INTO purchase_orders (po_number, vendor_id, order_date, created_by) \
         VALUES ('PO2612-0001', $1, '2026-12-17', $2) RETURNING id",
    )
    .bind(vendor)
    .bind(an)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO purchase_order_lines (po_id, line_no, item_id, uom_id, uom_code, uom_name, \
                                           conversion_factor, ordered_qty, unit_price) \
         SELECT $1, 3, i.id, i.base_uom_id, 'KG', 'Kilogam', 1, 5, 1000 FROM items i WHERE i.id = $2",
    )
    .bind(order)
    .bind(item)
    .execute(&pool)
    .await
    .unwrap();

    let repo = PgAuditLogRepo::new(pool.clone());
    let label = async |table: &str| {
        repo.list(&on(table), None, 1)
            .await
            .unwrap()
            .items
            .remove(0)
            .record_label
    };
    assert_eq!(label("purchase_orders").await.unwrap(), "PO2612-0001");
    assert_eq!(
        label("purchase_order_lines").await.unwrap(),
        "PO2612-0001 · dòng 3"
    );
    assert_eq!(
        label("vendor_items").await.unwrap(),
        "V1 · NCC 1 · GLY · Glycerin"
    );

    sqlx::query("DELETE FROM purchase_order_lines WHERE po_id = $1")
        .bind(order)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM purchase_orders WHERE id = $1")
        .bind(order)
        .execute(&pool)
        .await
        .unwrap();
    let deleted = repo
        .list(
            &AuditLogFilter {
                action: Some(AuditAction::Delete),
                ..on("purchase_orders")
            },
            None,
            10,
        )
        .await
        .unwrap()
        .items;
    assert_eq!(deleted[0].record_label.as_deref(), Some("PO2612-0001"));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn detail_needs_the_right_moment_and_hides_secrets(pool: PgPool) {
    let an = user(&pool, "an").await;
    sqlx::query(
        "INSERT INTO audit_logs (table_name, record_id, action, old_data, new_data, changed_by) \
         VALUES ('demo', 'a:b', 'UPDATE', '{\"api_token\": \"cu-lo-ra\", \"qty\": 1}', \
                 '{\"api_token\": \"moi-lo-ra\", \"qty\": 2}', 'SYSTEM')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let repo = PgAuditLogRepo::new(pool);
    let created = repo
        .list(&on("users"), None, 1)
        .await
        .unwrap()
        .items
        .remove(0);
    assert_eq!(created.record_id, an.to_string());
    assert!(
        repo.find(created.id, created.changed_at + Duration::milliseconds(1))
            .await
            .unwrap()
            .is_none()
    );
    let detail = repo
        .find(created.id, created.changed_at)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.record, created);
    assert!(detail.old_data.is_none());
    assert!(!detail.new_data.unwrap().to_string().contains("bi-mat"));

    let entry = repo
        .list(&on("demo"), None, 1)
        .await
        .unwrap()
        .items
        .remove(0);
    assert_eq!(entry.record_label, None);
    assert_eq!(entry.changed_fields, ["api_token", "qty"]);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn every_audited_table_has_a_vietnamese_label(pool: PgPool) {
    let audited: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT c.relname::TEXT FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
         WHERE t.tgname LIKE 'trg_audit_ins_del_%' AND NOT c.relispartition",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(!audited.is_empty());
    let missing: Vec<String> = audited
        .into_iter()
        .filter(|name| !AUDIT_TABLES.iter().any(|t| t.name == name))
        .collect();
    assert!(
        missing.is_empty(),
        "thêm nhãn vào AUDIT_TABLES (domain/entities/audit_log.rs): {missing:?}"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn label_columns_exist_in_the_schema(pool: PgPool) {
    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT table_name::TEXT, column_name::TEXT FROM information_schema.columns \
         WHERE table_schema = 'public'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut missing = Vec::new();
    for table in AUDIT_TABLES {
        if !columns.iter().any(|(t, _)| t == table.name) {
            continue;
        }
        let used = table
            .parts
            .iter()
            .flat_map(|p| p.columns())
            .chain(table.keys.iter().copied());
        for column in used {
            if !columns.iter().any(|(t, c)| t == table.name && c == column) {
                missing.push(format!("{}.{column}", table.name));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "AUDIT_TABLES trỏ tới cột không có: {missing:?}"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn audit_log_is_kept_for_five_years(pool: PgPool) {
    let (retention, keep): (String, bool) = sqlx::query_as(
        "SELECT retention, retention_keep_table FROM partman.part_config \
         WHERE parent_table = 'public.audit_logs'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((retention.as_str(), keep), ("5 years", false));
}
