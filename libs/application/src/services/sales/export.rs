use chrono::NaiveDate;
use domain::entities::payable::InvoicePaymentStatus;
use rust_decimal::Decimal;

use super::{
    customer_invoice::{kind_label, status_label},
    customer_receipt::invoice_kind_label,
};
use crate::{
    dto::{
        customer_invoice::CustomerInvoiceResponse,
        customer_receipt::{
            CustomerReceivableResponse, CustomerStatementResponse, ReceivableInvoiceResponse,
            ReceivableSummaryResponse,
        },
        sales::SalesOrderResponse,
        vendor_payment::{PayableAmountsResponse, PayableTotalResponse},
    },
    excel::{Column, Sheet, labels},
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

fn receivable_amount_columns<T: 'static>(
    amounts: fn(&T) -> &PayableAmountsResponse,
) -> Vec<Column<T>> {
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
        money("Khách trả trước", |a| a.advance),
        money("Còn phải thu", |a| a.net),
    ]
}

pub(super) fn receivable_summary_sheets(summary: ReceivableSummaryResponse) -> Vec<Sheet> {
    type Row = CustomerReceivableResponse;
    let as_of = summary.as_of;
    let mut customers = vec![
        Column::text("Mã khách", 14.0, |r: &Row| r.customer.code.clone()),
        Column::text("Khách hàng", 36.0, |r: &Row| r.customer.name.clone()),
        Column::text("Loại tiền", 10.0, |r: &Row| r.currency.as_str()),
    ];
    customers.extend(receivable_amount_columns(|r: &Row| &r.amounts));
    let mut totals = vec![
        Column::text("Loại tiền", 10.0, |r: &PayableTotalResponse| {
            r.currency.as_str()
        }),
        Column::date("Tính đến ngày", 14.0, move |_: &PayableTotalResponse| as_of),
    ];
    totals.extend(receivable_amount_columns(|r: &PayableTotalResponse| {
        &r.amounts
    }));
    vec![
        Sheet::new("Công nợ theo khách", customers, summary.items),
        Sheet::new("Tổng hợp", totals, summary.totals),
    ]
}

pub(super) fn receivable_invoice_columns() -> Vec<Column<ReceivableInvoiceResponse>> {
    type Row = ReceivableInvoiceResponse;
    vec![
        Column::text("Số nội bộ", 18.0, |r: &Row| r.invoice_number.clone()),
        Column::text("Loại", 14.0, |r: &Row| invoice_kind_label(r.kind)),
        Column::text("Ký hiệu", 12.0, |r: &Row| r.series.clone()),
        Column::text("Số hoá đơn", 16.0, |r: &Row| r.number.clone()),
        Column::text("Mã khách", 14.0, |r: &Row| r.customer.code.clone()),
        Column::text("Khách hàng", 36.0, |r: &Row| r.customer.name.clone()),
        Column::date("Ngày hoá đơn", 12.0, |r: &Row| r.invoice_date),
        Column::date("Hạn thanh toán", 12.0, |r: &Row| r.due_date),
        Column::number("Số ngày quá hạn", 12.0, |r: &Row| {
            r.days_overdue.filter(|d| *d > 0).map(Decimal::from)
        }),
        Column::text("Loại tiền", 10.0, |r: &Row| r.currency.as_str()),
        Column::number("Tỉ giá", 12.0, |r: &Row| r.exchange_rate),
        Column::money("Tổng tiền", 18.0, |r: &Row| r.total_amount),
        Column::money("Đã thu", 18.0, |r: &Row| r.paid_amount),
        Column::money("Còn nợ", 18.0, |r: &Row| r.outstanding_amount),
    ]
}

struct StatementRow {
    date: Option<NaiveDate>,
    doc_number: Option<String>,
    reference: Option<String>,
    description: String,
    debit: Option<Decimal>,
    credit: Option<Decimal>,
    balance: Option<Decimal>,
}

impl StatementRow {
    fn total(description: &str) -> Self {
        Self {
            date: None,
            doc_number: None,
            reference: None,
            description: description.to_owned(),
            debit: None,
            credit: None,
            balance: None,
        }
    }
}

fn party(label: &str, value: &str) -> (String, String) {
    (label.to_owned(), value.to_owned())
}

pub(super) fn statement_sheets(s: CustomerStatementResponse) -> Vec<Sheet> {
    let date = |d: NaiveDate| d.format("%d/%m/%Y").to_string();
    let (owed_by, amount) = if s.closing_balance < Decimal::ZERO {
        ("Bên A còn nợ Bên B", -s.closing_balance)
    } else {
        ("Bên B còn nợ Bên A", s.closing_balance)
    };
    let conclusion = format!(
        "Tính đến ngày {}, {owed_by} số tiền {} {}",
        date(s.to),
        amount,
        s.currency.as_str()
    );
    let customer = &s.customer;
    let info = vec![
        party("Tiêu đề", "BIÊN BẢN ĐỐI CHIẾU CÔNG NỢ"),
        (
            "Kỳ đối chiếu".to_owned(),
            format!("Từ ngày {} đến ngày {}", date(s.from), date(s.to)),
        ),
        party("Loại tiền", s.currency.as_str()),
        party("Bên A (bên bán)", &s.company.name),
        party("Địa chỉ bên A", &s.company.address),
        party("Mã số thuế bên A", &s.company.tax_code),
        party("Điện thoại bên A", &s.company.phone),
        (
            "Bên B (bên mua)".to_owned(),
            format!("{} – {}", customer.code, customer.name),
        ),
        party(
            "Địa chỉ bên B",
            customer.address.as_deref().unwrap_or_default(),
        ),
        party(
            "Mã số thuế bên B",
            customer.tax_code.as_deref().unwrap_or_default(),
        ),
        party(
            "Điện thoại bên B",
            customer.phone.as_deref().unwrap_or_default(),
        ),
        party(
            "Người liên hệ bên B",
            customer.contact_name.as_deref().unwrap_or_default(),
        ),
        ("Kết luận".to_owned(), conclusion),
    ];
    let mut rows = vec![StatementRow {
        date: Some(s.from),
        balance: Some(s.opening_balance),
        ..StatementRow::total("Số dư đầu kỳ")
    }];
    rows.extend(s.entries.into_iter().map(|e| StatementRow {
        date: Some(e.date),
        doc_number: Some(e.doc_number),
        reference: e.reference,
        description: e.description,
        debit: (!e.debit.is_zero()).then_some(e.debit),
        credit: (!e.credit.is_zero()).then_some(e.credit),
        balance: Some(e.balance),
    }));
    rows.push(StatementRow {
        debit: Some(s.total_debit),
        credit: Some(s.total_credit),
        ..StatementRow::total("Cộng phát sinh")
    });
    rows.push(StatementRow {
        date: Some(s.to),
        balance: Some(s.closing_balance),
        ..StatementRow::total("Số dư cuối kỳ")
    });
    let columns = vec![
        Column::date("Ngày", 12.0, |r: &StatementRow| r.date),
        Column::text("Số chứng từ", 18.0, |r: &StatementRow| {
            r.doc_number.clone()
        }),
        Column::text("Số hoá đơn", 20.0, |r: &StatementRow| {
            r.reference.clone()
        }),
        Column::text("Diễn giải", 40.0, |r: &StatementRow| {
            r.description.clone()
        }),
        Column::money("Phát sinh nợ", 18.0, |r: &StatementRow| r.debit),
        Column::money("Phát sinh có", 18.0, |r: &StatementRow| r.credit),
        Column::money("Số dư", 18.0, |r: &StatementRow| r.balance),
    ];
    let info_columns = vec![
        Column::text("Mục", 24.0, |r: &(String, String)| r.0.clone()),
        Column::text("Nội dung", 60.0, |r: &(String, String)| r.1.clone()),
    ];
    vec![
        Sheet::new("Đối chiếu công nợ", columns, rows),
        Sheet::new("Thông tin", info_columns, info),
    ]
}
