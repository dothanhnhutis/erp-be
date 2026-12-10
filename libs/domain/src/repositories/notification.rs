//! Thông báo trong app.
//!
//! - Phía worker ([`NotificationDispatchRepo`]): đọc chứng từ để dựng nội dung, tạo thông báo +
//!   chốt người nhận + xếp job email trong MỘT transaction, rồi gửi email từng người.
//! - Phía API ([`NotificationRepo`]): hộp thư của chính user (danh sách, chưa đọc, đọc), gửi bù
//!   cho SSE, tuỳ chọn email.
//! - [`NotificationPublisher`]: đẩy id lên kênh Redis sau khi commit.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        inventory_period::PeriodMonth,
        notification::{
            NotificationEntity, NotificationEvent, NotificationRecord, NotificationType, Severity,
        },
        production::{MaterialShortage, ProductionType},
        stock_alert::AlertDigest,
        warehouse::BinType,
    },
    pagination::{PageRequest, Paged},
    repositories::RepoError,
};

/// Lô đang chờ QC của một phiếu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingLot {
    pub lot_code: String,
    pub item_code: String,
    pub item_name: String,
}

/// Dữ kiện đọc từ chứng từ lúc worker chạy job (trạng thái hiện tại, không phải lúc ghi sổ).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationFacts {
    /// Phiếu đã ghi sổ còn lô QUARANTINE (theo thứ tự dòng).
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
    /// Lô vừa được duyệt / loại / tạm giữ và vẫn đang ở trạng thái đó.
    LotQc {
        lot_code: String,
        item_code: String,
        item_name: String,
        /// Tổng tồn (đơn vị chính).
        qty_base: Decimal,
        base_uom_code: String,
        /// Vị trí còn tồn (`kho/khu/vị trí`, loại vị trí), theo đường dẫn.
        bins: Vec<(String, BinType)>,
        /// `mã – tên` NCC của phiếu nhập tạo ra lô.
        vendor: Option<String>,
        /// Số chứng từ tạo ra lô (phiếu nhập / tồn đầu kỳ).
        source_number: Option<String>,
        /// Lý do / kết luận của lần QC gần nhất.
        notes: Option<String>,
    },
    /// Phiếu kiểm kê vẫn đang đếm và mọi dòng đã có số đếm.
    StockCountCounted {
        count_number: String,
        /// Phạm vi `kho[/khu[/vị trí]]`.
        scope: String,
        line_count: i64,
        /// Số dòng lệch (đếm ≠ sổ).
        diff_line_count: i64,
    },
    /// Một lần mở lại kỳ kho (dòng lịch sử REOPEN).
    InventoryPeriodReopened {
        period: PeriodMonth,
        reason: String,
        /// Kỳ vẫn đang mở (chưa khoá lại).
        still_open: bool,
    },
    /// Cảnh báo kho hằng ngày, tính lúc worker xử lý job. Không có cảnh báo nào → `None`.
    StockAlertDigest(Box<AlertDigest>),
    /// Công thức nháp vẫn đang chờ duyệt.
    BomPendingApproval {
        item_code: String,
        item_name: String,
        version: i32,
        production_type: ProductionType,
        effective_from: NaiveDate,
        line_count: i64,
    },
    /// Lệnh SX vẫn đang mở (đã phát / đang sản xuất).
    ProductionOrderReleased(Box<OrderSummary>),
    /// Lệnh SX đang mở còn thiếu nguyên vật liệu (tính lúc worker chạy; đủ rồi → `None`).
    ProductionShortage {
        order: Box<OrderSummary>,
        /// Chỉ hàng còn thiếu, theo mã hàng.
        shortages: Vec<MaterialShortage>,
    },
    /// Hoá đơn NCC vẫn đang chờ duyệt.
    VendorInvoiceVariance(Box<InvoiceVarianceFacts>),
    /// Các lô worker vừa tự chuyển sang chờ kiểm nghiệm lại mà vẫn đang chờ (lô hết hạn trước,
    /// rồi theo ngày tới hạn, mã lô). QC đã kết luận hết → `None`.
    LotRetestDue { lots: Vec<RetestLot> },
}

/// Lô chờ kiểm nghiệm lại trong thông báo gộp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetestLot {
    pub lot_code: String,
    pub item_code: String,
    pub item_name: String,
    /// Hạn dùng (`expired`) hoặc ngày kiểm lại.
    pub due_date: NaiveDate,
    /// Chuyển vì tới hạn dùng (không phải tới ngày kiểm lại).
    pub expired: bool,
}

/// Hoá đơn chờ duyệt trong nội dung thông báo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceVarianceFacts {
    pub invoice_number: String,
    /// Ký hiệu + số hoá đơn của NCC (vd `1C26TAA-0000123`).
    pub supplier_number: String,
    pub vendor_code: String,
    pub vendor_name: String,
    pub total_amount: Decimal,
    pub currency: Currency,
    /// Dòng hàng có giá khác phiếu nhập hoặc dòng PO đã lập hoá đơn vượt lượng đặt, theo STT.
    pub lines: Vec<InvoiceVarianceLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceVarianceLine {
    pub line_no: i32,
    pub item_code: String,
    pub item_name: String,
    pub gr_number: String,
    pub uom_code: String,
    pub gr_price: Decimal,
    pub invoice_price: Decimal,
    /// Tổng đã lập hoá đơn của dòng PO vượt lượng đặt: `(đặt, đã lập)` theo đơn vị chính.
    pub over_ordered: Option<(Decimal, Decimal)>,
}

/// Lệnh SX trong nội dung thông báo.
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

/// Thông báo đã dựng nội dung, chờ ghi. Quyền người nhận, email mặc định lấy từ `kind`.
#[derive(Debug, Clone, PartialEq)]
pub struct NewNotification {
    /// Id sinh sẵn trong job → khoá chống trùng.
    pub id: Uuid,
    pub kind: NotificationType,
    /// Thường là `kind.severity()`; nội dung có thể nâng lên.
    pub severity: Severity,
    /// ≤ 200 ký tự.
    pub title: String,
    /// ≤ 1000 ký tự.
    pub body: String,
    pub entity: Option<(NotificationEntity, Uuid)>,
    /// JSON object.
    pub data: serde_json::Value,
    /// Không nhận thông báo của chính mình. `None` = hệ thống.
    pub actor_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationCreated {
    /// Vừa tạo cho `recipients` người; `email_queued` = đã xếp job email (có người bật email).
    Created { recipients: u64, email_queued: bool },
    /// Đã có (job chạy lại): người nhận và job email đã commit cùng lần trước, không ghi gì thêm.
    AlreadyExists,
    /// Không ai nhận → không tạo.
    NoRecipients,
}

/// Người nhận còn chờ email: user còn ACTIVE, chưa gửi, đang bật email cho loại này.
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
    /// `None` = chứng từ không còn ở trạng thái cần báo (đã huỷ, lô đã qua QC...) → bỏ job.
    fn facts(
        &self,
        kind: NotificationType,
        entity: NotificationEntity,
        entity_id: Uuid,
    ) -> impl Future<Output = Result<Option<NotificationFacts>, RepoError>> + Send;

    /// Một transaction: INSERT thông báo `ON CONFLICT (id) DO NOTHING` → người nhận (user + role
    /// ACTIVE, chưa xoá, có quyền của loại, trừ người thao tác) → job email nếu có người bật.
    fn create(
        &self,
        notification: &NewNotification,
    ) -> impl Future<Output = Result<NotificationCreated, RepoError>> + Send;

    /// `None` nếu thông báo không tồn tại.
    fn pending_emails(
        &self,
        notification_id: Uuid,
    ) -> impl Future<Output = Result<Option<PendingEmails>, RepoError>> + Send;

    /// Đánh dấu đã gửi cho một người (gửi xong ai đánh dấu người đó → chạy lại không gửi trùng).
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

/// Mọi hàm chỉ chạm thông báo mà `user_id` là người nhận.
pub trait NotificationRepo: Send + Sync {
    /// Mới nhất trước.
    fn list(
        &self,
        user_id: Uuid,
        filter: &NotificationFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<NotificationRecord>, RepoError>> + Send;

    fn unread_count(&self, user_id: Uuid) -> impl Future<Output = Result<u64, RepoError>> + Send;

    /// Số chưa đọc của nhiều user (user không có dòng nào → 0).
    fn unread_counts(
        &self,
        user_ids: &[Uuid],
    ) -> impl Future<Output = Result<Vec<(Uuid, u64)>, RepoError>> + Send;

    /// `None` = không phải người nhận; `Some(false)` = đã đọc từ trước.
    fn mark_read(
        &self,
        user_id: Uuid,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<bool>, RepoError>> + Send;

    /// Trả số thông báo vừa đánh dấu đọc.
    fn mark_all_read(&self, user_id: Uuid) -> impl Future<Output = Result<u64, RepoError>> + Send;

    /// Gửi bù cho SSE: thông báo mới hơn `after` (uuidv7 tăng theo thời gian), cũ nhất trước,
    /// tối đa `limit`.
    fn since(
        &self,
        user_id: Uuid,
        after: Uuid,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<NotificationRecord>, RepoError>> + Send;

    /// Thông báo `id` (chưa đọc) + những user trong `among` là người nhận. `None` nếu không có.
    fn for_push(
        &self,
        id: Uuid,
        among: &[Uuid],
    ) -> impl Future<Output = Result<Option<(NotificationRecord, Vec<Uuid>)>, RepoError>> + Send;

    /// Các loại user đã tự chọn bật / tắt email (loại vắng mặt = mặc định).
    fn preferences(
        &self,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Vec<(NotificationType, bool)>, RepoError>> + Send;

    /// Ghi đè lựa chọn cho các loại trong `prefs` (upsert).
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

/// Đẩy sự kiện lên kênh chung của mọi instance API (Redis pub/sub). Chỉ gọi SAU khi commit.
pub trait NotificationPublisher: Send + Sync {
    fn publish(
        &self,
        event: NotificationEvent,
    ) -> impl Future<Output = Result<(), PublishError>> + Send;
}
