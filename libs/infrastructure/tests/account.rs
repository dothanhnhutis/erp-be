//! Tài khoản của tôi: đổi tên hiển thị, đổi mật khẩu (so sánh rồi ghi, giữ phiên hiện tại).
//! Chạy: cargo test -p infrastructure --test account  (cần DATABASE_URL)

use domain::{outbox::OutboxMessage, repositories::AccountRepo};
use infrastructure::repositories::user_repo::PgUserRepo;
use sqlx::PgPool;
use uuid::Uuid;

const OLD_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$Y3U";
const NEW_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$bW9p";

async fn insert_user(pool: &PgPool, email: &str, status: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO users (email, username, status, password_hash) VALUES ($1, 'Cũ', $2, $3) RETURNING id",
    )
    .bind(email)
    .bind(status)
    .bind(OLD_HASH)
    .fetch_one(pool)
    .await
    .unwrap()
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

fn outbox() -> OutboxMessage {
    OutboxMessage {
        topic: "email.password_changed",
        payload: r#"{"e2e": true}"#.into(),
    }
}

async fn outbox_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM outbox_events WHERE topic = 'email.password_changed'")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn change_password_keeps_current_session_only(pool: PgPool) {
    let repo = PgUserRepo::new(pool.clone());
    let user = insert_user(&pool, "an@erp.vn", "ACTIVE").await;
    let other_user = insert_user(&pool, "binh@erp.vn", "ACTIVE").await;
    let (current, s2, s3) = (
        add_session(&pool, user).await,
        add_session(&pool, user).await,
        add_session(&pool, user).await,
    );
    let foreign = add_session(&pool, other_user).await;
    sqlx::query("INSERT INTO password_tokens (user_id, token_hash, type, expires_at) VALUES ($1, 'h', 'RESET_PASSWORD', NOW() + INTERVAL '30 minutes')")
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();

    let mut revoked = repo
        .change_password(user, OLD_HASH, NEW_HASH, current, outbox())
        .await
        .unwrap()
        .expect("đổi được");
    revoked.sort();
    let mut expected = vec![s2, s3];
    expected.sort();
    assert_eq!(revoked, expected);

    let (hash, changed): (String, bool) =
        sqlx::query_as("SELECT password_hash, password_changed_at IS NOT NULL FROM users WHERE id = $1")
            .bind(user)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((hash.as_str(), changed), (NEW_HASH, true));

    let states: Vec<(Uuid, Option<String>)> =
        sqlx::query_as("SELECT id, revoke_reason FROM user_sessions ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    for (id, reason) in states {
        let want = if id == current || id == foreign { None } else { Some("FORCED") };
        assert_eq!(reason.as_deref(), want, "phiên {id}");
    }
    let token_used: bool =
        sqlx::query_scalar("SELECT used_at IS NOT NULL FROM password_tokens WHERE user_id = $1")
            .bind(user)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(token_used, "link đặt lại mật khẩu còn hạn phải bị huỷ");
    assert_eq!(outbox_count(&pool).await, 1);

    // Đổi lần nữa với hash cũ (yêu cầu song song đã kiểm tra mật khẩu trước khi lần 1 ghi)
    // → không ghi gì.
    assert!(repo
        .change_password(user, OLD_HASH, "khac", current, outbox())
        .await
        .unwrap()
        .is_none());
    assert_eq!(outbox_count(&pool).await, 1);
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(hash, NEW_HASH);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn inactive_user_cannot_change_password_or_name(pool: PgPool) {
    let repo = PgUserRepo::new(pool.clone());
    let deactivated = insert_user(&pool, "khoa@erp.vn", "DEACTIVATED").await;
    let session = add_session(&pool, deactivated).await;

    assert!(repo
        .change_password(deactivated, OLD_HASH, NEW_HASH, session, outbox())
        .await
        .unwrap()
        .is_none());
    assert!(repo.update_username(deactivated, "Mới").await.unwrap().is_none());
    assert_eq!(outbox_count(&pool).await, 0);

    let active = insert_user(&pool, "an@erp.vn", "ACTIVE").await;
    let user = repo.update_username(active, "Tên Mới").await.unwrap().unwrap();
    assert_eq!(user.username.as_deref(), Some("Tên Mới"));
    // Audit ghi chính user là người sửa.
    let actor: String = sqlx::query_scalar(
        "SELECT changed_by FROM audit_logs WHERE table_name = 'users' AND record_id = $1::text AND action = 'UPDATE' ORDER BY id DESC LIMIT 1",
    )
    .bind(active)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(actor, active.to_string());

    sqlx::query("UPDATE users SET deleted_at = NOW() WHERE id = $1")
        .bind(active)
        .execute(&pool)
        .await
        .unwrap();
    assert!(repo.update_username(active, "Nữa").await.unwrap().is_none());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn active_roles_skip_deactivated_ones_and_sort_by_name(pool: PgPool) {
    let repo = PgUserRepo::new(pool.clone());
    let user = insert_user(&pool, "roles@erp.vn", "ACTIVE").await;
    let lonely = insert_user(&pool, "lonely@erp.vn", "ACTIVE").await;
    let mut ids = Vec::new();
    for (name, status) in [
        ("Thủ kho", "ACTIVE"),
        ("Kế toán", "ACTIVE"),
        ("Đã tắt", "DEACTIVATED"),
    ] {
        let id: Uuid =
            sqlx::query_scalar("INSERT INTO roles (name, status) VALUES ($1, $2) RETURNING id")
                .bind(name)
                .bind(status)
                .fetch_one(&pool)
                .await
                .unwrap();
        sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
            .bind(user)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        ids.push(id);
    }

    let roles = repo.active_roles(user).await.unwrap();
    assert_eq!(
        roles
            .iter()
            .map(|r| (r.id, r.name.as_str(), r.code.as_deref()))
            .collect::<Vec<_>>(),
        vec![(ids[1], "Kế toán", None), (ids[0], "Thủ kho", None)]
    );
    assert!(repo.active_roles(lonely).await.unwrap().is_empty());

    // Role hệ thống trả kèm `code`.
    let super_admin: Uuid = sqlx::query_scalar(
        "INSERT INTO roles (code, name) VALUES ('SUPER_ADMIN', 'Super Admin') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
        .bind(lonely)
        .bind(super_admin)
        .execute(&pool)
        .await
        .unwrap();
    let roles = repo.active_roles(lonely).await.unwrap();
    assert_eq!(roles.len(), 1);
    assert_eq!(roles[0].code.as_deref(), Some("SUPER_ADMIN"));
}
