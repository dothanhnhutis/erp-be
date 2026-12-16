use domain::{
    outbox::DeletePublicObjectsJob,
    repositories::{AvatarRepo, NewAvatar, UserAdminRepo, UserChange},
};
use infrastructure::repositories::{avatar_repo::PgAvatarRepo, user_repo::PgUserRepo};
use sqlx::PgPool;
use uuid::Uuid;

const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA";

async fn insert_user(pool: &PgPool, email: &str, status: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO users (email, status, password_hash) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(email)
    .bind(status)
    .bind(HASH)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn new_avatar(user: Uuid) -> NewAvatar {
    let file_id = Uuid::now_v7();
    NewAvatar {
        file_id,
        destination: format!("avatars/{user}/{file_id}"),
        original_name: "chan dung.png".into(),
        mime_type: "image/jpeg",
        size: 34_567,
        side: 512,
    }
}

async fn delete_jobs(pool: &PgPool) -> Vec<(Vec<String>, i64)> {
    let rows: Vec<(sqlx::types::Json<DeletePublicObjectsJob>, i64)> = sqlx::query_as(
        "SELECT payload, EXTRACT(EPOCH FROM available_at - NOW())::BIGINT FROM outbox_events \
         WHERE topic = 'storage.delete_public' ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    rows.into_iter()
        .map(|(job, secs)| (job.0.keys, secs))
        .collect()
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn replace_retires_old_avatar_and_schedules_object_cleanup(pool: PgPool) {
    let repo = PgAvatarRepo::new(pool.clone());
    let user = insert_user(&pool, "an@erp.vn", "ACTIVE").await;
    assert!(repo.current(user).await.unwrap().is_none());

    let first = new_avatar(user);
    assert!(repo.replace(user, first.clone(), 3600).await.unwrap());
    let current = repo.current(user).await.unwrap().unwrap();
    assert_eq!(
        (current.file_id, current.destination.as_str()),
        (first.file_id, first.destination.as_str())
    );
    assert_eq!(current.main_key(), format!("{}/512.jpg", first.destination));
    let (visibility, path, uploaded_by, size): (String, String, Uuid, i64) =
        sqlx::query_as("SELECT visibility, path, uploaded_by, size FROM files WHERE id = $1")
            .bind(first.file_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        (visibility.as_str(), uploaded_by, size),
        ("PUBLIC", user, 34_567)
    );
    assert_eq!(path, current.main_key());
    assert!(
        delete_jobs(&pool).await.is_empty(),
        "chưa có ảnh cũ → không có gì để xoá"
    );

    let second = new_avatar(user);
    assert!(repo.replace(user, second.clone(), 3600).await.unwrap());
    assert_eq!(
        repo.current(user).await.unwrap().unwrap().file_id,
        second.file_id
    );
    let old_deleted: (bool, bool, bool) = sqlx::query_as(
        "SELECT f.deleted_at IS NOT NULL, ua.deleted_at IS NOT NULL, ua.is_primary \
         FROM files f JOIN user_avatars ua ON ua.file_id = f.id WHERE f.id = $1",
    )
    .bind(first.file_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(old_deleted, (true, true, false));

    let jobs = delete_jobs(&pool).await;
    assert_eq!(jobs.len(), 1);
    let (keys, due_in) = &jobs[0];
    assert_eq!(
        keys,
        &[
            format!("{}/512.jpg", first.destination),
            format!("{}/128.jpg", first.destination)
        ]
    );
    assert!(
        (3590..=3600).contains(due_in),
        "hẹn giờ ~1 giờ, còn {due_in}s"
    );

    assert!(repo.remove(user, 60).await.unwrap());
    assert!(repo.current(user).await.unwrap().is_none());
    assert!(!repo.remove(user, 60).await.unwrap());
    let jobs = delete_jobs(&pool).await;
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[1].0[0], format!("{}/512.jpg", second.destination));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn inactive_user_cannot_set_avatar(pool: PgPool) {
    let repo = PgAvatarRepo::new(pool.clone());
    let user = insert_user(&pool, "khoa@erp.vn", "DEACTIVATED").await;
    assert!(!repo.replace(user, new_avatar(user), 0).await.unwrap());
    let files: i64 = sqlx::query_scalar("SELECT count(*) FROM files")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(files, 0);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn avatar_shows_in_user_list_and_goes_with_deleted_user(pool: PgPool) {
    let avatars = PgAvatarRepo::new(pool.clone());
    let users = PgUserRepo::new(pool.clone());
    let user = insert_user(&pool, "an@erp.vn", "ACTIVE").await;
    let other = insert_user(&pool, "binh@erp.vn", "ACTIVE").await;
    let avatar = new_avatar(user);
    avatars.replace(user, avatar.clone(), 3600).await.unwrap();

    let found = users.find_with_roles(user).await.unwrap().unwrap();
    assert_eq!(
        found.avatar.map(|a| a.destination),
        Some(avatar.destination.clone())
    );
    assert!(
        users
            .find_with_roles(other)
            .await
            .unwrap()
            .unwrap()
            .avatar
            .is_none()
    );

    assert!(matches!(
        users.soft_delete(user, "TEST").await.unwrap(),
        UserChange::Done(_)
    ));
    assert!(avatars.current(user).await.unwrap().is_none());
    let jobs = delete_jobs(&pool).await;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].0[0], format!("{}/512.jpg", avatar.destination));
    assert!(jobs[0].1 <= 0, "user đã xoá → xoá object ngay");
}
