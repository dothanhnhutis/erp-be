DROP TABLE IF EXISTS equipment_logs;

DROP FUNCTION IF EXISTS protect_equipment_logs ();

DROP FUNCTION IF EXISTS equipment_faulty (UUID);

DROP FUNCTION IF EXISTS equipment_due_on (UUID, VARCHAR);

DROP TABLE IF EXISTS equipment;

DROP TABLE IF EXISTS internal_audits;

DROP TABLE IF EXISTS training_records;

DROP TABLE IF EXISTS controlled_documents;

DELETE FROM notifications
WHERE
    entity_type IN ('INTERNAL_AUDIT', 'TRAINING');

ALTER TABLE document_events
DISABLE TRIGGER trg_document_events_append_only;

DELETE FROM document_events
WHERE
    document_type = 'TRAINING';

ALTER TABLE document_events
ENABLE TRIGGER trg_document_events_append_only;

ALTER TABLE quality_files
DISABLE TRIGGER trg_quality_files_append_only;

DELETE FROM quality_files
WHERE
    document_type = 'TRAINING';

ALTER TABLE quality_files
ENABLE TRIGGER trg_quality_files_append_only;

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
            'STOCK_ISSUE',
            'ITEM_SPEC',
            'LOT_TEST_REPORT',
            'BATCH_RECORD',
            'DEVIATION',
            'COMPLAINT',
            'CONTROLLED_DOCUMENT'
        )
    )
);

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
        'SALES_ORDER',
        'ITEM_SPEC',
        'LOT_TEST_REPORT',
        'BATCH_RECORD',
        'DEVIATION',
        'COMPLAINT',
        'EQUIPMENT',
        'CONTROLLED_DOCUMENT',
        'INTERNAL_AUDIT'
    )
);

ALTER TABLE quality_files
DROP CONSTRAINT IF EXISTS chk_quality_files_document_type;

ALTER TABLE quality_files
ADD CONSTRAINT chk_quality_files_document_type CHECK (
    document_type IN (
        'ITEM_SPEC',
        'LOT_TEST_REPORT',
        'BATCH_RECORD',
        'DEVIATION',
        'COMPLAINT',
        'EQUIPMENT',
        'CONTROLLED_DOCUMENT',
        'INTERNAL_AUDIT'
    )
);
