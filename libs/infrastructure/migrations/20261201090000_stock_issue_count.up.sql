-- ==========================================================
-- ĐỢT 7: XUẤT KHO (GI), ĐIỀU CHỈNH (SA), KIỂM KÊ (SC)
--
-- Bảng chứng từ đã có từ migration kho; ở đây chỉ thêm:
-- - loại thông báo STOCK_COUNT_COUNTED (phiếu kiểm kê đã đếm đủ, chờ ghi sổ) + chứng từ
--   STOCK_COUNT;
-- - index tra cứu danh sách phiếu + tìm phiếu kiểm kê đang đếm khi khoá vị trí.
-- ==========================================================
-- ==========================================================
-- Loại thông báo / chứng từ mới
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

-- ==========================================================
-- Tra cứu phiếu xuất kho
-- ==========================================================
CREATE INDEX IF NOT EXISTS idx_stock_issues_status ON stock_issues (status);

CREATE INDEX IF NOT EXISTS idx_stock_issues_issued_at ON stock_issues (issued_at DESC);

-- Khoá ngoại RESTRICT: xoá NCC phải tìm phiếu trả hàng.
CREATE INDEX IF NOT EXISTS idx_stock_issues_vendor_id ON stock_issues (vendor_id)
WHERE
    vendor_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_stock_issue_lines_lot_id ON stock_issue_lines (lot_id);

CREATE INDEX IF NOT EXISTS idx_stock_issue_lines_item_id ON stock_issue_lines (item_id);

-- ==========================================================
-- Tra cứu phiếu điều chỉnh
-- ==========================================================
CREATE INDEX IF NOT EXISTS idx_stock_adjustments_status ON stock_adjustments (status);

CREATE INDEX IF NOT EXISTS idx_stock_adjustments_adjusted_at ON stock_adjustments (adjusted_at DESC);

CREATE INDEX IF NOT EXISTS idx_stock_adjustment_lines_lot_id ON stock_adjustment_lines (lot_id);

CREATE INDEX IF NOT EXISTS idx_stock_adjustment_lines_item_id ON stock_adjustment_lines (item_id);

-- ==========================================================
-- Kiểm kê
-- ==========================================================
CREATE INDEX IF NOT EXISTS idx_stock_counts_status ON stock_counts (status);

CREATE INDEX IF NOT EXISTS idx_stock_counts_created_at ON stock_counts (created_at DESC);

-- Mọi lần khoá vị trí để ghi sổ đều hỏi "vị trí có nằm trong phiếu đang đếm không".
CREATE INDEX IF NOT EXISTS idx_stock_counts_counting ON stock_counts (location_id)
WHERE
    status = 'COUNTING';

CREATE INDEX IF NOT EXISTS idx_stock_count_lines_lot_id ON stock_count_lines (lot_id);

CREATE INDEX IF NOT EXISTS idx_stock_count_lines_item_id ON stock_count_lines (item_id);
