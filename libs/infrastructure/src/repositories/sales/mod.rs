pub mod customer;
pub mod customer_invoice;
pub mod customer_receipt;
pub mod customer_return;
pub mod receivable;
pub mod sales_order;

use domain::entities::{customer::CustomerRef, sales_order::SalesOrderRef};
use sqlx::types::uuid::Uuid;

pub(crate) const CUSTOMER_COLUMNS: &str = "c.id AS customer_id, c.code AS customer_code, \
     c.name AS customer_name, c.is_active AS customer_is_active";

#[derive(sqlx::FromRow)]
pub(crate) struct CustomerCols {
    customer_id: Option<Uuid>,
    customer_code: Option<String>,
    customer_name: Option<String>,
    customer_is_active: Option<bool>,
}

impl CustomerCols {
    pub(crate) fn into_ref(self) -> Option<CustomerRef> {
        Some(CustomerRef {
            id: self.customer_id?,
            code: self.customer_code?,
            name: self.customer_name?,
            is_active: self.customer_is_active?,
        })
    }
}

pub(crate) fn sales_order_ref(
    id: Option<Uuid>,
    so_number: Option<String>,
) -> Option<SalesOrderRef> {
    Some(SalesOrderRef {
        id: id?,
        so_number: so_number?,
    })
}
