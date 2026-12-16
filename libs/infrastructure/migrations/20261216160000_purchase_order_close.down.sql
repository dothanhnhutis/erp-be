DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM purchase_orders WHERE status = 'CLOSED') THEN
        RAISE EXCEPTION 'còn phiếu mua hàng đã đóng: mở lại các phiếu đó trước khi gỡ migration';
    END IF;
END;
$$;

ALTER TABLE purchase_orders
DROP CONSTRAINT IF EXISTS chk_purchase_orders_closed;

ALTER TABLE purchase_orders
DROP CONSTRAINT IF EXISTS chk_purchase_orders_status;

ALTER TABLE purchase_orders
ADD CONSTRAINT chk_purchase_orders_status CHECK (
    status IN (
        'DRAFT',
        'CONFIRMED',
        'PARTIALLY_RECEIVED',
        'RECEIVED',
        'CANCELLED'
    )
);

ALTER TABLE purchase_orders
DROP COLUMN IF EXISTS close_reason,
DROP COLUMN IF EXISTS closed_at,
DROP COLUMN IF EXISTS closed_by;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
