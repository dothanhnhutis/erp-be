use chrono::NaiveDate;
use rust_decimal::Decimal;

use crate::{
    dto::{
        purchasing::ItemRefResponse,
        stock::{
            BalanceResponse, MovementResponse, StockBinResponse, StockCardEntryResponse,
            StockCardResponse, StockSummaryRowResponse, StockTotalsResponse,
        },
    },
    excel::{Column, Sheet, labels},
};

const CODE: f64 = 16.0;
const NAME: f64 = 36.0;
const LABEL: f64 = 18.0;
const UOM: f64 = 8.0;
const QTY: f64 = 16.0;
const MONEY: f64 = 20.0;
const DAY: f64 = 12.0;
const TIME: f64 = 20.0;
const NOTES: f64 = 40.0;

fn bin_path(bin: &StockBinResponse) -> String {
    format!("{}/{}/{}", bin.location.code, bin.zone.code, bin.code)
}

pub(super) fn balance_columns() -> Vec<Column<BalanceResponse>> {
    type Row = BalanceResponse;
    vec![
        Column::text("Mã hàng", CODE, |r: &Row| r.item.code.clone()),
        Column::text("Tên hàng", NAME, |r: &Row| r.item.name.clone()),
        Column::text("Loại hàng", LABEL, |r: &Row| {
            labels::item_type(r.item.item_type)
        }),
        Column::text("Mã lô", LABEL, |r: &Row| r.lot.lot_code.clone()),
        Column::text("Trạng thái QC", LABEL, |r: &Row| {
            labels::lot_status(r.lot.status)
        }),
        Column::text("Số lô NCC", LABEL, |r: &Row| {
            r.lot.vendor_lot_code.clone()
        }),
        Column::partial_date("Hạn dùng", DAY, |r: &Row| r.lot.expiry_date),
        Column::datetime("Ngày nhận", TIME, |r: &Row| r.lot.received_at),
        Column::text("Kho", CODE, |r: &Row| r.bin.location.name.clone()),
        Column::text("Khu vực", CODE, |r: &Row| r.bin.zone.name.clone()),
        Column::text("Vị trí", LABEL, |r: &Row| bin_path(&r.bin)),
        Column::text("Loại vị trí", CODE, |r: &Row| {
            labels::bin_type(r.bin.bin_type)
        }),
        Column::text("ĐVT", UOM, |r: &Row| r.item.base_uom_code.clone()),
        Column::number("Tồn", QTY, |r: &Row| r.qty_base),
        Column::number("Đang giữ", QTY, |r: &Row| r.reserved_qty_base),
        Column::number("Khả dụng", QTY, |r: &Row| r.available_qty_base),
        Column::money("Đơn giá vốn (VND)", MONEY, |r: &Row| r.unit_cost_vnd),
        Column::money("Giá trị (VND)", MONEY, |r: &Row| r.value_vnd),
    ]
}

pub(super) fn movement_columns() -> Vec<Column<MovementResponse>> {
    type Row = MovementResponse;
    vec![
        Column::datetime("Thời điểm", TIME, |r: &Row| r.movement_at),
        Column::text("Nghiệp vụ", LABEL, |r: &Row| {
            labels::movement_type(r.movement_type)
        }),
        Column::text("Bút toán đảo", 10.0, |r: &Row| {
            r.reverses_movement_id.map(|_| "Đảo".to_owned())
        }),
        Column::text("Loại chứng từ", LABEL, |r: &Row| {
            labels::stock_doc_kind(r.document.kind)
        }),
        Column::text("Số chứng từ", LABEL, |r: &Row| {
            r.document.number.clone()
        }),
        Column::text("Mã hàng", CODE, |r: &Row| r.item.code.clone()),
        Column::text("Tên hàng", NAME, |r: &Row| r.item.name.clone()),
        Column::text("Mã lô", LABEL, |r: &Row| r.lot.lot_code.clone()),
        Column::text("Vị trí", LABEL, |r: &Row| bin_path(&r.bin)),
        Column::text("ĐVT", UOM, |r: &Row| r.item.base_uom_code.clone()),
        Column::number("Số lượng", QTY, |r: &Row| r.qty_base),
        Column::money("Đơn giá vốn (VND)", MONEY, |r: &Row| {
            (!r.qty_base.is_zero()).then_some(r.unit_cost_vnd)
        }),
        Column::money("Giá trị (VND)", MONEY, |r: &Row| r.value_vnd),
        Column::text("Người ghi", LABEL, |r: &Row| labels::user(&r.created_by)),
        Column::text("Ghi chú", NOTES, |r: &Row| r.notes.clone()),
    ]
}

pub(super) fn summary_columns() -> Vec<Column<StockSummaryRowResponse>> {
    type Row = StockSummaryRowResponse;
    let mut columns = vec![
        Column::text("Mã hàng", CODE, |r: &Row| r.item.code.clone()),
        Column::text("Tên hàng", NAME, |r: &Row| r.item.name.clone()),
        Column::text("Loại hàng", LABEL, |r: &Row| {
            labels::item_type(r.item.item_type)
        }),
        Column::text("ĐVT", UOM, |r: &Row| r.item.base_uom_code.clone()),
    ];
    columns.extend(totals_columns(|r: &Row| &r.totals));
    columns
}

struct CardTotals {
    item: ItemRefResponse,
    from: NaiveDate,
    to: NaiveDate,
    totals: StockTotalsResponse,
}

fn totals_columns<T: 'static>(totals: fn(&T) -> &StockTotalsResponse) -> Vec<Column<T>> {
    let qty = |title, value: fn(&StockTotalsResponse) -> Decimal| {
        Column::number(title, QTY, move |r: &T| value(totals(r)))
    };
    let money = |title, value: fn(&StockTotalsResponse) -> Decimal| {
        Column::money(title, MONEY, move |r: &T| value(totals(r)))
    };
    vec![
        qty("SL đầu kỳ", |t| t.opening_qty),
        money("Giá trị đầu kỳ (VND)", |t| t.opening_value),
        qty("SL nhập", |t| t.in_qty),
        money("Giá trị nhập (VND)", |t| t.in_value),
        qty("SL xuất", |t| t.out_qty),
        money("Giá trị xuất (VND)", |t| t.out_value),
        money("Điều chỉnh giá (VND)", |t| t.adjust_value),
        qty("SL cuối kỳ", |t| t.closing_qty),
        money("Giá trị cuối kỳ (VND)", |t| t.closing_value),
    ]
}

fn card_columns() -> Vec<Column<StockCardEntryResponse>> {
    type Row = StockCardEntryResponse;
    vec![
        Column::datetime("Thời điểm", TIME, |r: &Row| r.movement.movement_at),
        Column::text("Nghiệp vụ", LABEL, |r: &Row| {
            labels::movement_type(r.movement.movement_type)
        }),
        Column::text("Bút toán đảo", 10.0, |r: &Row| {
            r.movement.reverses_movement_id.map(|_| "Đảo".to_owned())
        }),
        Column::text("Loại chứng từ", LABEL, |r: &Row| {
            labels::stock_doc_kind(r.movement.document.kind)
        }),
        Column::text("Số chứng từ", LABEL, |r: &Row| {
            r.movement.document.number.clone()
        }),
        Column::text("Mã lô", LABEL, |r: &Row| r.movement.lot.lot_code.clone()),
        Column::text("Vị trí", LABEL, |r: &Row| bin_path(&r.movement.bin)),
        Column::number("SL nhập", QTY, |r: &Row| r.in_qty),
        Column::number("SL xuất", QTY, |r: &Row| r.out_qty),
        Column::number("SL tồn", QTY, |r: &Row| r.balance_qty),
        Column::money("Giá trị nhập (VND)", MONEY, |r: &Row| r.in_value),
        Column::money("Giá trị xuất (VND)", MONEY, |r: &Row| r.out_value),
        Column::money("Điều chỉnh giá (VND)", MONEY, |r: &Row| {
            r.adjust_value
        }),
        Column::money("Giá trị tồn (VND)", MONEY, |r: &Row| r.balance_value),
        Column::text("Người ghi", LABEL, |r: &Row| {
            labels::user(&r.movement.created_by)
        }),
        Column::text("Ghi chú", NOTES, |r: &Row| r.movement.notes.clone()),
    ]
}

pub(super) fn stock_card_sheets(card: StockCardResponse) -> Vec<Sheet> {
    type Row = CardTotals;
    let mut totals = vec![
        Column::text("Mã hàng", CODE, |r: &Row| r.item.code.clone()),
        Column::text("Tên hàng", NAME, |r: &Row| r.item.name.clone()),
        Column::text("ĐVT", UOM, |r: &Row| r.item.base_uom_code.clone()),
        Column::date("Từ ngày", DAY, |r: &Row| r.from),
        Column::date("Đến ngày", DAY, |r: &Row| r.to),
    ];
    totals.extend(totals_columns(|r: &Row| &r.totals));
    vec![
        Sheet::new("Thẻ kho", card_columns(), card.entries.items),
        Sheet::new(
            "Tổng hợp",
            totals,
            vec![CardTotals {
                item: card.item,
                from: card.from,
                to: card.to,
                totals: card.totals,
            }],
        ),
    ]
}
