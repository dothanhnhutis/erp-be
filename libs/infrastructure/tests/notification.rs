use std::time::Duration;

use domain::{
    entities::notification::{NotificationEntity, NotificationEvent, NotificationType},
    pagination::PageRequest,
    permissions::codes,
    repositories::notification::{
        NewNotification, NotificationCreated, NotificationDispatchRepo, NotificationFilter,
        NotificationPublisher, NotificationRepo,
    },
};
use infrastructure::{
    cache::connect::init_redis,
    messaging::notification_bus::{BusSignal, RedisNotificationPublisher, spawn_subscriber},
    repositories::notification::PgNotificationRepo,
    seed::system::sync_system,
};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

const PAGE: PageRequest = PageRequest {
    page: 1,
    page_size: 20,
};

struct Fx {
    pool: PgPool,
    repo: PgNotificationRepo,
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        Self {
            repo: PgNotificationRepo::new(pool.clone()),
            pool,
        }
    }

    async fn user(&self, name: &str, status: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO users (email, username, status, password_hash, deactivated_at) \
             VALUES ($1 || '@test.vn', $1, $2, 'x', \
                     CASE WHEN $2 = 'DEACTIVATED' THEN now() END) RETURNING id",
        )
        .bind(name)
        .bind(status)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn role(&self, name: &str, status: &str, perms: &[&str], users: &[Uuid]) {
        let role: Uuid =
            sqlx::query_scalar("INSERT INTO roles (name, status) VALUES ($1, $2) RETURNING id")
                .bind(name)
                .bind(status)
                .fetch_one(&self.pool)
                .await
                .unwrap();
        sqlx::query(
            "INSERT INTO role_permissions (role_id, permission_id) \
             SELECT $1, id FROM permissions WHERE code = ANY($2)",
        )
        .bind(role)
        .bind(perms)
        .execute(&self.pool)
        .await
        .unwrap();
        for user in users {
            sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
                .bind(user)
                .bind(role)
                .execute(&self.pool)
                .await
                .unwrap();
        }
    }

    async fn count(&self, sql: &'static str, id: Uuid) -> i64 {
        sqlx::query_scalar(sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn email_jobs(&self, id: Uuid) -> i64 {
        self.count(
            "SELECT count(*) FROM outbox_events \
             WHERE topic = 'email.notification' AND payload->>'notification_id' = $1::TEXT",
            id,
        )
        .await
    }

    async fn recipients(&self, id: Uuid) -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT user_id FROM notification_recipients WHERE notification_id = $1 \
             ORDER BY user_id",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn notify(
        &self,
        kind: NotificationType,
        actor: Option<Uuid>,
    ) -> (Uuid, NotificationCreated) {
        let n = new(kind, actor);
        let created = self.repo.create(&n).await.unwrap();
        (n.id, created)
    }
}

fn new(kind: NotificationType, actor: Option<Uuid>) -> NewNotification {
    NewNotification {
        id: Uuid::now_v7(),
        kind,
        severity: kind.severity(),
        title: format!("{} – tiêu đề", kind.as_str()),
        body: "nội dung".into(),
        entity: Some((NotificationEntity::GoodsReceipt, Uuid::now_v7())),
        data: json!({"doc_number": "GR2611-0001"}),
        actor_id: actor,
    }
}

fn sorted(mut ids: Vec<Uuid>) -> Vec<Uuid> {
    ids.sort();
    ids
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn creates_once_for_active_users_with_the_permission(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let actor = fx.user("actor", "ACTIVE").await;
    let qc1 = fx.user("qc1", "ACTIVE").await;
    let qc2 = fx.user("qc2", "ACTIVE").await;
    let off = fx.user("off", "DEACTIVATED").await;
    let pending = fx.user("pending", "PENDING_PASSWORD").await;
    let deleted = fx.user("deleted", "ACTIVE").await;
    let via_dead_role = fx.user("dead_role", "ACTIVE").await;
    let no_perm = fx.user("kho", "ACTIVE").await;
    sqlx::query("UPDATE users SET deleted_at = now() WHERE id = $1")
        .bind(deleted)
        .execute(&fx.pool)
        .await
        .unwrap();
    fx.role(
        "QC",
        "ACTIVE",
        &[codes::LOT_QC, codes::STOCK_VIEW],
        &[actor, qc1, qc2, off, pending, deleted],
    )
    .await;
    fx.role("QC phụ", "ACTIVE", &[codes::LOT_QC], &[qc1]).await;
    fx.role("QC cũ", "DEACTIVATED", &[codes::LOT_QC], &[via_dead_role])
        .await;
    fx.role("Kho", "ACTIVE", &[codes::GOODS_RECEIPT_VIEW], &[no_perm])
        .await;

    let n = new(NotificationType::LotQcPending, Some(actor));
    assert_eq!(
        fx.repo.create(&n).await.unwrap(),
        NotificationCreated::Created {
            recipients: 2,
            email_queued: true
        }
    );
    assert_eq!(fx.recipients(n.id).await, sorted(vec![qc1, qc2]));
    assert_eq!(fx.email_jobs(n.id).await, 1);
    let (severity, created_by): (String, Option<Uuid>) =
        sqlx::query_as("SELECT severity, created_by FROM notifications WHERE id = $1")
            .bind(n.id)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    assert_eq!((severity.as_str(), created_by), ("WARNING", Some(actor)));

    fx.role("QC mới", "ACTIVE", &[codes::LOT_QC], &[no_perm])
        .await;
    assert_eq!(
        fx.repo.create(&n).await.unwrap(),
        NotificationCreated::AlreadyExists
    );
    assert_eq!(fx.recipients(n.id).await, sorted(vec![qc1, qc2]));
    assert_eq!(fx.email_jobs(n.id).await, 1);

    let (id, created) = fx.notify(NotificationType::PoConfirmed, Some(actor)).await;
    assert_eq!(created, NotificationCreated::NoRecipients);
    assert_eq!(
        fx.count("SELECT count(*) FROM notifications WHERE id = $1", id)
            .await,
        0
    );

    fx.role("Thủ kho", "ACTIVE", &[codes::GOODS_RECEIPT_CREATE], &[qc1])
        .await;
    let (id, created) = fx.notify(NotificationType::PoConfirmed, None).await;
    assert_eq!(
        created,
        NotificationCreated::Created {
            recipients: 1,
            email_queued: false
        }
    );
    assert_eq!(fx.email_jobs(id).await, 0);
    fx.repo
        .set_preferences(qc1, &[(NotificationType::PoConfirmed, true)], "TEST")
        .await
        .unwrap();
    let (id, created) = fx.notify(NotificationType::PoConfirmed, None).await;
    assert!(matches!(
        created,
        NotificationCreated::Created {
            email_queued: true,
            ..
        }
    ));
    assert_eq!(fx.email_jobs(id).await, 1);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn emails_go_once_to_recipients_who_keep_email_on(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let qc1 = fx.user("qc1", "ACTIVE").await;
    let qc2 = fx.user("qc2", "ACTIVE").await;
    let qc3 = fx.user("qc3", "ACTIVE").await;
    fx.role("QC", "ACTIVE", &[codes::LOT_QC], &[qc1, qc2, qc3])
        .await;
    fx.repo
        .set_preferences(qc2, &[(NotificationType::LotQcPending, false)], "TEST")
        .await
        .unwrap();
    let (id, _) = fx.notify(NotificationType::LotQcPending, None).await;

    sqlx::query("UPDATE users SET status = 'DEACTIVATED', deactivated_at = now() WHERE id = $1")
        .bind(qc3)
        .execute(&fx.pool)
        .await
        .unwrap();
    let pending = fx.repo.pending_emails(id).await.unwrap().unwrap();
    assert_eq!(pending.notification.id, id);
    assert_eq!(pending.notification.kind, NotificationType::LotQcPending);
    let to: Vec<_> = pending
        .recipients
        .iter()
        .map(|r| r.email.as_str())
        .collect();
    assert_eq!(to, ["qc1@test.vn"]);
    assert_eq!(pending.recipients[0].username.as_deref(), Some("qc1"));

    fx.repo.mark_emailed(id, qc1).await.unwrap();
    assert!(
        fx.repo
            .pending_emails(id)
            .await
            .unwrap()
            .unwrap()
            .recipients
            .is_empty()
    );
    assert!(
        fx.repo
            .pending_emails(Uuid::now_v7())
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn inbox_only_touches_own_notifications(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let me = fx.user("me", "ACTIVE").await;
    let other = fx.user("other", "ACTIVE").await;
    let kho = fx.user("kho", "ACTIVE").await;
    fx.role("QC", "ACTIVE", &[codes::LOT_QC], &[me, other])
        .await;
    fx.role("Kho", "ACTIVE", &[codes::GOODS_RECEIPT_CREATE], &[me, kho])
        .await;
    let (qc_a, _) = fx.notify(NotificationType::LotQcPending, Some(kho)).await;
    let (po, _) = fx.notify(NotificationType::PoConfirmed, Some(kho)).await;
    let (qc_b, _) = fx.notify(NotificationType::LotQcPending, Some(kho)).await;
    let (not_mine, _) = fx.notify(NotificationType::PoConfirmed, Some(me)).await;

    let all = |unread_only, kind| NotificationFilter { unread_only, kind };
    let page = fx.repo.list(me, &all(false, None), PAGE).await.unwrap();
    assert_eq!(page.total, 3);
    let ids: Vec<_> = page.items.iter().map(|n| n.id).collect();
    assert_eq!(ids, [qc_b, po, qc_a], "mới nhất trước");
    let first = &page.items[0];
    assert_eq!(first.created_by.as_ref().map(|a| a.id), Some(kho));
    assert_eq!(
        first.created_by.as_ref().unwrap().username.as_deref(),
        Some("kho")
    );
    assert_eq!(
        first.entity.map(|(t, _)| t),
        Some(NotificationEntity::GoodsReceipt)
    );
    assert_eq!(first.data["doc_number"], "GR2611-0001");
    let qc_only = fx
        .repo
        .list(me, &all(false, Some(NotificationType::LotQcPending)), PAGE)
        .await
        .unwrap();
    assert_eq!(qc_only.total, 2);

    assert_eq!(fx.repo.mark_read(me, po).await.unwrap(), Some(true));
    assert_eq!(fx.repo.mark_read(me, po).await.unwrap(), Some(false));
    assert_eq!(fx.repo.mark_read(me, not_mine).await.unwrap(), None);
    assert_eq!(fx.repo.unread_count(me).await.unwrap(), 2);
    let unread = fx.repo.list(me, &all(true, None), PAGE).await.unwrap();
    assert_eq!(unread.total, 2);
    assert!(unread.items.iter().all(|n| n.read_at.is_none()));
    let read = fx.repo.list(me, &all(false, None), PAGE).await.unwrap();
    assert!(read.items[1].read_at.is_some());

    assert_eq!(fx.repo.mark_all_read(me).await.unwrap(), 2);
    assert_eq!(fx.repo.mark_all_read(me).await.unwrap(), 0);
    let stranger = Uuid::now_v7();
    let counts = fx
        .repo
        .unread_counts(&[me, other, kho, stranger])
        .await
        .unwrap();
    assert_eq!(counts, [(me, 0), (other, 2), (kho, 1), (stranger, 0)]);

    let since: Vec<_> = fx
        .repo
        .since(me, qc_a, 50)
        .await
        .unwrap()
        .into_iter()
        .map(|n| n.id)
        .collect();
    assert_eq!(since, [po, qc_b]);
    let since = fx.repo.since(me, qc_a, 1).await.unwrap();
    assert_eq!(since.len(), 1);
    assert!(fx.repo.since(me, qc_b, 50).await.unwrap().is_empty());

    let (record, users) = fx
        .repo
        .for_push(qc_b, &[other, kho, stranger])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.id, qc_b);
    assert!(record.read_at.is_none());
    assert_eq!(users, [other]);
    assert!(fx.repo.for_push(qc_b, &[kho]).await.unwrap().is_none());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn recall_removes_only_unread_notifications_of_the_document(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let (reader, waiting) = (
        fx.user("doc-roi", "ACTIVE").await,
        fx.user("chua-doc", "ACTIVE").await,
    );
    fx.role("QC", "ACTIVE", &[codes::LOT_QC], &[reader, waiting])
        .await;
    let document = Uuid::now_v7();
    let entity = NotificationEntity::GoodsReceipt;
    let mut ids = Vec::new();
    for entity_id in [document, document, Uuid::now_v7()] {
        let n = NewNotification {
            entity: Some((entity, entity_id)),
            ..new(NotificationType::LotQcPending, None)
        };
        assert!(matches!(
            fx.repo.create(&n).await.unwrap(),
            NotificationCreated::Created { recipients: 2, .. }
        ));
        ids.push(n.id);
    }
    assert_eq!(fx.repo.mark_read(reader, ids[0]).await.unwrap(), Some(true));

    let affected = fx.repo.recall(entity, document).await.unwrap();
    assert_eq!(affected, sorted(vec![reader, waiting]));
    assert_eq!(fx.recipients(ids[0]).await, [reader]);
    assert!(fx.recipients(ids[1]).await.is_empty());
    assert!(fx.repo.pending_emails(ids[1]).await.unwrap().is_none());
    assert_eq!(fx.recipients(ids[2]).await.len(), 2);
    assert_eq!(fx.repo.unread_count(waiting).await.unwrap(), 1);

    assert!(fx.repo.recall(entity, document).await.unwrap().is_empty());
    assert!(
        fx.repo
            .recall(NotificationEntity::PurchaseOrder, document)
            .await
            .unwrap()
            .is_empty()
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn preferences_upsert_per_type(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let me = fx.user("me", "ACTIVE").await;
    assert!(fx.repo.preferences(me).await.unwrap().is_empty());
    fx.repo
        .set_preferences(
            me,
            &[
                (NotificationType::LotQcPending, false),
                (NotificationType::PoConfirmed, true),
            ],
            &me.to_string(),
        )
        .await
        .unwrap();
    fx.repo
        .set_preferences(
            me,
            &[(NotificationType::LotQcPending, true)],
            &me.to_string(),
        )
        .await
        .unwrap();
    assert_eq!(
        fx.repo.preferences(me).await.unwrap(),
        [
            (NotificationType::LotQcPending, true),
            (NotificationType::PoConfirmed, true)
        ]
    );
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE table_name = 'notification_preferences'",
    )
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert!(audited >= 2, "{audited}");
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn schema_rejects_bad_types_and_half_entities(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let insert = |kind: &'static str, entity_type: Option<&'static str>, entity: Option<Uuid>| {
        let pool = fx.pool.clone();
        async move {
            sqlx::query(
                "INSERT INTO notifications (id, type, severity, title, body, entity_type, entity_id) \
                 VALUES (uuidv7(), $1, 'INFO', 't', 'b', $2, $3)",
            )
            .bind(kind)
            .bind(entity_type)
            .bind(entity)
            .execute(&pool)
            .await
        }
    };
    assert!(insert("NOPE", None, None).await.is_err());
    assert!(
        insert("PO_CONFIRMED", Some("PURCHASE_ORDER"), None)
            .await
            .is_err()
    );
    assert!(
        insert("PO_CONFIRMED", None, Some(Uuid::now_v7()))
            .await
            .is_err()
    );
    assert!(
        insert("PO_CONFIRMED", Some("INVOICE"), Some(Uuid::now_v7()))
            .await
            .is_err()
    );
    assert!(insert("PO_CONFIRMED", None, None).await.is_ok());
}

#[tokio::test]
async fn every_subscriber_receives_published_events() {
    let url = std::env::var("REDIS_URL").expect("cần REDIS_URL để chạy test pub/sub");
    let (stop_tx, stop) = tokio::sync::watch::channel(false);
    let mut a = spawn_subscriber(&url, stop.clone()).unwrap();
    let mut b = spawn_subscriber(&url, stop.clone()).unwrap();
    let publisher = RedisNotificationPublisher::new(init_redis(&url).await.unwrap());

    let warmup = Uuid::now_v7();
    let mut ready = (false, false);
    for _ in 0..50 {
        publisher
            .publish(NotificationEvent::Read { user_id: warmup })
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        while let Ok(signal) = a.try_recv() {
            ready.0 |= signal == BusSignal::Event(NotificationEvent::Read { user_id: warmup });
        }
        while let Ok(signal) = b.try_recv() {
            ready.1 |= signal == BusSignal::Event(NotificationEvent::Read { user_id: warmup });
        }
        if ready == (true, true) {
            break;
        }
    }
    assert_eq!(ready, (true, true), "subscriber chưa sẵn sàng");

    let id = Uuid::now_v7();
    publisher
        .publish(NotificationEvent::Created { id })
        .await
        .unwrap();
    for rx in [&mut a, &mut b] {
        let got = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Some(BusSignal::Event(NotificationEvent::Created { id: got })) => break got,
                    Some(_) => continue,
                    None => panic!("kênh đóng"),
                }
            }
        })
        .await
        .expect("không nhận được message");
        assert_eq!(got, id);
    }

    stop_tx.send(true).unwrap();
    for rx in [&mut a, &mut b] {
        let closed = tokio::time::timeout(Duration::from_secs(5), async {
            while rx.recv().await.is_some() {}
        })
        .await;
        assert!(closed.is_ok(), "subscriber không dừng");
    }
}
