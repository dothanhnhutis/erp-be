ALTER TABLE purchase_orders
ADD COLUMN IF NOT EXISTS closed_by UUID,
ADD COLUMN IF NOT EXISTS closed_at TIMESTAMPTZ (3),
ADD COLUMN IF NOT EXISTS close_reason VARCHAR(500);

ALTER TABLE purchase_orders
ADD CONSTRAINT fk_purchase_orders_closed_by FOREIGN KEY (closed_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE purchase_orders
DROP CONSTRAINT IF EXISTS chk_purchase_orders_status;

ALTER TABLE purchase_orders
ADD CONSTRAINT chk_purchase_orders_status CHECK (
    status IN (
        'DRAFT',
        'CONFIRMED',
        'PARTIALLY_RECEIVED',
        'RECEIVED',
        'CLOSED',
        'CANCELLED'
    )
);

ALTER TABLE purchase_orders
ADD CONSTRAINT chk_purchase_orders_closed CHECK (
    (closed_by IS NULL) = (closed_at IS NULL)
    AND (closed_at IS NULL) = (close_reason IS NULL)
    AND (status = 'CLOSED') = (closed_at IS NOT NULL)
);

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
