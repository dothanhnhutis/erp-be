-- ==========================================================
-- LÔ CHỜ KIỂM NGHIỆM LẠI (RETEST)
--
-- - lots.status thêm RETEST: lô đã duyệt tới ngày kiểm lại (worker tự chuyển, job `lot.retest`
--   chạy từ đầu ngày giờ VN) hoặc QC chủ động kiểm lại (`POST /lots/{id}/retest`). Lô nằm
--   nguyên vị trí bảo quản, khoá bằng trạng thái: không xuất sản xuất / bán, không giữ cho lệnh
--   SX; xuất mẫu QC / trả NCC / huỷ vẫn được. QC duyệt (kèm ngày kiểm lại mới) hoặc loại.
--   Không có khu / loại vị trí riêng: chuyển kho lô RETEST chỉ tới vị trí bảo quản hoặc tạm trữ.
-- - Tồn đầu kỳ không khai được RETEST (CHECK của stock_opening_lines giữ nguyên).
-- - lot_status_events.created_by cho phép NULL = hệ thống (worker tự chuyển). Các dòng của một
--   lần chạy có cùng created_at (cùng transaction) — thông báo gộp tìm lại theo đó.
-- - Thông báo LOT_RETEST_DUE: một lô (QC bấm kiểm lại, chứng từ LOT) hoặc gộp mỗi ngày (chứng
--   từ STOCK_ALERT = một dòng hồ sơ QC của lần chạy).
-- ==========================================================
ALTER TABLE lots
DROP CONSTRAINT IF EXISTS chk_lots_status;

ALTER TABLE lots
ADD CONSTRAINT chk_lots_status CHECK (status IN ('QUARANTINE', 'RELEASED', 'REJECTED', 'RETEST'));

ALTER TABLE lot_status_events
DROP CONSTRAINT IF EXISTS chk_lot_status_events_from_status;

ALTER TABLE lot_status_events
ADD CONSTRAINT chk_lot_status_events_from_status CHECK (
    from_status IS NULL
    OR from_status IN ('QUARANTINE', 'RELEASED', 'REJECTED', 'RETEST')
);

ALTER TABLE lot_status_events
DROP CONSTRAINT IF EXISTS chk_lot_status_events_to_status;

ALTER TABLE lot_status_events
ADD CONSTRAINT chk_lot_status_events_to_status CHECK (
    to_status IN ('QUARANTINE', 'RELEASED', 'REJECTED', 'RETEST')
);

-- NULL = hệ thống.
ALTER TABLE lot_status_events
ALTER COLUMN created_by
DROP NOT NULL;

-- Thông báo gộp của lần chạy tìm các dòng hệ thống theo created_at.
CREATE INDEX IF NOT EXISTS idx_lot_status_events_system ON lot_status_events (created_at)
WHERE
    created_by IS NULL;

ALTER TABLE label_prints
DROP CONSTRAINT IF EXISTS chk_label_prints_lot_status;

ALTER TABLE label_prints
ADD CONSTRAINT chk_label_prints_lot_status CHECK (
    (label_kind = 'LOT_STATUS') = (lot_status IS NOT NULL)
    AND (
        lot_status IS NULL
        OR lot_status IN ('QUARANTINE', 'RELEASED', 'REJECTED', 'RETEST')
    )
);

-- ==========================================================
-- Việc định kỳ mới
-- ==========================================================
ALTER TABLE scheduled_job_runs
DROP CONSTRAINT IF EXISTS chk_scheduled_job_runs_job;

ALTER TABLE scheduled_job_runs
ADD CONSTRAINT chk_scheduled_job_runs_job CHECK (
    job IN ('stock_alert.digest', 'notification.purge', 'lot.retest')
);

COMMENT ON COLUMN scheduled_job_runs.job IS 'stock_alert.digest | notification.purge | lot.retest';

-- ==========================================================
-- Loại thông báo mới
-- ==========================================================
ALTER TABLE notifications
DROP CONSTRAINT IF EXISTS chk_notifications_type;

ALTER TABLE notifications
ADD CONSTRAINT chk_notifications_type CHECK (
    type IN (
        'LOT_QC_PENDING',
        'PO_CONFIRMED',
        'LOT_RELEASED',
        'LOT_REJECTED',
        'STOCK_COUNT_COUNTED',
        'INVENTORY_PERIOD_REOPENED',
        'STOCK_ALERT_DIGEST',
        'BOM_PENDING_APPROVAL',
        'PRODUCTION_ORDER_RELEASED',
        'PRODUCTION_SHORTAGE',
        'VENDOR_INVOICE_VARIANCE',
        'LOT_RETEST_DUE'
    )
);

ALTER TABLE notification_preferences
DROP CONSTRAINT IF EXISTS chk_notification_preferences_type;

ALTER TABLE notification_preferences
ADD CONSTRAINT chk_notification_preferences_type CHECK (
    type IN (
        'LOT_QC_PENDING',
        'PO_CONFIRMED',
        'LOT_RELEASED',
        'LOT_REJECTED',
        'STOCK_COUNT_COUNTED',
        'INVENTORY_PERIOD_REOPENED',
        'STOCK_ALERT_DIGEST',
        'BOM_PENDING_APPROVAL',
        'PRODUCTION_ORDER_RELEASED',
        'PRODUCTION_SHORTAGE',
        'VENDOR_INVOICE_VARIANCE',
        'LOT_RETEST_DUE'
    )
);

-- ==========================================================
-- Gắn trigger cho các bảng hiện có (luôn đặt cuối file)
-- ==========================================================
SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
