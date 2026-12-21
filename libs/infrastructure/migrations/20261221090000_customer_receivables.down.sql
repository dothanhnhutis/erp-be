DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM customer_invoices WHERE status IN ('POSTED', 'CANCELLED'))
       OR EXISTS (SELECT 1 FROM customer_receipts WHERE status IN ('POSTED', 'CANCELLED')) THEN
        RAISE EXCEPTION 'đã có hoá đơn bán hoặc phiếu thu được ghi sổ: không gỡ được migration công nợ khách hàng';
    END IF;
END;
$$;

DELETE FROM notifications
WHERE
    type = 'CUSTOMER_RECEIPT_PENDING_APPROVAL'
    OR entity_type = 'CUSTOMER_RECEIPT';

DELETE FROM notification_preferences
WHERE
    type = 'CUSTOMER_RECEIPT_PENDING_APPROVAL';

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

DROP TABLE IF EXISTS customer_settlements;

DROP TABLE IF EXISTS customer_receipts;

DROP TABLE IF EXISTS customer_invoice_lines;

DROP TABLE IF EXISTS customer_invoices;

DROP FUNCTION IF EXISTS sync_customer_settlement_sources ();

DROP FUNCTION IF EXISTS sync_customer_invoice_totals ();

DELETE FROM document_number_counters
WHERE
    doc_type IN ('SI', 'CN', 'AO', 'RC');
