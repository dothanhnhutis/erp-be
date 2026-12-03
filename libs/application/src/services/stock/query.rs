//! Tra cứu tồn hiện tại, sổ kho, thẻ kho, báo cáo nhập – xuất – tồn (chỉ đọc).

use domain::{
    permissions::StockView,
    repositories::stock::{StockCardQuery, StockQueryRepo, StockScope},
};
use uuid::Uuid;

use super::{LOT_NOT_FOUND, check_date_range, today_vn};
use crate::{
    authz::Granted,
    dto::{
        lot_trace::LotMovementsQuery,
        pagination::{Page, page_request},
        stock::{
            BalanceListQuery, BalanceResponse, MovementListQuery, MovementResponse,
            StockCardParams, StockCardResponse, StockSummaryQuery, StockSummaryRowResponse,
        },
    },
    errors::AppError,
    services::catalog::item::ITEM_NOT_FOUND,
};

pub struct StockQueryService<R: StockQueryRepo> {
    repo: R,
}

impl<R: StockQueryRepo> StockQueryService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    /// `GET /stock/balances`
    pub async fn balances(
        &self,
        _granted: Granted<StockView>,
        query: BalanceListQuery,
    ) -> Result<Page<BalanceResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let result = self.repo.balances(&filter, page).await?;
        Ok(Page::new(
            result.items.into_iter().map(Into::into).collect(),
            page,
            result.total,
        ))
    }

    /// `GET /stock/movements`
    pub async fn movements(
        &self,
        _granted: Granted<StockView>,
        query: MovementListQuery,
    ) -> Result<Page<MovementResponse>, AppError> {
        check_date_range(query.from, query.to)?;
        let (filter, page) = query.into_filter();
        let result = self.repo.movements(&filter, page).await?;
        Ok(Page::new(
            result.items.into_iter().map(Into::into).collect(),
            page,
            result.total,
        ))
    }

    /// `GET /stock/items/{item_id}/card`
    pub async fn stock_card(
        &self,
        _granted: Granted<StockView>,
        item_id: Uuid,
        params: StockCardParams,
    ) -> Result<StockCardResponse, AppError> {
        check_date_range(Some(params.from), Some(params.to))?;
        let page = page_request(params.page, params.page_size);
        let query = StockCardQuery {
            item_id,
            from: params.from,
            to: params.to,
            scope: params.scope(),
        };
        let card = self
            .repo
            .stock_card(query, page)
            .await?
            .ok_or_else(|| AppError::NotFound(ITEM_NOT_FOUND.into()))?;
        Ok(StockCardResponse::new(card, params.from, params.to, page))
    }

    /// `GET /lots/{id}/movements`: thẻ kho của riêng lô, từ ngày có bút toán đầu tiên tới hôm
    /// nay (giờ Việt Nam).
    pub async fn lot_movements(
        &self,
        _granted: Granted<StockView>,
        lot_id: Uuid,
        query: LotMovementsQuery,
    ) -> Result<StockCardResponse, AppError> {
        let span = self
            .repo
            .lot_span(lot_id)
            .await?
            .ok_or_else(|| AppError::NotFound(LOT_NOT_FOUND.into()))?;
        let page = page_request(query.page, query.page_size);
        let to = today_vn().max(span.first_date);
        let card_query = StockCardQuery {
            item_id: span.item_id,
            from: span.first_date,
            to,
            scope: StockScope {
                lot_id: Some(lot_id),
                ..StockScope::default()
            },
        };
        let card = self
            .repo
            .stock_card(card_query, page)
            .await?
            .ok_or_else(|| AppError::NotFound(LOT_NOT_FOUND.into()))?;
        Ok(StockCardResponse::new(card, span.first_date, to, page))
    }

    /// `GET /stock/summary`
    pub async fn summary(
        &self,
        _granted: Granted<StockView>,
        query: StockSummaryQuery,
    ) -> Result<Page<StockSummaryRowResponse>, AppError> {
        check_date_range(Some(query.from), Some(query.to))?;
        let (filter, page) = query.into_filter();
        let result = self.repo.summary(&filter, page).await?;
        Ok(Page::new(
            result.items.into_iter().map(Into::into).collect(),
            page,
            result.total,
        ))
    }
}
