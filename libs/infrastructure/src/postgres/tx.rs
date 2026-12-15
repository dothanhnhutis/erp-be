use sqlx::{PgPool, Postgres, Transaction};

pub async fn begin_as(
    pool: &PgPool,
    actor: &str,
) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    set_actor(&mut tx, actor).await?;
    Ok(tx)
}

pub async fn set_actor(tx: &mut Transaction<'_, Postgres>, actor: &str) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT set_config('ich_app.current_user_id', $1, true)")
        .bind(actor)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
