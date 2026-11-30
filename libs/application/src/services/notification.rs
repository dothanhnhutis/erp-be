//! Thông báo trong app.
//!
//! - [`NotificationDispatcher`] (worker): job `notification.create` → đọc chứng từ → dựng nội
//!   dung ([`render`]) → tạo + chốt người nhận + xếp email (một transaction) → publish id lên
//!   Redis SAU commit. Publish lỗi → lỗi tạm thời để job chạy lại (tạo lại không ghi gì thêm).
//! - [`NotificationService`] (API): hộp thư của chính user, gửi bù cho SSE, tuỳ chọn email.
//!   Chỉ cần đăng nhập, mỗi người chỉ thấy thông báo của mình.

use std::collections::HashSet;

use domain::{
    entities::{
        notification::{NotificationEntity, NotificationEvent, NotificationType},
        warehouse::BinType,
    },
    outbox::CreateNotificationJob,
    repositories::notification::{
        NewNotification, NotificationCreated, NotificationDispatchRepo, NotificationFacts,
        NotificationPublisher, NotificationRepo, PendingEmails, PendingLot,
    },
};
use serde_json::json;
use uuid::Uuid;

use crate::{
    authz::Actor,
    dto::{
        notification::{
            MarkAllReadResponse, NotificationListQuery, NotificationPreferenceResponse,
            NotificationResponse, UnreadCountResponse, UpdateNotificationPreferencesRequest,
        },
        pagination::Page,
    },
    errors::AppError,
};

pub const NOTIFICATION_NOT_FOUND: &str = "Thông báo không tồn tại";
pub const DUPLICATE_PREFERENCE: &str = "Mỗi loại thông báo chỉ được gửi một lần";
pub const NOT_A_USER: &str = "Chỉ người dùng đăng nhập mới có hộp thư thông báo";

/// Gửi bù tối đa khi SSE nối lại; nhiều hơn → báo erp-web tải lại.
pub const BACKLOG_LIMIT: usize = 50;
/// Số lô liệt kê tối đa trong nội dung `LOT_QC_PENDING`.
const MAX_LISTED_LOTS: usize = 20;
const TITLE_MAX_CHARS: usize = 200;
const BODY_MAX_CHARS: usize = 1000;

fn truncate(s: String, max: usize) -> String {
    if s.chars().count() <= max {
        return s;
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

fn doc_label(entity: NotificationEntity) -> &'static str {
    match entity {
        NotificationEntity::GoodsReceipt => "phiếu nhập",
        NotificationEntity::StockOpening => "phiếu tồn đầu kỳ",
        NotificationEntity::PurchaseOrder => "phiếu mua hàng",
        NotificationEntity::StockCount => "phiếu kiểm kê",
        NotificationEntity::Lot => "lô",
    }
}

/// Dòng "- LOT2611-0001 · GLY – Glycerin" cho tới khi đủ [`MAX_LISTED_LOTS`] lô hoặc gần chạm
/// giới hạn độ dài, rồi "… và N lô khác.".
fn lot_lines(lots: &[PendingLot]) -> String {
    const HEADER: &str = "Các lô đang ở khu tạm trữ, chờ QC duyệt:";
    // Chừa chỗ cho dòng "… và N lô khác."
    const RESERVE: usize = 40;
    let mut body = HEADER.to_owned();
    let mut listed = 0;
    for lot in lots.iter().take(MAX_LISTED_LOTS) {
        let line = format!(
            "\n- {} · {} – {}",
            lot.lot_code, lot.item_code, lot.item_name
        );
        if body.chars().count() + line.chars().count() > BODY_MAX_CHARS - RESERVE {
            break;
        }
        body.push_str(&line);
        listed += 1;
    }
    if listed < lots.len() {
        body.push_str(&format!("\n… và {} lô khác.", lots.len() - listed));
    }
    body
}

/// Số vị trí liệt kê tối đa trong nội dung thông báo về lô.
const MAX_LISTED_BINS: usize = 10;

/// Nội dung thông báo lô vừa duyệt / loại / tạm giữ: hàng, tồn, vị trí, việc cần làm tiếp
/// (theo loại vị trí đang chứa lô), chứng từ nhập, NCC, ghi chú QC.
#[allow(clippy::too_many_arguments)]
fn lot_qc_body(
    kind: NotificationType,
    item: (&str, &str),
    qty: String,
    bins: &[(String, BinType)],
    vendor: Option<&str>,
    source_number: Option<&str>,
    notes: Option<&str>,
) -> String {
    let mut body = format!("Hàng: {} – {}\nTồn hiện có: {qty}", item.0, item.1);
    if !bins.is_empty() {
        let mut listed: Vec<&str> = bins
            .iter()
            .take(MAX_LISTED_BINS)
            .map(|(p, _)| p.as_str())
            .collect::<Vec<_>>();
        let more = bins.len().saturating_sub(MAX_LISTED_BINS);
        let more = (more > 0).then(|| format!("và {more} vị trí khác"));
        listed.extend(more.as_deref());
        body.push_str(&format!("\nĐang ở: {}", listed.join(", ")));
    }
    let needs = |ok: fn(BinType) -> bool| bins.iter().any(|(_, t)| !ok(*t));
    let hint = match kind {
        NotificationType::LotReleased if needs(|t| t != BinType::Temporary) => {
            Some("Cần chuyển sang vị trí bảo quản.")
        }
        NotificationType::LotRejected
            if needs(|t| matches!(t, BinType::Returns | BinType::Disposal)) =>
        {
            Some("Cần chuyển sang khu hàng trả về / loại bỏ, rồi trả NCC hoặc huỷ.")
        }
        NotificationType::LotQcPending if needs(|t| t == BinType::Temporary) => {
            Some("Cần chuyển về khu tạm trữ, không xuất dùng cho tới khi QC kết luận.")
        }
        _ => None,
    };
    if let Some(hint) = hint {
        body.push_str(&format!("\n{hint}"));
    }
    if let Some(src) = source_number {
        body.push_str(&format!("\nChứng từ nhập: {src}"));
    }
    if let Some(vendor) = vendor {
        body.push_str(&format!("\nNhà cung cấp: {vendor}"));
    }
    if let Some(notes) = notes {
        let label = match kind {
            NotificationType::LotReleased => "Kết luận QC",
            _ => "Lý do",
        };
        body.push_str(&format!("\n{label}: {notes}"));
    }
    body
}

/// Nội dung thông báo từ dữ kiện chứng từ (hàm thuần).
pub fn render(job: &CreateNotificationJob, facts: &NotificationFacts) -> NewNotification {
    let (title, body, data) = match facts {
        NotificationFacts::LotQcPending { doc_number, lots } => (
            format!(
                "{} lô chờ kiểm nghiệm – {} {doc_number}",
                lots.len(),
                doc_label(job.entity_type)
            ),
            lot_lines(lots),
            json!({
                "doc_number": doc_number,
                "lot_codes": lots
                    .iter()
                    .take(MAX_LISTED_LOTS)
                    .map(|l| l.lot_code.as_str())
                    .collect::<Vec<_>>(),
                "lot_count": lots.len(),
            }),
        ),
        NotificationFacts::PoConfirmed {
            po_number,
            vendor_code,
            vendor_name,
            expected_delivery_date,
            line_count,
        } => {
            let expected = expected_delivery_date
                .map(|d| d.format("%d/%m/%Y").to_string())
                .unwrap_or_else(|| "chưa có".to_owned());
            (
                format!("Phiếu mua hàng {po_number} đã được xác nhận"),
                format!(
                    "Nhà cung cấp: {vendor_code} – {vendor_name}\n\
                     Ngày giao dự kiến: {expected}\n\
                     Số dòng hàng: {line_count}"
                ),
                json!({ "po_number": po_number, "vendor_code": vendor_code }),
            )
        }
        NotificationFacts::LotQc {
            lot_code,
            item_code,
            item_name,
            qty_base,
            base_uom_code,
            bins,
            vendor,
            source_number,
            notes,
        } => {
            let title = match job.kind {
                NotificationType::LotReleased => {
                    format!("Lô {lot_code} ({item_code}) đã được QC duyệt")
                }
                NotificationType::LotRejected => {
                    format!("Lô {lot_code} ({item_code}) không đạt QC")
                }
                _ => format!("Lô {lot_code} ({item_code}) được đưa về chờ kiểm nghiệm"),
            };
            (
                title,
                lot_qc_body(
                    job.kind,
                    (item_code, item_name),
                    format!("{qty_base} {base_uom_code}"),
                    bins,
                    vendor.as_deref(),
                    source_number.as_deref(),
                    notes.as_deref(),
                ),
                json!({ "lot_code": lot_code, "item_code": item_code }),
            )
        }
        NotificationFacts::StockCountCounted {
            count_number,
            scope,
            line_count,
            diff_line_count,
        } => (
            format!("Phiếu kiểm kê {count_number} đã đếm xong"),
            format!(
                "Phạm vi: {scope}\n\
                 Số dòng đã đếm: {line_count} ({diff_line_count} dòng lệch so với sổ)\n\
                 Phiếu đang chờ ghi sổ."
            ),
            json!({ "count_number": count_number }),
        ),
    };
    NewNotification {
        id: job.id,
        kind: job.kind,
        title: truncate(title, TITLE_MAX_CHARS),
        body: truncate(body, BODY_MAX_CHARS),
        entity: Some((job.entity_type, job.entity_id)),
        data,
        actor_id: job.actor_id,
    }
}

/// Kết quả xử lý một job `notification.create`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatched {
    Created {
        recipients: u64,
        email_queued: bool,
    },
    /// Job chạy lại: đã có, chỉ publish lại.
    AlreadyExists,
    NoRecipients,
    /// Chứng từ không còn cần báo (đã huỷ, lô đã qua QC...).
    Skipped,
}

pub struct NotificationDispatcher<R, P> {
    repo: R,
    publisher: P,
}

impl<R: NotificationDispatchRepo, P: NotificationPublisher> NotificationDispatcher<R, P> {
    pub fn new(repo: R, publisher: P) -> Self {
        Self { repo, publisher }
    }

    pub async fn create(&self, job: &CreateNotificationJob) -> Result<Dispatched, AppError> {
        let Some(facts) = self
            .repo
            .facts(job.kind, job.entity_type, job.entity_id)
            .await?
        else {
            return Ok(Dispatched::Skipped);
        };
        let outcome = match self.repo.create(&render(job, &facts)).await? {
            NotificationCreated::NoRecipients => return Ok(Dispatched::NoRecipients),
            NotificationCreated::AlreadyExists => Dispatched::AlreadyExists,
            NotificationCreated::Created {
                recipients,
                email_queued,
            } => Dispatched::Created {
                recipients,
                email_queued,
            },
        };
        self.publisher
            .publish(NotificationEvent::Created { id: job.id })
            .await
            .map_err(|e| AppError::Internal(e.to_string()))?;
        Ok(outcome)
    }

    /// `None` nếu thông báo không tồn tại.
    pub async fn pending_emails(&self, id: Uuid) -> Result<Option<PendingEmails>, AppError> {
        Ok(self.repo.pending_emails(id).await?)
    }

    pub async fn mark_emailed(&self, id: Uuid, user_id: Uuid) -> Result<(), AppError> {
        Ok(self.repo.mark_emailed(id, user_id).await?)
    }
}

/// Gửi bù cho SSE nối lại.
#[derive(Debug, Clone, PartialEq)]
pub enum Backlog {
    /// Cũ nhất trước.
    Items(Vec<NotificationResponse>),
    /// Lỡ quá [`BACKLOG_LIMIT`] thông báo → erp-web tải lại danh sách.
    TooMany,
}

pub struct NotificationService<R, P> {
    repo: R,
    publisher: P,
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Unauthorized(NOT_A_USER.into()))
}

impl<R: NotificationRepo, P: NotificationPublisher> NotificationService<R, P> {
    pub fn new(repo: R, publisher: P) -> Self {
        Self { repo, publisher }
    }

    /// Báo các tab khác của user cập nhật số chưa đọc. Lỗi chỉ log: dữ liệu đã ghi xong.
    async fn publish_read(&self, user_id: Uuid) {
        if let Err(e) = self
            .publisher
            .publish(NotificationEvent::Read { user_id })
            .await
        {
            tracing::warn!(%user_id, "không publish được sự kiện đã đọc: {e}");
        }
    }

    /// `GET /notifications`
    pub async fn list(
        &self,
        actor: &Actor,
        query: NotificationListQuery,
    ) -> Result<Page<NotificationResponse>, AppError> {
        let user_id = user_id(actor)?;
        let (filter, page) = query.into_filter();
        let result = self.repo.list(user_id, &filter, page).await?;
        Ok(Page::new(
            result.items.into_iter().map(Into::into).collect(),
            page,
            result.total,
        ))
    }

    /// `GET /notifications/unread-count`
    pub async fn unread_count(&self, actor: &Actor) -> Result<UnreadCountResponse, AppError> {
        let count = self.repo.unread_count(user_id(actor)?).await?;
        Ok(UnreadCountResponse { count })
    }

    /// `POST /notifications/{id}/read` — đã đọc từ trước vẫn thành công.
    pub async fn mark_read(&self, actor: &Actor, id: Uuid) -> Result<(), AppError> {
        let user_id = user_id(actor)?;
        match self.repo.mark_read(user_id, id).await? {
            None => Err(AppError::NotFound(NOTIFICATION_NOT_FOUND.into())),
            Some(changed) => {
                if changed {
                    self.publish_read(user_id).await;
                }
                Ok(())
            }
        }
    }

    /// `POST /notifications/read-all`
    pub async fn mark_all_read(&self, actor: &Actor) -> Result<MarkAllReadResponse, AppError> {
        let user_id = user_id(actor)?;
        let updated = self.repo.mark_all_read(user_id).await?;
        if updated > 0 {
            self.publish_read(user_id).await;
        }
        Ok(MarkAllReadResponse { updated })
    }

    /// Thông báo mới hơn `after` (id của sự kiện SSE cuối cùng client đã nhận).
    pub async fn backlog(&self, user_id: Uuid, after: Uuid) -> Result<Backlog, AppError> {
        let limit = i64::try_from(BACKLOG_LIMIT + 1).unwrap_or(i64::MAX);
        let items = self.repo.since(user_id, after, limit).await?;
        if items.len() > BACKLOG_LIMIT {
            return Ok(Backlog::TooMany);
        }
        Ok(Backlog::Items(items.into_iter().map(Into::into).collect()))
    }

    pub async fn unread_count_of(&self, user_id: Uuid) -> Result<u64, AppError> {
        Ok(self.repo.unread_count(user_id).await?)
    }

    pub async fn unread_counts(&self, user_ids: &[Uuid]) -> Result<Vec<(Uuid, u64)>, AppError> {
        Ok(self.repo.unread_counts(user_ids).await?)
    }

    /// Thông báo vừa tạo + những user trong `among` (đang mở SSE ở instance này) nhận nó.
    pub async fn for_push(
        &self,
        id: Uuid,
        among: &[Uuid],
    ) -> Result<Option<(NotificationResponse, Vec<Uuid>)>, AppError> {
        if among.is_empty() {
            return Ok(None);
        }
        Ok(self
            .repo
            .for_push(id, among)
            .await?
            .map(|(record, users)| (record.into(), users)))
    }

    /// Các loại user nhận được (theo quyền hiện tại) + bật / tắt email.
    async fn preference_list(
        &self,
        actor: &Actor,
        user_id: Uuid,
    ) -> Result<Vec<NotificationPreferenceResponse>, AppError> {
        let chosen = self.repo.preferences(user_id).await?;
        Ok(NotificationType::ALL
            .iter()
            .copied()
            .filter(|t| t.received_by(|code| actor.has(code)))
            .map(|kind| NotificationPreferenceResponse {
                kind,
                label: kind.label(),
                email_enabled: chosen
                    .iter()
                    .find(|(t, _)| *t == kind)
                    .map_or(kind.email_by_default(), |(_, on)| *on),
                email_default: kind.email_by_default(),
            })
            .collect())
    }

    /// `GET /notifications/preferences`
    pub async fn preferences(
        &self,
        actor: &Actor,
    ) -> Result<Vec<NotificationPreferenceResponse>, AppError> {
        let user_id = user_id(actor)?;
        self.preference_list(actor, user_id).await
    }

    /// `PUT /notifications/preferences` — chỉ đổi các loại gửi lên; loại không nhận được → 422.
    pub async fn set_preferences(
        &self,
        actor: &Actor,
        req: UpdateNotificationPreferencesRequest,
    ) -> Result<Vec<NotificationPreferenceResponse>, AppError> {
        let user_id = user_id(actor)?;
        let mut seen = HashSet::new();
        let mut prefs = Vec::with_capacity(req.items.len());
        for item in req.items {
            if !seen.insert(item.kind) {
                return Err(AppError::Validation(DUPLICATE_PREFERENCE.into()));
            }
            if !item.kind.received_by(|code| actor.has(code)) {
                return Err(AppError::Validation(format!(
                    "Bạn không nhận loại thông báo này: {}",
                    item.kind.label()
                )));
            }
            prefs.push((item.kind, item.email_enabled));
        }
        self.repo
            .set_preferences(user_id, &prefs, &actor.audit_id())
            .await?;
        self.preference_list(actor, user_id).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::{NaiveDate, Utc};
    use domain::{
        entities::notification::{NotificationRecord, Severity},
        pagination::{PageRequest, Paged},
        permissions::codes,
        repositories::{
            RepoError,
            notification::{NotificationFilter, PublishError},
        },
    };

    use super::*;
    use crate::dto::notification::NotificationPreferenceItem;

    fn lot(i: usize) -> PendingLot {
        PendingLot {
            lot_code: format!("LOT2611-{i:04}"),
            item_code: "GLY".into(),
            item_name: "Glycerin".into(),
        }
    }

    fn qc_job() -> CreateNotificationJob {
        CreateNotificationJob::new(
            NotificationType::LotQcPending,
            NotificationEntity::GoodsReceipt,
            Uuid::now_v7(),
            Some(Uuid::now_v7()),
        )
    }

    #[test]
    fn qc_pending_lists_lots_and_caps_length() {
        let job = qc_job();
        let facts = NotificationFacts::LotQcPending {
            doc_number: "GR2611-0001".into(),
            lots: vec![lot(1), lot(2)],
        };
        let n = render(&job, &facts);
        assert_eq!(n.id, job.id);
        assert_eq!(n.title, "2 lô chờ kiểm nghiệm – phiếu nhập GR2611-0001");
        assert!(n.body.contains("- LOT2611-0001 · GLY – Glycerin"));
        assert_eq!(
            n.entity,
            Some((NotificationEntity::GoodsReceipt, job.entity_id))
        );
        assert_eq!(n.data["lot_count"], 2);
        assert_eq!(n.actor_id, job.actor_id);

        // 30 lô → liệt kê 20, báo phần còn lại; tên hàng rất dài vẫn không vượt 1000 ký tự.
        let many: Vec<PendingLot> = (1..=30)
            .map(|i| PendingLot {
                item_name: "X".repeat(255),
                ..lot(i)
            })
            .collect();
        let n = render(
            &job,
            &NotificationFacts::LotQcPending {
                doc_number: "GR2611-0002".into(),
                lots: many,
            },
        );
        assert!(n.body.chars().count() <= 1000, "{}", n.body.len());
        assert!(n.body.contains("lô khác."));
        assert_eq!(n.data["lot_codes"].as_array().unwrap().len(), 20);
        assert_eq!(n.data["lot_count"], 30);
    }

    #[test]
    fn po_confirmed_shows_vendor_and_expected_date() {
        let job = CreateNotificationJob::new(
            NotificationType::PoConfirmed,
            NotificationEntity::PurchaseOrder,
            Uuid::now_v7(),
            None,
        );
        let n = render(
            &job,
            &NotificationFacts::PoConfirmed {
                po_number: "PO2611-0001".into(),
                vendor_code: "V1".into(),
                vendor_name: "Hoá chất A".into(),
                expected_delivery_date: NaiveDate::from_ymd_opt(2026, 12, 5),
                line_count: 3,
            },
        );
        assert_eq!(n.title, "Phiếu mua hàng PO2611-0001 đã được xác nhận");
        assert!(n.body.contains("V1 – Hoá chất A"));
        assert!(n.body.contains("05/12/2026"));
        assert!(n.body.contains("Số dòng hàng: 3"));
        assert_eq!(n.data["po_number"], "PO2611-0001");
    }

    #[test]
    fn lot_qc_tells_what_to_do_next_from_the_bins() {
        let facts = |bins: &[(&str, BinType)], notes: Option<&str>| NotificationFacts::LotQc {
            lot_code: "LOT2611-0007".into(),
            item_code: "GLY".into(),
            item_name: "Glycerin".into(),
            qty_base: "125.5".parse().unwrap(),
            base_uom_code: "KG".into(),
            bins: bins.iter().map(|(p, t)| ((*p).to_owned(), *t)).collect(),
            vendor: Some("V1 – Hoá chất A".into()),
            source_number: Some("GR2611-0003".into()),
            notes: notes.map(str::to_owned),
        };
        let job =
            |kind| CreateNotificationJob::new(kind, NotificationEntity::Lot, Uuid::now_v7(), None);
        let temp = [("K1/NL/TT", BinType::Temporary)];

        let n = render(
            &job(NotificationType::LotReleased),
            &facts(&temp, Some("Đạt")),
        );
        assert_eq!(n.title, "Lô LOT2611-0007 (GLY) đã được QC duyệt");
        assert_eq!(
            n.body,
            "Hàng: GLY – Glycerin\nTồn hiện có: 125.5 KG\nĐang ở: K1/NL/TT\n\
             Cần chuyển sang vị trí bảo quản.\nChứng từ nhập: GR2611-0003\n\
             Nhà cung cấp: V1 – Hoá chất A\nKết luận QC: Đạt"
        );
        assert_eq!(
            n.data,
            json!({"lot_code": "LOT2611-0007", "item_code": "GLY"})
        );
        assert_eq!(n.entity.unwrap().0, NotificationEntity::Lot);

        // Đã cất hàng rồi → không nhắc chuyển.
        let kept = [("K1/NL/A01", BinType::Preservation)];
        let n = render(&job(NotificationType::LotReleased), &facts(&kept, None));
        assert!(!n.body.contains("Cần chuyển"), "{}", n.body);

        let n = render(
            &job(NotificationType::LotRejected),
            &facts(&temp, Some("Sai màu")),
        );
        assert_eq!(n.title, "Lô LOT2611-0007 (GLY) không đạt QC");
        assert!(n.body.contains("khu hàng trả về / loại bỏ"), "{}", n.body);
        assert!(n.body.ends_with("Lý do: Sai màu"), "{}", n.body);

        let n = render(
            &job(NotificationType::LotQcPending),
            &facts(&kept, Some("Khiếu nại")),
        );
        assert_eq!(n.title, "Lô LOT2611-0007 (GLY) được đưa về chờ kiểm nghiệm");
        assert!(n.body.contains("Cần chuyển về khu tạm trữ"), "{}", n.body);

        // Nhiều vị trí: liệt kê 10 rồi "và N vị trí khác"; hết tồn → không có dòng vị trí.
        let many: Vec<(String, BinType)> = (1..=12)
            .map(|i| (format!("K1/NL/A{i:02}"), BinType::Preservation))
            .collect();
        let refs: Vec<(&str, BinType)> = many.iter().map(|(p, t)| (p.as_str(), *t)).collect();
        let n = render(
            &job(NotificationType::LotRejected),
            &facts(&refs, Some("x")),
        );
        assert!(n.body.contains("K1/NL/A10, và 2 vị trí khác"), "{}", n.body);
        let n = render(&job(NotificationType::LotRejected), &facts(&[], Some("x")));
        assert!(!n.body.contains("Đang ở"), "{}", n.body);
        assert!(!n.body.contains("Cần chuyển"), "{}", n.body);
    }

    #[derive(Default)]
    struct FakeBus(Mutex<Vec<NotificationEvent>>, bool);

    impl NotificationPublisher for &FakeBus {
        async fn publish(&self, event: NotificationEvent) -> Result<(), PublishError> {
            if self.1 {
                return Err(PublishError("down".into()));
            }
            self.0.lock().unwrap().push(event);
            Ok(())
        }
    }

    struct FakeDispatch {
        facts: Option<NotificationFacts>,
        created: NotificationCreated,
    }

    impl NotificationDispatchRepo for FakeDispatch {
        async fn facts(
            &self,
            _: NotificationType,
            _: NotificationEntity,
            _: Uuid,
        ) -> Result<Option<NotificationFacts>, RepoError> {
            Ok(self.facts.clone())
        }
        async fn create(&self, _: &NewNotification) -> Result<NotificationCreated, RepoError> {
            Ok(self.created)
        }
        async fn pending_emails(&self, _: Uuid) -> Result<Option<PendingEmails>, RepoError> {
            Ok(None)
        }
        async fn mark_emailed(&self, _: Uuid, _: Uuid) -> Result<(), RepoError> {
            Ok(())
        }
    }

    fn qc_facts() -> Option<NotificationFacts> {
        Some(NotificationFacts::LotQcPending {
            doc_number: "GR2611-0001".into(),
            lots: vec![lot(1)],
        })
    }

    #[tokio::test]
    async fn dispatch_publishes_after_create_and_on_retry_only() {
        let job = qc_job();
        let bus = FakeBus::default();
        let created = NotificationCreated::Created {
            recipients: 2,
            email_queued: true,
        };
        let cases = [
            (
                qc_facts(),
                created,
                Dispatched::Created {
                    recipients: 2,
                    email_queued: true,
                },
                1,
            ),
            (
                qc_facts(),
                NotificationCreated::AlreadyExists,
                Dispatched::AlreadyExists,
                2,
            ),
            (
                qc_facts(),
                NotificationCreated::NoRecipients,
                Dispatched::NoRecipients,
                2,
            ),
            (None, created, Dispatched::Skipped, 2),
        ];
        for (facts, created, expected, published) in cases {
            let d = NotificationDispatcher::new(FakeDispatch { facts, created }, &bus);
            assert_eq!(d.create(&job).await.unwrap(), expected);
            assert_eq!(bus.0.lock().unwrap().len(), published);
        }
        assert_eq!(
            bus.0.lock().unwrap()[0],
            NotificationEvent::Created { id: job.id }
        );

        // Redis lỗi → lỗi tạm thời (Internal) để job chạy lại.
        let down = FakeBus(Mutex::default(), true);
        let d = NotificationDispatcher::new(
            FakeDispatch {
                facts: qc_facts(),
                created,
            },
            &down,
        );
        assert!(matches!(d.create(&job).await, Err(AppError::Internal(_))));
    }

    #[derive(Default)]
    struct FakeInbox {
        read: Mutex<Option<Option<bool>>>,
        prefs: Mutex<Vec<(NotificationType, bool)>>,
        since: usize,
    }

    fn record() -> NotificationRecord {
        NotificationRecord {
            id: Uuid::now_v7(),
            kind: NotificationType::LotQcPending,
            severity: Severity::Warning,
            title: "T".into(),
            body: "B".into(),
            entity: None,
            data: json!({}),
            created_by: None,
            created_at: Utc::now(),
            read_at: None,
        }
    }

    impl NotificationRepo for FakeInbox {
        async fn list(
            &self,
            _: Uuid,
            _: &NotificationFilter,
            _: PageRequest,
        ) -> Result<Paged<NotificationRecord>, RepoError> {
            Ok(Paged {
                items: vec![record()],
                total: 1,
            })
        }
        async fn unread_count(&self, _: Uuid) -> Result<u64, RepoError> {
            Ok(3)
        }
        async fn unread_counts(&self, ids: &[Uuid]) -> Result<Vec<(Uuid, u64)>, RepoError> {
            Ok(ids.iter().map(|id| (*id, 0)).collect())
        }
        async fn mark_read(&self, _: Uuid, _: Uuid) -> Result<Option<bool>, RepoError> {
            Ok(self.read.lock().unwrap().unwrap_or(None))
        }
        async fn mark_all_read(&self, _: Uuid) -> Result<u64, RepoError> {
            Ok(0)
        }
        async fn since(
            &self,
            _: Uuid,
            _: Uuid,
            limit: i64,
        ) -> Result<Vec<NotificationRecord>, RepoError> {
            let n = self.since.min(usize::try_from(limit).unwrap());
            Ok((0..n).map(|_| record()).collect())
        }
        async fn for_push(
            &self,
            _: Uuid,
            among: &[Uuid],
        ) -> Result<Option<(NotificationRecord, Vec<Uuid>)>, RepoError> {
            Ok(Some((record(), among.to_vec())))
        }
        async fn preferences(&self, _: Uuid) -> Result<Vec<(NotificationType, bool)>, RepoError> {
            Ok(self.prefs.lock().unwrap().clone())
        }
        async fn set_preferences(
            &self,
            _: Uuid,
            prefs: &[(NotificationType, bool)],
            _: &str,
        ) -> Result<(), RepoError> {
            let mut stored = self.prefs.lock().unwrap();
            for (t, on) in prefs {
                stored.retain(|(k, _)| k != t);
                stored.push((*t, *on));
            }
            Ok(())
        }
    }

    fn qc_user() -> Actor {
        Actor::user(Uuid::now_v7(), [codes::LOT_QC.to_owned()])
    }

    #[tokio::test]
    async fn mark_read_publishes_only_when_something_changed() {
        let bus = FakeBus::default();
        let svc = NotificationService::new(FakeInbox::default(), &bus);
        let actor = qc_user();

        *svc.repo.read.lock().unwrap() = Some(None);
        assert!(matches!(
            svc.mark_read(&actor, Uuid::now_v7()).await,
            Err(AppError::NotFound(_))
        ));
        *svc.repo.read.lock().unwrap() = Some(Some(false));
        svc.mark_read(&actor, Uuid::now_v7()).await.unwrap();
        assert!(bus.0.lock().unwrap().is_empty());
        *svc.repo.read.lock().unwrap() = Some(Some(true));
        svc.mark_read(&actor, Uuid::now_v7()).await.unwrap();
        assert_eq!(
            bus.0.lock().unwrap().as_slice(),
            [NotificationEvent::Read {
                user_id: actor.user_id().unwrap()
            }]
        );
        // read-all không đổi gì → không publish.
        assert_eq!(svc.mark_all_read(&actor).await.unwrap().updated, 0);
        assert_eq!(bus.0.lock().unwrap().len(), 1);
        // Tiến trình hệ thống không có hộp thư.
        assert!(matches!(
            svc.unread_count(&Actor::System).await,
            Err(AppError::Unauthorized(_))
        ));
    }

    #[tokio::test]
    async fn backlog_asks_for_reload_when_too_far_behind() {
        let bus = FakeBus::default();
        let user = Uuid::now_v7();
        let svc = NotificationService::new(
            FakeInbox {
                since: 3,
                ..Default::default()
            },
            &bus,
        );
        assert!(matches!(
            svc.backlog(user, Uuid::now_v7()).await.unwrap(),
            Backlog::Items(items) if items.len() == 3
        ));
        let svc = NotificationService::new(
            FakeInbox {
                since: 80,
                ..Default::default()
            },
            &bus,
        );
        assert_eq!(
            svc.backlog(user, Uuid::now_v7()).await.unwrap(),
            Backlog::TooMany
        );
    }

    #[tokio::test]
    async fn preferences_only_cover_types_the_user_receives() {
        let bus = FakeBus::default();
        let svc = NotificationService::new(FakeInbox::default(), &bus);
        let actor = qc_user();

        let list = svc.preferences(&actor).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].kind, NotificationType::LotQcPending);
        assert!(list[0].email_enabled && list[0].email_default);

        let off = |kind| NotificationPreferenceItem {
            kind,
            email_enabled: false,
        };
        let list = svc
            .set_preferences(
                &actor,
                UpdateNotificationPreferencesRequest {
                    items: vec![off(NotificationType::LotQcPending)],
                },
            )
            .await
            .unwrap();
        assert!(!list[0].email_enabled);
        assert!(list[0].email_default);

        for items in [
            vec![off(NotificationType::PoConfirmed)],
            vec![
                off(NotificationType::LotQcPending),
                off(NotificationType::LotQcPending),
            ],
        ] {
            assert!(matches!(
                svc.set_preferences(&actor, UpdateNotificationPreferencesRequest { items })
                    .await,
                Err(AppError::Validation(_))
            ));
        }
    }
}
