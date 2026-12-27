use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{entities::purchase_order::UserRef, errors::DomainError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentType {
    Bom,
    VendorInvoice,
    VendorPayment,
    CustomerReceipt,
    PurchaseOrder,
    SalesOrder,
    ItemSpec,
    LotTestReport,
    BatchRecord,
    Deviation,
    Complaint,
    Equipment,
    ControlledDocument,
    InternalAudit,
    Training,
}

impl DocumentType {
    pub fn as_str(self) -> &'static str {
        match self {
            DocumentType::Bom => "BOM",
            DocumentType::VendorInvoice => "VENDOR_INVOICE",
            DocumentType::VendorPayment => "VENDOR_PAYMENT",
            DocumentType::CustomerReceipt => "CUSTOMER_RECEIPT",
            DocumentType::PurchaseOrder => "PURCHASE_ORDER",
            DocumentType::SalesOrder => "SALES_ORDER",
            DocumentType::ItemSpec => "ITEM_SPEC",
            DocumentType::LotTestReport => "LOT_TEST_REPORT",
            DocumentType::BatchRecord => "BATCH_RECORD",
            DocumentType::Deviation => "DEVIATION",
            DocumentType::Complaint => "COMPLAINT",
            DocumentType::Equipment => "EQUIPMENT",
            DocumentType::ControlledDocument => "CONTROLLED_DOCUMENT",
            DocumentType::InternalAudit => "INTERNAL_AUDIT",
            DocumentType::Training => "TRAINING",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DocumentAction {
    Submit,
    Reject,
    Approve,
    Post,
    Confirm,
    Close,
    Reopen,
    Obsolete,
    Cancel,
}

impl DocumentAction {
    pub fn as_str(self) -> &'static str {
        match self {
            DocumentAction::Submit => "SUBMIT",
            DocumentAction::Reject => "REJECT",
            DocumentAction::Approve => "APPROVE",
            DocumentAction::Post => "POST",
            DocumentAction::Confirm => "CONFIRM",
            DocumentAction::Close => "CLOSE",
            DocumentAction::Reopen => "REOPEN",
            DocumentAction::Obsolete => "OBSOLETE",
            DocumentAction::Cancel => "CANCEL",
        }
    }
}

impl FromStr for DocumentAction {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "SUBMIT" => Ok(DocumentAction::Submit),
            "REJECT" => Ok(DocumentAction::Reject),
            "APPROVE" => Ok(DocumentAction::Approve),
            "POST" => Ok(DocumentAction::Post),
            "CONFIRM" => Ok(DocumentAction::Confirm),
            "CLOSE" => Ok(DocumentAction::Close),
            "REOPEN" => Ok(DocumentAction::Reopen),
            "OBSOLETE" => Ok(DocumentAction::Obsolete),
            "CANCEL" => Ok(DocumentAction::Cancel),
            other => Err(DomainError::InvalidDocumentAction(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentEventRecord {
    pub id: Uuid,
    pub action: DocumentAction,
    pub reason: Option<String>,
    pub created_by: UserRef,
    pub created_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_round_trip() {
        for action in [
            DocumentAction::Submit,
            DocumentAction::Reject,
            DocumentAction::Approve,
            DocumentAction::Post,
            DocumentAction::Confirm,
            DocumentAction::Close,
            DocumentAction::Reopen,
            DocumentAction::Obsolete,
            DocumentAction::Cancel,
        ] {
            assert_eq!(action.as_str().parse::<DocumentAction>().unwrap(), action);
            assert_eq!(serde_json::to_value(action).unwrap(), action.as_str());
        }
        assert!("submit".parse::<DocumentAction>().is_err());
    }
}
