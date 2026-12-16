ALTER TABLE inventory_movements
ADD COLUMN IF NOT EXISTS corrects_movement_id UUID;

ALTER TABLE inventory_movements
ADD CONSTRAINT uq_inventory_movements_corrects UNIQUE (corrects_movement_id);

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_corrects_movement_id FOREIGN KEY (corrects_movement_id) REFERENCES inventory_movements (id) ON DELETE RESTRICT ON UPDATE CASCADE;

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

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
