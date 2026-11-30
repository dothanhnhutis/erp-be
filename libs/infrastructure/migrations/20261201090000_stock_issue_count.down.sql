DROP INDEX IF EXISTS idx_stock_count_lines_item_id;

DROP INDEX IF EXISTS idx_stock_count_lines_lot_id;

DROP INDEX IF EXISTS idx_stock_counts_counting;

DROP INDEX IF EXISTS idx_stock_counts_created_at;

DROP INDEX IF EXISTS idx_stock_counts_status;

DROP INDEX IF EXISTS idx_stock_adjustment_lines_item_id;

DROP INDEX IF EXISTS idx_stock_adjustment_lines_lot_id;

DROP INDEX IF EXISTS idx_stock_adjustments_adjusted_at;

DROP INDEX IF EXISTS idx_stock_adjustments_status;

DROP INDEX IF EXISTS idx_stock_issue_lines_item_id;

DROP INDEX IF EXISTS idx_stock_issue_lines_lot_id;

DROP INDEX IF EXISTS idx_stock_issues_vendor_id;

DROP INDEX IF EXISTS idx_stock_issues_issued_at;

DROP INDEX IF EXISTS idx_stock_issues_status;

-- Thông báo / tuỳ chọn của loại mới không còn hợp CHECK cũ → xoá trước (người nhận xoá theo).
DELETE FROM notifications
WHERE
    type = 'STOCK_COUNT_COUNTED'
    OR entity_type = 'STOCK_COUNT';

DELETE FROM notification_preferences
WHERE
    type = 'STOCK_COUNT_COUNTED';

ALTER TABLE notification_preferences
DROP CONSTRAINT IF EXISTS chk_notification_preferences_type;

ALTER TABLE notification_preferences
ADD CONSTRAINT chk_notification_preferences_type CHECK (
    type IN (
        'LOT_QC_PENDING',
        'PO_CONFIRMED',
        'LOT_RELEASED',
        'LOT_REJECTED'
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
            'PURCHASE_ORDER'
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
        'LOT_REJECTED'
    )
);
