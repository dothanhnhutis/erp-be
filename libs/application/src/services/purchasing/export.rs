use crate::{
    dto::purchasing::PurchaseOrderResponse,
    excel::{Column, labels},
};

pub(super) fn purchase_order_columns() -> Vec<Column<PurchaseOrderResponse>> {
    type Row = PurchaseOrderResponse;
    vec![
        Column::text("Số phiếu", 18.0, |r: &Row| r.po_number.clone()),
        Column::text("Trạng thái", 18.0, |r: &Row| labels::po_status(r.status)),
        Column::text("Mã NCC", 14.0, |r: &Row| r.vendor.code.clone()),
        Column::text("Nhà cung cấp", 36.0, |r: &Row| r.vendor.name.clone()),
        Column::date("Ngày đặt", 12.0, |r: &Row| r.order_date),
        Column::date("Ngày giao dự kiến", 14.0, |r: &Row| {
            r.expected_delivery_date
        }),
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
