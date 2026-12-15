pub mod coverage;
pub mod doc_number;
pub mod pool;
pub mod query;
pub mod tx;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
