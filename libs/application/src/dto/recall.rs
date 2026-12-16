use chrono::{DateTime, Utc};
use domain::entities::{
    customer::CustomerRef,
    recall::{LotRecall, RecallCustomer, RecallDelivery, RecallLot},
};
use rust_decimal::Decimal;
use serde::Serialize;
use uuid::Uuid;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    purchasing::ItemRefResponse,
    sales::{CustomerRefResponse, SalesOrderRefResponse},
    stock::StockDocResponse,
};

#[derive(Debug, Serialize)]
pub struct RecallLotResponse {
    pub id: Uuid,
    pub lot_code: String,
    pub item: ItemRefResponse,
}

impl From<RecallLot> for RecallLotResponse {
    fn from(l: RecallLot) -> Self {
        Self {
            id: l.id,
            lot_code: l.lot_code,
            item: l.item.into(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RecallDeliveryResponse {
    pub issue: StockDocResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub issued_at: DateTime<Utc>,
    pub lot_code: String,
    pub qty_base: Decimal,
    pub sales_order: Option<SalesOrderRefResponse>,
}

impl From<RecallDelivery> for RecallDeliveryResponse {
    fn from(d: RecallDelivery) -> Self {
        Self {
            issue: d.issue.into(),
            issued_at: d.issued_at,
            lot_code: d.lot_code,
            qty_base: d.qty_base.normalize(),
            sales_order: d.sales_order.map(Into::into),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RecallCustomerResponse {
    pub customer: Option<CustomerRefResponse>,
    pub name: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    pub contact_name: Option<String>,
    pub item: ItemRefResponse,
    pub base_uom_code: String,
    pub issued_qty_base: Decimal,
    pub returned_qty_base: Decimal,
    pub outstanding_qty_base: Decimal,
    pub deliveries: Vec<RecallDeliveryResponse>,
}

impl From<RecallCustomer> for RecallCustomerResponse {
    fn from(r: RecallCustomer) -> Self {
        let name = r.name().map(str::to_owned);
        let outstanding = r.outstanding_qty_base().normalize();
        let (customer, phone, email, address, contact_name) = match r.customer {
            Some(c) => (
                Some(CustomerRef {
                    id: c.id,
                    code: c.code,
                    name: c.name,
                    is_active: c.is_active,
                }),
                c.phone,
                c.email,
                c.address,
                c.contact_name,
            ),
            None => Default::default(),
        };
        Self {
            customer: customer.map(Into::into),
            name,
            phone,
            email,
            address,
            contact_name,
            base_uom_code: r.item.base_uom_code.clone(),
            item: r.item.into(),
            issued_qty_base: r.issued_qty_base.normalize(),
            returned_qty_base: r.returned_qty_base.normalize(),
            outstanding_qty_base: outstanding,
            deliveries: r.deliveries.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LotRecallResponse {
    pub lots: Vec<RecallLotResponse>,
    pub customers: Vec<RecallCustomerResponse>,
    pub truncated: bool,
}

impl From<LotRecall> for LotRecallResponse {
    fn from(r: LotRecall) -> Self {
        Self {
            lots: r.lots.into_iter().map(Into::into).collect(),
            customers: r.customers.into_iter().map(Into::into).collect(),
            truncated: r.truncated,
        }
    }
}
