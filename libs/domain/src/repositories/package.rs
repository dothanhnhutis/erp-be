use rust_decimal::Decimal;
use uuid::Uuid;

use crate::{
    entities::package::{LabelKind, PackageRecord, PackageScan, PrintedLabel, ScanTarget},
    repositories::RepoError,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackagePlan {
    Count(u32),
    Quantities(Vec<Decimal>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageWrite<T> {
    Done(T),
    NotFound,
    AlreadyPrinted,
    AlreadyCounted,
    NotReceived,
    TotalMismatch { expected: Decimal },
    CannotSplit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabelWrite<T> {
    Done(T),
    NotFound(Vec<Uuid>),
    PackagesVoid(Vec<String>),
    ReasonRequired(Vec<String>),
}

pub trait PackageRepo: Send + Sync {
    fn list_for_lot(
        &self,
        lot_id: Uuid,
    ) -> impl Future<Output = Result<Option<Vec<PackageRecord>>, RepoError>> + Send;

    fn scan(
        &self,
        package_code: &str,
    ) -> impl Future<Output = Result<Option<PackageScan>, RepoError>> + Send;

    fn resolve(
        &self,
        code: &str,
    ) -> impl Future<Output = Result<Option<ScanTarget>, RepoError>> + Send;

    fn replace(
        &self,
        lot_id: Uuid,
        plan: PackagePlan,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PackageWrite<Vec<PackageRecord>>, RepoError>> + Send;

    fn print(
        &self,
        kind: LabelKind,
        ids: &[Uuid],
        copies: i32,
        reason: Option<String>,
        user_id: Uuid,
    ) -> impl Future<Output = Result<LabelWrite<Vec<PrintedLabel>>, RepoError>> + Send;
}
