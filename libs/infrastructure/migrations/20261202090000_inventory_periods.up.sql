CREATE TABLE IF NOT EXISTS
    inventory_periods (
        period DATE NOT NULL,
        status VARCHAR(20) NOT NULL,
        closed_at TIMESTAMPTZ (3) NOT NULL,
        closed_by UUID NOT NULL,
        reopened_at TIMESTAMPTZ (3),
        reopened_by UUID,
        reopen_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_inventory_periods PRIMARY KEY (period),
        CONSTRAINT chk_inventory_periods_first_day CHECK (EXTRACT(DAY FROM period) = 1),
        CONSTRAINT chk_inventory_periods_status CHECK (status IN ('OPEN', 'CLOSED')),
        CONSTRAINT chk_inventory_periods_reopen CHECK (
            CASE status
                WHEN 'OPEN' THEN reopened_at IS NOT NULL
                AND reopened_by IS NOT NULL
                AND reopen_reason IS NOT NULL
                ELSE reopened_at IS NULL
                AND reopened_by IS NULL
                AND reopen_reason IS NULL
            END
        )
    );

ALTER TABLE inventory_periods
ADD CONSTRAINT fk_inventory_periods_closed_by FOREIGN KEY (closed_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_periods
ADD CONSTRAINT fk_inventory_periods_reopened_by FOREIGN KEY (reopened_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE TABLE IF NOT EXISTS
    inventory_period_events (
        id UUID NOT NULL DEFAULT uuidv7 (),
        period DATE NOT NULL,
        action VARCHAR(20) NOT NULL,
        reason VARCHAR(500),
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_inventory_period_events PRIMARY KEY (id),
        CONSTRAINT chk_inventory_period_events_action CHECK (action IN ('CLOSE', 'REOPEN')),
        CONSTRAINT chk_inventory_period_events_reason CHECK (
            action <> 'REOPEN'
            OR reason IS NOT NULL
        )
    );

CREATE INDEX IF NOT EXISTS idx_inventory_period_events_period ON inventory_period_events (period, created_at, id);

ALTER TABLE inventory_period_events
ADD CONSTRAINT fk_inventory_period_events_period FOREIGN KEY (period) REFERENCES inventory_periods (period) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_period_events
ADD CONSTRAINT fk_inventory_period_events_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION protect_inventory_period_events () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'lịch sử khoá sổ chỉ được ghi thêm'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_inventory_period_events_append_only';
END;
$$;

CREATE TRIGGER trg_inventory_period_events_append_only BEFORE
UPDATE
OR DELETE ON inventory_period_events FOR EACH ROW
EXECUTE FUNCTION protect_inventory_period_events ();

CREATE TABLE IF NOT EXISTS
    inventory_period_balances (
        period DATE NOT NULL,
        lot_id UUID NOT NULL,
        storage_bin_id UUID NOT NULL,
        item_id UUID NOT NULL,
        qty_base NUMERIC(18, 6) NOT NULL,
        value_vnd NUMERIC(20, 2) NOT NULL,
        CONSTRAINT pk_inventory_period_balances PRIMARY KEY (period, lot_id, storage_bin_id)
    );

CREATE INDEX IF NOT EXISTS idx_inventory_period_balances_item_id ON inventory_period_balances (period, item_id);

CREATE INDEX IF NOT EXISTS idx_inventory_period_balances_lot_id ON inventory_period_balances (lot_id);

CREATE INDEX IF NOT EXISTS idx_inventory_period_balances_storage_bin_id ON inventory_period_balances (storage_bin_id);

ALTER TABLE inventory_period_balances
ADD CONSTRAINT fk_inventory_period_balances_period FOREIGN KEY (period) REFERENCES inventory_periods (period) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_period_balances
ADD CONSTRAINT fk_inventory_period_balances_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_period_balances
ADD CONSTRAINT fk_inventory_period_balances_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'inventory_period_events',
        'lịch sử khoá sổ append-only: bản thân đã là nhật ký (người, thời điểm, lý do)'
    ),
    (
        'inventory_period_balances',
        'tồn cuối kỳ dẫn xuất từ sổ kho, chỉ thao tác khoá / mở lại kỳ ghi'
    )
ON CONFLICT (table_name) DO NOTHING;

CREATE INDEX IF NOT EXISTS idx_inventory_movements_movement_at ON inventory_movements (movement_at);

CREATE
OR REPLACE FUNCTION inventory_period_lock_key () RETURNS BIGINT LANGUAGE sql IMMUTABLE AS $$
    SELECT hashtextextended('erp:inventory_period_close', 0)
$$;

CREATE
OR REPLACE FUNCTION assert_inventory_period_open (p_at TIMESTAMPTZ, p_constraint TEXT) RETURNS VOID LANGUAGE plpgsql AS $$
DECLARE
    v_closed DATE;
BEGIN
    PERFORM pg_advisory_xact_lock_shared(inventory_period_lock_key());
    SELECT max(period) INTO v_closed FROM inventory_periods WHERE status = 'CLOSED';
    IF v_closed IS NOT NULL
        AND (p_at AT TIME ZONE 'Asia/Ho_Chi_Minh') < (v_closed + INTERVAL '1 month') THEN
        RAISE EXCEPTION 'kỳ kho tới tháng % đã khoá sổ, không ghi được ngày %',
            to_char(v_closed, 'MM/YYYY'), p_at
            USING ERRCODE = 'check_violation', CONSTRAINT = p_constraint;
    END IF;
END;
$$;

CREATE
OR REPLACE FUNCTION check_inventory_movement_period () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    PERFORM assert_inventory_period_open(NEW.movement_at, 'chk_inventory_movements_period_closed');
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_inventory_movements_period BEFORE INSERT ON inventory_movements FOR EACH ROW
EXECUTE FUNCTION check_inventory_movement_period ();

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
        'INVENTORY_PERIOD_REOPENED'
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
            'INVENTORY_PERIOD'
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
        'INVENTORY_PERIOD_REOPENED'
    )
);

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
