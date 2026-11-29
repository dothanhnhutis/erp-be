//! Repo đơn vị tính + hàng hoá. Alias cố định trong mọi câu SQL:
//! `u` = uoms, `i` = items, `c` = item_uom_conversions (ảnh / tài liệu: xem `item_file`).

pub mod item;
pub mod item_file;
pub mod uom;

use std::str::FromStr;

use domain::{
    entities::item::{UomDimension, UomRef},
    errors::DomainError,
};
use sqlx::types::uuid::Uuid;

pub(crate) fn count(n: i64) -> u64 {
    n.max(0) as u64
}

fn uom_ref(
    id: Uuid,
    code: String,
    name: String,
    dimension: &str,
    is_active: bool,
) -> Result<UomRef, DomainError> {
    Ok(UomRef {
        id,
        code,
        name,
        dimension: UomDimension::from_str(dimension)?,
        is_active,
    })
}
