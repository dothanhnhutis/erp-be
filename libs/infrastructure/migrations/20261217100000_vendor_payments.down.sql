DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM vendor_payments WHERE status IN ('POSTED', 'CANCELLED')) THEN
        RAISE EXCEPTION 'đã có phiếu chi được duyệt: không gỡ được migration phiếu chi NCC';
    END IF;
END;
$$;

DELETE FROM notifications
WHERE
    type IN ('VENDOR_PAYMENT_PENDING_APPROVAL', 'VENDOR_INVOICE_DUE_DIGEST')
    OR entity_type IN ('VENDOR_PAYMENT', 'PAYABLE');

DELETE FROM notification_preferences
WHERE
    type IN ('VENDOR_PAYMENT_PENDING_APPROVAL', 'VENDOR_INVOICE_DUE_DIGEST');

DELETE FROM scheduled_job_runs
WHERE
    job = 'vendor_invoice.due_digest';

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
        'LOT_RETEST_DUE'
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
            'VENDOR_INVOICE'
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
        'STOCK_ALERT_DIGEST',
        'BOM_PENDING_APPROVAL',
        'PRODUCTION_ORDER_RELEASED',
        'PRODUCTION_SHORTAGE',
        'VENDOR_INVOICE_VARIANCE',
        'LOT_RETEST_DUE'
    )
);

ALTER TABLE scheduled_job_runs
DROP CONSTRAINT IF EXISTS chk_scheduled_job_runs_job;

ALTER TABLE scheduled_job_runs
ADD CONSTRAINT chk_scheduled_job_runs_job CHECK (
    job IN (
        'stock_alert.digest',
        'notification.purge',
        'lot.retest'
    )
);

COMMENT ON COLUMN scheduled_job_runs.job IS 'stock_alert.digest | notification.purge | lot.retest';

DROP INDEX IF EXISTS idx_vendor_invoices_posted_due_date;

DROP TABLE IF EXISTS vendor_payment_allocations;

DROP TABLE IF EXISTS vendor_payments;

DROP FUNCTION IF EXISTS sync_vendor_payment_allocated ();

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
