DROP INDEX IF EXISTS idx_stock_transfer_lines_item_id;

DROP INDEX IF EXISTS idx_stock_transfer_lines_lot_id;

DROP INDEX IF EXISTS idx_stock_transfers_transferred_at;

DROP INDEX IF EXISTS idx_stock_transfers_status;

-- Thông báo / tuỳ chọn của loại mới không còn hợp CHECK cũ → xoá trước (người nhận xoá theo).
DELETE FROM notifications
WHERE
    type IN ('LOT_RELEASED', 'LOT_REJECTED');

DELETE FROM notification_preferences
WHERE
    type IN ('LOT_RELEASED', 'LOT_REJECTED');

ALTER TABLE notifications
DROP CONSTRAINT IF EXISTS chk_notifications_type;

ALTER TABLE notifications
ADD CONSTRAINT chk_notifications_type CHECK (type IN ('LOT_QC_PENDING', 'PO_CONFIRMED'));

ALTER TABLE notification_preferences
DROP CONSTRAINT IF EXISTS chk_notification_preferences_type;

ALTER TABLE notification_preferences
ADD CONSTRAINT chk_notification_preferences_type CHECK (type IN ('LOT_QC_PENDING', 'PO_CONFIRMED'));

DROP TABLE IF EXISTS lot_status_events;

DROP FUNCTION IF EXISTS protect_lot_status_events ();

DELETE FROM audit_excluded_tables
WHERE
    table_name = 'lot_status_events';
