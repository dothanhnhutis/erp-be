CREATE TABLE IF NOT EXISTS
    customer_invoices (
        id UUID NOT NULL DEFAULT uuidv7 (),
        invoice_number VARCHAR(20) NOT NULL,
        kind VARCHAR(20) NOT NULL,
        customer_id UUID NOT NULL,
        original_invoice_id UUID,
        series VARCHAR(20),
        number VARCHAR(50),
        invoice_date DATE NOT NULL,
        due_date DATE,
        currency VARCHAR(3) NOT NULL DEFAULT 'VND',
        exchange_rate NUMERIC(15, 6) NOT NULL DEFAULT 1,
        subtotal NUMERIC(15, 2) NOT NULL DEFAULT 0,
        tax_amount NUMERIC(15, 2) NOT NULL DEFAULT 0,
        total_amount NUMERIC(15, 2) GENERATED ALWAYS AS (subtotal + tax_amount) STORED,
        total_amount_vnd NUMERIC(20, 2) GENERATED ALWAYS AS ((subtotal + tax_amount) * exchange_rate) STORED,
        applied_amount NUMERIC(15, 2) NOT NULL DEFAULT 0,
        notes TEXT,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        revision INTEGER NOT NULL DEFAULT 1,
        created_by UUID NOT NULL,
        posted_at TIMESTAMPTZ (3),
        posted_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_customer_invoices PRIMARY KEY (id),
        CONSTRAINT uq_customer_invoices_invoice_number UNIQUE (invoice_number),
        CONSTRAINT uq_customer_invoices_id_customer_id UNIQUE (id, customer_id),
        CONSTRAINT chk_customer_invoices_kind CHECK (kind IN ('INVOICE', 'CREDIT_NOTE', 'OPENING')),
        CONSTRAINT chk_customer_invoices_original CHECK (
            (kind = 'CREDIT_NOTE') = (original_invoice_id IS NOT NULL)
            AND (
                original_invoice_id IS NULL
                OR original_invoice_id <> id
            )
        ),
        CONSTRAINT chk_customer_invoices_number CHECK (
            (
                number IS NULL
                OR btrim(number) <> ''
            )
            AND (
                series IS NULL
                OR btrim(series) <> ''
            )
            AND (
                series IS NULL
                OR number IS NOT NULL
            )
        ),
        CONSTRAINT chk_customer_invoices_number_posted CHECK (
            kind = 'OPENING'
            OR status = 'DRAFT'
            OR number IS NOT NULL
        ),
        CONSTRAINT chk_customer_invoices_status CHECK (status IN ('DRAFT', 'POSTED', 'CANCELLED')),
        CONSTRAINT chk_customer_invoices_currency CHECK (currency IN ('VND', 'USD')),
        CONSTRAINT chk_customer_invoices_exchange_rate CHECK (exchange_rate > 0),
        CONSTRAINT chk_customer_invoices_vnd_rate CHECK (
            currency <> 'VND'
            OR exchange_rate = 1
        ),
        CONSTRAINT chk_customer_invoices_amounts CHECK (
            subtotal >= 0
            AND tax_amount >= 0
        ),
        CONSTRAINT chk_customer_invoices_applied_amount CHECK (
            applied_amount >= 0
            AND applied_amount <= subtotal + tax_amount
            AND (
                kind = 'CREDIT_NOTE'
                OR applied_amount = 0
            )
        ),
        CONSTRAINT chk_customer_invoices_due_date CHECK (
            due_date IS NULL
            OR due_date >= invoice_date
        ),
        CONSTRAINT chk_customer_invoices_posted CHECK (
            (posted_by IS NULL) = (posted_at IS NULL)
            AND (status IN ('POSTED', 'CANCELLED')) = (posted_at IS NOT NULL)
        ),
        CONSTRAINT chk_customer_invoices_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_customer_invoices_customer_id ON customer_invoices (customer_id);

CREATE INDEX IF NOT EXISTS idx_customer_invoices_status ON customer_invoices (status);

CREATE INDEX IF NOT EXISTS idx_customer_invoices_invoice_date ON customer_invoices (invoice_date DESC);

CREATE INDEX IF NOT EXISTS idx_customer_invoices_original_invoice_id ON customer_invoices (original_invoice_id)
WHERE
    original_invoice_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_customer_invoices_posted_due_date ON customer_invoices (due_date)
WHERE
    status = 'POSTED';

CREATE UNIQUE INDEX IF NOT EXISTS uidx_customer_invoices_series_number ON customer_invoices (COALESCE(series, ''), number)
WHERE
    number IS NOT NULL
    AND kind <> 'OPENING'
    AND status <> 'CANCELLED';

CREATE TABLE IF NOT EXISTS
    customer_invoice_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        invoice_id UUID NOT NULL,
        line_no INT NOT NULL,
        line_type VARCHAR(10) NOT NULL,
        issue_line_id UUID,
        return_line_id UUID,
        sales_order_line_id UUID,
        item_id UUID,
        uom_id UUID,
        uom_code VARCHAR(20),
        uom_name VARCHAR(100),
        conversion_factor NUMERIC(18, 6),
        description VARCHAR(255),
        qty NUMERIC(15, 3) NOT NULL,
        qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (qty * conversion_factor) STORED,
        unit_price NUMERIC(15, 4) NOT NULL,
        vat_rate_pct NUMERIC(5, 2) NOT NULL DEFAULT 0,
        line_amount NUMERIC(15, 2) GENERATED ALWAYS AS (qty * unit_price) STORED,
        line_vat_amount NUMERIC(15, 2) GENERATED ALWAYS AS (qty * unit_price * vat_rate_pct / 100) STORED,
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_customer_invoice_lines PRIMARY KEY (id),
        CONSTRAINT uq_customer_invoice_lines_invoice_id_line_no UNIQUE (invoice_id, line_no),
        CONSTRAINT uq_customer_invoice_lines_invoice_id_issue_line_id UNIQUE (invoice_id, issue_line_id),
        CONSTRAINT uq_customer_invoice_lines_invoice_id_return_line_id UNIQUE (invoice_id, return_line_id),
        CONSTRAINT chk_customer_invoice_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_customer_invoice_lines_line_type CHECK (line_type IN ('GOODS', 'OTHER')),
        CONSTRAINT chk_customer_invoice_lines_target CHECK (
            CASE line_type
                WHEN 'GOODS' THEN num_nonnulls (issue_line_id, return_line_id) = 1
                AND item_id IS NOT NULL
                AND uom_id IS NOT NULL
                AND uom_code IS NOT NULL
                AND uom_name IS NOT NULL
                AND conversion_factor IS NOT NULL
                AND description IS NULL
                ELSE num_nonnulls (
                    issue_line_id,
                    return_line_id,
                    sales_order_line_id,
                    item_id,
                    uom_id,
                    uom_code,
                    uom_name,
                    conversion_factor
                ) = 0
                AND COALESCE(btrim(description), '') <> ''
            END
        ),
        CONSTRAINT chk_customer_invoice_lines_qty CHECK (qty > 0),
        CONSTRAINT chk_customer_invoice_lines_conversion_factor CHECK (
            conversion_factor IS NULL
            OR conversion_factor > 0
        ),
        CONSTRAINT chk_customer_invoice_lines_unit_price CHECK (unit_price >= 0),
        CONSTRAINT chk_customer_invoice_lines_vat_rate_pct CHECK (
            vat_rate_pct >= 0
            AND vat_rate_pct <= 100
        )
    );

CREATE INDEX IF NOT EXISTS idx_customer_invoice_lines_issue_line_id ON customer_invoice_lines (issue_line_id)
WHERE
    issue_line_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_customer_invoice_lines_return_line_id ON customer_invoice_lines (return_line_id)
WHERE
    return_line_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_customer_invoice_lines_sales_order_line_id ON customer_invoice_lines (sales_order_line_id)
WHERE
    sales_order_line_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_customer_invoice_lines_item_id ON customer_invoice_lines (item_id)
WHERE
    item_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS
    customer_receipts (
        id UUID NOT NULL DEFAULT uuidv7 (),
        receipt_number VARCHAR(20) NOT NULL,
        customer_id UUID NOT NULL,
        receipt_date DATE NOT NULL,
        method VARCHAR(20) NOT NULL,
        reference_no VARCHAR(100),
        currency VARCHAR(3) NOT NULL DEFAULT 'VND',
        exchange_rate NUMERIC(15, 6) NOT NULL DEFAULT 1,
        amount NUMERIC(15, 2) NOT NULL,
        allocated_amount NUMERIC(15, 2) NOT NULL DEFAULT 0,
        amount_vnd NUMERIC(20, 2) GENERATED ALWAYS AS (amount * exchange_rate) STORED,
        notes TEXT,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        revision INTEGER NOT NULL DEFAULT 1,
        created_by UUID NOT NULL,
        submitted_at TIMESTAMPTZ (3),
        submitted_by UUID,
        approved_at TIMESTAMPTZ (3),
        approved_by UUID,
        rejected_at TIMESTAMPTZ (3),
        rejected_by UUID,
        reject_reason VARCHAR(500),
        cancelled_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_customer_receipts PRIMARY KEY (id),
        CONSTRAINT uq_customer_receipts_receipt_number UNIQUE (receipt_number),
        CONSTRAINT chk_customer_receipts_status CHECK (
            status IN ('DRAFT', 'PENDING_APPROVAL', 'POSTED', 'CANCELLED')
        ),
        CONSTRAINT chk_customer_receipts_method CHECK (method IN ('CASH', 'BANK_TRANSFER')),
        CONSTRAINT chk_customer_receipts_reference_no CHECK (btrim(reference_no) <> ''),
        CONSTRAINT chk_customer_receipts_currency CHECK (currency IN ('VND', 'USD')),
        CONSTRAINT chk_customer_receipts_exchange_rate CHECK (exchange_rate > 0),
        CONSTRAINT chk_customer_receipts_vnd_rate CHECK (
            currency <> 'VND'
            OR exchange_rate = 1
        ),
        CONSTRAINT chk_customer_receipts_amount CHECK (amount > 0),
        CONSTRAINT chk_customer_receipts_allocated_amount CHECK (
            allocated_amount >= 0
            AND allocated_amount <= amount
        ),
        CONSTRAINT chk_customer_receipts_submitted CHECK (
            (submitted_at IS NULL) = (submitted_by IS NULL)
            AND (
                status = 'DRAFT'
                OR submitted_at IS NOT NULL
            )
        ),
        CONSTRAINT chk_customer_receipts_approved CHECK (
            (approved_at IS NULL) = (approved_by IS NULL)
            AND (approved_at IS NOT NULL) = (status IN ('POSTED', 'CANCELLED'))
        ),
        CONSTRAINT chk_customer_receipts_approver CHECK (
            approved_by IS NULL
            OR (
                approved_by <> created_by
                AND approved_by <> submitted_by
            )
        ),
        CONSTRAINT chk_customer_receipts_rejected CHECK (
            (rejected_at IS NULL) = (rejected_by IS NULL)
            AND (rejected_at IS NULL) = (reject_reason IS NULL)
        ),
        CONSTRAINT chk_customer_receipts_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_customer_receipts_customer_id ON customer_receipts (customer_id);

CREATE INDEX IF NOT EXISTS idx_customer_receipts_status ON customer_receipts (status);

CREATE INDEX IF NOT EXISTS idx_customer_receipts_receipt_date ON customer_receipts (receipt_date DESC);

CREATE TABLE IF NOT EXISTS
    customer_settlements (
        id UUID NOT NULL DEFAULT uuidv7 (),
        invoice_id UUID NOT NULL,
        receipt_id UUID,
        credit_note_id UUID,
        amount NUMERIC(15, 2) NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_customer_settlements PRIMARY KEY (id),
        CONSTRAINT uq_customer_settlements_receipt_id_invoice_id UNIQUE (receipt_id, invoice_id),
        CONSTRAINT uq_customer_settlements_credit_note_id_invoice_id UNIQUE (credit_note_id, invoice_id),
        CONSTRAINT chk_customer_settlements_source CHECK (num_nonnulls (receipt_id, credit_note_id) = 1),
        CONSTRAINT chk_customer_settlements_not_self CHECK (credit_note_id IS DISTINCT FROM invoice_id),
        CONSTRAINT chk_customer_settlements_amount CHECK (amount > 0)
    );

CREATE INDEX IF NOT EXISTS idx_customer_settlements_invoice_id ON customer_settlements (invoice_id);

CREATE INDEX IF NOT EXISTS idx_customer_settlements_credit_note_id ON customer_settlements (credit_note_id)
WHERE
    credit_note_id IS NOT NULL;

ALTER TABLE customer_invoices
ADD CONSTRAINT fk_customer_invoices_customer_id FOREIGN KEY (customer_id) REFERENCES customers (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_invoices_original FOREIGN KEY (original_invoice_id, customer_id) REFERENCES customer_invoices (id, customer_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_invoices_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_invoices_posted_by FOREIGN KEY (posted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_invoices_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE customer_invoice_lines
ADD CONSTRAINT fk_customer_invoice_lines_invoice_id FOREIGN KEY (invoice_id) REFERENCES customer_invoices (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_invoice_lines_issue_line_id FOREIGN KEY (issue_line_id) REFERENCES stock_issue_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_invoice_lines_return_line_id FOREIGN KEY (return_line_id) REFERENCES customer_return_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_invoice_lines_sales_order_line FOREIGN KEY (sales_order_line_id, item_id) REFERENCES sales_order_lines (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_invoice_lines_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_invoice_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE customer_receipts
ADD CONSTRAINT fk_customer_receipts_customer_id FOREIGN KEY (customer_id) REFERENCES customers (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_receipts_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_receipts_submitted_by FOREIGN KEY (submitted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_receipts_approved_by FOREIGN KEY (approved_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_receipts_rejected_by FOREIGN KEY (rejected_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_receipts_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE customer_settlements
ADD CONSTRAINT fk_customer_settlements_invoice_id FOREIGN KEY (invoice_id) REFERENCES customer_invoices (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_settlements_receipt_id FOREIGN KEY (receipt_id) REFERENCES customer_receipts (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_customer_settlements_credit_note_id FOREIGN KEY (credit_note_id) REFERENCES customer_invoices (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE TRIGGER trg_customer_invoices_bump_revision BEFORE
UPDATE ON customer_invoices FOR EACH ROW
EXECUTE FUNCTION bump_revision ();

CREATE TRIGGER trg_customer_receipts_bump_revision BEFORE
UPDATE ON customer_receipts FOR EACH ROW
EXECUTE FUNCTION bump_revision ();

CREATE
OR REPLACE FUNCTION sync_customer_invoice_totals () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_id UUID := CASE WHEN TG_OP = 'DELETE' THEN OLD.invoice_id ELSE NEW.invoice_id END;
BEGIN
    UPDATE customer_invoices v
    SET subtotal   = t.subtotal,
        tax_amount = t.tax_amount
    FROM (SELECT COALESCE(SUM(l.line_amount), 0)     AS subtotal,
                 COALESCE(SUM(l.line_vat_amount), 0) AS tax_amount
          FROM customer_invoice_lines l
          WHERE l.invoice_id = v_id) t
    WHERE v.id = v_id
      AND v.kind <> 'OPENING'
      AND (v.subtotal, v.tax_amount) IS DISTINCT FROM (t.subtotal, t.tax_amount);
    RETURN NULL;
END;
$$;

CREATE TRIGGER trg_customer_invoice_lines_sync_totals
AFTER INSERT
OR DELETE
OR
UPDATE OF qty,
unit_price,
vat_rate_pct ON customer_invoice_lines FOR EACH ROW
EXECUTE FUNCTION sync_customer_invoice_totals ();

CREATE
OR REPLACE FUNCTION sync_customer_settlement_sources () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    UPDATE customer_receipts r
    SET allocated_amount = COALESCE((SELECT SUM(s.amount)
                                     FROM customer_settlements s
                                     WHERE s.receipt_id = r.id), 0)
    WHERE r.id IN (SELECT c.receipt_id FROM changed c WHERE c.receipt_id IS NOT NULL);
    UPDATE customer_invoices n
    SET applied_amount = COALESCE((SELECT SUM(s.amount)
                                   FROM customer_settlements s
                                   WHERE s.credit_note_id = n.id), 0)
    WHERE n.id IN (SELECT c.credit_note_id FROM changed c WHERE c.credit_note_id IS NOT NULL);
    RETURN NULL;
END;
$$;

CREATE TRIGGER trg_customer_settlements_insert_sync
AFTER INSERT ON customer_settlements REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
EXECUTE FUNCTION sync_customer_settlement_sources ();

CREATE TRIGGER trg_customer_settlements_update_sync
AFTER
UPDATE ON customer_settlements REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
EXECUTE FUNCTION sync_customer_settlement_sources ();

CREATE TRIGGER trg_customer_settlements_delete_sync
AFTER DELETE ON customer_settlements REFERENCING OLD TABLE AS changed FOR EACH STATEMENT
EXECUTE FUNCTION sync_customer_settlement_sources ();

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
        'PRODUCTION_SHORTAGE',
        'VENDOR_INVOICE_VARIANCE',
        'LOT_RETEST_DUE',
        'VENDOR_PAYMENT_PENDING_APPROVAL',
        'VENDOR_INVOICE_DUE_DIGEST',
        'CUSTOMER_RECEIPT_PENDING_APPROVAL'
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
            'PRODUCTION_ORDER',
            'VENDOR_INVOICE',
            'VENDOR_PAYMENT',
            'PAYABLE',
            'CUSTOMER_RECEIPT'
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
        'STOCK_ALERT_DIGEST',
        'BOM_PENDING_APPROVAL',
        'PRODUCTION_ORDER_RELEASED',
        'PRODUCTION_SHORTAGE',
        'VENDOR_INVOICE_VARIANCE',
        'LOT_RETEST_DUE',
        'VENDOR_PAYMENT_PENDING_APPROVAL',
        'VENDOR_INVOICE_DUE_DIGEST',
        'CUSTOMER_RECEIPT_PENDING_APPROVAL'
    )
);

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
