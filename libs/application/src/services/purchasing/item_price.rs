use domain::{permissions::PurchaseOrderView, repositories::item_price::ItemPriceRepo};
use uuid::Uuid;

use crate::{
    authz::Granted,
    dto::{
        item_price::{
            ItemPriceHistoryResponse, ItemPriceListQuery, ItemPriceResponse, LastOrderPriceQuery,
            LastOrderPriceResponse, PriceHistoryQuery, PurchasePointResponse,
        },
        pagination::Page,
    },
    errors::AppError,
    excel::{Column, ExportFile, export_list, labels},
};

pub const ITEM_NOT_FOUND: &str = "Không tìm thấy hàng hoá";
pub const DATE_RANGE_INVALID: &str = "Từ ngày phải trước hoặc bằng đến ngày";

pub struct ItemPriceService<R: ItemPriceRepo> {
    repo: R,
}

fn check_range(
    from: Option<chrono::NaiveDate>,
    to: Option<chrono::NaiveDate>,
) -> Result<(), AppError> {
    match (from, to) {
        (Some(from), Some(to)) if from > to => Err(AppError::Validation(DATE_RANGE_INVALID.into())),
        _ => Ok(()),
    }
}

fn last(r: &ItemPriceResponse) -> Option<&PurchasePointResponse> {
    r.last.as_ref()
}

fn columns() -> Vec<Column<ItemPriceResponse>> {
    type Row = ItemPriceResponse;
    vec![
        Column::text("Mã hàng", 16.0, |r: &Row| r.item.code.clone()),
        Column::text("Tên hàng", 36.0, |r: &Row| r.item.name.clone()),
        Column::text("Loại", 16.0, |r: &Row| {
            labels::item_type(r.item.item_type)
        }),
        Column::text("Đơn vị giá", 10.0, |r: &Row| r.unit.code.clone()),
        Column::datetime("Lần nhập gần nhất", 20.0, |r: &Row| {
            last(r).map(|l| l.received_at)
        }),
        Column::text("Nhà cung cấp gần nhất", 30.0, |r: &Row| {
            last(r).and_then(|l| {
                l.vendor
                    .as_ref()
                    .map(|v| format!("{} – {}", v.code, v.name))
                    .or_else(|| l.seller_name.clone())
            })
        }),
        Column::text("Tiền tệ", 8.0, |r: &Row| {
            last(r).map(|l| l.currency.as_str().to_owned())
        }),
        Column::number("Giá gốc gần nhất", 16.0, |r: &Row| {
            last(r).map(|l| l.unit_price)
        }),
        Column::number("VAT (%)", 8.0, |r: &Row| last(r).map(|l| l.vat_rate_pct)),
        Column::money("Giá gần nhất (VND, chưa VAT)", 20.0, |r: &Row| {
            last(r).map(|l| l.unit_price_vnd)
        }),
        Column::money("Giá gần nhất (VND, có VAT)", 20.0, |r: &Row| {
            last(r).map(|l| l.unit_price_vnd_with_vat)
        }),
        Column::number("Số lần mua", 10.0, |r: &Row| {
            rust_decimal::Decimal::from(r.purchase_count)
        }),
        Column::number("Lượng đã mua", 14.0, |r: &Row| r.purchased_qty),
        Column::money("Thấp nhất (chưa VAT)", 18.0, |r: &Row| {
            r.price_vnd.as_ref().map(|p| p.min)
        }),
        Column::money("Cao nhất (chưa VAT)", 18.0, |r: &Row| {
            r.price_vnd.as_ref().map(|p| p.max)
        }),
        Column::money("Bình quân (chưa VAT)", 18.0, |r: &Row| {
            r.price_vnd.as_ref().map(|p| p.avg)
        }),
        Column::money("Thấp nhất (có VAT)", 18.0, |r: &Row| {
            r.price_vnd_with_vat.as_ref().map(|p| p.min)
        }),
        Column::money("Cao nhất (có VAT)", 18.0, |r: &Row| {
            r.price_vnd_with_vat.as_ref().map(|p| p.max)
        }),
        Column::money("Bình quân (có VAT)", 18.0, |r: &Row| {
            r.price_vnd_with_vat.as_ref().map(|p| p.avg)
        }),
        Column::number("Tồn kho", 14.0, |r: &Row| r.stock_qty),
        Column::money("Giá vốn tồn (chưa VAT)", 20.0, |r: &Row| {
            r.stock_cost_vnd
        }),
        Column::money("Giá vốn tồn (có VAT)", 20.0, |r: &Row| {
            r.stock_cost_vnd_with_vat
        }),
        Column::money("Giá trị tồn (chưa VAT)", 20.0, |r: &Row| {
            r.stock_value_vnd
        }),
        Column::money("Giá trị tồn (có VAT)", 20.0, |r: &Row| {
            r.stock_value_vnd_with_vat
        }),
    ]
}

impl<R: ItemPriceRepo> ItemPriceService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<PurchaseOrderView>,
        query: ItemPriceListQuery,
    ) -> Result<Page<ItemPriceResponse>, AppError> {
        check_range(query.date_from, query.date_to)?;
        let (filter, page) = query.into_filter();
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn export(
        &self,
        _granted: Granted<PurchaseOrderView>,
        query: ItemPriceListQuery,
    ) -> Result<ExportFile, AppError> {
        check_range(query.date_from, query.date_to)?;
        let (filter, _) = query.into_filter();
        export_list("gia-hang-hoa", "Giá hàng hoá", columns(), |page| {
            self.repo.list(&filter, page)
        })
        .await
    }

    pub async fn history(
        &self,
        _granted: Granted<PurchaseOrderView>,
        item_id: Uuid,
        query: PriceHistoryQuery,
    ) -> Result<ItemPriceHistoryResponse, AppError> {
        check_range(query.date_from, query.date_to)?;
        self.repo
            .history(item_id, &query.into())
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(ITEM_NOT_FOUND.into()))
    }

    pub async fn last_order_price(
        &self,
        _granted: Granted<PurchaseOrderView>,
        query: LastOrderPriceQuery,
    ) -> Result<Option<LastOrderPriceResponse>, AppError> {
        Ok(self
            .repo
            .last_order_price(query.item_id, query.vendor_id)
            .await?
            .map(Into::into))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_range_must_be_ordered() {
        let d = |day| chrono::NaiveDate::from_ymd_opt(2026, 12, day).unwrap();
        assert!(check_range(Some(d(1)), Some(d(2))).is_ok());
        assert!(check_range(Some(d(2)), Some(d(2))).is_ok());
        assert!(check_range(None, Some(d(2))).is_ok());
        assert!(matches!(
            check_range(Some(d(3)), Some(d(2))),
            Err(AppError::Validation(m)) if m == DATE_RANGE_INVALID
        ));
    }
}
