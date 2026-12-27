use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{Signature, code_enum};
use crate::entities::{
    document_event::DocumentEventRecord, item::ItemRef, purchase_order::UserRef,
};

code_enum!(SpecStatus {
    Draft => "DRAFT",
    Active => "ACTIVE",
    Obsolete => "OBSOLETE",
});

code_enum!(CriterionKind {
    Numeric => "NUMERIC",
    Qualitative => "QUALITATIVE",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Criterion {
    pub name: String,
    pub method: Option<String>,
    pub kind: CriterionKind,
    pub min_value: Option<Decimal>,
    pub max_value: Option<Decimal>,
    pub unit: Option<String>,
    pub expected: Option<String>,
}

impl Criterion {
    pub fn accepts(&self, value: Decimal) -> bool {
        self.min_value.is_none_or(|min| value >= min)
            && self.max_value.is_none_or(|max| value <= max)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecRecord {
    pub id: Uuid,
    pub item: ItemRef,
    pub version: i32,
    pub revision: i32,
    pub status: SpecStatus,
    pub criteria_count: u64,
    pub sampling: Option<String>,
    pub notes: Option<String>,
    pub review_notes: Option<String>,
    pub created_by: UserRef,
    pub submitted: Option<Signature>,
    pub approved: Option<Signature>,
    pub obsoleted: Option<Signature>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecDetail {
    pub spec: SpecRecord,
    pub criteria: Vec<Criterion>,
    pub events: Vec<DocumentEventRecord>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_limits_are_inclusive_and_may_be_one_sided() {
        let c = |min: Option<&str>, max: Option<&str>| Criterion {
            name: "pH".into(),
            method: None,
            kind: CriterionKind::Numeric,
            min_value: min.map(|v| v.parse().unwrap()),
            max_value: max.map(|v| v.parse().unwrap()),
            unit: None,
            expected: None,
        };
        let d = |s: &str| s.parse::<Decimal>().unwrap();
        assert!(c(Some("5.5"), Some("6.5")).accepts(d("5.5")));
        assert!(c(Some("5.5"), Some("6.5")).accepts(d("6.50")));
        assert!(!c(Some("5.5"), Some("6.5")).accepts(d("6.51")));
        assert!(c(None, Some("100")).accepts(d("0")));
        assert!(!c(Some("1"), None).accepts(d("0.999")));
    }
}
