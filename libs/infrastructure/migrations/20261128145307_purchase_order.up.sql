CREATE TABLE IF NOT EXISTS
    document_number_counters (
        doc_type VARCHAR(10) NOT NULL,
        period VARCHAR(6) NOT NULL,
        last_seq INT NOT NULL DEFAULT 0,
        CONSTRAINT pk_document_number_counters PRIMARY KEY (doc_type, period),
        CONSTRAINT chk_document_number_counters_doc_type CHECK (doc_type ~ '^[A-Z]{2,10}$'),
        CONSTRAINT chk_document_number_counters_period CHECK (period ~ '^[0-9]{4}$'),
        CONSTRAINT chk_document_number_counters_last_seq CHECK (last_seq >= 0)
    );

INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'document_number_counters',
        'bộ đếm số chứng từ, tăng mỗi lần tạo chứng từ'
    )
ON CONFLICT (table_name) DO NOTHING;

CREATE TABLE IF NOT EXISTS
    purchase_orders (
        id UUID NOT NULL DEFAULT uuidv7 (),
        po_number VARCHAR(50) NOT NULL,
        vendor_id UUID NOT NULL,
        status VARCHAR(30) NOT NULL DEFAULT 'DRAFT',
        order_date DATE NOT NULL,
        expected_delivery_date DATE,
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
        created_by UUID NOT NULL,
        confirmed_by UUID,
        confirmed_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_purchase_orders PRIMARY KEY (id),
        CONSTRAINT uq_purchase_orders_po_number UNIQUE (po_number),
        CONSTRAINT chk_purchase_orders_status CHECK (
            status IN (
                'DRAFT',
                'CONFIRMED',
                'PARTIALLY_RECEIVED',
                'RECEIVED',
                'CANCELLED'
            )
        ),
        CONSTRAINT chk_purchase_orders_currency CHECK (currency IN ('VND', 'USD')),
        CONSTRAINT chk_purchase_orders_exchange_rate CHECK (exchange_rate > 0),
        CONSTRAINT chk_purchase_orders_vnd_rate CHECK (
            currency <> 'VND'
            OR exchange_rate = 1
        ),
        CONSTRAINT chk_purchase_orders_amounts CHECK (
            subtotal >= 0
            AND shipping_fee >= 0
            AND tax_amount >= 0
            AND discount_amount >= 0
        ),
        CONSTRAINT chk_purchase_orders_expected_delivery_date CHECK (
            expected_delivery_date IS NULL
            OR expected_delivery_date >= order_date
        ),
        CONSTRAINT chk_purchase_orders_confirmed CHECK (
            (confirmed_by IS NULL) = (confirmed_at IS NULL)
            AND CASE status
                WHEN 'DRAFT' THEN confirmed_at IS NULL
                WHEN 'CANCELLED' THEN TRUE
                ELSE confirmed_at IS NOT NULL
            END
        ),
        CONSTRAINT chk_purchase_orders_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_purchase_orders_vendor_id ON purchase_orders (vendor_id);

CREATE INDEX IF NOT EXISTS idx_purchase_orders_status ON purchase_orders (status);

CREATE INDEX IF NOT EXISTS idx_purchase_orders_order_date ON purchase_orders (order_date DESC);

CREATE TABLE IF NOT EXISTS
    purchase_order_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        po_id UUID NOT NULL,
        line_no INT NOT NULL,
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
        unit_price_base NUMERIC(23, 6) GENERATED ALWAYS AS (unit_price / conversion_factor) STORED,
        line_vat_amount NUMERIC(15, 2) GENERATED ALWAYS AS (ordered_qty * unit_price * vat_rate_pct / 100) STORED,
        line_amount_with_vat NUMERIC(15, 2) GENERATED ALWAYS AS (
            round(ordered_qty * unit_price, 2) + round(ordered_qty * unit_price * vat_rate_pct / 100, 2)
        ) STORED,
        received_qty NUMERIC(18, 6) NOT NULL DEFAULT 0,
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_purchase_order_lines PRIMARY KEY (id),
        CONSTRAINT uq_purchase_order_lines_po_id_line_no UNIQUE (po_id, line_no),
        CONSTRAINT chk_purchase_order_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_purchase_order_lines_ordered_qty CHECK (ordered_qty > 0),
        CONSTRAINT chk_purchase_order_lines_conversion_factor CHECK (conversion_factor > 0),
        CONSTRAINT chk_purchase_order_lines_unit_price CHECK (unit_price >= 0),
        CONSTRAINT chk_purchase_order_lines_vat_rate_pct CHECK (
            vat_rate_pct >= 0
            AND vat_rate_pct <= 100
        ),
        CONSTRAINT chk_purchase_order_lines_received_qty CHECK (received_qty >= 0)
    );

CREATE INDEX IF NOT EXISTS idx_purchase_order_lines_item_id ON purchase_order_lines (item_id);

ALTER TABLE purchase_orders
ADD CONSTRAINT fk_purchase_orders_vendor_id FOREIGN KEY (vendor_id) REFERENCES vendors (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE purchase_orders
ADD CONSTRAINT fk_purchase_orders_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE purchase_orders
ADD CONSTRAINT fk_purchase_orders_confirmed_by FOREIGN KEY (confirmed_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE purchase_orders
ADD CONSTRAINT fk_purchase_orders_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE purchase_order_lines
ADD CONSTRAINT fk_purchase_order_lines_po_id FOREIGN KEY (po_id) REFERENCES purchase_orders (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE purchase_order_lines
ADD CONSTRAINT fk_purchase_order_lines_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE purchase_order_lines
ADD CONSTRAINT fk_purchase_order_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION sync_purchase_order_totals () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_po_id UUID := CASE WHEN TG_OP = 'DELETE' THEN OLD.po_id ELSE NEW.po_id END;
BEGIN
    UPDATE purchase_orders p
    SET subtotal   = t.subtotal,
        tax_amount = t.tax_amount
    FROM (SELECT COALESCE(SUM(l.line_amount), 0)     AS subtotal,
                 COALESCE(SUM(l.line_vat_amount), 0) AS tax_amount
          FROM purchase_order_lines l
          WHERE l.po_id = v_po_id) t
    WHERE p.id = v_po_id
      AND (p.subtotal, p.tax_amount) IS DISTINCT FROM (t.subtotal, t.tax_amount);
    RETURN NULL;
END;
$$;

CREATE TRIGGER trg_purchase_order_lines_sync_totals
AFTER INSERT
OR DELETE
OR
UPDATE OF ordered_qty,
unit_price,
vat_rate_pct ON purchase_order_lines FOR EACH ROW
EXECUTE FUNCTION sync_purchase_order_totals ();

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
