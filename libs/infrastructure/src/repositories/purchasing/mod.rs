//! Repo nhà cung cấp + phiếu mua hàng. Alias cố định trong mọi câu SQL:
//! `v` = vendors, `vi` = vendor_items, `i` = items, `b` = uoms (đơn vị chính của hàng),
//! `p` = purchase_orders, `l` = purchase_order_lines.

pub mod purchase_order;
pub mod vendor;
pub mod vendor_invoice;

use std::str::FromStr;

use domain::{
    entities::item::{ItemRef, ItemType},
    errors::DomainError,
};
use sqlx::types::uuid::Uuid;

pub(crate) use super::catalog::count;

pub(crate) fn item_ref(
    id: Uuid,
    code: String,
    name: String,
    item_type: &str,
    base_uom_code: String,
    is_active: bool,
) -> Result<ItemRef, DomainError> {
    Ok(ItemRef {
        id,
        code,
        name,
        item_type: ItemType::from_str(item_type)?,
        base_uom_code,
        is_active,
    })
}
