DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM inventory_movements WHERE customer_return_line_id IS NOT NULL) THEN
        RAISE EXCEPTION 'đã có bút toán khách trả hàng: không gỡ được migration';
    END IF;
    IF EXISTS (SELECT 1 FROM stock_issues WHERE customer_id IS NOT NULL AND status <> 'DRAFT') THEN
        RAISE EXCEPTION 'đã có phiếu xuất bán gắn khách hàng: không gỡ được migration';
    END IF;
    IF EXISTS (SELECT 1 FROM sales_orders WHERE status <> 'DRAFT') THEN
        RAISE EXCEPTION 'đã có đơn bán hàng được xác nhận: không gỡ được migration';
    END IF;
END;
$$;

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

    IF NEW.corrects_movement_id IS NOT NULL THEN
        SELECT * INTO v_orig FROM inventory_movements WHERE id = NEW.corrects_movement_id;
        IF NOT FOUND
            OR v_orig.reverses_movement_id IS NULL
            OR v_orig.lot_id <> NEW.lot_id
            OR v_orig.storage_bin_id <> NEW.storage_bin_id
            OR v_orig.opening_line_id IS DISTINCT FROM NEW.opening_line_id
            OR v_orig.gr_line_id IS DISTINCT FROM NEW.gr_line_id
            OR v_orig.transfer_line_id IS DISTINCT FROM NEW.transfer_line_id
            OR v_orig.issue_line_id IS DISTINCT FROM NEW.issue_line_id
            OR v_orig.count_line_id IS DISTINCT FROM NEW.count_line_id
            OR v_orig.adjustment_line_id IS DISTINCT FROM NEW.adjustment_line_id
            OR v_orig.production_receipt_id IS DISTINCT FROM NEW.production_receipt_id
            OR v_orig.production_return_line_id IS DISTINCT FROM NEW.production_return_line_id THEN
            RAISE EXCEPTION 'bút toán bù giá vốn không khớp bút toán đảo %', NEW.corrects_movement_id
                USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_inventory_movements_correction';
        END IF;
        NEW.value_vnd := round(v_orig.qty_base * (NEW.unit_cost_vnd - v_orig.unit_cost_vnd), 2);
    ELSIF NEW.movement_type <> 'COST_ADJUSTMENT' THEN
        NEW.value_vnd := round(NEW.qty_base * NEW.unit_cost_vnd, 2);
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
            OR v_orig.production_return_line_id IS DISTINCT FROM NEW.production_return_line_id
            OR v_orig.cost_adjustment_id IS DISTINCT FROM NEW.cost_adjustment_id THEN
            RAISE EXCEPTION 'bút toán đảo không khớp dòng gốc %', NEW.reverses_movement_id
                USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_inventory_movements_reversal';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;

ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS chk_inventory_movements_source;

ALTER TABLE inventory_movements
ADD CONSTRAINT chk_inventory_movements_source CHECK (
    num_nonnulls (
        opening_line_id,
        gr_line_id,
        transfer_line_id,
        issue_line_id,
        count_line_id,
        adjustment_line_id,
        production_receipt_id,
        production_return_line_id,
        cost_adjustment_id
    ) = 1
    AND (
        cost_adjustment_id IS NOT NULL
        OR corrects_movement_id IS NOT NULL
    ) = (movement_type = 'COST_ADJUSTMENT')
    AND num_nonnulls (cost_adjustment_id, corrects_movement_id) <= 1
);

ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS chk_inventory_movements_direction;

ALTER TABLE inventory_movements
ADD CONSTRAINT chk_inventory_movements_direction CHECK (
    CASE
        WHEN movement_type IN (
            'OPENING',
            'RECEIPT',
            'TRANSFER_IN',
            'PRODUCTION_IN',
            'PRODUCTION_RETURN'
        ) THEN (qty_base > 0) = (reverses_movement_id IS NULL)
        WHEN movement_type IN ('TRANSFER_OUT', 'ISSUE', 'RETURN_OUT', 'SCRAP') THEN (qty_base < 0) = (reverses_movement_id IS NULL)
        ELSE TRUE
    END
);

ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS chk_inventory_movements_type;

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
        'PRODUCTION_RETURN',
        'COST_ADJUSTMENT'
    )
);

DROP INDEX IF EXISTS idx_inventory_movements_customer_return_line_id;

ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS fk_inventory_movements_customer_return_line_id,
DROP COLUMN IF EXISTS customer_return_line_id;

DROP INDEX IF EXISTS uidx_stock_reservations_customer_return_line;

ALTER TABLE stock_reservations
DROP CONSTRAINT IF EXISTS fk_stock_reservations_customer_return_line_id,
DROP CONSTRAINT IF EXISTS chk_stock_reservations_source,
DROP COLUMN IF EXISTS customer_return_line_id,
ALTER COLUMN production_order_id
SET NOT NULL;

DROP TABLE IF EXISTS customer_return_lines;

DROP TABLE IF EXISTS customer_returns;

DROP FUNCTION IF EXISTS touch_customer_return_from_lines ();

DROP INDEX IF EXISTS idx_stock_issue_lines_sales_order_line_id;

ALTER TABLE stock_issue_lines
DROP CONSTRAINT IF EXISTS fk_stock_issue_lines_sales_order_line,
DROP COLUMN IF EXISTS sales_order_line_id;

DROP INDEX IF EXISTS idx_stock_issues_sales_order_id;

DROP INDEX IF EXISTS idx_stock_issues_customer_id;

ALTER TABLE stock_issues
DROP CONSTRAINT IF EXISTS fk_stock_issues_sales_order,
DROP CONSTRAINT IF EXISTS fk_stock_issues_customer_id,
DROP CONSTRAINT IF EXISTS chk_stock_issues_sales_order_customer,
DROP CONSTRAINT IF EXISTS chk_stock_issues_sale_fields,
DROP COLUMN IF EXISTS ship_address,
DROP COLUMN IF EXISTS sales_order_id,
DROP COLUMN IF EXISTS customer_id;

DROP TABLE IF EXISTS sales_order_lines;

DROP TABLE IF EXISTS sales_orders;

DROP FUNCTION IF EXISTS sync_sales_order_from_lines ();

DROP TABLE IF EXISTS customer_addresses;

DROP TABLE IF EXISTS customers;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
