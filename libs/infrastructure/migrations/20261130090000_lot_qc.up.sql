-- ==========================================================
-- QC LÔ + CHUYỂN KHO
--
-- - lot_status_events: hồ sơ QC của lô — mỗi lần đổi trạng thái (duyệt / loại / tạm giữ) và lúc
--   lô được tạo (phiếu nhập, tồn đầu kỳ) ghi MỘT dòng. Chỉ ghi thêm. Audit log của `lots` vẫn
--   ghi như cũ; bảng này là lịch sử hiển thị trên màn hình lô.
-- - Thông báo: thêm LOT_RELEASED (QC duyệt → cất hàng), LOT_REJECTED (QC loại → chuyển khu trả /
--   huỷ, báo mua hàng).
-- - Phiếu chuyển kho (stock_transfers) đã có từ migration kho; ở đây chỉ thêm index tra cứu.
-- ==========================================================
CREATE TABLE IF NOT EXISTS
    lot_status_events (
        id UUID NOT NULL DEFAULT uuidv7 (),
        lot_id UUID NOT NULL,
        -- NULL = lô vừa được tạo (ghi sổ phiếu nhập / tồn đầu kỳ) hoặc khởi tạo lại (tồn đầu kỳ
        -- dùng lại mã lô của phiếu đã huỷ).
        from_status VARCHAR(20),
        to_status VARCHAR(20) NOT NULL,
        notes VARCHAR(1000), -- lý do / kết luận QC; tạo lô: chứng từ tạo ra lô
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        -- CỐ Ý KHÔNG CÓ updated_at: bảng bất biến.
        CONSTRAINT pk_lot_status_events PRIMARY KEY (id),
        CONSTRAINT chk_lot_status_events_from_status CHECK (
            from_status IS NULL
            OR from_status IN ('QUARANTINE', 'RELEASED', 'REJECTED')
        ),
        CONSTRAINT chk_lot_status_events_to_status CHECK (
            to_status IN ('QUARANTINE', 'RELEASED', 'REJECTED')
        ),
        CONSTRAINT chk_lot_status_events_changed CHECK (from_status IS DISTINCT FROM to_status)
    );

CREATE INDEX IF NOT EXISTS idx_lot_status_events_lot_id ON lot_status_events (lot_id, created_at, id);

ALTER TABLE lot_status_events
ADD CONSTRAINT fk_lot_status_events_lot_id FOREIGN KEY (lot_id) REFERENCES lots (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE lot_status_events
ADD CONSTRAINT fk_lot_status_events_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION protect_lot_status_events () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'hồ sơ QC của lô chỉ được ghi thêm'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_lot_status_events_append_only';
END;
$$;

CREATE TRIGGER trg_lot_status_events_append_only BEFORE
UPDATE
OR DELETE ON lot_status_events FOR EACH ROW
EXECUTE FUNCTION protect_lot_status_events ();

-- Lô đã có trước migration: một dòng "tạo lô" với trạng thái hiện tại, người = người ghi sổ
-- chứng từ tạo ra lô (hoặc người duyệt / loại gần nhất).
INSERT INTO
    lot_status_events (lot_id, from_status, to_status, notes, created_by, created_at)
SELECT
    l.id,
    NULL,
    l.status,
    l.qc_notes,
    src.user_id,
    l.created_at
FROM
    lots l
    CROSS JOIN LATERAL (
        SELECT
            COALESCE(
                (
                    SELECT
                        g.posted_by
                    FROM
                        goods_receipt_lines gl
                        JOIN goods_receipts g ON g.id = gl.gr_id
                    WHERE
                        gl.lot_id = l.id
                ),
                (
                    SELECT
                        so.posted_by
                    FROM
                        stock_opening_lines sol
                        JOIN stock_openings so ON so.id = sol.opening_id
                    WHERE
                        sol.lot_id = l.id
                    ORDER BY
                        so.posted_at DESC
                    LIMIT
                        1
                ),
                l.released_by,
                l.rejected_by
            ) AS user_id
    ) src
WHERE
    src.user_id IS NOT NULL
    AND NOT EXISTS (
        SELECT
            1
        FROM
            lot_status_events e
        WHERE
            e.lot_id = l.id
    );

INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'lot_status_events',
        'hồ sơ QC append-only: bản thân đã là nhật ký (người, thời điểm, trạng thái trước → sau)'
    )
ON CONFLICT (table_name) DO NOTHING;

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
        'LOT_REJECTED'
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
        'LOT_REJECTED'
    )
);

-- ==========================================================
-- Tra cứu phiếu chuyển kho
-- ==========================================================
CREATE INDEX IF NOT EXISTS idx_stock_transfers_status ON stock_transfers (status);

CREATE INDEX IF NOT EXISTS idx_stock_transfers_transferred_at ON stock_transfers (transferred_at DESC);

CREATE INDEX IF NOT EXISTS idx_stock_transfer_lines_lot_id ON stock_transfer_lines (lot_id);

CREATE INDEX IF NOT EXISTS idx_stock_transfer_lines_item_id ON stock_transfer_lines (item_id);

-- ==========================================================
-- Gắn trigger cho các bảng hiện có (luôn đặt cuối file)
-- ==========================================================
SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
