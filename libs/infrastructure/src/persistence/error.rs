use domain::cache::CacheError;
use domain::repositories::RepoError;
use redis::ServerErrorKind;
use redis::{self};
use sqlx::error::ErrorKind;

const RESTRICT_VIOLATION: &str = "23001";

const EXCLUSION_VIOLATION: &str = "23P01";

const NUMERIC_VALUE_OUT_OF_RANGE: &str = "22003";

pub fn map_sqlx_error(err: sqlx::Error) -> RepoError {
    if let Some(db) = err.as_database_error() {
        match db.code().as_deref() {
            Some(RESTRICT_VIOLATION) => {
                return RepoError::ForeignKeyViolation(
                    db.constraint().unwrap_or_default().to_owned(),
                );
            }
            Some(NUMERIC_VALUE_OUT_OF_RANGE) => return RepoError::NumericOverflow,
            Some(EXCLUSION_VIOLATION) => {
                return RepoError::CheckViolation(db.constraint().unwrap_or_default().to_owned());
            }
            _ => {}
        }
        match db.kind() {
            ErrorKind::UniqueViolation => {
                return RepoError::UniqueViolation(db.constraint().unwrap_or_default().to_owned());
            }
            ErrorKind::ForeignKeyViolation => {
                return RepoError::ForeignKeyViolation(
                    db.constraint().unwrap_or_default().to_owned(),
                );
            }
            ErrorKind::CheckViolation => {
                return RepoError::CheckViolation(db.constraint().unwrap_or_default().to_owned());
            }
            _ => {}
        }
    }
    RepoError::Unexpected(Box::new(err))
}

pub fn map_redis(err: redis::RedisError) -> CacheError {
    let transient = err.is_timeout()
        || err.is_connection_dropped()
        || err.is_connection_refusal()
        || err.is_io_error()
        || err.is_cluster_error()
        || matches!(
            err.kind(),
            redis::ErrorKind::Server(
                ServerErrorKind::BusyLoading
                    | ServerErrorKind::MasterDown
                    | ServerErrorKind::ReadOnly
            )
        );

    if transient {
        CacheError::Unavailable(Box::new(err))
    } else {
        CacheError::Unexpected(Box::new(err))
    }
}

pub fn map_json(err: serde_json::Error) -> CacheError {
    CacheError::Serialization(err.to_string())
}
