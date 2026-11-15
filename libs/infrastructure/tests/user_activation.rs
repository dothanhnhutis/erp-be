//! Tạo user chờ kích hoạt (outbox) + token kích hoạt dùng một lần.
//! Chạy: cargo test -p infrastructure --test user_activation  (cần DATABASE_URL, user có quyền CREATE DATABASE)

use chrono::{Duration, Utc};
use domain::{
    entities::{
        password_token::PasswordTokenKind::Init,
        user::{NewPendingUser, UserStatus},
    },
    outbox::OutboxMessage,
    repositories::{
        EmailThrottle, FK_USER_ROLES_ROLE, PasswordTokenRepo, RepoError, UserEmailEnqueue,
        UserRepo,
    },
};
use infrastructure::repositories::{
    password_token_repo::PgPasswordTokenRepo, user_repo::PgUserRepo,
};
use sqlx::PgPool;
use uuid::Uuid;

const FAKE_PASSWORD_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA";

fn new_user(email: &str, role_ids: Vec<Uuid>) -> (NewPendingUser, OutboxMessage) {
    let id = Uuid::now_v7();
    (
        NewPendingUser {
            id,
            email: email.to_owned(),
            username: Some("Tên admin đặt".to_owned()),
            role_ids,
        },
        OutboxMessage {
            topic: "email.activation",
            payload: format!(r#"{{"user_id":"{id}"}}"#),
        },
    )
}

async fn create_pending(pool: &PgPool, email: &str) -> Uuid {
    let (user, outbox) = new_user(email, vec![]);
    PgUserRepo::new(pool.clone())
        .create_pending(user, "TEST", outbox)
        .await
        .unwrap()
        .id
}

async fn count(pool: &PgPool, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn create_pending_writes_user_and_outbox_together(pool: PgPool) {
    let id = create_pending(&pool, "a@erp.vn").await;

    let (topic, user_id): (String, String) =
        sqlx::query_as("SELECT topic, payload->>'user_id' FROM outbox_events")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(topic, "email.activation");
    assert_eq!(user_id, id.to_string());

    let (status, username): (String, Option<String>) =
        sqlx::query_as("SELECT status, username FROM users WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "PENDING_PASSWORD");
    assert_eq!(username.as_deref(), Some("Tên admin đặt"));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn unknown_role_rolls_back_everything(pool: PgPool) {
    let (user, outbox) = new_user("a@erp.vn", vec![Uuid::now_v7()]);
    let err = PgUserRepo::new(pool.clone())
        .create_pending(user, "TEST", outbox)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, RepoError::ForeignKeyViolation(c) if c == FK_USER_ROLES_ROLE),
        "{err:?}"
    );
    assert_eq!(count(&pool, "users").await, 0);
    assert_eq!(count(&pool, "outbox_events").await, 0);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn duplicate_email_is_rejected_case_insensitively(pool: PgPool) {
    create_pending(&pool, "a@erp.vn").await;
    let (user, outbox) = new_user("A@ERP.vn", vec![]);
    let err = PgUserRepo::new(pool.clone())
        .create_pending(user, "TEST", outbox)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, RepoError::UniqueViolation(c) if c == "idx_users_email_unique"),
        "{err:?}"
    );
    assert_eq!(count(&pool, "outbox_events").await, 1);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn activation_token_is_single_use_and_revokes_siblings(pool: PgPool) {
    let id = create_pending(&pool, "a@erp.vn").await;
    let tokens = PgPasswordTokenRepo::new(pool.clone());
    let in_1h = Utc::now() + Duration::hours(1);

    // worker retry → 2 token cùng hợp lệ
    assert!(tokens.issue(Init, id, "hash-a", in_1h).await.unwrap());
    assert!(tokens.issue(Init, id, "hash-b", in_1h).await.unwrap());
    let pending = tokens
        .find_user_by_token(Init, "hash-a")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (pending.id, pending.username.as_deref()),
        (id, Some("Tên admin đặt"))
    );

    assert!(
        tokens
            .activate_with_init_token("hash-a", FAKE_PASSWORD_HASH, "Tên tôi chọn")
            .await
            .unwrap()
    );
    // dùng lại → từ chối; token còn lại cũng bị vô hiệu
    assert!(
        !tokens
            .activate_with_init_token("hash-a", FAKE_PASSWORD_HASH, "Tên tôi chọn")
            .await
            .unwrap()
    );
    assert!(
        tokens
            .find_user_by_token(Init, "hash-b")
            .await
            .unwrap()
            .is_none()
    );

    let (status, username): (String, Option<String>) =
        sqlx::query_as("SELECT status, username FROM users WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "ACTIVE");
    assert_eq!(username.as_deref(), Some("Tên tôi chọn"));

    // đã ACTIVE → không cấp token kích hoạt nữa
    assert!(!tokens.issue(Init, id, "hash-c", in_1h).await.unwrap());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn expired_token_cannot_activate(pool: PgPool) {
    let id = create_pending(&pool, "a@erp.vn").await;
    let tokens = PgPasswordTokenRepo::new(pool.clone());

    assert!(
        tokens
            .issue(Init, id, "hash-old", Utc::now() - Duration::minutes(1))
            .await
            .unwrap()
    );
    assert!(
        tokens
            .find_user_by_token(Init, "hash-old")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        !tokens
            .activate_with_init_token("hash-old", FAKE_PASSWORD_HASH, "A")
            .await
            .unwrap()
    );
}

fn activation_outbox(user_id: Uuid) -> OutboxMessage {
    OutboxMessage {
        topic: "email.activation",
        payload: format!(r#"{{"user_id":"{user_id}"}}"#),
    }
}

async fn resend(pool: &PgPool, user_id: Uuid, cooldown_secs: i64) -> UserEmailEnqueue {
    PgUserRepo::new(pool.clone())
        .enqueue_user_email(
            user_id,
            UserStatus::PendingPassword,
            "TEST",
            activation_outbox(user_id),
            EmailThrottle {
                min_interval_secs: cooldown_secs,
                max_per_day: None,
            },
        )
        .await
        .unwrap()
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn resend_right_after_create_is_too_soon(pool: PgPool) {
    let id = create_pending(&pool, "a@erp.vn").await;

    // Event lúc tạo user cũng tính vào cooldown.
    match resend(&pool, id, 60).await {
        UserEmailEnqueue::TooSoon { retry_after_secs } => {
            assert!((1..=60).contains(&retry_after_secs), "{retry_after_secs}");
        }
        other => panic!("cần TooSoon, nhận {other:?}"),
    }
    assert_eq!(count(&pool, "outbox_events").await, 1);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn resend_after_cooldown_enqueues_another_job(pool: PgPool) {
    let id = create_pending(&pool, "a@erp.vn").await;

    assert_eq!(resend(&pool, id, 0).await, UserEmailEnqueue::Enqueued);
    let jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_events WHERE topic = 'email.activation' AND payload->>'user_id' = $1",
    )
    .bind(id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(jobs, 2);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn resend_rejects_activated_and_unknown_users(pool: PgPool) {
    let id = create_pending(&pool, "a@erp.vn").await;
    let tokens = PgPasswordTokenRepo::new(pool.clone());
    assert!(
        tokens
            .issue(Init, id, "hash-a", Utc::now() + Duration::hours(1))
            .await
            .unwrap()
    );
    assert!(
        tokens
            .activate_with_init_token("hash-a", FAKE_PASSWORD_HASH, "A")
            .await
            .unwrap()
    );

    assert_eq!(resend(&pool, id, 0).await, UserEmailEnqueue::WrongStatus);
    assert_eq!(resend(&pool, Uuid::now_v7(), 0).await, UserEmailEnqueue::NotFound);
    assert_eq!(count(&pool, "outbox_events").await, 1);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn resend_waits_for_user_row_lock_then_sees_committed_job(pool: PgPool) {
    // User chờ kích hoạt nhưng chưa có job nào trong outbox (vd outbox đã được dọn).
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO users (id, email) VALUES ($1, 'a@erp.vn')")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();

    // Một yêu cầu "gửi lại" khác đang giữ khoá dòng user và chuẩn bị ghi job.
    let mut other = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut *other)
        .await
        .unwrap();

    let pending = tokio::spawn({
        let pool = pool.clone();
        async move { resend(&pool, id, 60).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!pending.is_finished(), "gửi lại phải chờ khoá dòng user");

    sqlx::query("INSERT INTO outbox_events (topic, payload) VALUES ('email.activation', $1::jsonb)")
        .bind(format!(r#"{{"user_id":"{id}"}}"#))
        .execute(&mut *other)
        .await
        .unwrap();
    other.commit().await.unwrap();

    // Sau khi được nhả khoá, thấy job vừa commit → không xếp thêm job thứ 2.
    let outcome = pending.await.unwrap();
    assert!(matches!(outcome, UserEmailEnqueue::TooSoon { .. }), "{outcome:?}");
    assert_eq!(count(&pool, "outbox_events").await, 1);
}
