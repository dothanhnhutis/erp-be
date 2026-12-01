-- ==========================================================
-- CẢNH BÁO KHO + LỊCH CHẠY HẰNG NGÀY
--
-- - items: tồn tối thiểu, lượng đặt gợi ý, số ngày cảnh báo trước hạn dùng (NULL = không cảnh
--   báo tồn thấp / dùng mặc định cấu hình). Theo đơn vị chính; chỉ hàng quản lý tồn kho.
-- - lots.retest_date: ngày kiểm lại do QC đặt lúc duyệt. Quá ngày chỉ cảnh báo, không chặn xuất.
-- - scheduled_job_runs: mỗi việc định kỳ chạy đúng MỘT lần mỗi ngày (giờ VN), kể cả khi chạy
--   nhiều worker — worker nào chèn được dòng (job, run_date) thì làm.
-- - Thông báo STOCK_ALERT_DIGEST (hằng ngày), gắn "chứng từ" STOCK_ALERT = id lần chạy.
-- ==========================================================
ALTER TABLE items
ADD COLUMN IF NOT EXISTS min_stock_qty_base NUMERIC(18, 6),
ADD COLUMN IF NOT EXISTS reorder_qty_base NUMERIC(18, 6),
ADD COLUMN IF NOT EXISTS expiry_warning_days INTEGER;

ALTER TABLE items
ADD CONSTRAINT chk_items_min_stock_qty_base CHECK (min_stock_qty_base > 0),
ADD CONSTRAINT chk_items_reorder_qty_base CHECK (reorder_qty_base > 0),
ADD CONSTRAINT chk_items_expiry_warning_days CHECK (expiry_warning_days BETWEEN 1 AND 3650),
ADD CONSTRAINT chk_items_untracked_no_stock_levels CHECK (
    is_stock_tracked
    OR (
        min_stock_qty_base IS NULL
        AND reorder_qty_base IS NULL
        AND expiry_warning_days IS NULL
    )
);

ALTER TABLE lots
ADD COLUMN IF NOT EXISTS retest_date DATE;

-- Cảnh báo kiểm lại: lô đã duyệt có ngày kiểm lại.
CREATE INDEX IF NOT EXISTS idx_lots_retest_date ON lots (retest_date)
WHERE
    retest_date IS NOT NULL;

-- Cảnh báo hết hạn: lô NCC có hạn dùng.
CREATE INDEX IF NOT EXISTS idx_vendor_lots_expiry_date ON vendor_lots (expiry_date)
WHERE
    expiry_date IS NOT NULL;

CREATE TABLE IF NOT EXISTS
    scheduled_job_runs (
        job VARCHAR(50) NOT NULL, -- stock_alert.digest | notification.purge
        run_date DATE NOT NULL, -- ngày theo giờ VN
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_scheduled_job_runs PRIMARY KEY (job, run_date),
        CONSTRAINT chk_scheduled_job_runs_job CHECK (
            job IN ('stock_alert.digest', 'notification.purge')
        )
    );

INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'scheduled_job_runs',
        'nhật ký lịch chạy của worker, chỉ hệ thống ghi'
    )
ON CONFLICT (table_name) DO NOTHING;

-- Xoá thông báo cũ theo thời điểm tạo.
CREATE INDEX IF NOT EXISTS idx_notifications_created_at ON notifications (created_at);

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
        'STOCK_ALERT_DIGEST'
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
            'INVENTORY_PERIOD',
            'STOCK_ALERT'
        )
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
        'STOCK_ALERT_DIGEST'
    )
);

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
