-- Thông báo / tuỳ chọn của loại mới không còn hợp CHECK cũ → xoá trước (người nhận xoá theo).
DELETE FROM notifications
WHERE
    type = 'STOCK_ALERT_DIGEST'
    OR entity_type = 'STOCK_ALERT';

DELETE FROM notification_preferences
WHERE
    type = 'STOCK_ALERT_DIGEST';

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
        'INVENTORY_PERIOD_REOPENED'
    )
);

ALTER TABLE notifications
DROP CONSTRAINT IF EXISTS chk_notifications_entity;

ALTER TABLE notifications
ADD CONSTRAINT chk_notifications_entity CHECK (
    (entity_type IS NULL) = (entity_id IS NULL)
    AND (
        entity_type IS NULL
        OR entity_type IN (
            'LOT',
            'GOODS_RECEIPT',
            'STOCK_OPENING',
            'PURCHASE_ORDER',
            'STOCK_COUNT',
            'INVENTORY_PERIOD'
        )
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
        'INVENTORY_PERIOD_REOPENED'
    )
);

DROP INDEX IF EXISTS idx_notifications_created_at;

DROP TABLE IF EXISTS scheduled_job_runs;

DELETE FROM audit_excluded_tables
WHERE
    table_name = 'scheduled_job_runs';

DROP INDEX IF EXISTS idx_vendor_lots_expiry_date;

DROP INDEX IF EXISTS idx_lots_retest_date;

ALTER TABLE lots
DROP COLUMN IF EXISTS retest_date;

ALTER TABLE items
DROP CONSTRAINT IF EXISTS chk_items_untracked_no_stock_levels,
DROP CONSTRAINT IF EXISTS chk_items_expiry_warning_days,
DROP CONSTRAINT IF EXISTS chk_items_reorder_qty_base,
DROP CONSTRAINT IF EXISTS chk_items_min_stock_qty_base,
DROP COLUMN IF EXISTS expiry_warning_days,
DROP COLUMN IF EXISTS reorder_qty_base,
DROP COLUMN IF EXISTS min_stock_qty_base;
