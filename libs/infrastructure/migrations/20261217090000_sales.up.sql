CREATE TABLE IF NOT EXISTS
    customers (
        id UUID NOT NULL DEFAULT uuidv7 (),
        code VARCHAR(50) NOT NULL,
        name VARCHAR(255) NOT NULL,
        alias VARCHAR(255),
        tax_code VARCHAR(50),
        address VARCHAR(500),
        phone VARCHAR(50),
        email VARCHAR(255),
        contact_name VARCHAR(255),
        payment_term_days INTEGER,
        notes TEXT,
        is_active BOOLEAN NOT NULL DEFAULT TRUE,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_customers PRIMARY KEY (id),
        CONSTRAINT uq_customers_code UNIQUE (code),
        CONSTRAINT chk_customers_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._-]*$'),
        CONSTRAINT chk_customers_payment_term_days CHECK (payment_term_days BETWEEN 0 AND 365)
    );

CREATE TABLE IF NOT EXISTS
    customer_addresses (
        id UUID NOT NULL DEFAULT uuidv7 (),
        customer_id UUID NOT NULL,
        label VARCHAR(100) NOT NULL,
        address VARCHAR(500) NOT NULL,
        contact_name VARCHAR(255),
        phone VARCHAR(50),
        is_default BOOLEAN NOT NULL DEFAULT FALSE,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_customer_addresses PRIMARY KEY (id)
    );

CREATE INDEX IF NOT EXISTS idx_customer_addresses_customer_id ON customer_addresses (customer_id);

CREATE UNIQUE INDEX IF NOT EXISTS uidx_customer_addresses_default ON customer_addresses (customer_id)
WHERE
    is_default;

ALTER TABLE customer_addresses
ADD CONSTRAINT fk_customer_addresses_customer_id FOREIGN KEY (customer_id) REFERENCES customers (id) ON DELETE CASCADE ON UPDATE CASCADE;

CREATE TABLE IF NOT EXISTS
    sales_orders (
        id UUID NOT NULL DEFAULT uuidv7 (),
        so_number VARCHAR(50) NOT NULL,
        customer_id UUID NOT NULL,
        customer_po_no VARCHAR(100),
        status VARCHAR(30) NOT NULL DEFAULT 'DRAFT',
        order_date DATE NOT NULL,
        expected_delivery_date DATE,
        ship_address VARCHAR(500),
        ship_contact VARCHAR(255),
        ship_phone VARCHAR(50),
        currency VARCHAR(3) NOT NULL DEFAULT 'VND',
        exchange_rate NUMERIC(15, 6) NOT NULL DEFAULT 1,
        subtotal NUMERIC(15, 2) NOT NULL DEFAULT 0,
        shipping_fee NUMERIC(15, 2) NOT NULL DEFAULT 0,
        tax_amount NUMERIC(15, 2) NOT NULL DEFAULT 0,
        discount_amount NUMERIC(15, 2) NOT NULL DEFAULT 0,
        total_amount NUMERIC(15, 2) GENERATED ALWAYS AS (
            subtotal + shipping_fee + tax_amount - discount_amount
        ) STORED,
        total_amount_vnd NUMERIC(15, 2) GENERATED ALWAYS AS (
            (
                subtotal + shipping_fee + tax_amount - discount_amount
            ) * exchange_rate
        ) STORED,
        notes TEXT,
        revision INTEGER NOT NULL DEFAULT 1,
        created_by UUID NOT NULL,
        confirmed_by UUID,
        confirmed_at TIMESTAMPTZ (3),
        closed_by UUID,
        closed_at TIMESTAMPTZ (3),
        close_reason VARCHAR(500),
        cancelled_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_sales_orders PRIMARY KEY (id),
        CONSTRAINT uq_sales_orders_so_number UNIQUE (so_number),
        CONSTRAINT uq_sales_orders_id_customer_id UNIQUE (id, customer_id),
        CONSTRAINT chk_sales_orders_status CHECK (
            status IN (
                'DRAFT',
                'CONFIRMED',
                'PARTIALLY_DELIVERED',
                'DELIVERED',
                'CLOSED',
                'CANCELLED'
            )
        ),
        CONSTRAINT chk_sales_orders_currency CHECK (currency IN ('VND', 'USD')),
        CONSTRAINT chk_sales_orders_exchange_rate CHECK (exchange_rate > 0),
        CONSTRAINT chk_sales_orders_vnd_rate CHECK (
            currency <> 'VND'
            OR exchange_rate = 1
        ),
        CONSTRAINT chk_sales_orders_amounts CHECK (
            subtotal >= 0
            AND shipping_fee >= 0
            AND tax_amount >= 0
            AND discount_amount >= 0
        ),
        CONSTRAINT chk_sales_orders_expected_delivery_date CHECK (
            expected_delivery_date IS NULL
            OR expected_delivery_date >= order_date
        ),
        CONSTRAINT chk_sales_orders_confirmed CHECK (
            (confirmed_by IS NULL) = (confirmed_at IS NULL)
            AND CASE status
                WHEN 'DRAFT' THEN confirmed_at IS NULL
                WHEN 'CANCELLED' THEN TRUE
                ELSE confirmed_at IS NOT NULL
            END
        ),
        CONSTRAINT chk_sales_orders_closed CHECK (
            (closed_by IS NULL) = (closed_at IS NULL)
            AND (closed_at IS NULL) = (close_reason IS NULL)
            AND (status = 'CLOSED') = (closed_at IS NOT NULL)
        ),
        CONSTRAINT chk_sales_orders_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_sales_orders_customer_id ON sales_orders (customer_id);

CREATE INDEX IF NOT EXISTS idx_sales_orders_status ON sales_orders (status);

CREATE INDEX IF NOT EXISTS idx_sales_orders_order_date ON sales_orders (order_date DESC);

CREATE TABLE IF NOT EXISTS
    sales_order_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        so_id UUID NOT NULL,
        line_no INTEGER NOT NULL,
        item_id UUID NOT NULL,
        uom_id UUID NOT NULL,
        uom_code VARCHAR(20) NOT NULL,
        uom_name VARCHAR(100) NOT NULL,
        conversion_factor NUMERIC(18, 6) NOT NULL,
        ordered_qty NUMERIC(15, 3) NOT NULL,
        ordered_qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (ordered_qty * conversion_factor) STORED,
        unit_price NUMERIC(15, 4) NOT NULL,
        vat_rate_pct NUMERIC(5, 2) NOT NULL DEFAULT 0,
        line_amount NUMERIC(15, 2) GENERATED ALWAYS AS (ordered_qty * unit_price) STORED,
        line_vat_amount NUMERIC(15, 2) GENERATED ALWAYS AS (ordered_qty * unit_price * vat_rate_pct / 100) STORED,
        line_amount_with_vat NUMERIC(15, 2) GENERATED ALWAYS AS (
            round(ordered_qty * unit_price, 2) + round(ordered_qty * unit_price * vat_rate_pct / 100, 2)
        ) STORED,
        delivered_qty_base NUMERIC(18, 6) NOT NULL DEFAULT 0,
        returned_qty_base NUMERIC(18, 6) NOT NULL DEFAULT 0,
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_sales_order_lines PRIMARY KEY (id),
        CONSTRAINT uq_sales_order_lines_so_id_line_no UNIQUE (so_id, line_no),
        CONSTRAINT uq_sales_order_lines_id_item_id UNIQUE (id, item_id),
        CONSTRAINT chk_sales_order_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_sales_order_lines_ordered_qty CHECK (ordered_qty > 0),
        CONSTRAINT chk_sales_order_lines_conversion_factor CHECK (conversion_factor > 0),
        CONSTRAINT chk_sales_order_lines_unit_price CHECK (unit_price >= 0),
        CONSTRAINT chk_sales_order_lines_vat_rate_pct CHECK (
            vat_rate_pct >= 0
            AND vat_rate_pct <= 100
        ),
        CONSTRAINT chk_sales_order_lines_delivered CHECK (
            delivered_qty_base >= 0
            AND delivered_qty_base <= ordered_qty_base
        ),
        CONSTRAINT chk_sales_order_lines_returned CHECK (
            returned_qty_base >= 0
            AND returned_qty_base <= delivered_qty_base
        )
    );

CREATE INDEX IF NOT EXISTS idx_sales_order_lines_item_id ON sales_order_lines (item_id);

ALTER TABLE sales_orders
ADD CONSTRAINT fk_sales_orders_customer_id FOREIGN KEY (customer_id) REFERENCES customers (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_sales_orders_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_sales_orders_confirmed_by FOREIGN KEY (confirmed_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_sales_orders_closed_by FOREIGN KEY (closed_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_sales_orders_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE sales_order_lines
ADD CONSTRAINT fk_sales_order_lines_so_id FOREIGN KEY (so_id) REFERENCES sales_orders (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_sales_order_lines_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_sales_order_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE TRIGGER trg_sales_orders_bump_revision BEFORE
UPDATE ON sales_orders FOR EACH ROW
EXECUTE FUNCTION bump_revision ();

CREATE
OR REPLACE FUNCTION sync_sales_order_from_lines () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    UPDATE sales_orders o
    SET subtotal   = COALESCE((SELECT SUM(l.line_amount) FROM sales_order_lines l WHERE l.so_id = o.id), 0),
        tax_amount = COALESCE((SELECT SUM(l.line_vat_amount) FROM sales_order_lines l WHERE l.so_id = o.id), 0)
    WHERE o.id IN (SELECT c.so_id FROM changed c);
    RETURN NULL;
END;
$$;

CREATE TRIGGER trg_sales_order_lines_insert_sync_parent
AFTER INSERT ON sales_order_lines REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
EXECUTE FUNCTION sync_sales_order_from_lines ();

CREATE TRIGGER trg_sales_order_lines_update_sync_parent
AFTER UPDATE ON sales_order_lines REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
EXECUTE FUNCTION sync_sales_order_from_lines ();

CREATE TRIGGER trg_sales_order_lines_delete_sync_parent
AFTER DELETE ON sales_order_lines REFERENCING OLD TABLE AS changed FOR EACH STATEMENT
EXECUTE FUNCTION sync_sales_order_from_lines ();

ALTER TABLE stock_issues
ADD COLUMN IF NOT EXISTS customer_id UUID,
ADD COLUMN IF NOT EXISTS sales_order_id UUID,
ADD COLUMN IF NOT EXISTS ship_address VARCHAR(500);

ALTER TABLE stock_issues
ADD CONSTRAINT chk_stock_issues_sale_fields CHECK (
    issue_type = 'SALE'
    OR num_nonnulls (customer_id, sales_order_id, ship_address) = 0
),
ADD CONSTRAINT chk_stock_issues_sales_order_customer CHECK (
    sales_order_id IS NULL
    OR customer_id IS NOT NULL
),
ADD CONSTRAINT fk_stock_issues_customer_id FOREIGN KEY (customer_id) REFERENCES customers (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_stock_issues_sales_order FOREIGN KEY (sales_order_id, customer_id) REFERENCES sales_orders (id, customer_id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE INDEX IF NOT EXISTS idx_stock_issues_customer_id ON stock_issues (customer_id)
WHERE
    customer_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_stock_issues_sales_order_id ON stock_issues (sales_order_id)
WHERE
    sales_order_id IS NOT NULL;

ALTER TABLE stock_issue_lines
ADD COLUMN IF NOT EXISTS sales_order_line_id UUID;

ALTER TABLE stock_issue_lines
ADD CONSTRAINT fk_stock_issue_lines_sales_order_line FOREIGN KEY (sales_order_line_id, item_id) REFERENCES sales_order_lines (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE INDEX IF NOT EXISTS idx_stock_issue_lines_sales_order_line_id ON stock_issue_lines (sales_order_line_id)
WHERE
    sales_order_line_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS
    customer_returns (
        id UUID NOT NULL DEFAULT uuidv7 (),
        return_number VARCHAR(20) NOT NULL,
        customer_id UUID NOT NULL,
        issue_id UUID NOT NULL,
        sales_order_id UUID,
        returned_at TIMESTAMPTZ (3) NOT NULL,
        reason VARCHAR(500) NOT NULL,
        notes TEXT,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        revision INTEGER NOT NULL DEFAULT 1,
        created_by UUID NOT NULL,
        posted_by UUID,
        posted_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_customer_returns PRIMARY KEY (id),
        CONSTRAINT uq_customer_returns_return_number UNIQUE (return_number),
        CONSTRAINT chk_customer_returns_reason CHECK (btrim(reason) <> ''),
        CONSTRAINT chk_customer_returns_status CHECK (status IN ('DRAFT', 'POSTED', 'CANCELLED')),
        CONSTRAINT chk_customer_returns_posted CHECK (
            (posted_by IS NULL) = (posted_at IS NULL)
            AND (status = 'DRAFT') = (posted_at IS NULL)
        ),
        CONSTRAINT chk_customer_returns_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_customer_returns_status ON customer_returns (status);

CREATE INDEX IF NOT EXISTS idx_customer_returns_returned_at ON customer_returns (returned_at DESC);

CREATE INDEX IF NOT EXISTS idx_customer_returns_customer_id ON customer_returns (customer_id);

CREATE INDEX IF NOT EXISTS idx_customer_returns_issue_id ON customer_returns (issue_id);

CREATE INDEX IF NOT EXISTS idx_customer_returns_sales_order_id ON customer_returns (sales_order_id)
WHERE
    sales_order_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS
    customer_return_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        return_id UUID NOT NULL,
        line_no INTEGER NOT NULL,
        issue_line_id UUID NOT NULL,
        item_id UUID NOT NULL,
        lot_id UUID NOT NULL,
        storage_bin_id UUID NOT NULL,
        uom_id UUID NOT NULL,
        uom_code VARCHAR(20) NOT NULL,
        uom_name VARCHAR(100) NOT NULL,
        conversion_factor NUMERIC(18, 6) NOT NULL,
        qty NUMERIC(15, 3) NOT NULL,
        qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (qty * conversion_factor) STORED,
        notes TEXT,
        decision VARCHAR(20),
        decided_by UUID,
        decided_at TIMESTAMPTZ (3),
        decision_notes VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_customer_return_lines PRIMARY KEY (id),
        CONSTRAINT uq_customer_return_lines_return_id_line_no UNIQUE (return_id, line_no),
        CONSTRAINT chk_customer_return_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_customer_return_lines_qty CHECK (qty > 0),
        CONSTRAINT chk_customer_return_lines_conversion_factor CHECK (conversion_factor > 0),
        CONSTRAINT chk_customer_return_lines_decision CHECK (decision IN ('PENDING', 'ACCEPTED', 'REJECTED')),
        CONSTRAINT chk_customer_return_lines_decided CHECK (
            (decided_by IS NULL) = (decided_at IS NULL)
            AND (decided_at IS NOT NULL) = (COALESCE(decision, 'PENDING') <> 'PENDING')
            AND (
                decided_at IS NOT NULL
                OR decision_notes IS NULL
            )
            AND (
                decision IS DISTINCT FROM 'REJECTED'
                OR COALESCE(btrim(decision_notes), '') <> ''
            )
        )
    );

CREATE INDEX IF NOT EXISTS idx_customer_return_lines_issue_line_id ON customer_return_lines (issue_line_id);

CREATE INDEX IF NOT EXISTS idx_customer_return_lines_lot_id ON customer_return_lines (lot_id);

CREATE INDEX IF NOT EXISTS idx_customer_return_lines_pending ON customer_return_lines (return_id)
WHERE
    decision = 'PENDING';

ALTER TABLE customer_returns
ADD CONSTRAINT fk_customer_returns_customer_id FOREIGN KEY (customer_id) REFERENCES customers (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_returns_issue_id FOREIGN KEY (issue_id) REFERENCES stock_issues (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_returns_sales_order_id FOREIGN KEY (sales_order_id) REFERENCES sales_orders (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_returns_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_returns_posted_by FOREIGN KEY (posted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_returns_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE customer_return_lines
ADD CONSTRAINT fk_customer_return_lines_return_id FOREIGN KEY (return_id) REFERENCES customer_returns (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_return_lines_issue_line_id FOREIGN KEY (issue_line_id) REFERENCES stock_issue_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_return_lines_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_return_lines_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_return_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_return_lines_decided_by FOREIGN KEY (decided_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE TRIGGER trg_customer_returns_bump_revision BEFORE
UPDATE ON customer_returns FOR EACH ROW
EXECUTE FUNCTION bump_revision ();

CREATE
OR REPLACE FUNCTION touch_customer_return_from_lines () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    UPDATE customer_returns r
    SET updated_at = now()
    WHERE r.id IN (SELECT c.return_id FROM changed c);
    RETURN NULL;
END;
$$;

CREATE TRIGGER trg_customer_return_lines_insert_sync_parent
AFTER INSERT ON customer_return_lines REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
EXECUTE FUNCTION touch_customer_return_from_lines ();

CREATE TRIGGER trg_customer_return_lines_update_sync_parent
AFTER UPDATE ON customer_return_lines REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
EXECUTE FUNCTION touch_customer_return_from_lines ();

CREATE TRIGGER trg_customer_return_lines_delete_sync_parent
AFTER DELETE ON customer_return_lines REFERENCING OLD TABLE AS changed FOR EACH STATEMENT
EXECUTE FUNCTION touch_customer_return_from_lines ();

ALTER TABLE stock_reservations
ALTER COLUMN production_order_id
DROP NOT NULL,
ADD COLUMN IF NOT EXISTS customer_return_line_id UUID;

ALTER TABLE stock_reservations
ADD CONSTRAINT chk_stock_reservations_source CHECK (
    num_nonnulls (production_order_id, customer_return_line_id) = 1
),
ADD CONSTRAINT fk_stock_reservations_customer_return_line_id FOREIGN KEY (customer_return_line_id) REFERENCES customer_return_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE UNIQUE INDEX IF NOT EXISTS uidx_stock_reservations_customer_return_line ON stock_reservations (customer_return_line_id)
WHERE
    customer_return_line_id IS NOT NULL;

ALTER TABLE inventory_movements
ADD COLUMN IF NOT EXISTS customer_return_line_id UUID;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_customer_return_line_id FOREIGN KEY (customer_return_line_id) REFERENCES customer_return_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE INDEX IF NOT EXISTS idx_inventory_movements_customer_return_line_id ON inventory_movements (customer_return_line_id)
WHERE
    customer_return_line_id IS NOT NULL;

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
        'CUSTOMER_RETURN',
        'COST_ADJUSTMENT'
    )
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
            'PRODUCTION_RETURN',
            'CUSTOMER_RETURN'
        ) THEN (qty_base > 0) = (reverses_movement_id IS NULL)
        WHEN movement_type IN ('TRANSFER_OUT', 'ISSUE', 'RETURN_OUT', 'SCRAP') THEN (qty_base < 0) = (reverses_movement_id IS NULL)
        ELSE TRUE
    END
);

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
        customer_return_line_id,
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
            OR v_orig.production_return_line_id IS DISTINCT FROM NEW.production_return_line_id
            OR v_orig.customer_return_line_id IS DISTINCT FROM NEW.customer_return_line_id THEN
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
            OR v_orig.customer_return_line_id IS DISTINCT FROM NEW.customer_return_line_id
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
