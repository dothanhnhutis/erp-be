//! Phiên đăng nhập: danh sách phiên còn sống, thu hồi một phiên (chỉ của đúng user), thu hồi
//! tất cả trừ phiên hiện tại.
//! Chạy: cargo test -p infrastructure --test sessions  (cần DATABASE_URL)

use domain::repositories::SessionRepo;
use infrastructure::repositories::session_repo::PgSessionRepo;
use sqlx::PgPool;
use uuid::Uuid;

async fn insert_user(pool: &PgPool, email: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO users (email) VALUES ($1) RETURNING id")
        .bind(email)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// `expires` / `absolute` / `last_seen`: biểu thức SQL tương đối so với NOW().
async fn add_session(pool: &PgPool, user_id: Uuid, expires: &str, absolute: &str, last_seen: &str) -> Uuid {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        r#"INSERT INTO user_sessions
               (user_id, refresh_token_hash, device_type, device_name, ip_address,
                expires_at, absolute_expires_at, last_seen_at)
           VALUES ($1, repeat('a', 64), 'mobile', 'iPhone', '203.0.113.7'::inet,
                   NOW() + INTERVAL '{expires}', NOW() + INTERVAL '{absolute}', NOW() + INTERVAL '{last_seen}')
           RETURNING id"#
    )))
    .bind(user_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn reason(pool: &PgPool, id: Uuid) -> Option<String> {
    sqlx::query_scalar("SELECT revoke_reason FROM user_sessions WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn lists_only_alive_sessions_most_recent_first(pool: PgPool) {
    let repo = PgSessionRepo::new(pool.clone());
    let user = insert_user(&pool, "an@erp.vn").await;
    let older = add_session(&pool, user, "1 day", "7 days", "-2 hours").await;
    let newer = add_session(&pool, user, "1 day", "7 days", "-1 minute").await;
    let slid_out = add_session(&pool, user, "-1 minute", "7 days", "-2 days").await;
    let absolute_out = add_session(&pool, user, "1 day", "-1 minute", "-1 hour").await;
    let revoked = add_session(&pool, user, "1 day", "7 days", "0 seconds").await;
    repo.revoke(revoked, "LOGOUT").await.unwrap();
    let other = insert_user(&pool, "binh@erp.vn").await;
    add_session(&pool, other, "1 day", "7 days", "0 seconds").await;

    let list = repo.list_active_for_user(user).await.unwrap();
    assert_eq!(list.iter().map(|s| s.id).collect::<Vec<_>>(), [newer, older]);
    assert_eq!(list[0].ip_address.as_deref(), Some("203.0.113.7"));
    assert_eq!(list[0].device_name.as_deref(), Some("iPhone"));

    // Phiên đã hết hạn không bị "thu hồi" (không dùng lại được nên không cần).
    let mut ids = repo.revoke_all_for_user(user, Some(newer), "USER").await.unwrap();
    ids.sort();
    assert_eq!(ids, [older]);
    assert_eq!(reason(&pool, slid_out).await, None);
    assert_eq!(reason(&pool, absolute_out).await, None);
    assert_eq!(reason(&pool, newer).await, None);
    assert_eq!(reason(&pool, older).await.as_deref(), Some("USER"));
    assert_eq!(repo.active_ids_for_user(user).await.unwrap(), [newer]);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn revoke_one_only_touches_own_alive_session(pool: PgPool) {
    let repo = PgSessionRepo::new(pool.clone());
    let (an, binh) = (insert_user(&pool, "an@erp.vn").await, insert_user(&pool, "binh@erp.vn").await);
    let an_session = add_session(&pool, an, "1 day", "7 days", "0 seconds").await;
    let binh_session = add_session(&pool, binh, "1 day", "7 days", "0 seconds").await;
    let expired = add_session(&pool, an, "-1 minute", "7 days", "0 seconds").await;

    assert!(!repo.revoke_for_user(an, binh_session, "USER").await.unwrap(), "phiên của người khác");
    assert_eq!(reason(&pool, binh_session).await, None);
    assert!(!repo.revoke_for_user(an, expired, "USER").await.unwrap(), "phiên đã hết hạn");

    assert!(repo.revoke_for_user(an, an_session, "FORCED").await.unwrap());
    assert_eq!(reason(&pool, an_session).await.as_deref(), Some("FORCED"));
    assert!(!repo.revoke_for_user(an, an_session, "USER").await.unwrap(), "đã thu hồi rồi");
    assert_eq!(reason(&pool, an_session).await.as_deref(), Some("FORCED"));

    assert_eq!(repo.revoke_all_for_user(binh, None, "FORCED").await.unwrap(), [binh_session]);
}
