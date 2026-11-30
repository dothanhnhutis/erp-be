//! Thông báo trong app: tạo (worker) + hộp thư của từng user (API).
//!
//! - Tạo: MỘT transaction — INSERT thông báo `ON CONFLICT (id) DO NOTHING` (job chạy lại không
//!   tạo trùng) → chốt người nhận theo quyền → xếp job email nếu có người bật. Không ai nhận thì
//!   rollback, không để lại dòng nào.
//! - Nghiệp vụ gọi [`enqueue`] trong transaction của chính nó để xếp job `notification.create`.

use std::str::FromStr;

use domain::{
    entities::{
        notification::{
            NotificationActor, NotificationEntity, NotificationRecord, NotificationType,
        },
        stock::LotStatus,
        warehouse::BinType,
    },
    outbox::{CreateNotificationJob, NotificationEmailJob},
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        notification::{
            EmailRecipient, NewNotification, NotificationCreated, NotificationDispatchRepo,
            NotificationFacts, NotificationFilter, NotificationRepo, PendingEmails, PendingLot,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgPool, Postgres, Transaction,
    types::chrono::{DateTime, NaiveDate, Utc},
};
use uuid::Uuid;

use crate::{outbox, persistence::error::map_sqlx_error, postgres::tx::begin_as};

/// Người thao tác của transaction tạo thông báo (worker).
const SYSTEM_ACTOR: &str = "SYSTEM";

/// Xếp job tạo thông báo trong transaction nghiệp vụ `tx`.
pub(crate) async fn enqueue(
    tx: &mut Transaction<'_, Postgres>,
    job: &CreateNotificationJob,
) -> Result<(), RepoError> {
    let message = job
        .to_outbox()
        .map_err(|e| RepoError::Unexpected(Box::new(e)))?;
    outbox::insert(tx, &message).await.map_err(map_sqlx_error)
}

#[derive(Clone)]
pub struct PgNotificationRepo {
    pool: PgPool,
}

impl PgNotificationRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[derive(sqlx::FromRow)]
struct RecordRow {
    id: Uuid,
    kind: String,
    severity: String,
    title: String,
    body: String,
    entity_type: Option<String>,
    entity_id: Option<Uuid>,
    data: serde_json::Value,
    created_by: Option<Uuid>,
    created_by_name: Option<String>,
    created_at: DateTime<Utc>,
    read_at: Option<DateTime<Utc>>,
}

impl TryFrom<RecordRow> for NotificationRecord {
    type Error = RepoError;
    fn try_from(r: RecordRow) -> Result<Self, Self::Error> {
        let entity = match (r.entity_type, r.entity_id) {
            (Some(t), Some(id)) => Some((t.parse::<NotificationEntity>()?, id)),
            _ => None,
        };
        Ok(NotificationRecord {
            id: r.id,
            kind: r.kind.parse()?,
            severity: r.severity.parse()?,
            title: r.title,
            body: r.body,
            entity,
            data: r.data,
            created_by: r.created_by.map(|id| NotificationActor {
                id,
                username: r.created_by_name,
            }),
            created_at: r.created_at,
            read_at: r.read_at,
        })
    }
}

fn records(rows: Vec<RecordRow>) -> Result<Vec<NotificationRecord>, RepoError> {
    rows.into_iter().map(TryInto::try_into).collect()
}

/// Thông báo trong hộp thư của `$1`.
const SELECT_INBOX: &str = "\
    SELECT n.id, n.type AS kind, n.severity, n.title, n.body, n.entity_type, n.entity_id, n.data, \
           n.created_by, u.username AS created_by_name, n.created_at, r.read_at \
    FROM notification_recipients r \
    JOIN notifications n ON n.id = r.notification_id \
    LEFT JOIN users u ON u.id = n.created_by \
    WHERE r.user_id = $1";

/// Một thông báo, không gắn người nhận (`read_at` NULL).
const SELECT_ONE: &str = "\
    SELECT n.id, n.type AS kind, n.severity, n.title, n.body, n.entity_type, n.entity_id, n.data, \
           n.created_by, u.username AS created_by_name, n.created_at, NULL::TIMESTAMPTZ AS read_at \
    FROM notifications n \
    LEFT JOIN users u ON u.id = n.created_by \
    WHERE n.id = $1";

const LIST: &str = "\
    SELECT n.id, n.type AS kind, n.severity, n.title, n.body, n.entity_type, n.entity_id, n.data, \
           n.created_by, u.username AS created_by_name, n.created_at, r.read_at \
    FROM notification_recipients r \
    JOIN notifications n ON n.id = r.notification_id \
    LEFT JOIN users u ON u.id = n.created_by \
    WHERE r.user_id = $1 AND ($2::BOOLEAN IS FALSE OR r.read_at IS NULL) \
      AND ($3::TEXT IS NULL OR n.type = $3) \
    ORDER BY r.notification_id DESC LIMIT $4 OFFSET $5";

const COUNT: &str = "\
    SELECT count(*) FROM notification_recipients r \
    JOIN notifications n ON n.id = r.notification_id \
    WHERE r.user_id = $1 AND ($2::BOOLEAN IS FALSE OR r.read_at IS NULL) \
      AND ($3::TEXT IS NULL OR n.type = $3)";

/// User ACTIVE, chưa xoá, có ít nhất một quyền trong `$2` qua role ACTIVE, trừ người thao tác.
const INSERT_RECIPIENTS: &str = "\
    INSERT INTO notification_recipients (notification_id, user_id) \
    SELECT $1, u.id FROM users u \
    WHERE u.status = 'ACTIVE' AND u.deleted_at IS NULL AND u.id IS DISTINCT FROM $3 \
      AND EXISTS ( \
          SELECT 1 FROM user_roles ur \
          JOIN roles ro ON ro.id = ur.role_id AND ro.status = 'ACTIVE' \
          JOIN role_permissions rp ON rp.role_id = ro.id \
          JOIN permissions p ON p.id = rp.permission_id \
          WHERE ur.user_id = u.id AND p.code = ANY($2))";

/// Có người nhận nào đang bật email cho loại `$2` (mặc định `$3`) không.
const ANY_EMAIL: &str = "\
    SELECT EXISTS ( \
        SELECT 1 FROM notification_recipients r \
        LEFT JOIN notification_preferences p ON p.user_id = r.user_id AND p.type = $2 \
        WHERE r.notification_id = $1 AND COALESCE(p.email_enabled, $3))";

const PENDING_EMAILS: &str = "\
    SELECT r.user_id, u.email, u.username FROM notification_recipients r \
    JOIN users u ON u.id = r.user_id \
    LEFT JOIN notification_preferences p ON p.user_id = r.user_id AND p.type = $2 \
    WHERE r.notification_id = $1 AND r.emailed_at IS NULL \
      AND u.status = 'ACTIVE' AND u.deleted_at IS NULL AND COALESCE(p.email_enabled, $3) \
    ORDER BY r.user_id";

async fn fetch_one(pool: &PgPool, id: Uuid) -> Result<Option<NotificationRecord>, RepoError> {
    sqlx::query_as::<_, RecordRow>(SELECT_ONE)
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_error)?
        .map(TryInto::try_into)
        .transpose()
}

/// Lô QUARANTINE của dòng phiếu (`$1` = id phiếu), theo thứ tự dòng.
const GR_PENDING_LOTS: &str = "\
    SELECT l.lot_code, i.code, i.name FROM goods_receipt_lines gl \
    JOIN lots l ON l.id = gl.lot_id JOIN items i ON i.id = l.item_id \
    WHERE gl.gr_id = $1 AND l.status = 'QUARANTINE' ORDER BY gl.line_no";

/// Nhiều dòng tồn đầu có thể cùng một lô → gộp theo lô, xếp theo dòng đầu tiên.
const OB_PENDING_LOTS: &str = "\
    SELECT l.lot_code, i.code, i.name \
    FROM (SELECT lot_id, min(line_no) AS line_no FROM stock_opening_lines \
          WHERE opening_id = $1 AND lot_id IS NOT NULL GROUP BY lot_id) ol \
    JOIN lots l ON l.id = ol.lot_id JOIN items i ON i.id = l.item_id \
    WHERE l.status = 'QUARANTINE' ORDER BY ol.line_no";

/// Lô (`$1`) còn đang ở trạng thái `$2`: hàng, tổng tồn, NCC / người bán và số chứng từ tạo ra
/// lô (phiếu nhập, hoặc phiếu tồn đầu kỳ chưa huỷ gần nhất), ghi chú QC gần nhất.
const LOT_QC_FACTS: &str = "\
    SELECT l.lot_code, i.code, i.name, bu.code, l.qc_notes, \
        COALESCE((SELECT sum(x.qty_base) FROM stock_balances x WHERE x.lot_id = l.id), 0), \
        COALESCE(v.code || ' – ' || v.name, g.seller_name), \
        COALESCE(g.gr_number, (SELECT so.opening_number FROM stock_opening_lines sol \
                               JOIN stock_openings so ON so.id = sol.opening_id \
                               WHERE sol.lot_id = l.id \
                               ORDER BY so.status = 'CANCELLED', so.posted_at DESC LIMIT 1)) \
    FROM lots l JOIN items i ON i.id = l.item_id JOIN uoms bu ON bu.id = i.base_uom_id \
    LEFT JOIN goods_receipt_lines gl ON gl.lot_id = l.id \
    LEFT JOIN goods_receipts g ON g.id = gl.gr_id \
    LEFT JOIN vendors v ON v.id = g.vendor_id \
    WHERE l.id = $1 AND l.status = $2";

/// Phiếu kiểm kê đang đếm, đã đếm đủ: số phiếu, phạm vi, số dòng, số dòng lệch.
const STOCK_COUNT_FACTS: &str = "\
    SELECT sc.count_number, \
           lo.code || COALESCE('/' || z.code, '') || COALESCE('/' || sb.code, ''), \
           (SELECT count(*) FROM stock_count_lines x WHERE x.count_id = sc.id), \
           (SELECT count(*) FROM stock_count_lines x \
            WHERE x.count_id = sc.id AND x.diff_qty_base <> 0) \
    FROM stock_counts sc JOIN locations lo ON lo.id = sc.location_id \
    LEFT JOIN warehouse_zones z ON z.id = sc.zone_id \
    LEFT JOIN storage_bins sb ON sb.id = sc.storage_bin_id \
    WHERE sc.id = $1 AND sc.status = 'COUNTING' AND NOT EXISTS \
        (SELECT 1 FROM stock_count_lines x \
         WHERE x.count_id = sc.id AND x.counted_qty_base IS NULL)";

/// Vị trí còn tồn của lô, theo đường dẫn.
const LOT_QC_BINS: &str = "\
    SELECT lo.code || '/' || z.code || '/' || sb.code AS path, sb.bin_type \
    FROM stock_balances x JOIN storage_bins sb ON sb.id = x.storage_bin_id \
    JOIN warehouse_zones z ON z.id = sb.zone_id JOIN locations lo ON lo.id = z.location_id \
    WHERE x.lot_id = $1 AND x.qty_base > 0 ORDER BY path";

async fn lot_qc(
    pool: &PgPool,
    id: Uuid,
    status: LotStatus,
) -> Result<Option<NotificationFacts>, RepoError> {
    #[allow(clippy::type_complexity)]
    let row: Option<(
        String,
        String,
        String,
        String,
        Option<String>,
        Decimal,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(LOT_QC_FACTS)
        .bind(id)
        .bind(status.as_str())
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_error)?;
    let Some((lot_code, item_code, item_name, base_uom_code, notes, qty_base, vendor, source)) =
        row
    else {
        return Ok(None);
    };
    let bins: Vec<(String, String)> = sqlx::query_as(LOT_QC_BINS)
        .bind(id)
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Some(NotificationFacts::LotQc {
        lot_code,
        item_code,
        item_name,
        qty_base: qty_base.normalize(),
        base_uom_code,
        bins: bins
            .into_iter()
            .map(|(path, t)| Ok((path, BinType::from_str(&t)?)))
            .collect::<Result<_, domain::errors::DomainError>>()?,
        vendor,
        source_number: source,
        notes,
    }))
}

async fn qc_pending(
    pool: &PgPool,
    number_sql: &'static str,
    lots_sql: &'static str,
    id: Uuid,
) -> Result<Option<NotificationFacts>, RepoError> {
    let number: Option<String> = sqlx::query_scalar(number_sql)
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_error)?;
    let Some(doc_number) = number else {
        return Ok(None);
    };
    let lots: Vec<(String, String, String)> = sqlx::query_as(lots_sql)
        .bind(id)
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_error)?;
    if lots.is_empty() {
        return Ok(None);
    }
    Ok(Some(NotificationFacts::LotQcPending {
        doc_number,
        lots: lots
            .into_iter()
            .map(|(lot_code, item_code, item_name)| PendingLot {
                lot_code,
                item_code,
                item_name,
            })
            .collect(),
    }))
}

impl NotificationDispatchRepo for PgNotificationRepo {
    async fn facts(
        &self,
        kind: NotificationType,
        entity: NotificationEntity,
        entity_id: Uuid,
    ) -> Result<Option<NotificationFacts>, RepoError> {
        match (kind, entity) {
            (NotificationType::LotQcPending, NotificationEntity::GoodsReceipt) => {
                qc_pending(
                    &self.pool,
                    "SELECT gr_number FROM goods_receipts WHERE id = $1 AND status = 'POSTED'",
                    GR_PENDING_LOTS,
                    entity_id,
                )
                .await
            }
            (NotificationType::LotQcPending, NotificationEntity::StockOpening) => {
                qc_pending(
                    &self.pool,
                    "SELECT opening_number FROM stock_openings \
                     WHERE id = $1 AND status = 'POSTED'",
                    OB_PENDING_LOTS,
                    entity_id,
                )
                .await
            }
            // Lô vừa đổi trạng thái QC: chỉ báo nếu lô vẫn đang ở trạng thái đó.
            (NotificationType::LotQcPending, NotificationEntity::Lot) => {
                lot_qc(&self.pool, entity_id, LotStatus::Quarantine).await
            }
            (NotificationType::LotReleased, NotificationEntity::Lot) => {
                lot_qc(&self.pool, entity_id, LotStatus::Released).await
            }
            (NotificationType::LotRejected, NotificationEntity::Lot) => {
                lot_qc(&self.pool, entity_id, LotStatus::Rejected).await
            }
            (NotificationType::PoConfirmed, NotificationEntity::PurchaseOrder) => {
                let row: Option<(String, String, String, Option<NaiveDate>, i64)> = sqlx::query_as(
                    "SELECT p.po_number, v.code, v.name, p.expected_delivery_date, \
                         (SELECT count(*) FROM purchase_order_lines l WHERE l.po_id = p.id) \
                         FROM purchase_orders p JOIN vendors v ON v.id = p.vendor_id \
                         WHERE p.id = $1 AND p.status NOT IN ('DRAFT', 'CANCELLED')",
                )
                .bind(entity_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_sqlx_error)?;
                Ok(row.map(
                    |(po_number, vendor_code, vendor_name, expected_delivery_date, line_count)| {
                        NotificationFacts::PoConfirmed {
                            po_number,
                            vendor_code,
                            vendor_name,
                            expected_delivery_date,
                            line_count,
                        }
                    },
                ))
            }
            // Chỉ báo khi phiếu vẫn đang đếm và mọi dòng đã có số đếm.
            (NotificationType::StockCountCounted, NotificationEntity::StockCount) => {
                let row: Option<(String, String, i64, i64)> = sqlx::query_as(STOCK_COUNT_FACTS)
                    .bind(entity_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(map_sqlx_error)?;
                Ok(
                    row.map(|(count_number, scope, line_count, diff_line_count)| {
                        NotificationFacts::StockCountCounted {
                            count_number,
                            scope,
                            line_count,
                            diff_line_count,
                        }
                    }),
                )
            }
            _ => Ok(None),
        }
    }

    async fn create(&self, n: &NewNotification) -> Result<NotificationCreated, RepoError> {
        let mut tx = begin_as(&self.pool, SYSTEM_ACTOR)
            .await
            .map_err(map_sqlx_error)?;
        let inserted = sqlx::query(
            "INSERT INTO notifications \
             (id, type, severity, title, body, entity_type, entity_id, data, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) ON CONFLICT (id) DO NOTHING",
        )
        .bind(n.id)
        .bind(n.kind.as_str())
        .bind(n.kind.severity().as_str())
        .bind(&n.title)
        .bind(&n.body)
        .bind(n.entity.map(|(t, _)| t.as_str()))
        .bind(n.entity.map(|(_, id)| id))
        .bind(&n.data)
        .bind(n.actor_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?
        .rows_affected();
        if inserted == 0 {
            return Ok(NotificationCreated::AlreadyExists);
        }

        let codes: Vec<&str> = n.kind.recipient_permissions().to_vec();
        let recipients = sqlx::query(INSERT_RECIPIENTS)
            .bind(n.id)
            .bind(&codes)
            .bind(n.actor_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
        if recipients == 0 {
            // Rollback khi drop: không để lại thông báo không ai nhận.
            return Ok(NotificationCreated::NoRecipients);
        }

        let email_queued: bool = sqlx::query_scalar(ANY_EMAIL)
            .bind(n.id)
            .bind(n.kind.as_str())
            .bind(n.kind.email_by_default())
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if email_queued {
            let message = NotificationEmailJob {
                notification_id: n.id,
            }
            .to_outbox()
            .map_err(|e| RepoError::Unexpected(Box::new(e)))?;
            outbox::insert(&mut tx, &message)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(NotificationCreated::Created {
            recipients,
            email_queued,
        })
    }

    async fn pending_emails(
        &self,
        notification_id: Uuid,
    ) -> Result<Option<PendingEmails>, RepoError> {
        let Some(notification) = fetch_one(&self.pool, notification_id).await? else {
            return Ok(None);
        };
        let rows: Vec<(Uuid, String, Option<String>)> = sqlx::query_as(PENDING_EMAILS)
            .bind(notification_id)
            .bind(notification.kind.as_str())
            .bind(notification.kind.email_by_default())
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Some(PendingEmails {
            notification,
            recipients: rows
                .into_iter()
                .map(|(user_id, email, username)| EmailRecipient {
                    user_id,
                    email,
                    username,
                })
                .collect(),
        }))
    }

    async fn mark_emailed(&self, notification_id: Uuid, user_id: Uuid) -> Result<(), RepoError> {
        sqlx::query(
            "UPDATE notification_recipients SET emailed_at = now() \
             WHERE notification_id = $1 AND user_id = $2 AND emailed_at IS NULL",
        )
        .bind(notification_id)
        .bind(user_id)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }
}

impl NotificationRepo for PgNotificationRepo {
    async fn list(
        &self,
        user_id: Uuid,
        filter: &NotificationFilter,
        page: PageRequest,
    ) -> Result<Paged<NotificationRecord>, RepoError> {
        let kind = filter.kind.map(NotificationType::as_str);
        let rows: Vec<RecordRow> = sqlx::query_as(LIST)
            .bind(user_id)
            .bind(filter.unread_only)
            .bind(kind)
            .bind(page.limit())
            .bind(page.offset())
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let total: i64 = sqlx::query_scalar(COUNT)
            .bind(user_id)
            .bind(filter.unread_only)
            .bind(kind)
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: records(rows)?,
            total: u64::try_from(total).unwrap_or(0),
        })
    }

    async fn unread_count(&self, user_id: Uuid) -> Result<u64, RepoError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM notification_recipients WHERE user_id = $1 AND read_at IS NULL",
        )
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    async fn unread_counts(&self, user_ids: &[Uuid]) -> Result<Vec<(Uuid, u64)>, RepoError> {
        let rows: Vec<(Uuid, i64)> = sqlx::query_as(
            "SELECT t.id, (SELECT count(*) FROM notification_recipients r \
                           WHERE r.user_id = t.id AND r.read_at IS NULL) \
             FROM UNNEST($1::UUID[]) AS t (id)",
        )
        .bind(user_ids)
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows
            .into_iter()
            .map(|(id, n)| (id, u64::try_from(n).unwrap_or(0)))
            .collect())
    }

    async fn mark_read(&self, user_id: Uuid, id: Uuid) -> Result<Option<bool>, RepoError> {
        let changed = sqlx::query(
            "UPDATE notification_recipients SET read_at = now() \
             WHERE notification_id = $1 AND user_id = $2 AND read_at IS NULL",
        )
        .bind(id)
        .bind(user_id)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?
        .rows_affected();
        if changed > 0 {
            return Ok(Some(true));
        }
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM notification_recipients \
             WHERE notification_id = $1 AND user_id = $2)",
        )
        .bind(id)
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        Ok(exists.then_some(false))
    }

    async fn mark_all_read(&self, user_id: Uuid) -> Result<u64, RepoError> {
        Ok(sqlx::query(
            "UPDATE notification_recipients SET read_at = now() \
             WHERE user_id = $1 AND read_at IS NULL",
        )
        .bind(user_id)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?
        .rows_affected())
    }

    async fn since(
        &self,
        user_id: Uuid,
        after: Uuid,
        limit: i64,
    ) -> Result<Vec<NotificationRecord>, RepoError> {
        static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            format!(
                "{SELECT_INBOX} AND r.notification_id > $2 \
                 ORDER BY r.notification_id ASC LIMIT $3"
            )
        });
        let rows: Vec<RecordRow> = sqlx::query_as(SQL.as_str())
            .bind(user_id)
            .bind(after)
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        records(rows)
    }

    async fn for_push(
        &self,
        id: Uuid,
        among: &[Uuid],
    ) -> Result<Option<(NotificationRecord, Vec<Uuid>)>, RepoError> {
        let users: Vec<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM notification_recipients \
             WHERE notification_id = $1 AND user_id = ANY($2) ORDER BY user_id",
        )
        .bind(id)
        .bind(among)
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        if users.is_empty() {
            return Ok(None);
        }
        Ok(fetch_one(&self.pool, id)
            .await?
            .map(|record| (record, users)))
    }

    async fn preferences(&self, user_id: Uuid) -> Result<Vec<(NotificationType, bool)>, RepoError> {
        let rows: Vec<(String, bool)> = sqlx::query_as(
            "SELECT type, email_enabled FROM notification_preferences \
             WHERE user_id = $1 ORDER BY type",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        rows.into_iter()
            .map(|(t, on)| Ok((t.parse()?, on)))
            .collect()
    }

    async fn set_preferences(
        &self,
        user_id: Uuid,
        prefs: &[(NotificationType, bool)],
        actor: &str,
    ) -> Result<(), RepoError> {
        let kinds: Vec<&str> = prefs.iter().map(|(t, _)| t.as_str()).collect();
        let enabled: Vec<bool> = prefs.iter().map(|(_, on)| *on).collect();
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        sqlx::query(
            "INSERT INTO notification_preferences (user_id, type, email_enabled) \
             SELECT $1, t.kind, t.enabled FROM UNNEST($2::TEXT[], $3::BOOLEAN[]) AS t (kind, enabled) \
             ON CONFLICT (user_id, type) DO UPDATE SET email_enabled = EXCLUDED.email_enabled \
             WHERE notification_preferences.email_enabled IS DISTINCT FROM EXCLUDED.email_enabled",
        )
        .bind(user_id)
        .bind(&kinds)
        .bind(&enabled)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(())
    }
}
