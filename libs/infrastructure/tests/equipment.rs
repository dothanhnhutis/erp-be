use chrono::{DateTime, Duration, NaiveDate, Utc};
use domain::{
    entities::quality::equipment::{EquipmentContent, EquipmentKind, EquipmentLogKind},
    pagination::PageRequest,
    repositories::quality::{
        QualityRefusal,
        equipment::{EquipmentFilter, EquipmentRepo, NewEquipmentLog},
    },
};
use infrastructure::repositories::quality::equipment::PgEquipmentRepo;
use sqlx::PgPool;
use uuid::Uuid;

const PAGE: PageRequest = PageRequest {
    page: 1,
    page_size: 20,
};

async fn user(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO users (email, username, status, password_hash) \
         VALUES ($1 || '@test.vn', $1, 'ACTIVE', 'x') RETURNING id",
    )
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn scale(code: &str) -> EquipmentContent {
    EquipmentContent {
        code: code.into(),
        name: "Cân 30 kg".into(),
        kind: EquipmentKind::Instrument,
        location: Some("Phòng cân".into()),
        model: None,
        serial_no: None,
        limits: None,
        calibration_days: Some(365),
        maintenance_days: None,
        notes: None,
        is_active: true,
    }
}

fn log(kind: EquipmentLogKind, performed_at: DateTime<Utc>, passed: bool) -> NewEquipmentLog {
    NewEquipmentLog {
        kind,
        performed_at,
        details: "Đã làm".into(),
        reading: None,
        passed,
        next_due_on: None,
    }
}

fn vn_day(at: DateTime<Utc>) -> NaiveDate {
    (at + Duration::hours(7)).date_naive()
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn calibration_sets_the_next_due_date(pool: PgPool) {
    let worker = user(&pool, "worker").await;
    let checker = user(&pool, "checker").await;
    let repo = PgEquipmentRepo::new(pool.clone());
    let e = repo.create(scale("CAN-01"), worker).await.unwrap().unwrap();
    assert_eq!(e.calibration_due_on, Some(vn_day(e.created_at)));
    assert_eq!(e.maintenance_due_on, None);
    assert!(!e.overdue);
    assert_eq!(
        repo.create(scale("CAN-01"), worker)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::CodeTaken
    );

    let attention = || async {
        repo.list(
            &EquipmentFilter {
                attention: true,
                ..EquipmentFilter::default()
            },
            PAGE,
        )
        .await
        .unwrap()
        .total
    };
    let now = Utc::now();
    let long_ago = now - Duration::days(400);
    let add = |l| repo.add_log(e.id, l, worker);
    let old = add(log(EquipmentLogKind::Calibration, long_ago, true))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        old.calibration_due_on,
        Some(vn_day(long_ago) + Duration::days(365))
    );
    assert!(old.overdue);
    assert_eq!(attention().await, 1);

    let bad = add(log(
        EquipmentLogKind::Calibration,
        now - Duration::hours(2),
        false,
    ))
    .await
    .unwrap()
    .unwrap();
    assert!(bad.overdue && bad.faulty);
    let good = add(log(EquipmentLogKind::Calibration, now, true))
        .await
        .unwrap()
        .unwrap();
    assert!(!good.overdue && !good.faulty);
    assert_eq!(attention().await, 0);
    let clean = add(log(EquipmentLogKind::Cleaning, now, true))
        .await
        .unwrap()
        .unwrap();
    assert!(clean.last_cleaned_at.is_some());

    let logs = repo
        .logs(e.id, Some(EquipmentLogKind::Calibration), PAGE)
        .await
        .unwrap();
    assert_eq!(logs.total, 3);
    let last = logs.items[0].id;
    assert_eq!(
        repo.check_log(e.id, last, worker)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::SelfCheck
    );
    repo.check_log(e.id, last, checker).await.unwrap().unwrap();
    assert_eq!(
        repo.check_log(e.id, last, checker)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::LogChecked
    );
    assert_eq!(
        repo.check_log(Uuid::nil(), last, checker)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::LogNotFound
    );
    for sql in [
        "UPDATE equipment_logs SET details = 'x' WHERE id = $1",
        "DELETE FROM equipment_logs WHERE id = $1",
    ] {
        assert!(sqlx::query(sql).bind(last).execute(&pool).await.is_err());
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn edits_need_the_latest_revision(pool: PgPool) {
    let worker = user(&pool, "worker").await;
    let repo = PgEquipmentRepo::new(pool.clone());
    let e = repo.create(scale("CAN-01"), worker).await.unwrap().unwrap();
    repo.create(scale("CAN-02"), worker).await.unwrap().unwrap();
    let mut change = scale("CAN-01");
    change.is_active = false;
    let saved = repo
        .update(e.id, e.revision, change.clone(), worker)
        .await
        .unwrap()
        .unwrap();
    assert!(!saved.content.is_active);
    let again = |c, revision| repo.update(e.id, revision, c, worker);
    assert_eq!(
        again(change, e.revision).await.unwrap().unwrap_err(),
        QualityRefusal::Stale
    );
    assert_eq!(
        again(scale("CAN-02"), saved.revision)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::CodeTaken
    );
    assert_eq!(
        repo.update(Uuid::nil(), 1, scale("CAN-03"), worker)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::NotFound
    );
    assert_eq!(
        repo.add_log(
            Uuid::nil(),
            log(EquipmentLogKind::Cleaning, Utc::now(), true),
            worker
        )
        .await
        .unwrap()
        .unwrap_err(),
        QualityRefusal::NotFound
    );
    let active = EquipmentFilter {
        q: Some("cân 30".into()),
        kind: Some(EquipmentKind::Instrument),
        is_active: Some(true),
        attention: false,
    };
    assert_eq!(repo.list(&active, PAGE).await.unwrap().total, 1);
}
