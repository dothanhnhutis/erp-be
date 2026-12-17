CREATE TABLE IF NOT EXISTS
    vendor_payments (
        id UUID NOT NULL DEFAULT uuidv7 (),
        payment_number VARCHAR(20) NOT NULL,
        vendor_id UUID NOT NULL,
        payment_date DATE NOT NULL,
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
        CONSTRAINT pk_vendor_payments PRIMARY KEY (id),
        CONSTRAINT uq_vendor_payments_payment_number UNIQUE (payment_number),
        CONSTRAINT chk_vendor_payments_status CHECK (
            status IN ('DRAFT', 'PENDING_APPROVAL', 'POSTED', 'CANCELLED')
        ),
        CONSTRAINT chk_vendor_payments_method CHECK (method IN ('CASH', 'BANK_TRANSFER')),
        CONSTRAINT chk_vendor_payments_reference_no CHECK (btrim(reference_no) <> ''),
        CONSTRAINT chk_vendor_payments_currency CHECK (currency IN ('VND', 'USD')),
        CONSTRAINT chk_vendor_payments_exchange_rate CHECK (exchange_rate > 0),
        CONSTRAINT chk_vendor_payments_vnd_rate CHECK (
            currency <> 'VND'
            OR exchange_rate = 1
        ),
        CONSTRAINT chk_vendor_payments_amount CHECK (amount > 0),
        CONSTRAINT chk_vendor_payments_allocated_amount CHECK (
            allocated_amount >= 0
            AND allocated_amount <= amount
        ),
        CONSTRAINT chk_vendor_payments_submitted CHECK (
            (submitted_at IS NULL) = (submitted_by IS NULL)
            AND (
                status = 'DRAFT'
                OR submitted_at IS NOT NULL
            )
        ),
        CONSTRAINT chk_vendor_payments_approved CHECK (
            (approved_at IS NULL) = (approved_by IS NULL)
            AND (approved_at IS NOT NULL) = (status IN ('POSTED', 'CANCELLED'))
        ),
        CONSTRAINT chk_vendor_payments_approver CHECK (
            approved_by IS NULL
            OR (
                approved_by <> created_by
                AND approved_by <> submitted_by
            )
        ),
        CONSTRAINT chk_vendor_payments_rejected CHECK (
            (rejected_at IS NULL) = (rejected_by IS NULL)
            AND (rejected_at IS NULL) = (reject_reason IS NULL)
        ),
        CONSTRAINT chk_vendor_payments_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_vendor_payments_vendor_id ON vendor_payments (vendor_id);

CREATE INDEX IF NOT EXISTS idx_vendor_payments_status ON vendor_payments (status);

CREATE INDEX IF NOT EXISTS idx_vendor_payments_payment_date ON vendor_payments (payment_date DESC);

CREATE TABLE IF NOT EXISTS
    vendor_payment_allocations (
        id UUID NOT NULL DEFAULT uuidv7 (),
        payment_id UUID NOT NULL,
        invoice_id UUID NOT NULL,
        amount NUMERIC(15, 2) NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_vendor_payment_allocations PRIMARY KEY (id),
        CONSTRAINT uq_vendor_payment_allocations_payment_id_invoice_id UNIQUE (payment_id, invoice_id),
        CONSTRAINT chk_vendor_payment_allocations_amount CHECK (amount > 0)
    );

CREATE INDEX IF NOT EXISTS idx_vendor_payment_allocations_invoice_id ON vendor_payment_allocations (invoice_id);

ALTER TABLE vendor_payments
ADD CONSTRAINT fk_vendor_payments_vendor_id FOREIGN KEY (vendor_id) REFERENCES vendors (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_payments_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_payments_submitted_by FOREIGN KEY (submitted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_payments_approved_by FOREIGN KEY (approved_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_payments_rejected_by FOREIGN KEY (rejected_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_payments_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE vendor_payment_allocations
ADD CONSTRAINT fk_vendor_payment_allocations_payment_id FOREIGN KEY (payment_id) REFERENCES vendor_payments (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_payment_allocations_invoice_id FOREIGN KEY (invoice_id) REFERENCES vendor_invoices (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE TRIGGER trg_vendor_payments_bump_revision BEFORE
UPDATE ON vendor_payments FOR EACH ROW
EXECUTE FUNCTION bump_revision ();

CREATE
OR REPLACE FUNCTION sync_vendor_payment_allocated () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    UPDATE vendor_payments p
    SET allocated_amount = COALESCE((SELECT SUM(a.amount)
                                     FROM vendor_payment_allocations a
                                     WHERE a.payment_id = p.id), 0)
    WHERE p.id IN (SELECT c.payment_id FROM changed c);
    RETURN NULL;
END;
$$;

CREATE TRIGGER trg_vendor_payment_allocations_insert_sync
AFTER INSERT ON vendor_payment_allocations REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
EXECUTE FUNCTION sync_vendor_payment_allocated ();

CREATE TRIGGER trg_vendor_payment_allocations_update_sync
AFTER
UPDATE ON vendor_payment_allocations REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
EXECUTE FUNCTION sync_vendor_payment_allocated ();

CREATE TRIGGER trg_vendor_payment_allocations_delete_sync
AFTER DELETE ON vendor_payment_allocations REFERENCING OLD TABLE AS changed FOR EACH STATEMENT
EXECUTE FUNCTION sync_vendor_payment_allocated ();

CREATE INDEX IF NOT EXISTS idx_vendor_invoices_posted_due_date ON vendor_invoices (due_date)
WHERE
    status = 'POSTED';

ALTER TABLE scheduled_job_runs
DROP CONSTRAINT IF EXISTS chk_scheduled_job_runs_job;

ALTER TABLE scheduled_job_runs
ADD CONSTRAINT chk_scheduled_job_runs_job CHECK (
    job IN (
        'stock_alert.digest',
        'notification.purge',
        'lot.retest',
        'vendor_invoice.due_digest'
    )
);

COMMENT ON COLUMN scheduled_job_runs.job IS 'stock_alert.digest | notification.purge | lot.retest | vendor_invoice.due_digest';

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
        'VENDOR_INVOICE_DUE_DIGEST'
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
            'PAYABLE'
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
        'VENDOR_INVOICE_DUE_DIGEST'
    )
);

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
