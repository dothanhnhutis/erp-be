use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        inventory_period::PeriodMonth,
        notification::{
            NotificationEntity, NotificationEvent, NotificationRecord, NotificationType, Severity,
        },
        payable::DueDigest,
        production::{MaterialShortage, ProductionType},
        stock_alert::AlertDigest,
        vendor_payment::PaymentMethod,
        warehouse::BinType,
    },
    pagination::{PageRequest, Paged},
    repositories::RepoError,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingLot {
    pub lot_code: String,
    pub item_code: String,
    pub item_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationFacts {
    LotQcPending {
        doc_number: String,
        lots: Vec<PendingLot>,
    },
    PoConfirmed {
        po_number: String,
        vendor_code: String,
        vendor_name: String,
        expected_delivery_date: Option<NaiveDate>,
        line_count: i64,
    },
    LotQc {
        lot_code: String,
        item_code: String,
        item_name: String,
        qty_base: Decimal,
        base_uom_code: String,
        bins: Vec<(String, BinType)>,
        vendor: Option<String>,
        source_number: Option<String>,
        notes: Option<String>,
    },
    StockCountCounted {
        count_number: String,
        scope: String,
        line_count: i64,
        diff_line_count: i64,
    },
    InventoryPeriodReopened {
        period: PeriodMonth,
        reason: String,
        still_open: bool,
    },
    StockAlertDigest(Box<AlertDigest>),
    QualityPendingReview {
        name: String,
        body: String,
    },
    BomPendingApproval {
        item_code: String,
        item_name: String,
        version: i32,
        production_type: ProductionType,
        effective_from: NaiveDate,
        line_count: i64,
    },
    ProductionOrderReleased(Box<OrderSummary>),
    ProductionShortage {
        order: Box<OrderSummary>,
        shortages: Vec<MaterialShortage>,
    },
    VendorInvoiceVariance(Box<InvoiceVarianceFacts>),
    LotRetestDue {
        lots: Vec<RetestLot>,
    },
    VendorPaymentPendingApproval(Box<PaymentPendingFacts>),
    VendorInvoiceDueDigest(Box<DueDigest>),
    CustomerReceiptPendingApproval(Box<ReceiptPendingFacts>),
    DeliveryProblem(Box<DeliveryProblemFacts>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryProblemFacts {
    pub issue_number: String,
    pub customer: Option<String>,
    pub so_number: Option<String>,
    pub receiver_name: String,
    pub receiver_phone: Option<String>,
    pub note: String,
    pub confirmed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptPendingFacts {
    pub receipt_number: String,
    pub customer_code: String,
    pub customer_name: String,
    pub receipt_date: NaiveDate,
    pub method: PaymentMethod,
    pub currency: Currency,
    pub amount: Decimal,
    pub allocated_amount: Decimal,
    pub invoice_count: i64,
    pub submitted_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentPendingFacts {
    pub payment_number: String,
    pub vendor_code: String,
    pub vendor_name: String,
    pub payment_date: NaiveDate,
    pub method: PaymentMethod,
    pub currency: Currency,
    pub amount: Decimal,
    pub allocated_amount: Decimal,
    pub invoice_count: i64,
    pub submitted_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetestLot {
    pub lot_code: String,
    pub item_code: String,
    pub item_name: String,
    pub due_date: NaiveDate,
    pub expired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceVarianceFacts {
    pub invoice_number: String,
    pub supplier_number: String,
    pub vendor_code: String,
    pub vendor_name: String,
    pub total_amount: Decimal,
    pub currency: Currency,
    pub lines: Vec<InvoiceVarianceLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceVarianceLine {
    pub line_no: i32,
    pub item_code: String,
    pub item_name: String,
    pub gr_number: String,
    pub uom_code: String,
    pub po_price: Option<Decimal>,
    pub gr_price: Decimal,
    pub invoice_price: Decimal,
    pub over_ordered: Option<(Decimal, Decimal)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderSummary {
    pub order_number: String,
    pub batch_no: String,
    pub production_type: ProductionType,
    pub item_code: String,
    pub item_name: String,
    pub planned_qty: Decimal,
    pub uom_code: String,
    pub planned_start: NaiveDate,
    pub planned_end: NaiveDate,
    pub material_count: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewNotification {
    pub id: Uuid,
    pub kind: NotificationType,
    pub severity: Severity,
    pub title: String,
    pub body: String,
    pub entity: Option<(NotificationEntity, Uuid)>,
    pub data: serde_json::Value,
    pub actor_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationCreated {
    Created { recipients: u64, email_queued: bool },
    AlreadyExists,
    NoRecipients,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailRecipient {
    pub user_id: Uuid,
    pub email: String,
    pub username: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingEmails {
    pub notification: NotificationRecord,
    pub recipients: Vec<EmailRecipient>,
}

pub trait NotificationDispatchRepo: Send + Sync {
    fn facts(
        &self,
        kind: NotificationType,
        entity: NotificationEntity,
        entity_id: Uuid,
    ) -> impl Future<Output = Result<Option<NotificationFacts>, RepoError>> + Send;

    fn create(
        &self,
        notification: &NewNotification,
    ) -> impl Future<Output = Result<NotificationCreated, RepoError>> + Send;

    fn recall(
        &self,
        entity: NotificationEntity,
        entity_id: Uuid,
    ) -> impl Future<Output = Result<Vec<Uuid>, RepoError>> + Send;

    fn pending_emails(
        &self,
        notification_id: Uuid,
    ) -> impl Future<Output = Result<Option<PendingEmails>, RepoError>> + Send;

    fn mark_emailed(
        &self,
        notification_id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = Result<(), RepoError>> + Send;
}

#[derive(Debug, Clone, Default)]
pub struct NotificationFilter {
    pub unread_only: bool,
    pub kind: Option<NotificationType>,
}

pub trait NotificationRepo: Send + Sync {
    fn list(
        &self,
        user_id: Uuid,
        filter: &NotificationFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<NotificationRecord>, RepoError>> + Send;

    fn unread_count(&self, user_id: Uuid) -> impl Future<Output = Result<u64, RepoError>> + Send;

    fn unread_counts(
        &self,
        user_ids: &[Uuid],
    ) -> impl Future<Output = Result<Vec<(Uuid, u64)>, RepoError>> + Send;

    fn mark_read(
        &self,
        user_id: Uuid,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<bool>, RepoError>> + Send;

    fn mark_all_read(&self, user_id: Uuid) -> impl Future<Output = Result<u64, RepoError>> + Send;

    fn since(
        &self,
        user_id: Uuid,
        after: Uuid,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<NotificationRecord>, RepoError>> + Send;

    fn for_push(
        &self,
        id: Uuid,
        among: &[Uuid],
    ) -> impl Future<Output = Result<Option<(NotificationRecord, Vec<Uuid>)>, RepoError>> + Send;

    fn preferences(
        &self,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Vec<(NotificationType, bool)>, RepoError>> + Send;

    fn set_preferences(
        &self,
        user_id: Uuid,
        prefs: &[(NotificationType, bool)],
        actor: &str,
    ) -> impl Future<Output = Result<(), RepoError>> + Send;
}

#[derive(Debug, thiserror::Error)]
#[error("publish thông báo lỗi: {0}")]
pub struct PublishError(pub String);

pub trait NotificationPublisher: Send + Sync {
    fn publish(
        &self,
        event: NotificationEvent,
    ) -> impl Future<Output = Result<(), PublishError>> + Send;
}
