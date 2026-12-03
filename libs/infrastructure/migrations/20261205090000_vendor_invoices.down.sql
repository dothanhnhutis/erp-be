-- Đã điều chỉnh giá vốn thì sổ kho có bút toán COST_ADJUSTMENT (chỉ ghi thêm, không xoá được) và
-- giá vốn lô đã đổi → không quay về schema cũ được một cách an toàn.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM lot_cost_adjustments) THEN
        RAISE EXCEPTION 'đã có điều chỉnh giá vốn: không gỡ được migration hoá đơn NCC';
    END IF;
END;
$$;

-- Thông báo / tuỳ chọn của loại mới không còn hợp CHECK cũ → xoá trước (người nhận xoá theo).
DELETE FROM notifications
WHERE
    type = 'VENDOR_INVOICE_VARIANCE'
    OR entity_type = 'VENDOR_INVOICE';

DELETE FROM notification_preferences
WHERE
    type = 'VENDOR_INVOICE_VARIANCE';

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
        'PRODUCTION_SHORTAGE'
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
            'STOCK_ALERT',
            'BOM',
            'PRODUCTION_ORDER'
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
        'INVENTORY_PERIOD_REOPENED',
        'STOCK_ALERT_DIGEST',
        'BOM_PENDING_APPROVAL',
        'PRODUCTION_ORDER_RELEASED',
        'PRODUCTION_SHORTAGE'
    )
);

-- ---------------------------------------------------------------- sổ kho
CREATE
OR REPLACE FUNCTION check_inventory_movement () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_tracked BOOLEAN;
    v_orig inventory_movements%ROWTYPE;
BEGIN
    SELECT is_stock_tracked INTO v_tracked FROM items WHERE id = NEW.item_id;
    IF v_tracked IS FALSE THEN
        RAISE EXCEPTION 'hàng % không quản lý tồn kho, không ghi sổ kho', NEW.item_id
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_inventory_movements_stock_tracked';
    END IF;

    IF NEW.reverses_movement_id IS NOT NULL THEN
        SELECT * INTO v_orig FROM inventory_movements WHERE id = NEW.reverses_movement_id;
        IF NOT FOUND
            OR v_orig.reverses_movement_id IS NOT NULL
            OR v_orig.movement_type <> NEW.movement_type
            OR v_orig.lot_id <> NEW.lot_id
            OR v_orig.storage_bin_id <> NEW.storage_bin_id
            OR v_orig.qty_base <> -NEW.qty_base
            OR v_orig.unit_cost_vnd <> NEW.unit_cost_vnd
            OR v_orig.opening_line_id IS DISTINCT FROM NEW.opening_line_id
            OR v_orig.gr_line_id IS DISTINCT FROM NEW.gr_line_id
            OR v_orig.transfer_line_id IS DISTINCT FROM NEW.transfer_line_id
            OR v_orig.issue_line_id IS DISTINCT FROM NEW.issue_line_id
            OR v_orig.count_line_id IS DISTINCT FROM NEW.count_line_id
            OR v_orig.adjustment_line_id IS DISTINCT FROM NEW.adjustment_line_id
            OR v_orig.production_receipt_id IS DISTINCT FROM NEW.production_receipt_id
            OR v_orig.production_return_line_id IS DISTINCT FROM NEW.production_return_line_id THEN
            RAISE EXCEPTION 'bút toán đảo không khớp dòng gốc %', NEW.reverses_movement_id
                USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_inventory_movements_reversal';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;

ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS fk_inventory_movements_cost_adjustment_id,
DROP CONSTRAINT IF EXISTS chk_inventory_movements_source,
DROP CONSTRAINT IF EXISTS chk_inventory_movements_value,
DROP CONSTRAINT IF EXISTS chk_inventory_movements_qty,
DROP CONSTRAINT IF EXISTS chk_inventory_movements_type;

DROP INDEX IF EXISTS idx_inventory_movements_cost_adjustment_id;

ALTER TABLE inventory_movements
DROP COLUMN IF EXISTS cost_adjustment_id;

-- Trở lại cột generated (cột đứng cuối bảng; mọi câu SQL đọc theo tên cột).
ALTER TABLE inventory_movements
DROP COLUMN IF EXISTS value_vnd;

ALTER TABLE inventory_movements
ADD COLUMN value_vnd NUMERIC(20, 2) GENERATED ALWAYS AS (round(qty_base * unit_cost_vnd, 2)) STORED;

ALTER TABLE inventory_movements
ADD CONSTRAINT chk_inventory_movements_type CHECK (
    movement_type IN (
        'OPENING',
        'RECEIPT',
        'TRANSFER_OUT',
        'TRANSFER_IN',
        'ISSUE',
        'RETURN_OUT',
        'SCRAP',
        'ADJUSTMENT',
        'PRODUCTION_IN',
        'PRODUCTION_RETURN'
    )
),
ADD CONSTRAINT chk_inventory_movements_qty CHECK (qty_base <> 0),
ADD CONSTRAINT chk_inventory_movements_source CHECK (
    num_nonnulls (
        opening_line_id,
        gr_line_id,
        transfer_line_id,
        issue_line_id,
        count_line_id,
        adjustment_line_id,
        production_receipt_id,
        production_return_line_id
    ) = 1
);

-- ---------------------------------------------------------------- bảng mới
DELETE FROM audit_excluded_tables
WHERE
    table_name = 'lot_cost_adjustments';

-- Trigger audit / updated_at của bảng bị DROP TABLE xoá theo.
DROP TABLE IF EXISTS lot_cost_adjustments;

DROP FUNCTION IF EXISTS check_lot_cost_adjustment_period ();

DROP FUNCTION IF EXISTS protect_lot_cost_adjustments ();

DROP TABLE IF EXISTS vendor_invoice_lines;

DROP FUNCTION IF EXISTS sync_vendor_invoice_totals ();

DROP TABLE IF EXISTS vendor_invoices;
