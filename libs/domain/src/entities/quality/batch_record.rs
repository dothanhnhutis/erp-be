use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{DocStatus, Signature, code_enum, spec::Criterion};
use crate::entities::{
    document_event::DocumentEventRecord,
    item::ItemRef,
    production::{ProductionOrderStatus, ProductionType},
    purchase_order::UserRef,
};

code_enum!(StepSection {
    Clearance => "CLEARANCE",
    Step => "STEP",
    InProcess => "IN_PROCESS",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchStepPlan {
    pub section: StepSection,
    pub criterion: Criterion,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchOrder {
    pub id: Uuid,
    pub order_number: String,
    pub batch_no: String,
    pub production_type: ProductionType,
    pub status: ProductionOrderStatus,
    pub bom_id: Uuid,
    pub bom_version: i32,
    pub planned_qty_base: Decimal,
    pub produced_qty_base: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRecord {
    pub id: Uuid,
    pub record_number: String,
    pub order: BatchOrder,
    pub item: ItemRef,
    pub revision: i32,
    pub status: DocStatus,
    pub steps_total: u64,
    pub steps_checked: u64,
    pub steps_failed: u64,
    pub notes: Option<String>,
    pub yield_notes: Option<String>,
    pub review_notes: Option<String>,
    pub created_by: UserRef,
    pub submitted: Option<Signature>,
    pub approved: Option<Signature>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchStep {
    pub id: Uuid,
    pub line_no: i32,
    pub section: StepSection,
    pub criterion: Criterion,
    pub from_bom: bool,
    pub value: Option<Decimal>,
    pub observed: Option<String>,
    pub passed: Option<bool>,
    pub equipment: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub done: Option<Signature>,
    pub checked: Option<Signature>,
    pub correction_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchMaterial {
    pub item: ItemRef,
    pub lot_id: Uuid,
    pub lot_code: String,
    pub vendor_lot_code: Option<String>,
    pub qty_base: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchLot {
    pub id: Uuid,
    pub lot_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRecordDetail {
    pub record: BatchRecord,
    pub lots: Vec<BatchLot>,
    pub steps: Vec<BatchStep>,
    pub materials: Vec<BatchMaterial>,
    pub events: Vec<DocumentEventRecord>,
}

pub fn unfinished(order: ProductionOrderStatus, steps: &[BatchStep]) -> Vec<String> {
    let mut out = Vec::new();
    if order != ProductionOrderStatus::Completed {
        out.push("lệnh sản xuất chưa hoàn thành".to_owned());
    }
    if steps.is_empty() {
        out.push("chưa có bước nào".to_owned());
    }
    for s in steps {
        let name = &s.criterion.name;
        if s.done.is_none() {
            out.push(format!("bước {} \"{name}\" chưa ghi", s.line_no));
        } else if s.checked.is_none() {
            out.push(format!("bước {} \"{name}\" chưa có người kiểm", s.line_no));
        }
    }
    out
}

pub fn took_part(steps: &[BatchStep], user_id: Uuid) -> bool {
    steps
        .iter()
        .flat_map(|s| [&s.done, &s.checked])
        .flatten()
        .any(|s| s.by.id == user_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::quality::spec::CriterionKind;

    fn sign(id: u128) -> Option<Signature> {
        Some(Signature {
            by: UserRef {
                id: Uuid::from_u128(id),
                username: None,
                email: "a@b.c".into(),
            },
            at: DateTime::UNIX_EPOCH,
        })
    }

    fn step(done: Option<Signature>, checked: Option<Signature>) -> BatchStep {
        BatchStep {
            id: Uuid::nil(),
            line_no: 1,
            section: StepSection::Step,
            criterion: Criterion {
                name: "Pha A".into(),
                method: None,
                kind: CriterionKind::Qualitative,
                min_value: None,
                max_value: None,
                unit: None,
                expected: Some("Khuấy tan".into()),
            },
            from_bom: true,
            value: None,
            observed: None,
            passed: done.as_ref().map(|_| true),
            equipment: None,
            started_at: None,
            ended_at: None,
            done,
            checked,
            correction_reason: None,
        }
    }

    #[test]
    fn a_record_is_complete_when_every_step_is_done_and_checked() {
        let done = ProductionOrderStatus::Completed;
        assert_eq!(unfinished(done, &[]), ["chưa có bước nào"]);
        assert_eq!(
            unfinished(
                ProductionOrderStatus::InProgress,
                &[step(None, None), step(sign(1), None)]
            ),
            [
                "lệnh sản xuất chưa hoàn thành",
                "bước 1 \"Pha A\" chưa ghi",
                "bước 1 \"Pha A\" chưa có người kiểm"
            ]
        );
        assert!(unfinished(done, &[step(sign(1), sign(2))]).is_empty());
    }

    #[test]
    fn performers_and_checkers_took_part() {
        let steps = [step(sign(1), sign(2)), step(None, None)];
        assert!(took_part(&steps, Uuid::from_u128(1)));
        assert!(took_part(&steps, Uuid::from_u128(2)));
        assert!(!took_part(&steps, Uuid::from_u128(3)));
    }
}
