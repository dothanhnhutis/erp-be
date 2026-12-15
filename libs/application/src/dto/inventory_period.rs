use chrono::{DateTime, NaiveDate, Utc};
use domain::entities::{
    inventory_period::{
        CountingCount, DraftDocument, InventoryPeriodDetail, InventoryPeriodList,
        InventoryPeriodRecord, PeriodAction, PeriodEventRecord, PeriodMonth, PeriodStatus,
    },
    stock::StockDocKind,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis, pagination::serialize_opt_dt_to_3millis,
    purchasing::UserRefResponse,
};

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ReopenPeriodRequest {
    #[validate(length(max = 500, message = "Lý do mở lại kỳ tối đa 500 ký tự"))]
    pub reason: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct InventoryPeriodResponse {
    pub period: PeriodMonth,
    pub status: PeriodStatus,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub closed_at: DateTime<Utc>,
    pub closed_by: UserRefResponse,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub reopened_at: Option<DateTime<Utc>>,
    pub reopened_by: Option<UserRefResponse>,
    pub reopen_reason: Option<String>,
    pub balance_count: u64,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<InventoryPeriodRecord> for InventoryPeriodResponse {
    fn from(r: InventoryPeriodRecord) -> Self {
        Self {
            period: r.period,
            status: r.status,
            closed_at: r.closed_at,
            closed_by: r.closed_by.into(),
            reopened_at: r.reopened_at,
            reopened_by: r.reopened_by.map(Into::into),
            reopen_reason: r.reopen_reason,
            balance_count: r.balance_count,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct InventoryPeriodListResponse {
    pub latest_closed: Option<PeriodMonth>,
    pub next_to_close: Option<PeriodMonth>,
    pub current_period: PeriodMonth,
    pub items: Vec<InventoryPeriodResponse>,
}

impl From<InventoryPeriodList> for InventoryPeriodListResponse {
    fn from(l: InventoryPeriodList) -> Self {
        Self {
            latest_closed: l.state.latest_closed,
            next_to_close: l.state.next_to_close(),
            current_period: l.state.current,
            items: l.items.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PeriodEventResponse {
    pub id: Uuid,
    pub action: PeriodAction,
    pub reason: Option<String>,
    pub created_by: UserRefResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
}

impl From<PeriodEventRecord> for PeriodEventResponse {
    fn from(e: PeriodEventRecord) -> Self {
        Self {
            id: e.id,
            action: e.action,
            reason: e.reason,
            created_by: e.created_by.into(),
            created_at: e.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CountingCountResponse {
    pub id: Uuid,
    pub count_number: String,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub started_at: DateTime<Utc>,
}

impl From<CountingCount> for CountingCountResponse {
    fn from(c: CountingCount) -> Self {
        Self {
            id: c.id,
            count_number: c.count_number,
            started_at: c.started_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DraftDocumentResponse {
    pub kind: StockDocKind,
    pub id: Uuid,
    pub number: String,
    pub doc_date: NaiveDate,
}

impl From<DraftDocument> for DraftDocumentResponse {
    fn from(d: DraftDocument) -> Self {
        Self {
            kind: d.kind,
            id: d.id,
            number: d.number,
            doc_date: d.doc_date,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct InventoryPeriodDetailResponse {
    pub period: PeriodMonth,
    pub status: PeriodStatus,
    pub record: Option<InventoryPeriodResponse>,
    pub events: Vec<PeriodEventResponse>,
    pub can_close: bool,
    pub close_blocked_reason: Option<String>,
    pub can_reopen: bool,
    pub counting_counts: Vec<CountingCountResponse>,
    pub draft_documents: Vec<DraftDocumentResponse>,
    pub draft_document_count: u64,
}

impl InventoryPeriodDetailResponse {
    pub fn new(d: InventoryPeriodDetail, close_blocked_reason: Option<String>) -> Self {
        Self {
            period: d.period,
            status: d.status(),
            can_close: close_blocked_reason.is_none(),
            close_blocked_reason,
            can_reopen: d.reopen_blocker().is_none(),
            record: d.record.map(Into::into),
            events: d.events.into_iter().map(Into::into).collect(),
            counting_counts: d.counting.into_iter().map(Into::into).collect(),
            draft_documents: d.drafts.into_iter().map(Into::into).collect(),
            draft_document_count: d.draft_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reopen_request_rejects_unknown_fields() {
        let req: ReopenPeriodRequest =
            serde_json::from_value(json!({"reason": "Hoá đơn về muộn"})).unwrap();
        assert_eq!(req.reason.as_deref(), Some("Hoá đơn về muộn"));
        assert!(
            serde_json::from_value::<ReopenPeriodRequest>(json!({"period": "2026-11"})).is_err()
        );
    }
}
