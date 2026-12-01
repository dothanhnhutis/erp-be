-- Thông báo / tuỳ chọn của loại mới không còn hợp CHECK cũ → xoá trước (người nhận xoá theo).
DELETE FROM notifications
WHERE
    type = 'INVENTORY_PERIOD_REOPENED'
    OR entity_type = 'INVENTORY_PERIOD';

DELETE FROM notification_preferences
WHERE
    type = 'INVENTORY_PERIOD_REOPENED';

ALTER TABLE notification_preferences
DROP CONSTRAINT IF EXISTS chk_notification_preferences_type;

ALTER TABLE notification_preferences
ADD CONSTRAINT chk_notification_preferences_type CHECK (
    type IN (
        'LOT_QC_PENDING',
        'PO_CONFIRMED',
        'LOT_RELEASED',
        'LOT_REJECTED',
        'STOCK_COUNT_COUNTED'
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
            'STOCK_COUNT'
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
        'STOCK_COUNT_COUNTED'
    )
);

DROP TRIGGER IF EXISTS trg_inventory_movements_period ON inventory_movements;

DROP FUNCTION IF EXISTS check_inventory_movement_period ();

DROP FUNCTION IF EXISTS assert_inventory_period_open (TIMESTAMPTZ, TEXT);

DROP FUNCTION IF EXISTS inventory_period_lock_key ();

DROP INDEX IF EXISTS idx_inventory_movements_movement_at;

DELETE FROM audit_excluded_tables
WHERE
    table_name IN ('inventory_period_events', 'inventory_period_balances');

DROP TABLE IF EXISTS inventory_period_balances;

DROP TABLE IF EXISTS inventory_period_events;

DROP FUNCTION IF EXISTS protect_inventory_period_events ();

-- Trigger audit / updated_at của bảng bị DROP TABLE xoá theo.
DROP TABLE IF EXISTS inventory_periods;
