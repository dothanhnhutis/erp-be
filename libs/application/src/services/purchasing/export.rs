use rust_decimal::Decimal;

use crate::{
    dto::{
        purchasing::PurchaseOrderResponse,
        vendor_payment::{
            PayableAmountsResponse, PayableInvoiceResponse, PayableSummaryResponse,
            PayableTotalResponse, VendorPayableResponse,
        },
    },
    excel::{Column, Sheet, labels},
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

fn amount_columns<T: 'static>(amounts: fn(&T) -> &PayableAmountsResponse) -> Vec<Column<T>> {
    let money = |title, value: fn(&PayableAmountsResponse) -> Decimal| {
        Column::money(title, 18.0, move |r: &T| value(amounts(r)))
    };
    vec![
        money("Chưa đến hạn", |a| a.not_due),
        money("Quá 1–30 ngày", |a| a.overdue_1_30),
        money("Quá 31–60 ngày", |a| a.overdue_31_60),
        money("Quá 61–90 ngày", |a| a.overdue_61_90),
        money("Quá trên 90 ngày", |a| a.overdue_over_90),
        money("Không hạn", |a| a.no_due_date),
        money("Tổng còn nợ", |a| a.outstanding),
        money("Trả trước", |a| a.advance),
        money("Còn phải trả", |a| a.net),
    ]
}

pub(super) fn payable_summary_sheets(summary: PayableSummaryResponse) -> Vec<Sheet> {
    type Row = VendorPayableResponse;
    let as_of = summary.as_of;
    let mut vendors = vec![
        Column::text("Mã NCC", 14.0, |r: &Row| r.vendor.code.clone()),
        Column::text("Nhà cung cấp", 36.0, |r: &Row| r.vendor.name.clone()),
        Column::text("Loại tiền", 10.0, |r: &Row| r.currency.as_str()),
    ];
    vendors.extend(amount_columns(|r: &Row| &r.amounts));
    let mut totals = vec![
        Column::text("Loại tiền", 10.0, |r: &PayableTotalResponse| {
            r.currency.as_str()
        }),
        Column::date("Tính đến ngày", 14.0, move |_: &PayableTotalResponse| as_of),
    ];
    totals.extend(amount_columns(|r: &PayableTotalResponse| &r.amounts));
    vec![
        Sheet::new("Công nợ theo NCC", vendors, summary.items),
        Sheet::new("Tổng hợp", totals, summary.totals),
    ]
}

pub(super) fn payable_invoice_columns() -> Vec<Column<PayableInvoiceResponse>> {
    type Row = PayableInvoiceResponse;
    vec![
        Column::text("Số nội bộ", 18.0, |r: &Row| r.invoice_number.clone()),
        Column::text("Ký hiệu", 12.0, |r: &Row| r.series.clone()),
        Column::text("Số hoá đơn", 16.0, |r: &Row| r.number.clone()),
        Column::text("Mã NCC", 14.0, |r: &Row| r.vendor.code.clone()),
        Column::text("Nhà cung cấp", 36.0, |r: &Row| r.vendor.name.clone()),
        Column::date("Ngày hoá đơn", 12.0, |r: &Row| r.invoice_date),
        Column::date("Hạn trả", 12.0, |r: &Row| r.due_date),
        Column::number("Số ngày quá hạn", 12.0, |r: &Row| {
            r.days_overdue.filter(|d| *d > 0).map(Decimal::from)
        }),
        Column::text("Loại tiền", 10.0, |r: &Row| r.currency.as_str()),
        Column::number("Tỉ giá", 12.0, |r: &Row| r.exchange_rate),
        Column::money("Tổng tiền", 18.0, |r: &Row| r.total_amount),
        Column::money("Đã trả", 18.0, |r: &Row| r.paid_amount),
        Column::money("Còn nợ", 18.0, |r: &Row| r.outstanding_amount),
    ]
}
