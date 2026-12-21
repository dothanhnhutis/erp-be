CREATE TABLE IF NOT EXISTS
    delivery_confirmations (
        issue_id UUID NOT NULL,
        token VARCHAR(64) NOT NULL DEFAULT replace(gen_random_uuid()::TEXT || gen_random_uuid()::TEXT, '-', ''),
        status VARCHAR(20) NOT NULL DEFAULT 'PENDING',
        receiver_name VARCHAR(255),
        receiver_phone VARCHAR(50),
        note VARCHAR(1000),
        confirmed_at TIMESTAMPTZ (3),
        client_ip VARCHAR(64),
        user_agent VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_delivery_confirmations PRIMARY KEY (issue_id),
        CONSTRAINT uq_delivery_confirmations_token UNIQUE (token),
        CONSTRAINT chk_delivery_confirmations_token CHECK (length(token) >= 32),
        CONSTRAINT chk_delivery_confirmations_status CHECK (status IN ('PENDING', 'RECEIVED', 'PROBLEM')),
        CONSTRAINT chk_delivery_confirmations_confirmed CHECK (
            (status = 'PENDING') = (confirmed_at IS NULL)
            AND (
                status = 'PENDING'
                OR btrim(receiver_name) <> ''
            )
            AND (
                status <> 'PROBLEM'
                OR btrim(note) <> ''
            )
        )
    );

CREATE INDEX IF NOT EXISTS idx_delivery_confirmations_status ON delivery_confirmations (status);

ALTER TABLE delivery_confirmations
ADD CONSTRAINT fk_delivery_confirmations_issue_id FOREIGN KEY (issue_id) REFERENCES stock_issues (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION create_delivery_confirmation () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO delivery_confirmations (issue_id) VALUES (NEW.id)
    ON CONFLICT (issue_id) DO NOTHING;
    RETURN NULL;
END;
$$;

CREATE TRIGGER trg_stock_issues_delivery_confirmation
AFTER
UPDATE OF status ON stock_issues FOR EACH ROW WHEN (
    NEW.status = 'POSTED'
    AND OLD.status <> 'POSTED'
    AND NEW.issue_type = 'SALE'
)
EXECUTE FUNCTION create_delivery_confirmation ();

INSERT INTO
    delivery_confirmations (issue_id)
SELECT
    id
FROM
    stock_issues
WHERE
    issue_type = 'SALE'
    AND status = 'POSTED'
ON CONFLICT (issue_id) DO NOTHING;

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

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
