use chrono::NaiveDate;
use rust_decimal::Decimal;
use uuid::Uuid;

use super::Refusable;
use crate::{
    entities::{
        quality::{
            ReleaseCheck,
            test_report::{TestReportDetail, TestReportRecord, TestReportStatus},
        },
        stock::ReevaluationResult,
    },
    pagination::{PageRequest, Paged},
    repositories::RepoError,
};

#[derive(Debug, Clone, Default)]
pub struct TestReportFilter {
    pub q: Option<String>,
    pub lot_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub status: Option<TestReportStatus>,
    pub result: Option<ReevaluationResult>,
}

#[derive(Debug, Clone)]
pub struct TestResultInput {
    pub line_no: i32,
    pub value: Option<Decimal>,
    pub observed: Option<String>,
    pub passed: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct TestReportContent {
    pub sampled_on: Option<NaiveDate>,
    pub sampled_by: Option<String>,
    pub sample_qty: Option<String>,
    pub tested_on: Option<NaiveDate>,
    pub lab_name: Option<String>,
    pub lab_report_no: Option<String>,
    pub notes: Option<String>,
    pub results: Vec<TestResultInput>,
}

pub trait TestReportRepo: Send + Sync {
    fn list(
        &self,
        filter: &TestReportFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<TestReportRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<TestReportDetail>, RepoError>> + Send;

    fn create(
        &self,
        lot_id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<TestReportDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        revision: i32,
        content: TestReportContent,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<TestReportDetail>, RepoError>> + Send;

    fn submit(
        &self,
        id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<TestReportDetail>, RepoError>> + Send;

    fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<TestReportDetail>, RepoError>> + Send;

    fn reject(
        &self,
        id: Uuid,
        reason: String,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<TestReportDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        reason: String,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<TestReportDetail>, RepoError>> + Send;

    fn release_check(
        &self,
        lot_id: Uuid,
    ) -> impl Future<Output = Result<Option<ReleaseCheck>, RepoError>> + Send;
}
