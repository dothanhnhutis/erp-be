use domain::{
    permissions::StockView,
    repositories::stock::{StockCardQuery, StockQueryRepo, StockScope},
};
use uuid::Uuid;

use super::{LOT_NOT_FOUND, check_date_range, export, today_vn};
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
    excel::{ALL_ROWS, COUNT_ONLY, Export, ExportFile, check_row_limit, export_list},
    services::catalog::item::ITEM_NOT_FOUND,
};

pub struct StockQueryService<R: StockQueryRepo> {
    repo: R,
}

impl<R: StockQueryRepo> StockQueryService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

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

    pub async fn export_balances(
        &self,
        _granted: Granted<StockView>,
        query: BalanceListQuery,
    ) -> Result<ExportFile, AppError> {
        let (filter, _) = query.into_filter();
        export_list("ton-kho", "Tồn kho", export::balance_columns(), |page| {
            self.repo.balances(&filter, page)
        })
        .await
    }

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

    pub async fn export_movements(
        &self,
        _granted: Granted<StockView>,
        query: MovementListQuery,
    ) -> Result<ExportFile, AppError> {
        check_date_range(query.from, query.to)?;
        let (filter, _) = query.into_filter();
        export_list("so-kho", "Sổ kho", export::movement_columns(), |page| {
            self.repo.movements(&filter, page)
        })
        .await
    }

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

    pub async fn export_stock_card(
        &self,
        _granted: Granted<StockView>,
        item_id: Uuid,
        params: StockCardParams,
    ) -> Result<ExportFile, AppError> {
        check_date_range(Some(params.from), Some(params.to))?;
        let query = StockCardQuery {
            item_id,
            from: params.from,
            to: params.to,
            scope: params.scope(),
        };
        let export = Export::begin("the-kho").await?;
        let load = async |page| {
            let card = self
                .repo
                .stock_card(query, page)
                .await?
                .ok_or_else(|| AppError::NotFound(ITEM_NOT_FOUND.into()))?;
            check_row_limit(card.entry_count)?;
            Ok::<_, AppError>(card)
        };
        load(COUNT_ONLY).await?;
        let card = StockCardResponse::new(load(ALL_ROWS).await?, params.from, params.to, ALL_ROWS);
        export.finish(export::stock_card_sheets(card)).await
    }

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
    pub async fn export_summary(
        &self,
        _granted: Granted<StockView>,
        query: StockSummaryQuery,
    ) -> Result<ExportFile, AppError> {
        check_date_range(Some(query.from), Some(query.to))?;
        let (filter, _) = query.into_filter();
        export_list(
            "nhap-xuat-ton",
            "Nhập – xuất – tồn",
            export::summary_columns(),
            |page| self.repo.summary(&filter, page),
        )
        .await
    }
}
