use crate::{
    dto::sales::SalesOrderResponse,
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
