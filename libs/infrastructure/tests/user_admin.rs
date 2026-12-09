//! Quản trị người dùng: danh sách (phân trang, lọc, sắp xếp), sửa, đổi trạng thái, xoá mềm,
//! và bảo vệ "luôn còn ít nhất 1 Super Admin đang hoạt động".
//! Chạy: cargo test -p infrastructure --test user_admin  (cần DATABASE_URL)

use std::time::Duration;

use domain::{
    entities::user::UserStatus,
    pagination::{PageRequest, SortKey, SortOrder},
    permissions::SUPER_ADMIN,
    repositories::{
        FK_USER_ROLES_ROLE, RepoError, RoleRepo, UserAdminRepo, UserChange, UserFilter, UserPatch,
        UserSort,
    },
};
use infrastructure::{
    repositories::{role_repo::PgRoleRepo, user_repo::PgUserRepo},
    seed::system::{sync_system, system_role_id},
};
use sqlx::PgPool;
use uuid::Uuid;

const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA";

async fn insert_user(pool: &PgPool, email: &str, username: Option<&str>, status: &str) -> Uuid {
    let id = Uuid::now_v7();
    let hash = (status != "PENDING_PASSWORD").then_some(HASH);
    sqlx::query("INSERT INTO users (id, email, username, status, password_hash) VALUES ($1, $2, $3, $4, $5)")
        .bind(id)
        .bind(email)
        .bind(username)
        .bind(status)
        .bind(hash)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn insert_role(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO roles (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn assign(pool: &PgPool, user: Uuid, role: Uuid) {
    sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
        .bind(user)
        .bind(role)
        .execute(pool)
        .await
        .unwrap();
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

/// Seed permission + role SUPER_ADMIN, tạo 1 Super Admin đang hoạt động.
async fn super_admin(pool: &PgPool, email: &str) -> (Uuid, Uuid) {
    sync_system(pool).await.unwrap();
    let role = system_role_id(pool, SUPER_ADMIN.code).await.unwrap().unwrap();
    let user = insert_user(pool, email, Some("Admin"), "ACTIVE").await;
    assign(pool, user, role).await;
    (user, role)
}

fn filter() -> UserFilter {
    UserFilter {
        q: None,
        status: None,
        role_id: None,
        sort: vec![SortKey::new(UserSort::Email, SortOrder::Asc)],
    }
}

fn page(page: u32, page_size: u32) -> PageRequest {
    PageRequest { page, page_size }
}

async fn emails(repo: &PgUserRepo, f: &UserFilter, p: PageRequest) -> (Vec<String>, u64) {
    let paged = repo.list(f, p).await.unwrap();
    (
        paged.items.into_iter().map(|u| u.user.email).collect(),
        paged.total,
    )
}

// ---------------------------------------------------------------- danh sách

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn list_paginates_filters_and_hides_deleted(pool: PgPool) {
    let repo = PgUserRepo::new(pool.clone());
    let accountant = insert_role(&pool, "Kế toán").await;
    for i in 1..=7 {
        let id = insert_user(&pool, &format!("u{i}@erp.vn"), Some(&format!("User {i}")), "ACTIVE").await;
        if i % 2 == 0 {
            assign(&pool, id, accountant).await;
        }
    }
    insert_user(&pool, "pending@erp.vn", None, "PENDING_PASSWORD").await;
    let gone = insert_user(&pool, "gone@erp.vn", None, "ACTIVE").await;
    sqlx::query("UPDATE users SET deleted_at = NOW() WHERE id = $1")
        .bind(gone)
        .execute(&pool)
        .await
        .unwrap();

    // 8 user chưa xoá, 3 trang × 3 dòng
    let f = filter();
    let (p1, total) = emails(&repo, &f, page(1, 3)).await;
    let (p2, _) = emails(&repo, &f, page(2, 3)).await;
    let (p3, _) = emails(&repo, &f, page(3, 3)).await;
    let (p4, _) = emails(&repo, &f, page(4, 3)).await;
    assert_eq!(total, 8);
    assert_eq!(p1, ["pending@erp.vn", "u1@erp.vn", "u2@erp.vn"]);
    assert_eq!(p2, ["u3@erp.vn", "u4@erp.vn", "u5@erp.vn"]);
    assert_eq!(p3, ["u6@erp.vn", "u7@erp.vn"]);
    assert!(p4.is_empty());

    // lọc trạng thái + vai trò
    let (pending, n) = emails(
        &repo,
        &UserFilter {
            status: Some(UserStatus::PendingPassword),
            ..filter()
        },
        page(1, 20),
    )
    .await;
    assert_eq!((pending, n), (vec!["pending@erp.vn".to_owned()], 1));
    let (with_role, n) = emails(
        &repo,
        &UserFilter {
            role_id: Some(accountant),
            ..filter()
        },
        page(1, 20),
    )
    .await;
    assert_eq!(n, 3);
    assert_eq!(with_role, ["u2@erp.vn", "u4@erp.vn", "u6@erp.vn"]);

    // vai trò đi kèm từng user
    let detail = repo.list(&UserFilter { role_id: Some(accountant), ..filter() }, page(1, 1)).await.unwrap();
    assert_eq!(detail.items[0].roles[0].name, "Kế toán");

    // tìm theo tên hiển thị, không phân biệt hoa thường
    let (found, _) = emails(&repo, &UserFilter { q: Some("user 7".into()), ..filter() }, page(1, 20)).await;
    assert_eq!(found, ["u7@erp.vn"]);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn search_treats_wildcards_literally(pool: PgPool) {
    let repo = PgUserRepo::new(pool.clone());
    insert_user(&pool, "a@erp.vn", Some("Giảm 50% giá"), "ACTIVE").await;
    insert_user(&pool, "b@erp.vn", Some("Giảm 500 giá"), "ACTIVE").await;
    insert_user(&pool, "c_d@erp.vn", None, "ACTIVE").await;
    insert_user(&pool, "cxd@erp.vn", None, "ACTIVE").await;

    let (found, _) = emails(&repo, &UserFilter { q: Some("50%".into()), ..filter() }, page(1, 20)).await;
    assert_eq!(found, ["a@erp.vn"]);
    let (found, _) = emails(&repo, &UserFilter { q: Some("c_d".into()), ..filter() }, page(1, 20)).await;
    assert_eq!(found, ["c_d@erp.vn"]);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn order_is_stable_when_sort_values_tie(pool: PgPool) {
    let repo = PgUserRepo::new(pool.clone());
    let mut ids = Vec::new();
    for i in 0..5 {
        ids.push(insert_user(&pool, &format!("t{i}@erp.vn"), Some("Trùng tên"), "ACTIVE").await);
    }
    sqlx::query("UPDATE users SET created_at = '2026-01-01T00:00:00Z'")
        .execute(&pool)
        .await
        .unwrap();

    // Cùng created_at + cùng username → thứ tự quyết định bởi id (UUID v7 tăng dần).
    for (sort, order) in [
        (UserSort::CreatedAt, SortOrder::Desc),
        (UserSort::Username, SortOrder::Asc),
    ] {
        let f = UserFilter {
            sort: vec![SortKey::new(sort, order)],
            ..filter()
        };
        let mut seen = Vec::new();
        for p in 1..=3 {
            let paged = repo.list(&f, page(p, 2)).await.unwrap();
            seen.extend(paged.items.into_iter().map(|u| u.user.id));
        }
        let mut expected = ids.clone();
        if order == SortOrder::Desc {
            expected.reverse();
        }
        assert_eq!(seen, expected, "{sort:?} {order:?}");
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn sorts_by_several_columns(pool: PgPool) {
    use SortOrder::{Asc, Desc};
    use UserSort::{Email, Status, UpdatedAt, Username};

    let repo = PgUserRepo::new(pool.clone());
    // Chèn xen kẽ để thứ tự chèn (id) không trùng thứ tự mong đợi.
    for (email, name, status) in [
        ("d1@erp.vn", Some("Binh"), "DEACTIVATED"),
        ("a1@erp.vn", Some("an"), "ACTIVE"),
        ("p1@erp.vn", None, "PENDING_PASSWORD"),
        ("a2@erp.vn", None, "ACTIVE"),
        ("d2@erp.vn", Some("An"), "DEACTIVATED"),
        ("p2@erp.vn", None, "PENDING_PASSWORD"),
        ("a3@erp.vn", Some("Cuong"), "ACTIVE"),
    ] {
        insert_user(&pool, email, name, status).await;
    }
    let sorted = |keys: &[(UserSort, SortOrder)]| UserFilter {
        sort: keys.iter().map(|&(f, o)| SortKey::new(f, o)).collect(),
        ..filter()
    };

    // Trạng thái theo thứ tự nghiệp vụ (không theo chữ cái), trong nhóm: email Z→A.
    let (got, _) = emails(&repo, &sorted(&[(Status, Asc), (Email, Desc)]), page(1, 20)).await;
    assert_eq!(got, ["a3@erp.vn", "a2@erp.vn", "a1@erp.vn", "p2@erp.vn", "p1@erp.vn", "d2@erp.vn", "d1@erp.vn"]);

    // Trạng thái ngược, trong nhóm: tên A→Z, chưa có tên ở cuối; trùng hết → id theo hướng
    // khoá đầu (desc) nên p2 trước p1.
    let (got, _) = emails(&repo, &sorted(&[(Status, Desc), (Username, Asc)]), page(1, 20)).await;
    assert_eq!(got, ["d2@erp.vn", "d1@erp.vn", "p2@erp.vn", "p1@erp.vn", "a1@erp.vn", "a3@erp.vn", "a2@erp.vn"]);

    // Phân trang qua nhiều cột vẫn đủ, không trùng.
    let f = sorted(&[(Status, Asc), (Username, Desc), (UpdatedAt, Desc)]);
    let mut seen = Vec::new();
    for p in 1..=4 {
        seen.extend(emails(&repo, &f, page(p, 2)).await.0);
    }
    let (all, total) = emails(&repo, &f, page(1, 20)).await;
    assert_eq!((seen, total), (all, 7));
}

// ---------------------------------------------------------------- sửa

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn update_replaces_roles_and_rejects_unassignable(pool: PgPool) {
    let repo = PgUserRepo::new(pool.clone());
    let user = insert_user(&pool, "a@erp.vn", Some("A"), "ACTIVE").await;
    let (r1, r2) = (insert_role(&pool, "R1").await, insert_role(&pool, "R2").await);
    assign(&pool, user, r1).await;

    let UserChange::Done(updated) = repo
        .update(
            user,
            UserPatch {
                username: Some("Tên mới".into()),
                role_ids: Some(vec![r2]),
            },
            "TEST",
        )
        .await
        .unwrap()
    else {
        panic!("cần Done");
    };
    assert_eq!(updated.user.username.as_deref(), Some("Tên mới"));
    assert_eq!(updated.roles.iter().map(|r| r.id).collect::<Vec<_>>(), [r2]);

    // Vai trò đã xoá → không gán được, toàn bộ thay đổi rollback.
    sqlx::query("DELETE FROM roles WHERE id = $1")
        .bind(r1)
        .execute(&pool)
        .await
        .unwrap();
    let err = repo
        .update(
            user,
            UserPatch {
                username: Some("Không được lưu".into()),
                role_ids: Some(vec![r1]),
            },
            "TEST",
        )
        .await
        .unwrap_err();
    assert!(matches!(&err, RepoError::ForeignKeyViolation(c) if c == FK_USER_ROLES_ROLE), "{err:?}");
    let after = repo.find_with_roles(user).await.unwrap().unwrap();
    assert_eq!(after.user.username.as_deref(), Some("Tên mới"));
    assert_eq!(after.roles.len(), 1);

    assert!(matches!(
        repo.update(Uuid::now_v7(), UserPatch::default(), "TEST").await.unwrap(),
        UserChange::NotFound
    ));
}

/// Đổi vai trò chỉ xoá vai trò bị bỏ và thêm vai trò mới: vai trò giữ nguyên không đổi người gán
/// / thời điểm gán và không cần còn "gán được"; vai trò mới ghi người gán (NULL khi hệ thống).
#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn role_change_records_grantor_and_keeps_existing_grants(pool: PgPool) {
    let repo = PgUserRepo::new(pool.clone());
    let hr = insert_user(&pool, "hr@erp.vn", Some("Nhân sự"), "ACTIVE").await;
    let lead = insert_user(&pool, "lead@erp.vn", None, "ACTIVE").await;
    let user = insert_user(&pool, "a@erp.vn", Some("A"), "ACTIVE").await;
    let (r1, r2, r3) = (
        insert_role(&pool, "R1").await,
        insert_role(&pool, "R2").await,
        insert_role(&pool, "R3").await,
    );
    let set_roles = |ids: Vec<Uuid>, actor: Uuid| {
        let repo = PgUserRepo::new(pool.clone());
        async move {
            let patch = UserPatch {
                username: None,
                role_ids: Some(ids),
            };
            match repo.update(user, patch, &actor.to_string()).await.unwrap() {
                UserChange::Done(u) => u,
                _ => panic!("cần Done"),
            }
        }
    };

    let first = set_roles(vec![r1], hr).await;
    let r1_at = first.roles[0].granted_at;
    assert_eq!(first.roles[0].granted_by.as_ref().map(|u| u.id), Some(hr));
    assert_eq!(
        first.roles[0]
            .granted_by
            .as_ref()
            .and_then(|u| u.username.as_deref()),
        Some("Nhân sự")
    );

    // R1 ngưng sử dụng nhưng vẫn giữ được khi thêm R2.
    sqlx::query("UPDATE roles SET status = 'DEACTIVATED' WHERE id = $1")
        .bind(r1)
        .execute(&pool)
        .await
        .unwrap();
    let second = set_roles(vec![r1, r2], lead).await;
    let by = |u: &domain::repositories::UserWithRoles, id: Uuid| {
        let r = u.roles.iter().find(|r| r.id == id).unwrap();
        (r.granted_by.as_ref().map(|g| g.id), r.granted_at)
    };
    assert_eq!(by(&second, r1), (Some(hr), r1_at));
    assert_eq!(by(&second, r2).0, Some(lead));

    // Bỏ R1, thêm R3 bởi hệ thống → granted_by NULL.
    let UserChange::Done(third) = repo
        .update(
            user,
            UserPatch {
                username: None,
                role_ids: Some(vec![r2, r3]),
            },
            "SYSTEM",
        )
        .await
        .unwrap()
    else {
        panic!("cần Done");
    };
    assert_eq!(
        third.roles.iter().map(|r| r.id).collect::<Vec<_>>(),
        [r2, r3]
    );
    assert_eq!(by(&third, r2).0, Some(lead));
    assert_eq!(by(&third, r3).0, None);
}

// ---------------------------------------------------------------- trạng thái + xoá

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn deactivate_revokes_sessions_and_tokens_then_reactivate(pool: PgPool) {
    let repo = PgUserRepo::new(pool.clone());
    let user = insert_user(&pool, "a@erp.vn", Some("A"), "ACTIVE").await;
    let s1 = add_session(&pool, user).await;
    sqlx::query("INSERT INTO password_tokens (user_id, token_hash, type, expires_at) VALUES ($1, 'h', 'RESET_PASSWORD', NOW() + INTERVAL '30 minutes')")
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();

    let UserChange::Done(m) = repo.set_status(user, UserStatus::Deactivated, "TEST").await.unwrap() else {
        panic!("cần Done");
    };
    assert_eq!(m.revoked_sessions, [s1]);
    assert_eq!(m.user.user.status, UserStatus::Deactivated);
    assert!(m.user.user.deactivated_at.is_some());
    let token_used: bool = sqlx::query_scalar("SELECT used_at IS NOT NULL FROM password_tokens WHERE user_id = $1")
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(token_used);

    // Đã vô hiệu hoá rồi → WrongStatus; kích hoạt lại xoá deactivated_at.
    assert!(matches!(
        repo.set_status(user, UserStatus::Deactivated, "TEST").await.unwrap(),
        UserChange::WrongStatus { current: UserStatus::Deactivated }
    ));
    let UserChange::Done(m) = repo.set_status(user, UserStatus::Active, "TEST").await.unwrap() else {
        panic!("cần Done");
    };
    assert_eq!((m.user.user.status, m.user.user.deactivated_at), (UserStatus::Active, None));

    // User chưa kích hoạt không đổi trạng thái được (CHECK constraint cần password_hash).
    let pending = insert_user(&pool, "p@erp.vn", None, "PENDING_PASSWORD").await;
    assert!(matches!(
        repo.set_status(pending, UserStatus::Deactivated, "TEST").await.unwrap(),
        UserChange::WrongStatus { current: UserStatus::PendingPassword }
    ));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn soft_delete_hides_user_and_frees_email(pool: PgPool) {
    let repo = PgUserRepo::new(pool.clone());
    let user = insert_user(&pool, "a@erp.vn", Some("A"), "ACTIVE").await;
    let s1 = add_session(&pool, user).await;

    let UserChange::Done(revoked) = repo.soft_delete(user, "TEST").await.unwrap() else {
        panic!("cần Done");
    };
    assert_eq!(revoked, [s1]);
    assert!(repo.find_with_roles(user).await.unwrap().is_none());
    assert!(matches!(repo.soft_delete(user, "TEST").await.unwrap(), UserChange::NotFound));
    assert_eq!(repo.list(&filter(), page(1, 20)).await.unwrap().total, 0);

    // Dòng vẫn còn (xoá mềm) và audit ghi người xoá.
    let changed_by: String = sqlx::query_scalar(
        "SELECT changed_by FROM audit_logs WHERE table_name = 'users' AND record_id = $1::text \
         AND new_data ? 'deleted_at' ORDER BY id DESC LIMIT 1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(changed_by, "TEST");

    // Email dùng lại được (unique index chỉ áp cho bản ghi chưa xoá).
    insert_user(&pool, "a@erp.vn", None, "PENDING_PASSWORD").await;
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn last_super_admin_cannot_be_removed(pool: PgPool) {
    let repo = PgUserRepo::new(pool.clone());
    let (admin, sa_role) = super_admin(&pool, "admin@erp.vn").await;

    assert!(matches!(
        repo.soft_delete(admin, "TEST").await.unwrap(),
        UserChange::LastSuperAdmin
    ));
    assert!(matches!(
        repo.set_status(admin, UserStatus::Deactivated, "TEST").await.unwrap(),
        UserChange::LastSuperAdmin
    ));
    assert!(matches!(
        repo.update(admin, UserPatch { username: None, role_ids: Some(vec![]) }, "TEST").await.unwrap(),
        UserChange::LastSuperAdmin
    ));
    // Không có gì thay đổi.
    let still = repo.find_with_roles(admin).await.unwrap().unwrap();
    assert_eq!(still.user.status, UserStatus::Active);
    assert_eq!(still.roles.iter().map(|r| r.id).collect::<Vec<_>>(), [sa_role]);

    // Có Super Admin thứ hai → xoá được người thứ nhất; người cuối cùng lại được bảo vệ.
    let second = insert_user(&pool, "admin2@erp.vn", Some("Admin 2"), "ACTIVE").await;
    assign(&pool, second, sa_role).await;
    assert!(matches!(repo.soft_delete(admin, "TEST").await.unwrap(), UserChange::Done(_)));
    assert!(matches!(
        repo.soft_delete(second, "TEST").await.unwrap(),
        UserChange::LastSuperAdmin
    ));

    // Đổi tên Super Admin cuối vẫn được (không làm giảm số Super Admin).
    assert!(matches!(
        repo.update(second, UserPatch { username: Some("Tên mới".into()), role_ids: None }, "TEST").await.unwrap(),
        UserChange::Done(_)
    ));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn admin_changes_wait_for_super_admin_lock(pool: PgPool) {
    let (_, _) = super_admin(&pool, "admin@erp.vn").await;
    let user = insert_user(&pool, "a@erp.vn", Some("A"), "ACTIVE").await;

    // Một thao tác quản trị khác đang giữ khoá dòng role SUPER_ADMIN.
    let mut other = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM roles WHERE code = $1 FOR UPDATE")
        .bind(SUPER_ADMIN.code)
        .execute(&mut *other)
        .await
        .unwrap();

    let pending = tokio::spawn({
        let repo = PgUserRepo::new(pool.clone());
        async move { repo.soft_delete(user, "TEST").await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!pending.is_finished(), "phải chờ khoá SUPER_ADMIN");

    other.commit().await.unwrap();
    assert!(matches!(pending.await.unwrap(), UserChange::Done(_)));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn assigning_waits_for_role_deletion_then_fails(pool: PgPool) {
    let repo = PgUserRepo::new(pool.clone());
    let user = insert_user(&pool, "a@erp.vn", Some("A"), "ACTIVE").await;
    let role = insert_role(&pool, "Sắp xoá").await;

    // Transaction khác đang xoá vai trò (giữ khoá dòng role, chưa commit).
    let mut deleting = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM roles WHERE id = $1 FOR UPDATE")
        .bind(role)
        .execute(&mut *deleting)
        .await
        .unwrap();
    sqlx::query("DELETE FROM roles WHERE id = $1")
        .bind(role)
        .execute(&mut *deleting)
        .await
        .unwrap();

    let pending = tokio::spawn(async move {
        repo.update(user, UserPatch { username: None, role_ids: Some(vec![role]) }, "TEST")
            .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!pending.is_finished(), "gán vai trò phải chờ transaction xoá vai trò");

    deleting.commit().await.unwrap();
    let err = pending.await.unwrap().unwrap_err();
    assert!(
        matches!(&err, RepoError::ForeignKeyViolation(c) if c == FK_USER_ROLES_ROLE),
        "{err:?}"
    );
}

// ---------------------------------------------------------------- Super Admin (guard quản trị)

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn is_super_admin_only_for_users_holding_the_system_role(pool: PgPool) {
    let (boss, _) = super_admin(&pool, "boss@erp.vn").await;
    let staff = insert_user(&pool, "staff@erp.vn", None, "ACTIVE").await;
    let hr = insert_role(&pool, "Nhân sự").await;
    assign(&pool, staff, hr).await;
    let roles = PgRoleRepo::new(pool.clone());

    assert!(roles.is_super_admin(boss).await.unwrap());
    assert!(!roles.is_super_admin(staff).await.unwrap());
    assert!(!roles.is_super_admin(Uuid::now_v7()).await.unwrap());
    // Super Admin có mọi quyền (kể cả quyền nghiệp vụ) → guard so toàn bộ.
    assert!(
        roles
            .find_permission_codes_for_user(boss)
            .await
            .unwrap()
            .contains(&domain::permissions::codes::STOCK_VIEW.to_owned())
    );
}
