use chrono::{DateTime, Utc};
use domain::entities::{
    currency::Currency,
    delivery::{
        DeliveryConfirmation, DeliveryCustomer, DeliveryNote, DeliveryNoteLine, DeliveryStatus,
    },
    stock::{PartialDate, StockDocStatus},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::{Validate, ValidationError};

use crate::dto::{
    auth::serialize_dt_to_3millis, customer_receipt::CompanyResponse,
    pagination::serialize_opt_dt_to_3millis,
};

pub fn delivery_url(web_app_url: Option<&str>, token: &str) -> Option<String> {
    web_app_url.map(|base| format!("{base}/giao-hang/{token}"))
}

pub fn is_token(token: &str) -> bool {
    (32..=64).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Debug, Serialize)]
pub struct DeliveryCustomerResponse {
    pub code: String,
    pub name: String,
    pub address: Option<String>,
    pub tax_code: Option<String>,
    pub phone: Option<String>,
    pub contact_name: Option<String>,
}

impl From<DeliveryCustomer> for DeliveryCustomerResponse {
    fn from(c: DeliveryCustomer) -> Self {
        Self {
            code: c.code,
            name: c.name,
            address: c.address,
            tax_code: c.tax_code,
            phone: c.phone,
            contact_name: c.contact_name,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DeliverySalesOrderResponse {
    pub id: Uuid,
    pub so_number: String,
    pub customer_po_no: Option<String>,
    pub currency: Currency,
    pub ship_contact: Option<String>,
    pub ship_phone: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct DeliveryLineResponse {
    pub line_no: i32,
    pub item_code: String,
    pub item_name: String,
    pub lot_code: String,
    pub market_lot_code: Option<String>,
    pub mfg_date: Option<PartialDate>,
    pub expiry_date: Option<PartialDate>,
    pub uom_code: String,
    pub uom_name: String,
    pub qty: Decimal,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    pub amount: Option<Decimal>,
    pub vat_amount: Option<Decimal>,
}

impl From<DeliveryNoteLine> for DeliveryLineResponse {
    fn from(l: DeliveryNoteLine) -> Self {
        Self {
            amount: l.amount(),
            vat_amount: l.vat_amount(),
            line_no: l.line_no,
            item_code: l.item_code,
            item_name: l.item_name,
            lot_code: l.lot_code,
            market_lot_code: l.market_lot_code,
            mfg_date: l.mfg_date,
            expiry_date: l.expiry_date,
            uom_code: l.uom_code,
            uom_name: l.uom_name,
            qty: l.qty,
            unit_price: l.unit_price.map(|d| d.normalize()),
            vat_rate_pct: l.vat_rate_pct.map(|d| d.normalize()),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DeliveryConfirmationResponse {
    pub token: String,
    pub url: Option<String>,
    pub status: DeliveryStatus,
    pub receiver_name: Option<String>,
    pub receiver_phone: Option<String>,
    pub note: Option<String>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub confirmed_at: Option<DateTime<Utc>>,
}

impl DeliveryConfirmationResponse {
    fn new(c: DeliveryConfirmation, web_app_url: Option<&str>) -> Self {
        Self {
            url: delivery_url(web_app_url, &c.token),
            token: c.token,
            status: c.status,
            receiver_name: c.receiver_name,
            receiver_phone: c.receiver_phone,
            note: c.note,
            confirmed_at: c.confirmed_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DeliveryNoteResponse {
    pub company: CompanyResponse,
    pub issue_id: Uuid,
    pub issue_number: String,
    pub status: StockDocStatus,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub issued_at: DateTime<Utc>,
    pub customer: Option<DeliveryCustomerResponse>,
    pub counterparty: Option<String>,
    pub ship_address: Option<String>,
    pub notes: Option<String>,
    pub sales_order: Option<DeliverySalesOrderResponse>,
    pub warehouses: Vec<String>,
    pub created_by: String,
    pub lines: Vec<DeliveryLineResponse>,
    pub total_qty: Decimal,
    pub total_amount: Decimal,
    pub total_vat_amount: Decimal,
    pub total_with_vat: Decimal,
    pub confirmation: Option<DeliveryConfirmationResponse>,
}

impl DeliveryNoteResponse {
    pub fn new(company: CompanyResponse, n: DeliveryNote, web_app_url: Option<&str>) -> Self {
        let totals = n.totals();
        Self {
            company,
            issue_id: n.issue_id,
            issue_number: n.issue_number,
            status: n.status,
            issued_at: n.issued_at,
            customer: n.customer.map(Into::into),
            counterparty: n.counterparty,
            ship_address: n.ship_address,
            notes: n.notes,
            sales_order: n.sales_order.map(|s| DeliverySalesOrderResponse {
                id: s.id,
                so_number: s.so_number,
                customer_po_no: s.customer_po_no,
                currency: s.currency,
                ship_contact: s.ship_contact,
                ship_phone: s.ship_phone,
            }),
            warehouses: n.warehouses,
            created_by: n.created_by,
            lines: n.lines.into_iter().map(Into::into).collect(),
            total_qty: totals.qty.normalize(),
            total_amount: totals.amount.normalize(),
            total_vat_amount: totals.vat_amount.normalize(),
            total_with_vat: (totals.amount + totals.vat_amount).normalize(),
            confirmation: n
                .confirmation
                .map(|c| DeliveryConfirmationResponse::new(c, web_app_url)),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PublicCompanyResponse {
    pub name: String,
    pub phone: String,
}

#[derive(Debug, Serialize)]
pub struct PublicDeliveryLineResponse {
    pub line_no: i32,
    pub item_code: String,
    pub item_name: String,
    pub lot_code: String,
    pub market_lot_code: Option<String>,
    pub expiry_date: Option<PartialDate>,
    pub uom_code: String,
    pub uom_name: String,
    pub qty: Decimal,
}

#[derive(Debug, Serialize)]
pub struct PublicDeliveryResponse {
    pub company: PublicCompanyResponse,
    pub issue_number: String,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub issued_at: DateTime<Utc>,
    pub cancelled: bool,
    pub customer_name: Option<String>,
    pub ship_address: Option<String>,
    pub lines: Vec<PublicDeliveryLineResponse>,
    pub total_qty: Decimal,
    pub status: DeliveryStatus,
    pub receiver_name: Option<String>,
    pub note: Option<String>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub confirmed_at: Option<DateTime<Utc>>,
}

impl PublicDeliveryResponse {
    pub fn new(company: &CompanyResponse, n: DeliveryNote) -> Self {
        let total_qty = n.totals().qty.normalize();
        let customer_name = n.receiver().map(str::to_owned);
        let confirmation = n.confirmation;
        Self {
            company: PublicCompanyResponse {
                name: company.name.clone(),
                phone: company.phone.clone(),
            },
            issue_number: n.issue_number,
            issued_at: n.issued_at,
            cancelled: n.status == StockDocStatus::Cancelled,
            customer_name,
            ship_address: n.ship_address,
            lines: n
                .lines
                .into_iter()
                .map(|l| PublicDeliveryLineResponse {
                    line_no: l.line_no,
                    item_code: l.item_code,
                    item_name: l.item_name,
                    lot_code: l.lot_code,
                    market_lot_code: l.market_lot_code,
                    expiry_date: l.expiry_date,
                    uom_code: l.uom_code,
                    uom_name: l.uom_name,
                    qty: l.qty,
                })
                .collect(),
            total_qty,
            status: confirmation
                .as_ref()
                .map_or(DeliveryStatus::Pending, |c| c.status),
            receiver_name: confirmation.as_ref().and_then(|c| c.receiver_name.clone()),
            note: confirmation.as_ref().and_then(|c| c.note.clone()),
            confirmed_at: confirmation.and_then(|c| c.confirmed_at),
        }
    }
}

fn confirm_status(status: &DeliveryStatus) -> Result<(), ValidationError> {
    if *status == DeliveryStatus::Pending {
        return Err(ValidationError::new("status")
            .with_message("Chọn đã nhận đủ hàng hoặc có vấn đề".into()));
    }
    Ok(())
}

fn not_blank(s: &str) -> Result<(), ValidationError> {
    if s.trim().is_empty() {
        return Err(
            ValidationError::new("receiver_name").with_message("Nhập tên người nhận hàng".into())
        );
    }
    Ok(())
}

fn problem_needs_note(req: &ConfirmDeliveryRequest) -> Result<(), ValidationError> {
    let blank = req.note.as_deref().is_none_or(|n| n.trim().is_empty());
    if req.status == DeliveryStatus::Problem && blank {
        return Err(
            ValidationError::new("note").with_message("Nhập vấn đề gặp phải khi nhận hàng".into())
        );
    }
    Ok(())
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
#[validate(schema(function = "problem_needs_note"))]
pub struct ConfirmDeliveryRequest {
    #[validate(custom(function = "confirm_status"))]
    pub status: DeliveryStatus,
    #[validate(
        custom(function = "not_blank"),
        length(max = 255, message = "Tên người nhận tối đa 255 ký tự")
    )]
    pub receiver_name: String,
    #[validate(length(max = 50, message = "Số điện thoại tối đa 50 ký tự"))]
    pub receiver_phone: Option<String>,
    #[validate(length(max = 1000, message = "Ghi chú tối đa 1000 ký tự"))]
    pub note: Option<String>,
}

fn trimmed(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

impl ConfirmDeliveryRequest {
    pub fn into_receipt(
        self,
        client_ip: Option<String>,
        user_agent: Option<String>,
    ) -> domain::entities::delivery::DeliveryReceipt {
        domain::entities::delivery::DeliveryReceipt {
            status: self.status,
            receiver_name: self.receiver_name.trim().to_owned(),
            receiver_phone: trimmed(self.receiver_phone),
            note: trimmed(self.note),
            client_ip,
            user_agent: user_agent.map(|u| u.chars().take(500).collect()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(status: DeliveryStatus, name: &str, note: Option<&str>) -> ConfirmDeliveryRequest {
        ConfirmDeliveryRequest {
            status,
            receiver_name: name.into(),
            receiver_phone: Some("  ".into()),
            note: note.map(Into::into),
        }
    }

    #[test]
    fn confirm_request_rules() {
        assert!(
            req(DeliveryStatus::Received, "Lan", None)
                .validate()
                .is_ok()
        );
        assert!(
            req(DeliveryStatus::Pending, "Lan", None)
                .validate()
                .is_err()
        );
        assert!(
            req(DeliveryStatus::Received, "  ", None)
                .validate()
                .is_err()
        );
        assert!(
            req(DeliveryStatus::Problem, "Lan", Some(" "))
                .validate()
                .is_err()
        );
        assert!(
            req(DeliveryStatus::Problem, "Lan", Some("Thiếu hàng"))
                .validate()
                .is_ok()
        );
        let r = req(DeliveryStatus::Received, " Lan ", Some(" ")).into_receipt(None, None);
        assert_eq!(r.receiver_name, "Lan");
        assert_eq!(r.receiver_phone, None);
        assert_eq!(r.note, None);
    }

    #[test]
    fn token_and_url() {
        let token = "a".repeat(64);
        assert!(is_token(&token));
        assert!(!is_token("abc"));
        assert!(!is_token(&"z".repeat(40)));
        assert_eq!(
            delivery_url(Some("https://erp.vn"), "ab").as_deref(),
            Some("https://erp.vn/giao-hang/ab")
        );
        assert_eq!(delivery_url(None, "ab"), None);
    }
}
