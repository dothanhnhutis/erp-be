pub mod system;
pub mod uoms;

use domain::entities::audit_log::SEEDER_ACTOR;
use sqlx::{Postgres, Transaction};

pub const SEED_LOCK_KEY: i64 = 0x0045_5250_5345_4544;

pub const SEED_ACTOR: &str = SEEDER_ACTOR;

pub async fn lock(tx: &mut Transaction<'_, Postgres>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT pg_advisory_xact_lock($1), set_config('ich_app.current_user_id', $2, true)",
    )
    .bind(SEED_LOCK_KEY)
    .bind(SEED_ACTOR)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
