CREATE TABLE IF NOT EXISTS
    document_events (
        id UUID NOT NULL DEFAULT uuidv7 (),
        document_type VARCHAR(30) NOT NULL,
        document_id UUID NOT NULL,
        action VARCHAR(20) NOT NULL,
        reason VARCHAR(1000),
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_document_events PRIMARY KEY (id),
        CONSTRAINT chk_document_events_document_type CHECK (
            document_type IN (
                'BOM',
                'VENDOR_INVOICE',
                'VENDOR_PAYMENT',
                'CUSTOMER_RECEIPT',
                'PURCHASE_ORDER',
                'SALES_ORDER'
            )
        ),
        CONSTRAINT chk_document_events_action CHECK (
            action IN (
                'SUBMIT',
                'REJECT',
                'APPROVE',
                'POST',
                'CONFIRM',
                'CLOSE',
                'REOPEN',
                'OBSOLETE',
                'CANCEL'
            )
        ),
        CONSTRAINT chk_document_events_reason CHECK (
            action <> 'REJECT'
            OR reason IS NOT NULL
        )
    );

CREATE INDEX IF NOT EXISTS idx_document_events_document ON document_events (document_type, document_id, created_at, id);

CREATE INDEX IF NOT EXISTS idx_document_events_created_by ON document_events (created_by);

ALTER TABLE document_events
ADD CONSTRAINT fk_document_events_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION protect_document_events () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'lịch sử chứng từ chỉ được ghi thêm'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_document_events_append_only';
END;
$$;

CREATE TRIGGER trg_document_events_append_only BEFORE
UPDATE
OR DELETE ON document_events FOR EACH ROW
EXECUTE FUNCTION protect_document_events ();

INSERT INTO
    document_events (document_type, document_id, action, reason, created_by, created_at)
SELECT
    e.document_type,
    e.document_id,
    e.action,
    e.reason,
    e.created_by,
    e.created_at
FROM
    (
        SELECT 'BOM' AS document_type, id AS document_id, 1 AS seq, 'SUBMIT' AS action, NULL::TEXT AS reason, submitted_by AS created_by, submitted_at AS created_at FROM boms
        UNION ALL
        SELECT 'BOM', id, 3, 'APPROVE', NULL, approved_by, approved_at FROM boms
        UNION ALL
        SELECT 'BOM', id, 5, 'OBSOLETE', NULL, obsoleted_by, obsoleted_at FROM boms
        UNION ALL
        SELECT 'VENDOR_INVOICE', id, 1, 'SUBMIT', NULL, submitted_by, submitted_at FROM vendor_invoices
        UNION ALL
        SELECT 'VENDOR_INVOICE', id, 2, 'REJECT', reject_reason, rejected_by, rejected_at FROM vendor_invoices
        UNION ALL
        SELECT 'VENDOR_INVOICE', id, 3, 'APPROVE', NULL, approved_by, approved_at FROM vendor_invoices
        UNION ALL
        SELECT 'VENDOR_INVOICE', id, 4, 'POST', NULL, posted_by, posted_at FROM vendor_invoices
        UNION ALL
        SELECT 'VENDOR_INVOICE', id, 5, 'CANCEL', cancel_reason, cancelled_by, cancelled_at FROM vendor_invoices
        UNION ALL
        SELECT 'VENDOR_PAYMENT', id, 1, 'SUBMIT', NULL, submitted_by, submitted_at FROM vendor_payments
        UNION ALL
        SELECT 'VENDOR_PAYMENT', id, 2, 'REJECT', reject_reason, rejected_by, rejected_at FROM vendor_payments
        UNION ALL
        SELECT 'VENDOR_PAYMENT', id, 3, 'APPROVE', NULL, approved_by, approved_at FROM vendor_payments
        UNION ALL
        SELECT 'VENDOR_PAYMENT', id, 5, 'CANCEL', cancel_reason, cancelled_by, cancelled_at FROM vendor_payments
        UNION ALL
        SELECT 'CUSTOMER_RECEIPT', id, 1, 'SUBMIT', NULL, submitted_by, submitted_at FROM customer_receipts
        UNION ALL
        SELECT 'CUSTOMER_RECEIPT', id, 2, 'REJECT', reject_reason, rejected_by, rejected_at FROM customer_receipts
        UNION ALL
        SELECT 'CUSTOMER_RECEIPT', id, 3, 'APPROVE', NULL, approved_by, approved_at FROM customer_receipts
        UNION ALL
        SELECT 'CUSTOMER_RECEIPT', id, 5, 'CANCEL', cancel_reason, cancelled_by, cancelled_at FROM customer_receipts
        UNION ALL
        SELECT 'PURCHASE_ORDER', id, 1, 'CONFIRM', NULL, confirmed_by, confirmed_at FROM purchase_orders
        UNION ALL
        SELECT 'PURCHASE_ORDER', id, 4, 'CLOSE', close_reason, closed_by, closed_at FROM purchase_orders
        UNION ALL
        SELECT 'PURCHASE_ORDER', id, 5, 'CANCEL', cancel_reason, cancelled_by, cancelled_at FROM purchase_orders
        UNION ALL
        SELECT 'SALES_ORDER', id, 1, 'CONFIRM', NULL, confirmed_by, confirmed_at FROM sales_orders
        UNION ALL
        SELECT 'SALES_ORDER', id, 4, 'CLOSE', close_reason, closed_by, closed_at FROM sales_orders
        UNION ALL
        SELECT 'SALES_ORDER', id, 5, 'CANCEL', cancel_reason, cancelled_by, cancelled_at FROM sales_orders
    ) e
WHERE
    e.created_by IS NOT NULL
    AND e.created_at IS NOT NULL
ORDER BY
    e.created_at,
    e.document_id,
    e.seq;

INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'document_events',
        'lịch sử chứng từ append-only: bản thân đã là nhật ký (người, thời điểm, lý do)'
    )
ON CONFLICT (table_name) DO NOTHING;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
