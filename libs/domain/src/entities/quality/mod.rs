pub mod batch_record;
pub mod case;
pub mod complaint;
pub mod deviation;
pub mod document;
pub mod equipment;
pub mod internal_audit;
pub mod spec;
pub mod test_report;
pub mod training;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::entities::{
    document_event::DocumentType, notification::NotificationEntity, operation_mode::OperationMode,
    purchase_order::UserRef, stock::CoaFile,
};

macro_rules! code_enum {
    ($name:ident { $( $variant:ident => $code:literal ),* $(,)? }) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
        )]
        #[serde(rename_all = "SCREAMING_SNAKE_CASE")]
        pub enum $name {
            $( $variant, )*
        }

        impl $name {
            pub const ALL: &'static [$name] = &[ $( $name::$variant, )* ];

            pub fn as_str(self) -> &'static str {
                match self {
                    $( $name::$variant => $code, )*
                }
            }
        }

        impl std::str::FromStr for $name {
            type Err = $crate::errors::DomainError;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                $name::ALL
                    .iter()
                    .copied()
                    .find(|v| v.as_str() == s)
                    .ok_or_else(|| {
                        $crate::errors::DomainError::InvalidQualityCode(s.to_owned())
                    })
            }
        }
    };
}
pub(crate) use code_enum;

code_enum!(QualityDoc {
    ItemSpec => "ITEM_SPEC",
    LotTestReport => "LOT_TEST_REPORT",
    BatchRecord => "BATCH_RECORD",
    Deviation => "DEVIATION",
    Complaint => "COMPLAINT",
    Equipment => "EQUIPMENT",
    ControlledDocument => "CONTROLLED_DOCUMENT",
    InternalAudit => "INTERNAL_AUDIT",
    Training => "TRAINING",
});

impl QualityDoc {
    pub fn document_type(self) -> DocumentType {
        match self {
            QualityDoc::ItemSpec => DocumentType::ItemSpec,
            QualityDoc::LotTestReport => DocumentType::LotTestReport,
            QualityDoc::BatchRecord => DocumentType::BatchRecord,
            QualityDoc::Deviation => DocumentType::Deviation,
            QualityDoc::Complaint => DocumentType::Complaint,
            QualityDoc::Equipment => DocumentType::Equipment,
            QualityDoc::ControlledDocument => DocumentType::ControlledDocument,
            QualityDoc::InternalAudit => DocumentType::InternalAudit,
            QualityDoc::Training => DocumentType::Training,
        }
    }

    pub fn notification_entity(self) -> Option<NotificationEntity> {
        match self {
            QualityDoc::ItemSpec => Some(NotificationEntity::ItemSpec),
            QualityDoc::LotTestReport => Some(NotificationEntity::LotTestReport),
            QualityDoc::BatchRecord => Some(NotificationEntity::BatchRecord),
            QualityDoc::Deviation => Some(NotificationEntity::Deviation),
            QualityDoc::Complaint => Some(NotificationEntity::Complaint),
            QualityDoc::ControlledDocument => Some(NotificationEntity::ControlledDocument),
            QualityDoc::InternalAudit => Some(NotificationEntity::InternalAudit),
            QualityDoc::Training => Some(NotificationEntity::Training),
            QualityDoc::Equipment => None,
        }
    }
}

code_enum!(DocStatus {
    Draft => "DRAFT",
    Submitted => "SUBMITTED",
    Approved => "APPROVED",
    Cancelled => "CANCELLED",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub by: UserRef,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualityFile {
    pub id: Uuid,
    pub notes: Option<String>,
    pub file: CoaFile,
}

code_enum!(ReleaseCheckKind {
    Coa => "COA",
    TestReport => "TEST_REPORT",
    BatchRecord => "BATCH_RECORD",
    Deviation => "DEVIATION",
});

code_enum!(ReleaseCheckState {
    Ok => "OK",
    Missing => "MISSING",
    Failed => "FAILED",
    NotNeeded => "NOT_NEEDED",
});

impl ReleaseCheckState {
    pub fn blocks(self) -> bool {
        matches!(self, ReleaseCheckState::Missing | ReleaseCheckState::Failed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseCheckItem {
    pub kind: ReleaseCheckKind,
    pub state: ReleaseCheckState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseCheck {
    pub mode: OperationMode,
    pub items: Vec<ReleaseCheckItem>,
}

impl ReleaseCheck {
    pub fn blocking(&self) -> Vec<ReleaseCheckItem> {
        if self.mode != OperationMode::Gmp {
            return Vec::new();
        }
        self.items
            .iter()
            .copied()
            .filter(|i| i.state.blocks())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn codes_round_trip_and_match_document_types() {
        for d in QualityDoc::ALL {
            assert_eq!(QualityDoc::from_str(d.as_str()).unwrap(), *d);
            assert_eq!(serde_json::to_value(d).unwrap(), d.as_str());
            assert_eq!(d.document_type().as_str(), d.as_str());
            if let Some(e) = d.notification_entity() {
                assert_eq!(e.as_str(), d.as_str());
            }
        }
        assert!(QualityDoc::from_str("BOM").is_err());
    }

    #[test]
    fn only_gmp_blocks_on_missing_records() {
        let check = |mode| ReleaseCheck {
            mode,
            items: vec![
                ReleaseCheckItem {
                    kind: ReleaseCheckKind::Coa,
                    state: ReleaseCheckState::Ok,
                },
                ReleaseCheckItem {
                    kind: ReleaseCheckKind::TestReport,
                    state: ReleaseCheckState::Missing,
                },
            ],
        };
        assert!(check(OperationMode::Basic).blocking().is_empty());
        let blocking = check(OperationMode::Gmp).blocking();
        assert_eq!(blocking.len(), 1);
        assert_eq!(blocking[0].kind, ReleaseCheckKind::TestReport);
    }
}
