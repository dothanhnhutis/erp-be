use domain::entities::payable::InvoicePaymentStatus;

use super::customer_invoice::{kind_label, status_label};
use crate::{
    dto::{customer_invoice::CustomerInvoiceResponse, sales::SalesOrderResponse},
    excel::{Column, labels},
};

pub(super) fn sales_order_columns() -> Vec<Column<SalesOrderResponse>> {
    type Row = SalesOrderResponse;
    vec![
        Column::text("Số đơn", 18.0, |r: &Row| r.so_number.clone()),
        Column::text("Trạng thái", 18.0, |r: &Row| labels::so_status(r.status)),
        Column::text("Mã khách", 14.0, |r: &Row| r.customer.code.clone()),
        Column::text("Khách hàng", 36.0, |r: &Row| r.customer.name.clone()),
        Column::text("Số PO của khách", 18.0, |r: &Row| {
            r.customer_po_no.clone()
        }),
        Column::date("Ngày đặt", 12.0, |r: &Row| r.order_date),
        Column::date("Ngày giao dự kiến", 14.0, |r: &Row| {
            r.expected_delivery_date
        }),
        Column::text("Người nhận", 24.0, |r: &Row| r.ship_contact.clone()),
        Column::text("Điện thoại", 16.0, |r: &Row| r.ship_phone.clone()),
        Column::text("Địa chỉ giao", 40.0, |r: &Row| r.ship_address.clone()),
        Column::text("Loại tiền", 10.0, |r: &Row| r.currency.as_str()),
        Column::number("Tỉ giá", 12.0, |r: &Row| r.exchange_rate),
        Column::money("Tiền hàng", 18.0, |r: &Row| r.subtotal),
        Column::money("Phí vận chuyển", 16.0, |r: &Row| r.shipping_fee),
        Column::money("Thuế", 16.0, |r: &Row| r.tax_amount),
        Column::money("Chiết khấu", 16.0, |r: &Row| r.discount_amount),
        Column::money("Tổng tiền", 18.0, |r: &Row| r.total_amount),
        Column::money("Tổng tiền (VND)", 20.0, |r: &Row| r.total_amount_vnd),
        Column::text("Người tạo", 18.0, |r: &Row| {
            labels::user(&r.created_by)
        }),
        Column::datetime("Thời điểm tạo", 20.0, |r: &Row| r.created_at),
        Column::text("Ghi chú", 40.0, |r: &Row| r.notes.clone()),
    ]
}

fn payment_label(s: Option<InvoicePaymentStatus>) -> &'static str {
    match s {
        Some(InvoicePaymentStatus::Unpaid) => "Chưa thu",
        Some(InvoicePaymentStatus::Partial) => "Thu một phần",
        Some(InvoicePaymentStatus::Paid) => "Đã thu đủ",
        None => "",
    }
}

pub(super) fn customer_invoice_columns() -> Vec<Column<CustomerInvoiceResponse>> {
    type Row = CustomerInvoiceResponse;
    vec![
        Column::text("Số chứng từ", 16.0, |r: &Row| {
            r.invoice_number.clone()
        }),
        Column::text("Loại", 22.0, |r: &Row| kind_label(r.kind)),
        Column::text("Trạng thái", 14.0, |r: &Row| status_label(r.status)),
        Column::text("Ký hiệu", 12.0, |r: &Row| r.series.clone()),
        Column::text("Số hoá đơn", 14.0, |r: &Row| r.number.clone()),
        Column::date("Ngày hoá đơn", 12.0, |r: &Row| r.invoice_date),
        Column::date("Hạn thanh toán", 14.0, |r: &Row| r.due_date),
        Column::text("Mã khách", 14.0, |r: &Row| r.customer.code.clone()),
        Column::text("Khách hàng", 36.0, |r: &Row| r.customer.name.clone()),
        Column::text("Hoá đơn gốc", 16.0, |r: &Row| {
            r.original_invoice
                .as_ref()
                .map(|o| o.invoice_number.clone())
        }),
        Column::text("Phiếu xuất", 24.0, |r: &Row| r.issue_numbers.join(", ")),
        Column::text("Đơn bán", 24.0, |r: &Row| r.so_numbers.join(", ")),
        Column::text("Phiếu trả hàng", 24.0, |r: &Row| {
            r.return_numbers.join(", ")
        }),
        Column::text("Loại tiền", 10.0, |r: &Row| r.currency.as_str()),
        Column::number("Tỉ giá", 12.0, |r: &Row| r.exchange_rate),
        Column::money("Tiền hàng", 18.0, |r: &Row| r.subtotal),
        Column::money("Thuế", 16.0, |r: &Row| r.tax_amount),
        Column::money("Tổng tiền", 18.0, |r: &Row| r.total_amount),
        Column::money("Tổng tiền (VND)", 20.0, |r: &Row| r.total_amount_vnd),
        Column::money("Đã thu", 18.0, |r: &Row| r.paid_amount),
        Column::money("Còn nợ", 18.0, |r: &Row| r.outstanding_amount),
        Column::text("Thu tiền", 14.0, |r: &Row| {
            payment_label(r.payment_status)
        }),
        Column::money("Đã cấn trừ", 18.0, |r: &Row| r.applied_amount),
        Column::money("Chưa cấn trừ", 18.0, |r: &Row| r.unapplied_amount),
        Column::text("Người tạo", 18.0, |r: &Row| {
            labels::user(&r.created_by)
        }),
        Column::datetime("Thời điểm tạo", 20.0, |r: &Row| r.created_at),
        Column::datetime("Thời điểm ghi sổ", 20.0, |r: &Row| r.posted_at),
        Column::text("Lý do huỷ", 30.0, |r: &Row| r.cancel_reason.clone()),
        Column::text("Ghi chú", 40.0, |r: &Row| r.notes.clone()),
    ]
}
