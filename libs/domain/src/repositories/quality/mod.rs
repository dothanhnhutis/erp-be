pub mod batch_record;
pub mod case;
pub mod equipment;
pub mod file;
pub mod spec;
pub mod test_report;

use crate::entities::{
    production::ProductionOrderStatus, quality::ReleaseCheckItem, stock::LotStatus,
};

pub type Refusable<T> = Result<T, QualityRefusal>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QualityRefusal {
    NotFound,
    WrongStatus(&'static str),
    Stale,
    AlreadySubmitted,
    NotSubmitted,
    SelfApproval,
    ItemNotUsable,
    NoCriteria,
    LotNotFound,
    LotWrongStatus(LotStatus),
    SpecMissing,
    ReportOpen(String),
    UnknownLine(i32),
    Incomplete(Vec<String>),
    ReleaseBlocked(Vec<ReleaseCheckItem>),
    ItemNotFound,
    CustomerNotFound,
    DocumentNotFound,
    VersionOpen(String),
    CodeTaken,
    LogNotFound,
    LogChecked,
    OrderNotFound,
    OrderWrongStatus(ProductionOrderStatus),
    RecordExists(String),
    BomLocked,
    StepNotFound,
    StepNotDone,
    StepKept,
    ReasonNeeded,
    FailureUnexplained,
    SelfCheck,
    Participated,
}
