pub mod item_price;
pub mod payable;
pub mod purchase_order;
pub mod vendor;
pub mod vendor_invoice;
pub mod vendor_payment;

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
