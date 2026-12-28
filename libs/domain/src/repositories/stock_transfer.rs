use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        stock::{LotStatus, StockDocStatus, StockShortfall},
        stock_transfer::{StockTransferDetail, StockTransferRecord},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockTransferSort {
    TransferNumber,
    TransferredAt,
    Status,
    CreatedAt,
    UpdatedAt,
}

impl SortField for StockTransferSort {
    fn default_order(self) -> SortOrder {
        match self {
            StockTransferSort::Status => SortOrder::Asc,
            StockTransferSort::TransferNumber
            | StockTransferSort::TransferredAt
            | StockTransferSort::CreatedAt
            | StockTransferSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StockTransferFilter {
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<StockTransferSort>>,
}

#[derive(Debug, Clone)]
pub struct NewTransferLine {
    pub lot_id: Uuid,
    pub from_bin_id: Uuid,
    pub to_bin_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewStockTransfer {
    pub transferred_at: Option<DateTime<Utc>>,
    pub reason: Option<String>,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub lines: Vec<NewTransferLine>,
}

#[derive(Debug, Clone, Default)]
pub struct StockTransferPatch {
    pub transferred_at: Option<DateTime<Utc>>,
    pub reason: Option<Option<String>>,
    pub notes: Option<Option<String>>,
}

impl StockTransferPatch {
    pub fn is_empty(&self) -> bool {
        self.transferred_at.is_none() && self.reason.is_none() && self.notes.is_none()
    }
}

#[derive(Debug, Clone, Default)]
pub struct TransferLinePatch {
    pub from_bin_id: Option<Uuid>,
    pub to_bin_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub qty: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl TransferLinePatch {
    pub fn is_empty(&self) -> bool {
        self.from_bin_id.is_none()
            && self.to_bin_id.is_none()
            && self.uom_id.is_none()
            && self.qty.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferLineRejection {
    LotNotFound,
    FromBinNotFound,
    ToBinNotFound,
    SameBin,
    ToBinInactive,
    ToBinZoneMismatch,
    ToBinTypeMismatch(LotStatus),
    BinCounting,
    UomNotUsable,
    FactorTooPrecise,
    BeforeLotReceived,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    LinesChanged,
    WrongStatus(StockDocStatus),
    LinesRejected(Vec<(i32, TransferLineRejection)>),
    NoLines,
    Shortfall(Vec<StockShortfall>),
    BinsCounting(Vec<String>),
}

pub trait StockTransferRepo: Send + Sync {
    fn list(
        &self,
        filter: &StockTransferFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<StockTransferRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<StockTransferDetail>, RepoError>> + Send;

    fn create(
        &self,
        transfer: NewStockTransfer,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: StockTransferPatch,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<()>, RepoError>> + Send;

    fn add_line(
        &self,
        transfer_id: Uuid,
        line: NewTransferLine,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        transfer_id: Uuid,
        line_id: Uuid,
        patch: TransferLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        transfer_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<()>, RepoError>> + Send;

    fn reorder_lines(
        &self,
        transfer_id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;

    fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;
}
