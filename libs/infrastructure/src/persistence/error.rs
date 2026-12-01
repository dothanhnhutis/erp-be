use domain::cache::CacheError;
use domain::repositories::RepoError;
use redis::ServerErrorKind;
use redis::{self};
use sqlx::error::ErrorKind;

/// SQLSTATE `restrict_violation`: khoá ngoại `ON DELETE/UPDATE RESTRICT` chặn. sqlx không xếp
/// mã này vào `ErrorKind::ForeignKeyViolation` (chỉ `23503`, của NO ACTION) nên phải tự nhận.
const RESTRICT_VIOLATION: &str = "23001";

/// SQLSTATE `exclusion_violation`: ràng buộc EXCLUDE (vd hai BOM ACTIVE chồng hiệu lực). Coi như
/// CHECK giữa nhiều dòng → `CheckViolation(tên ràng buộc)`.
const EXCLUSION_VIOLATION: &str = "23P01";

/// SQLSTATE `numeric_value_out_of_range`: số vượt độ chính xác của cột `NUMERIC` (vd tổng tiền
/// do trigger cộng dồn, cột generated).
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
            // Gồm cả trigger RAISE ... USING ERRCODE = 'check_violation', CONSTRAINT = '...'
            ErrorKind::CheckViolation => {
                return RepoError::CheckViolation(db.constraint().unwrap_or_default().to_owned());
            }
            _ => {}
        }
    }
    RepoError::Unexpected(Box::new(err))
}

pub fn map_redis(err: redis::RedisError) -> CacheError {
    // Nhóm "cache tạm không khả dụng" → degrade, fallback nguồn sự thật (DB)
    let transient = err.is_timeout()
        || err.is_connection_dropped()
        || err.is_connection_refusal()
        || err.is_io_error()
        || err.is_cluster_error()            // Moved / Ask / TryAgain / ClusterDown
        || matches!(
            err.kind(),
            redis::ErrorKind::Server(
                ServerErrorKind::BusyLoading   // server đang load dump
                    | ServerErrorKind::MasterDown
                    | ServerErrorKind::ReadOnly // ghi nhầm vào replica
            )
        );

    if transient {
        CacheError::Unavailable(Box::new(err))
    } else {
        CacheError::Unexpected(Box::new(err)) // ResponseError, ExecAbort, AuthFailed, config…
    }
}

pub fn map_json(err: serde_json::Error) -> CacheError {
    CacheError::Serialization(err.to_string())
}
