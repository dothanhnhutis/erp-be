pub mod customer;
pub mod customer_invoice;
pub mod customer_receipt;
pub mod customer_return;
mod export;
pub mod receivable;
pub mod sales_order;

use super::master_data::normalize_optional_text;

pub(crate) fn new_text(text: &Option<String>) -> Option<String> {
    text.as_deref().and_then(normalize_optional_text)
}

pub(crate) fn changed_text(text: &Option<Option<String>>) -> Option<Option<String>> {
    text.as_ref()
        .map(|t| t.as_deref().and_then(normalize_optional_text))
}
