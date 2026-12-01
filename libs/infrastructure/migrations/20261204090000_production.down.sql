-- Lệnh SX đã có thì có thể đã có bút toán sản xuất (sổ kho chỉ ghi thêm, không xoá được) và phiếu
-- xuất PRODUCTION gắn lệnh → không quay về schema cũ được một cách an toàn.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM production_orders) THEN
        RAISE EXCEPTION 'đã có lệnh sản xuất: không gỡ được migration sản xuất';
    END IF;
END;
$$;

-- Thông báo / tuỳ chọn của loại mới không còn hợp CHECK cũ → xoá trước (người nhận xoá theo).
DELETE FROM notifications
WHERE
    type IN (
        'BOM_PENDING_APPROVAL',
        'PRODUCTION_ORDER_RELEASED',
        'PRODUCTION_SHORTAGE'
    )
    OR entity_type IN ('BOM', 'PRODUCTION_ORDER');

DELETE FROM notification_preferences
WHERE
    type IN (
        'BOM_PENDING_APPROVAL',
        'PRODUCTION_ORDER_RELEASED',
        'PRODUCTION_SHORTAGE'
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

-- ---------------------------------------------------------------- chống vòng BOM
DROP TRIGGER IF EXISTS trg_boms_no_cycle ON boms;

DROP TRIGGER IF EXISTS trg_bom_lines_no_cycle ON bom_lines;

DROP FUNCTION IF EXISTS check_bom_cycle ();

DROP FUNCTION IF EXISTS check_bom_line_cycle ();

DROP FUNCTION IF EXISTS assert_no_bom_cycle (UUID, UUID);

-- ---------------------------------------------------------------- thùng
ALTER TABLE packages
DROP CONSTRAINT IF EXISTS fk_packages_production_receipt_id;

ALTER TABLE packages
DROP CONSTRAINT IF EXISTS chk_packages_source;

ALTER TABLE packages
DROP COLUMN IF EXISTS production_receipt_id;

ALTER TABLE packages
ADD CONSTRAINT chk_packages_source CHECK (num_nonnulls (gr_line_id, opening_line_id) <= 1);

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
            OR v_orig.adjustment_line_id IS DISTINCT FROM NEW.adjustment_line_id THEN
            RAISE EXCEPTION 'bút toán đảo không khớp dòng gốc %', NEW.reverses_movement_id
                USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_inventory_movements_reversal';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;

ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS fk_inventory_movements_production_receipt_id,
DROP CONSTRAINT IF EXISTS fk_inventory_movements_production_return_line_id;

DROP INDEX IF EXISTS idx_inventory_movements_production_receipt_id;

DROP INDEX IF EXISTS idx_inventory_movements_production_return_line_id;

ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS chk_inventory_movements_source;

ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS chk_inventory_movements_direction;

ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS chk_inventory_movements_type;

ALTER TABLE inventory_movements
DROP COLUMN IF EXISTS production_receipt_id,
DROP COLUMN IF EXISTS production_return_line_id;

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
        'ADJUSTMENT'
    )
),
ADD CONSTRAINT chk_inventory_movements_direction CHECK (
    CASE
        WHEN movement_type IN ('OPENING', 'RECEIPT', 'TRANSFER_IN') THEN (qty_base > 0) = (reverses_movement_id IS NULL)
        WHEN movement_type IN ('TRANSFER_OUT', 'ISSUE', 'RETURN_OUT', 'SCRAP') THEN (qty_base < 0) = (reverses_movement_id IS NULL)
        ELSE TRUE
    END
),
ADD CONSTRAINT chk_inventory_movements_source CHECK (
    num_nonnulls (
        opening_line_id,
        gr_line_id,
        transfer_line_id,
        issue_line_id,
        count_line_id,
        adjustment_line_id
    ) = 1
);

-- ---------------------------------------------------------------- phiếu xuất
ALTER TABLE stock_issue_lines
DROP CONSTRAINT IF EXISTS fk_stock_issue_lines_production_order_material_id,
DROP CONSTRAINT IF EXISTS fk_stock_issue_lines_verified_by,
DROP CONSTRAINT IF EXISTS chk_stock_issue_lines_verified;

DROP INDEX IF EXISTS idx_stock_issue_lines_production_order_material_id;

ALTER TABLE stock_issue_lines
DROP COLUMN IF EXISTS production_order_material_id,
DROP COLUMN IF EXISTS verified_by,
DROP COLUMN IF EXISTS verified_at;

ALTER TABLE stock_issues
DROP CONSTRAINT IF EXISTS fk_stock_issues_production_order_id,
DROP CONSTRAINT IF EXISTS chk_stock_issues_production_order;

DROP INDEX IF EXISTS idx_stock_issues_production_order_id;

ALTER TABLE stock_issues
DROP COLUMN IF EXISTS production_order_id;

ALTER TABLE stock_issues
ADD COLUMN IF NOT EXISTS batch_ref VARCHAR(50);

ALTER TABLE stock_issues
ADD CONSTRAINT chk_stock_issues_batch_ref CHECK (
    issue_type <> 'PRODUCTION'
    OR COALESCE(btrim(batch_ref), '') <> ''
);

-- ---------------------------------------------------------------- lô
ALTER TABLE lots
DROP CONSTRAINT IF EXISTS fk_lots_production_order_id,
DROP CONSTRAINT IF EXISTS chk_lots_own_dates,
DROP CONSTRAINT IF EXISTS chk_lots_expiry_after_mfg;

DROP INDEX IF EXISTS idx_lots_expiry_date;

DROP INDEX IF EXISTS idx_lots_production_order_id;

ALTER TABLE lots
DROP COLUMN IF EXISTS mfg_date,
DROP COLUMN IF EXISTS expiry_date,
DROP COLUMN IF EXISTS production_order_id;

-- ---------------------------------------------------------------- giữ hàng
DROP TABLE IF EXISTS stock_reservations;

DROP FUNCTION IF EXISTS apply_stock_reservation ();

ALTER TABLE stock_balances
DROP CONSTRAINT IF EXISTS chk_stock_balances_reserved;

ALTER TABLE stock_balances
DROP COLUMN IF EXISTS reserved_qty_base;

-- ---------------------------------------------------------------- bảng sản xuất
DROP TABLE IF EXISTS production_return_lines;

DROP TABLE IF EXISTS production_returns;

DROP TABLE IF EXISTS production_receipts;

DROP TABLE IF EXISTS production_order_materials;

DROP TABLE IF EXISTS production_order_phases;

DROP TABLE IF EXISTS production_orders;

DROP TABLE IF EXISTS bom_lines;

DROP TABLE IF EXISTS bom_phases;

DROP TABLE IF EXISTS boms;

-- ---------------------------------------------------------------- hàng hoá
ALTER TABLE items
DROP CONSTRAINT IF EXISTS chk_items_untracked_no_shelf_life,
DROP CONSTRAINT IF EXISTS chk_items_shelf_life_months;

ALTER TABLE items
DROP COLUMN IF EXISTS shelf_life_months;

-- btree_gist giữ lại: extension dùng chung, gỡ có thể phá đối tượng khác.
