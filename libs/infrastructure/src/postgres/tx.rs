use sqlx::{PgPool, Postgres, Transaction};

/// Mở transaction và đánh dấu người thực hiện cho trigger audit (`ich_app.current_user_id`).
/// `actor`: uuid user, hoặc nhãn tiến trình (`SYSTEM`, `SEEDER`...).
pub async fn begin_as(
    pool: &PgPool,
    actor: &str,
) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    set_actor(&mut tx, actor).await?;
    Ok(tx)
}

/// Đổi người thực hiện giữa transaction (vd khi chỉ biết user sau một truy vấn).
pub async fn set_actor(tx: &mut Transaction<'_, Postgres>, actor: &str) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT set_config('ich_app.current_user_id', $1, true)")
        .bind(actor)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
