DELETE FROM notification_preferences
WHERE
    type = 'QUALITY_PENDING_REVIEW';

DELETE FROM notification_recipients
WHERE
    notification_id IN (
        SELECT
            id
        FROM
            notifications
        WHERE
            type = 'QUALITY_PENDING_REVIEW'
    );

DELETE FROM notifications
WHERE
    type = 'QUALITY_PENDING_REVIEW';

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
        'CUSTOMER_RECEIPT_PENDING_APPROVAL',
        'DELIVERY_PROBLEM'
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
            'CUSTOMER_RECEIPT',
            'STOCK_ISSUE'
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
        'CUSTOMER_RECEIPT_PENDING_APPROVAL',
        'DELIVERY_PROBLEM'
    )
);

ALTER TABLE document_events
DISABLE TRIGGER trg_document_events_append_only;

DELETE FROM document_events
WHERE
    document_type IN (
        'ITEM_SPEC',
        'LOT_TEST_REPORT',
        'BATCH_RECORD',
        'DEVIATION',
        'COMPLAINT',
        'EQUIPMENT',
        'CONTROLLED_DOCUMENT',
        'INTERNAL_AUDIT'
    );

ALTER TABLE document_events
ENABLE TRIGGER trg_document_events_append_only;

ALTER TABLE document_events
DROP CONSTRAINT IF EXISTS chk_document_events_document_type;

ALTER TABLE document_events
ADD CONSTRAINT chk_document_events_document_type CHECK (
    document_type IN (
        'BOM',
        'VENDOR_INVOICE',
        'VENDOR_PAYMENT',
        'CUSTOMER_RECEIPT',
        'PURCHASE_ORDER',
        'SALES_ORDER'
    )
);

DROP FUNCTION IF EXISTS lot_report_state (UUID);

CREATE
OR REPLACE FUNCTION lot_test_result (p_lot_id UUID) RETURNS VARCHAR LANGUAGE sql STABLE AS $$
    SELECT t.result FROM lot_tests t WHERE t.lot_id = p_lot_id
    ORDER BY t.created_at DESC, t.id DESC LIMIT 1
$$;

DROP TABLE IF EXISTS quality_files;

DROP TABLE IF EXISTS lot_test_report_results;

DROP TABLE IF EXISTS lot_test_reports;

DROP TABLE IF EXISTS item_spec_criteria;

DROP TABLE IF EXISTS item_specs;

DROP FUNCTION IF EXISTS protect_quality_files ();

DROP FUNCTION IF EXISTS protect_lot_test_report_results ();

DROP FUNCTION IF EXISTS protect_item_spec_criteria ();

DELETE FROM audit_excluded_tables
WHERE
    table_name = 'quality_files';
