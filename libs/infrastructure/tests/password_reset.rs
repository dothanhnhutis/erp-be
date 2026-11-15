//! Token đặt lại mật khẩu + throttle email theo user.
//! Chạy: cargo test -p infrastructure --test password_reset  (cần DATABASE_URL, user có quyền CREATE DATABASE)

use chrono::{Duration, Utc};
use domain::{
    entities::{password_token::PasswordTokenKind::ResetPassword, user::UserStatus},
    outbox::OutboxMessage,
    repositories::{EmailThrottle, PasswordTokenRepo, UserEmailEnqueue, UserRepo},
};
use infrastructure::repositories::{
    password_token_repo::PgPasswordTokenRepo, user_repo::PgUserRepo,
};
use sqlx::PgPool;
use uuid::Uuid;

const OLD_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$b2xk";
const NEW_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$bmV3";

async fn create_user(pool: &PgPool, email: &str, status: &str) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO users (id, email, password_hash, status) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(email)
        .bind(OLD_HASH)
        .bind(status)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn add_session(pool: &PgPool, user_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO user_sessions
               (user_id, refresh_token_hash, device_type, expires_at, absolute_expires_at)
           VALUES ($1, repeat('a', 64), 'web', NOW() + INTERVAL '1 day', NOW() + INTERVAL '7 days')
           RETURNING id"#,
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn changed_outbox(user_id: Uuid) -> OutboxMessage {
    OutboxMessage {
        topic: "email.password_changed",
        payload: format!(r#"{{"user_id":"{user_id}","changed_at":"2026-11-15T00:00:00Z"}}"#),
    }
}

async fn password_hash(pool: &PgPool, user_id: Uuid) -> String {
    sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn outbox_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM outbox_events")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn reset_token_is_issued_only_for_active_users(pool: PgPool) {
    let tokens = PgPasswordTokenRepo::new(pool.clone());
    let in_30m = Utc::now() + Duration::minutes(30);

    let active = create_user(&pool, "active@erp.vn", "ACTIVE").await;
    let deactivated = create_user(&pool, "off@erp.vn", "DEACTIVATED").await;
    let pending = Uuid::now_v7();
    sqlx::query("INSERT INTO users (id, email) VALUES ($1, 'pending@erp.vn')")
        .bind(pending)
        .execute(&pool)
        .await
        .unwrap();

    assert!(tokens.issue(ResetPassword, active, "h1", in_30m).await.unwrap());
    assert!(!tokens.issue(ResetPassword, deactivated, "h2", in_30m).await.unwrap());
    assert!(!tokens.issue(ResetPassword, pending, "h3", in_30m).await.unwrap());
    assert!(!tokens.issue(ResetPassword, Uuid::now_v7(), "h4", in_30m).await.unwrap());

    let holder = tokens.find_user_by_token(ResetPassword, "h1").await.unwrap().unwrap();
    assert_eq!(holder.id, active);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn reset_is_single_use_and_signs_out_everywhere(pool: PgPool) {
    let id = create_user(&pool, "a@erp.vn", "ACTIVE").await;
    let tokens = PgPasswordTokenRepo::new(pool.clone());
    let in_30m = Utc::now() + Duration::minutes(30);

    // 2 email "quên mật khẩu" → 2 link cùng hợp lệ
    assert!(tokens.issue(ResetPassword, id, "hash-a", in_30m).await.unwrap());
    assert!(tokens.issue(ResetPassword, id, "hash-b", in_30m).await.unwrap());
    let s1 = add_session(&pool, id).await;
    let s2 = add_session(&pool, id).await;
    let logged_out = add_session(&pool, id).await;
    sqlx::query("UPDATE user_sessions SET revoked_at = NOW(), revoke_reason = 'LOGOUT' WHERE id = $1")
        .bind(logged_out)
        .execute(&pool)
        .await
        .unwrap();

    let mut revoked = tokens
        .reset_password_with_token("hash-a", id, NEW_HASH, changed_outbox(id))
        .await
        .unwrap()
        .expect("token hợp lệ");
    revoked.sort();
    let mut expected = vec![s1, s2];
    expected.sort();
    // Chỉ các phiên còn sống bị thu hồi; phiên đã logout giữ nguyên lý do cũ.
    assert_eq!(revoked, expected);

    assert_eq!(password_hash(&pool, id).await, NEW_HASH);
    let changed_at: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT password_changed_at FROM users WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(changed_at.is_some());

    let reasons: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, revoke_reason FROM user_sessions WHERE user_id = $1 ORDER BY id")
            .bind(id)
            .fetch_all(&pool)
            .await
            .unwrap();
    for (sid, reason) in reasons {
        let want = if sid == logged_out { "LOGOUT" } else { "FORCED" };
        assert_eq!(reason, want, "phiên {sid}");
    }

    let (topic, user_id): (String, String) =
        sqlx::query_as("SELECT topic, payload->>'user_id' FROM outbox_events")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((topic.as_str(), user_id), ("email.password_changed", id.to_string()));

    // Dùng lại → từ chối; link còn lại cũng bị vô hiệu.
    assert!(
        tokens
            .reset_password_with_token("hash-a", id, OLD_HASH, changed_outbox(id))
            .await
            .unwrap()
            .is_none()
    );
    assert!(tokens.find_user_by_token(ResetPassword, "hash-b").await.unwrap().is_none());
    assert!(
        tokens
            .reset_password_with_token("hash-b", id, OLD_HASH, changed_outbox(id))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(password_hash(&pool, id).await, NEW_HASH);
    assert_eq!(outbox_count(&pool).await, 1);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn expired_or_foreign_token_changes_nothing(pool: PgPool) {
    let alice = create_user(&pool, "alice@erp.vn", "ACTIVE").await;
    let bob = create_user(&pool, "bob@erp.vn", "ACTIVE").await;
    let tokens = PgPasswordTokenRepo::new(pool.clone());
    let bob_session = add_session(&pool, bob).await;

    assert!(
        tokens
            .issue(ResetPassword, alice, "expired", Utc::now() - Duration::minutes(1))
            .await
            .unwrap()
    );
    assert!(
        tokens
            .issue(ResetPassword, alice, "alice-ok", Utc::now() + Duration::minutes(30))
            .await
            .unwrap()
    );

    assert!(tokens.find_user_by_token(ResetPassword, "expired").await.unwrap().is_none());
    assert!(
        tokens
            .reset_password_with_token("expired", alice, NEW_HASH, changed_outbox(alice))
            .await
            .unwrap()
            .is_none()
    );
    // Token của alice không đổi được mật khẩu của bob.
    assert!(
        tokens
            .reset_password_with_token("alice-ok", bob, NEW_HASH, changed_outbox(bob))
            .await
            .unwrap()
            .is_none()
    );

    assert_eq!(password_hash(&pool, alice).await, OLD_HASH);
    assert_eq!(password_hash(&pool, bob).await, OLD_HASH);
    assert_eq!(outbox_count(&pool).await, 0);
    let bob_revoked: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM user_sessions WHERE id = $1")
            .bind(bob_session)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(bob_revoked.is_none());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn deactivated_after_request_cannot_reset(pool: PgPool) {
    let id = create_user(&pool, "a@erp.vn", "ACTIVE").await;
    let tokens = PgPasswordTokenRepo::new(pool.clone());
    assert!(
        tokens
            .issue(ResetPassword, id, "hash-a", Utc::now() + Duration::minutes(30))
            .await
            .unwrap()
    );
    let session = add_session(&pool, id).await;

    sqlx::query("UPDATE users SET status = 'DEACTIVATED', deactivated_at = NOW() WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();

    assert!(tokens.find_user_by_token(ResetPassword, "hash-a").await.unwrap().is_none());
    assert!(
        tokens
            .reset_password_with_token("hash-a", id, NEW_HASH, changed_outbox(id))
            .await
            .unwrap()
            .is_none()
    );
    // Rollback toàn bộ: mật khẩu, phiên, token, outbox đều như cũ.
    assert_eq!(password_hash(&pool, id).await, OLD_HASH);
    assert_eq!(outbox_count(&pool).await, 0);
    let used: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT used_at FROM password_tokens WHERE token_hash = 'hash-a'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(used.is_none());
    let revoked: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM user_sessions WHERE id = $1")
            .bind(session)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(revoked.is_none());
}

// ---------------------------------------------------------------------------
// Throttle email theo user (enqueue_user_email)
// ---------------------------------------------------------------------------

const SELF_SERVICE: EmailThrottle = EmailThrottle {
    min_interval_secs: 60,
    max_per_day: Some(5),
};
const ADMIN: EmailThrottle = EmailThrottle {
    min_interval_secs: 60,
    max_per_day: None,
};

fn reset_outbox(user_id: Uuid) -> OutboxMessage {
    OutboxMessage {
        topic: "email.password_reset",
        payload: format!(r#"{{"user_id":"{user_id}"}}"#),
    }
}

/// Chèn job `email.password_reset` cho user, lùi về `hours_ago` giờ trước.
async fn past_jobs(pool: &PgPool, user_id: Uuid, hours_ago: &[i32]) {
    for h in hours_ago {
        sqlx::query(
            "INSERT INTO outbox_events (topic, payload, created_at)
             VALUES ('email.password_reset', $1::jsonb, NOW() - make_interval(hours => $2))",
        )
        .bind(format!(r#"{{"user_id":"{user_id}"}}"#))
        .bind(h)
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn enqueue(pool: &PgPool, user_id: Uuid, throttle: EmailThrottle) -> UserEmailEnqueue {
    PgUserRepo::new(pool.clone())
        .enqueue_user_email(
            user_id,
            UserStatus::Active,
            &user_id.to_string(),
            reset_outbox(user_id),
            throttle,
        )
        .await
        .unwrap()
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn self_service_is_capped_at_five_per_day(pool: PgPool) {
    let id = create_user(&pool, "a@erp.vn", "ACTIVE").await;
    // 5 job trong 24 giờ, cách nhau > 60 giây; job cũ nhất 23 giờ trước → còn ~1 giờ mới ra khỏi cửa sổ.
    past_jobs(&pool, id, &[23, 20, 10, 5, 2]).await;

    match enqueue(&pool, id, SELF_SERVICE).await {
        UserEmailEnqueue::TooSoon { retry_after_secs } => {
            assert!((3500..=3600).contains(&retry_after_secs), "{retry_after_secs}");
        }
        other => panic!("cần TooSoon, nhận {other:?}"),
    }
    assert_eq!(outbox_count(&pool).await, 5);

    // Admin không bị giới hạn theo ngày.
    assert_eq!(enqueue(&pool, id, ADMIN).await, UserEmailEnqueue::Enqueued);
    assert_eq!(outbox_count(&pool).await, 6);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn day_window_slides(pool: PgPool) {
    let id = create_user(&pool, "a@erp.vn", "ACTIVE").await;
    // Job 25 giờ trước đã ra khỏi cửa sổ → chỉ còn 4 job trong 24 giờ.
    past_jobs(&pool, id, &[25, 20, 10, 5, 2]).await;
    assert_eq!(enqueue(&pool, id, SELF_SERVICE).await, UserEmailEnqueue::Enqueued);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn min_interval_applies_before_day_cap(pool: PgPool) {
    let id = create_user(&pool, "a@erp.vn", "ACTIVE").await;
    assert_eq!(enqueue(&pool, id, SELF_SERVICE).await, UserEmailEnqueue::Enqueued);

    match enqueue(&pool, id, SELF_SERVICE).await {
        UserEmailEnqueue::TooSoon { retry_after_secs } => {
            assert!((1..=60).contains(&retry_after_secs), "{retry_after_secs}");
        }
        other => panic!("cần TooSoon, nhận {other:?}"),
    }
    // Sai trạng thái mong đợi (user ACTIVE nhưng job kích hoạt cần PENDING) → không xếp.
    let wrong = PgUserRepo::new(pool.clone())
        .enqueue_user_email(
            id,
            UserStatus::PendingPassword,
            "TEST",
            reset_outbox(id),
            ADMIN,
        )
        .await
        .unwrap();
    assert_eq!(wrong, UserEmailEnqueue::WrongStatus);
    assert_eq!(outbox_count(&pool).await, 1);
}
