use domain::{
    entities::role::RoleStatus,
    pagination::{PageRequest, SortKey, SortOrder},
    permissions::{SUPER_ADMIN, codes},
    repositories::{
        CHK_ROLE_GRANTABLE_ROLES_ACYCLIC, CHK_ROLE_GRANTABLE_ROLES_NOT_SELF,
        CHK_ROLE_GRANTABLE_ROLES_NOT_SYSTEM, CHK_ROLES_SYSTEM_PROTECTED,
        FK_ROLE_GRANTABLE_ROLES_GRANTABLE, FK_ROLE_PERMISSIONS_PERMISSION, NewRole, RepoError,
        RoleAdminRepo, RoleDeletion, RoleFilter, RolePatch, RoleRepo, RoleSort,
    },
};
use infrastructure::{
    persistence::error::map_sqlx_error,
    repositories::role_repo::PgRoleRepo,
    seed::system::{sync_system, system_role_id},
};
use sqlx::PgPool;
use uuid::Uuid;

fn new_role(name: &str, codes: &[&str]) -> NewRole {
    NewRole {
        name: name.into(),
        description: "mô tả".into(),
        permission_codes: codes.iter().map(|c| c.to_string()).collect(),
        grantable_role_ids: vec![],
    }
}

async fn allow(repo: &PgRoleRepo, role: Uuid, ids: &[Uuid]) -> Result<(), RepoError> {
    repo.update(
        role,
        RolePatch {
            grantable_role_ids: Some(ids.to_vec()),
            ..Default::default()
        },
        "TEST",
    )
    .await
    .map(|_| ())
}

fn check_violation(r: Result<(), RepoError>, constraint: &str) {
    assert!(
        matches!(&r, Err(RepoError::CheckViolation(c)) if c == constraint),
        "mong {constraint}, nhận {r:?}"
    );
}

fn filter() -> RoleFilter {
    RoleFilter {
        q: None,
        status: None,
        sort: vec![SortKey::new(RoleSort::Name, SortOrder::Asc)],
    }
}

async fn insert_user(pool: &PgPool, email: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO users (email) VALUES ($1) RETURNING id")
        .bind(email)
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

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn create_and_update_replace_permission_set(pool: PgPool) {
    sync_system(&pool).await.unwrap();
    let repo = PgRoleRepo::new(pool.clone());

    let role = repo
        .create(
            new_role("Kế toán", &[codes::USER_VIEW, codes::ROLE_VIEW]),
            "TEST",
        )
        .await
        .unwrap();
    assert_eq!(role.permission_codes, [codes::ROLE_VIEW, codes::USER_VIEW]);
    assert_eq!(
        (role.code, role.status, role.user_count),
        (None, RoleStatus::Active, 0)
    );

    let updated = repo
        .update(
            role.id,
            RolePatch {
                name: Some("Kế toán trưởng".into()),
                status: Some(RoleStatus::Deactivated),
                permission_codes: Some(vec![codes::USER_UPDATE.into()]),
                ..Default::default()
            },
            "TEST",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.name, "Kế toán trưởng");
    assert_eq!(updated.description, "mô tả");
    assert_eq!(updated.status, RoleStatus::Deactivated);
    assert_eq!(updated.permission_codes, [codes::USER_UPDATE]);
    let deactivated: bool =
        sqlx::query_scalar("SELECT deactivated_at IS NOT NULL FROM roles WHERE id = $1")
            .bind(role.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(deactivated);

    let err = repo
        .create(new_role("Kế toán trưởng", &[]), "TEST")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::UniqueViolation(c) if c == "uq_roles_name"),
        "{err:?}"
    );
    let err = repo
        .create(new_role("Khác", &["KHONG_CO"]), "TEST")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::ForeignKeyViolation(c) if c == FK_ROLE_PERMISSIONS_PERMISSION),
        "{err:?}"
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM roles WHERE name = 'Khác'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);

    assert!(
        repo.update(Uuid::now_v7(), RolePatch::default(), "TEST")
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn list_counts_only_live_users_and_paginates(pool: PgPool) {
    let repo = PgRoleRepo::new(pool.clone());
    let mut ids = Vec::new();
    for name in ["C", "a", "B"] {
        ids.push(repo.create(new_role(name, &[]), "TEST").await.unwrap().id);
    }
    let (live, gone) = (
        insert_user(&pool, "live@erp.vn").await,
        insert_user(&pool, "gone@erp.vn").await,
    );
    assign(&pool, live, ids[0]).await;
    assign(&pool, gone, ids[0]).await;
    sqlx::query("UPDATE users SET deleted_at = NOW() WHERE id = $1")
        .bind(gone)
        .execute(&pool)
        .await
        .unwrap();

    let page = repo
        .list(
            &filter(),
            PageRequest {
                page: 1,
                page_size: 2,
            },
        )
        .await
        .unwrap();
    assert_eq!(page.total, 3);
    assert_eq!(
        page.items
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["a", "B"]
    );
    let c = repo.find(ids[0]).await.unwrap().unwrap();
    assert_eq!(c.user_count, 1);

    let found = repo
        .list(
            &RoleFilter {
                q: Some("b".into()),
                ..filter()
            },
            PageRequest {
                page: 1,
                page_size: 20,
            },
        )
        .await
        .unwrap();
    assert_eq!(found.items.len(), 1);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn sorts_by_counts_status_and_name(pool: PgPool) {
    use RoleSort::{Name, PermissionCount, Status, UserCount};
    use SortOrder::{Asc, Desc};

    sync_system(&pool).await.unwrap();
    let repo = PgRoleRepo::new(pool.clone());
    let kho = repo
        .create(new_role("Kho", &[codes::USER_VIEW]), "TEST")
        .await
        .unwrap()
        .id;
    repo.create(new_role("Ban hang", &[]), "TEST")
        .await
        .unwrap();
    let ke = repo
        .create(
            new_role(
                "Ke toan",
                &[codes::USER_VIEW, codes::ROLE_VIEW, codes::USER_UPDATE],
            ),
            "TEST",
        )
        .await
        .unwrap()
        .id;
    for (i, role) in [kho, kho, ke, ke, ke].into_iter().enumerate() {
        let user = insert_user(&pool, &format!("u{i}@erp.vn")).await;
        assign(&pool, user, role).await;
    }
    sqlx::query("UPDATE users SET deleted_at = NOW() WHERE email = 'u4@erp.vn'")
        .execute(&pool)
        .await
        .unwrap();

    let names = async |keys: &[(RoleSort, SortOrder)]| -> Vec<String> {
        let f = RoleFilter {
            sort: keys.iter().map(|&(f, o)| SortKey::new(f, o)).collect(),
            ..filter()
        };
        let page = repo
            .list(
                &f,
                PageRequest {
                    page: 1,
                    page_size: 20,
                },
            )
            .await
            .unwrap();
        page.items
            .into_iter()
            .filter(|r| r.code.is_none())
            .map(|r| r.name)
            .collect()
    };

    assert_eq!(
        names(&[(UserCount, Desc), (Name, Asc)]).await,
        ["Ke toan", "Kho", "Ban hang"]
    );
    assert_eq!(
        names(&[(PermissionCount, Desc)]).await,
        ["Ke toan", "Kho", "Ban hang"]
    );
    assert_eq!(
        names(&[(PermissionCount, Asc)]).await,
        ["Ban hang", "Kho", "Ke toan"]
    );

    repo.update(
        kho,
        RolePatch {
            status: Some(RoleStatus::Deactivated),
            ..Default::default()
        },
        "TEST",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        names(&[(Status, Asc), (UserCount, Desc)]).await,
        ["Ke toan", "Ban hang", "Kho"]
    );
    assert_eq!(
        names(&[(Status, Desc), (Name, Desc)]).await,
        ["Kho", "Ke toan", "Ban hang"]
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn delete_is_blocked_while_assigned_then_removes_row(pool: PgPool) {
    sync_system(&pool).await.unwrap();
    let repo = PgRoleRepo::new(pool.clone());
    let role = repo
        .create(new_role("Thủ kho", &[codes::USER_VIEW]), "TEST")
        .await
        .unwrap();
    let (u1, u2) = (
        insert_user(&pool, "u1@erp.vn").await,
        insert_user(&pool, "u2@erp.vn").await,
    );
    assign(&pool, u1, role.id).await;
    assign(&pool, u2, role.id).await;

    assert_eq!(
        repo.delete(role.id, "TEST").await.unwrap(),
        RoleDeletion::InUse { users: 2 }
    );

    sqlx::query("UPDATE users SET deleted_at = NOW() WHERE id = $1")
        .bind(u1)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        repo.delete(role.id, "TEST").await.unwrap(),
        RoleDeletion::InUse { users: 1 }
    );
    sqlx::query("DELETE FROM user_roles WHERE user_id = $1")
        .bind(u2)
        .execute(&pool)
        .await
        .unwrap();
    let actor = Uuid::now_v7().to_string();
    assert_eq!(
        repo.delete(role.id, &actor).await.unwrap(),
        RoleDeletion::Deleted
    );

    let left: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM roles WHERE id = $1), \
                (SELECT count(*) FROM role_permissions WHERE role_id = $1), \
                (SELECT count(*) FROM user_roles WHERE role_id = $1)",
    )
    .bind(role.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, (0, 0, 0));
    assert!(repo.find(role.id).await.unwrap().is_none());
    assert_eq!(
        repo.delete(role.id, "TEST").await.unwrap(),
        RoleDeletion::NotFound
    );

    let (old_name, changed_by): (String, String) = sqlx::query_as(
        "SELECT old_data->>'name', changed_by FROM audit_logs \
         WHERE table_name = 'roles' AND action = 'DELETE' AND record_id = $1",
    )
    .bind(role.id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (old_name.as_str(), changed_by.as_str()),
        ("Thủ kho", actor.as_str())
    );

    repo.create(new_role("Thủ kho", &[]), "TEST").await.unwrap();
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn delete_reports_reference_from_other_tables(pool: PgPool) {
    let repo = PgRoleRepo::new(pool.clone());
    let role = repo
        .create(new_role("Duyệt phiếu", &[]), "TEST")
        .await
        .unwrap();
    sqlx::query(
        "CREATE TABLE demo_approval (id uuid PRIMARY KEY DEFAULT uuidv7(), \
         role_id uuid NOT NULL REFERENCES roles (id) ON DELETE RESTRICT)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO demo_approval (role_id) VALUES ($1)")
        .bind(role.id)
        .execute(&pool)
        .await
        .unwrap();

    assert_eq!(
        repo.delete(role.id, "TEST").await.unwrap(),
        RoleDeletion::Referenced
    );
    assert!(
        repo.find(role.id).await.unwrap().is_some(),
        "rollback → vai trò vẫn còn"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn role_name_is_unique(pool: PgPool) {
    let repo = PgRoleRepo::new(pool.clone());
    repo.create(new_role("Kế toán", &[]), "TEST").await.unwrap();
    let err = repo
        .create(new_role("Kế toán", &[]), "TEST")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::UniqueViolation(c) if c == "uq_roles_name"),
        "{err:?}"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn system_role_is_protected(pool: PgPool) {
    sync_system(&pool).await.unwrap();
    let repo = PgRoleRepo::new(pool.clone());
    let sa = system_role_id(&pool, SUPER_ADMIN.code)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(repo.delete(sa, "TEST").await.unwrap(), RoleDeletion::System);

    let renamed = repo
        .update(
            sa,
            RolePatch {
                name: Some("Quản trị hệ thống".into()),
                ..Default::default()
            },
            "TEST",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(renamed.name, "Quản trị hệ thống");
    let err = repo
        .update(
            sa,
            RolePatch {
                status: Some(RoleStatus::Deactivated),
                ..Default::default()
            },
            "TEST",
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::CheckViolation(c) if c == CHK_ROLES_SYSTEM_PROTECTED),
        "{err:?}"
    );

    let err = sqlx::query("DELETE FROM roles WHERE id = $1")
        .bind(sa)
        .execute(&pool)
        .await
        .map_err(map_sqlx_error)
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::CheckViolation(c) if c == CHK_ROLES_SYSTEM_PROTECTED),
        "{err:?}"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn permission_catalog_comes_from_db(pool: PgPool) {
    sync_system(&pool).await.unwrap();
    let repo = PgRoleRepo::new(pool.clone());
    let all = repo.list_permissions().await.unwrap();
    assert!(
        all.iter()
            .any(|p| p.code == codes::USER_DELETE && p.description == "Xoá người dùng")
    );
    let mut sorted = all.clone();
    sorted.sort_by(|a, b| a.code.cmp(&b.code));
    assert_eq!(all, sorted);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn grantable_roles_reject_self_system_unknown_and_cycles(pool: PgPool) {
    sync_system(&pool).await.unwrap();
    let repo = PgRoleRepo::new(pool.clone());
    let sa = system_role_id(&pool, SUPER_ADMIN.code)
        .await
        .unwrap()
        .unwrap();
    let mut ids = Vec::new();
    for name in ["A", "B", "C"] {
        ids.push(repo.create(new_role(name, &[]), "TEST").await.unwrap().id);
    }
    let (a, b, c) = (ids[0], ids[1], ids[2]);

    allow(&repo, a, &[b]).await.unwrap();
    allow(&repo, b, &[c]).await.unwrap();
    check_violation(
        allow(&repo, b, &[c, a]).await,
        CHK_ROLE_GRANTABLE_ROLES_ACYCLIC,
    );
    check_violation(
        allow(&repo, c, &[a]).await,
        CHK_ROLE_GRANTABLE_ROLES_ACYCLIC,
    );
    check_violation(
        allow(&repo, a, &[b, a]).await,
        CHK_ROLE_GRANTABLE_ROLES_NOT_SELF,
    );
    check_violation(
        allow(&repo, c, &[sa]).await,
        CHK_ROLE_GRANTABLE_ROLES_NOT_SYSTEM,
    );
    let err = allow(&repo, c, &[Uuid::now_v7()]).await.unwrap_err();
    assert!(
        matches!(&err, RepoError::ForeignKeyViolation(c) if c == FK_ROLE_GRANTABLE_ROLES_GRANTABLE),
        "{err:?}"
    );

    let b_rec = repo.find(b).await.unwrap().unwrap();
    assert_eq!(
        b_rec
            .grantable_roles
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [c]
    );
    let before: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "SELECT created_at FROM role_grantable_roles WHERE role_id = $1 AND grantable_role_id = $2",
    )
    .bind(a)
    .bind(b)
    .fetch_one(&pool)
    .await
    .unwrap();
    allow(&repo, a, &[b, c]).await.unwrap();
    let after: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "SELECT created_at FROM role_grantable_roles WHERE role_id = $1 AND grantable_role_id = $2",
    )
    .bind(a)
    .bind(b)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(before, after);
    let names: Vec<String> = repo
        .find(a)
        .await
        .unwrap()
        .unwrap()
        .grantable_roles
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(names, ["B", "C"]);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn grantable_closure_is_transitive_from_active_roles(pool: PgPool) {
    sync_system(&pool).await.unwrap();
    let repo = PgRoleRepo::new(pool.clone());
    let lead = repo
        .create(new_role("Trưởng phòng NS", &[]), "TEST")
        .await
        .unwrap()
        .id;
    let hr = repo
        .create(new_role("Nhân sự", &[]), "TEST")
        .await
        .unwrap()
        .id;
    let prod = repo
        .create(new_role("Sản xuất", &[]), "TEST")
        .await
        .unwrap()
        .id;
    allow(&repo, lead, &[hr]).await.unwrap();
    allow(&repo, hr, &[prod]).await.unwrap();
    let boss = insert_user(&pool, "lead@erp.vn").await;
    assign(&pool, boss, lead).await;
    let worker = insert_user(&pool, "hr@erp.vn").await;
    assign(&pool, worker, hr).await;

    let sorted = |mut v: Vec<Uuid>| {
        v.sort();
        v
    };
    assert_eq!(
        sorted(repo.find_grantable_role_ids(boss).await.unwrap()),
        sorted(vec![hr, prod])
    );
    assert_eq!(repo.find_grantable_role_ids(worker).await.unwrap(), [prod]);
    assert_eq!(repo.find_role_ids_for_user(worker).await.unwrap(), [hr]);
    assert!(!repo.is_super_admin(boss).await.unwrap());

    let deactivate = |id: Uuid| {
        let repo = repo.clone();
        async move {
            repo.update(
                id,
                RolePatch {
                    status: Some(RoleStatus::Deactivated),
                    ..Default::default()
                },
                "TEST",
            )
            .await
            .unwrap();
        }
    };
    deactivate(hr).await;
    assert_eq!(
        sorted(repo.find_grantable_role_ids(boss).await.unwrap()),
        sorted(vec![hr, prod])
    );
    assert!(
        repo.find_grantable_role_ids(worker)
            .await
            .unwrap()
            .is_empty()
    );
    let options = repo.list_active_roles(Some(&[hr, prod])).await.unwrap();
    assert_eq!(options.iter().map(|o| o.id).collect::<Vec<_>>(), [prod]);
    deactivate(lead).await;
    assert!(repo.find_grantable_role_ids(boss).await.unwrap().is_empty());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn deleting_role_removes_its_grantable_edges(pool: PgPool) {
    let repo = PgRoleRepo::new(pool.clone());
    let (a, b, c) = (
        repo.create(new_role("A", &[]), "TEST").await.unwrap().id,
        repo.create(new_role("B", &[]), "TEST").await.unwrap().id,
        repo.create(new_role("C", &[]), "TEST").await.unwrap().id,
    );
    allow(&repo, a, &[b]).await.unwrap();
    allow(&repo, b, &[c]).await.unwrap();

    assert_eq!(repo.delete(b, "TEST").await.unwrap(), RoleDeletion::Deleted);
    assert!(
        repo.find(a)
            .await
            .unwrap()
            .unwrap()
            .grantable_roles
            .is_empty()
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM role_grantable_roles")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}
