-- Gỡ trạng thái RETEST: lô đang chờ kiểm nghiệm lại về chờ QC (QUARANTINE — vẫn bị khoá xuất SX /
-- bán, QC duyệt / loại như cũ). Hồ sơ QC và nhật ký in nhãn là bảng chỉ ghi thêm → tạm tắt trigger
-- bảo vệ để đổi RETEST thành QUARANTINE; dòng hệ thống (created_by NULL) gán cho người của dòng
-- đầu tiên có người của lô (luôn có: dòng tạo lô).
-- Thông báo / tuỳ chọn / lần chạy của loại mới không còn hợp CHECK cũ → xoá trước.
DELETE FROM notifications
WHERE
    type = 'LOT_RETEST_DUE';

DELETE FROM notification_preferences
WHERE
    type = 'LOT_RETEST_DUE';

DELETE FROM scheduled_job_runs
WHERE
    job = 'lot.retest';

UPDATE lots
SET
    status = 'QUARANTINE'
WHERE
    status = 'RETEST';

ALTER TABLE lot_status_events
DISABLE TRIGGER trg_lot_status_events_append_only;

UPDATE lot_status_events
SET
    from_status = 'QUARANTINE'
WHERE
    from_status = 'RETEST';

UPDATE lot_status_events
SET
    to_status = 'QUARANTINE'
WHERE
    to_status = 'RETEST';

UPDATE lot_status_events e
SET
    created_by = (
        SELECT
            x.created_by
        FROM
            lot_status_events x
        WHERE
            x.lot_id = e.lot_id
            AND x.created_by IS NOT NULL
        ORDER BY
            x.created_at,
            x.id
        LIMIT
            1
    )
WHERE
    e.created_by IS NULL;

ALTER TABLE lot_status_events
ENABLE TRIGGER trg_lot_status_events_append_only;

ALTER TABLE label_prints
DISABLE TRIGGER trg_label_prints_append_only;

UPDATE label_prints
SET
    lot_status = 'QUARANTINE'
WHERE
    lot_status = 'RETEST';

ALTER TABLE label_prints
ENABLE TRIGGER trg_label_prints_append_only;

DROP INDEX IF EXISTS idx_lot_status_events_system;

ALTER TABLE lot_status_events
ALTER COLUMN created_by
SET NOT NULL;

ALTER TABLE label_prints
DROP CONSTRAINT IF EXISTS chk_label_prints_lot_status;

ALTER TABLE label_prints
ADD CONSTRAINT chk_label_prints_lot_status CHECK (
    (label_kind = 'LOT_STATUS') = (lot_status IS NOT NULL)
    AND (
        lot_status IS NULL
        OR lot_status IN ('QUARANTINE', 'RELEASED', 'REJECTED')
    )
);

ALTER TABLE lot_status_events
DROP CONSTRAINT IF EXISTS chk_lot_status_events_to_status;

ALTER TABLE lot_status_events
ADD CONSTRAINT chk_lot_status_events_to_status CHECK (
    to_status IN ('QUARANTINE', 'RELEASED', 'REJECTED')
);

ALTER TABLE lot_status_events
DROP CONSTRAINT IF EXISTS chk_lot_status_events_from_status;

ALTER TABLE lot_status_events
ADD CONSTRAINT chk_lot_status_events_from_status CHECK (
    from_status IS NULL
    OR from_status IN ('QUARANTINE', 'RELEASED', 'REJECTED')
);

ALTER TABLE lots
DROP CONSTRAINT IF EXISTS chk_lots_status;

ALTER TABLE lots
ADD CONSTRAINT chk_lots_status CHECK (status IN ('QUARANTINE', 'RELEASED', 'REJECTED'));

ALTER TABLE scheduled_job_runs
DROP CONSTRAINT IF EXISTS chk_scheduled_job_runs_job;

ALTER TABLE scheduled_job_runs
ADD CONSTRAINT chk_scheduled_job_runs_job CHECK (job IN ('stock_alert.digest', 'notification.purge'));

COMMENT ON COLUMN scheduled_job_runs.job IS NULL;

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
        'VENDOR_INVOICE_VARIANCE'
    )
);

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
        'VENDOR_INVOICE_VARIANCE'
    )
);
