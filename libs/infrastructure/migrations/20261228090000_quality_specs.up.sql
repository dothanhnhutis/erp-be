CREATE TABLE IF NOT EXISTS
    item_specs (
        id UUID NOT NULL DEFAULT uuidv7 (),
        item_id UUID NOT NULL,
        version INTEGER NOT NULL,
        revision INTEGER NOT NULL DEFAULT 1,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        sampling VARCHAR(1000),
        notes VARCHAR(2000),
        review_notes VARCHAR(1000),
        created_by UUID NOT NULL,
        submitted_by UUID,
        submitted_at TIMESTAMPTZ (3),
        approved_by UUID,
        approved_at TIMESTAMPTZ (3),
        obsoleted_by UUID,
        obsoleted_at TIMESTAMPTZ (3),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_item_specs PRIMARY KEY (id),
        CONSTRAINT uq_item_specs_item_version UNIQUE (item_id, version),
        CONSTRAINT chk_item_specs_version CHECK (version > 0),
        CONSTRAINT chk_item_specs_status CHECK (status IN ('DRAFT', 'ACTIVE', 'OBSOLETE')),
        CONSTRAINT chk_item_specs_submitted CHECK (
            (submitted_at IS NULL) = (submitted_by IS NULL)
            AND (
                status = 'DRAFT'
                OR submitted_at IS NOT NULL
            )
        ),
        CONSTRAINT chk_item_specs_approved CHECK (
            (approved_at IS NULL) = (approved_by IS NULL)
            AND (status = 'DRAFT') = (approved_at IS NULL)
        ),
        CONSTRAINT chk_item_specs_approver CHECK (approved_by <> created_by),
        CONSTRAINT chk_item_specs_obsoleted CHECK (
            (obsoleted_at IS NULL) = (obsoleted_by IS NULL)
            AND (status = 'OBSOLETE') = (obsoleted_at IS NOT NULL)
        )
    );

CREATE UNIQUE INDEX IF NOT EXISTS uidx_item_specs_active ON item_specs (item_id)
WHERE
    status = 'ACTIVE';

CREATE INDEX IF NOT EXISTS idx_item_specs_status ON item_specs (status);

CREATE INDEX IF NOT EXISTS idx_item_specs_created_by ON item_specs (created_by);

ALTER TABLE item_specs
ADD CONSTRAINT fk_item_specs_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_item_specs_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_item_specs_submitted_by FOREIGN KEY (submitted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_item_specs_approved_by FOREIGN KEY (approved_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_item_specs_obsoleted_by FOREIGN KEY (obsoleted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON TABLE item_specs IS 'Tiêu chuẩn chất lượng của hàng hoá, có phiên bản và duyệt chéo';

CREATE TABLE IF NOT EXISTS
    item_spec_criteria (
        id UUID NOT NULL DEFAULT uuidv7 (),
        spec_id UUID NOT NULL,
        line_no INTEGER NOT NULL,
        name VARCHAR(255) NOT NULL,
        method VARCHAR(255),
        kind VARCHAR(20) NOT NULL,
        min_value NUMERIC(18, 6),
        max_value NUMERIC(18, 6),
        unit VARCHAR(50),
        expected VARCHAR(500),
        CONSTRAINT pk_item_spec_criteria PRIMARY KEY (id),
        CONSTRAINT uq_item_spec_criteria_line UNIQUE (spec_id, line_no),
        CONSTRAINT chk_item_spec_criteria_kind CHECK (
            (
                kind = 'NUMERIC'
                AND (
                    min_value IS NOT NULL
                    OR max_value IS NOT NULL
                )
                AND (
                    min_value IS NULL
                    OR max_value IS NULL
                    OR min_value <= max_value
                )
                AND expected IS NULL
            )
            OR (
                kind = 'QUALITATIVE'
                AND expected IS NOT NULL
                AND min_value IS NULL
                AND max_value IS NULL
                AND unit IS NULL
            )
        )
    );

ALTER TABLE item_spec_criteria
ADD CONSTRAINT fk_item_spec_criteria_spec_id FOREIGN KEY (spec_id) REFERENCES item_specs (id) ON DELETE CASCADE ON UPDATE CASCADE;

CREATE TABLE IF NOT EXISTS
    lot_test_reports (
        id UUID NOT NULL DEFAULT uuidv7 (),
        report_number VARCHAR(50) NOT NULL,
        lot_id UUID NOT NULL,
        spec_id UUID NOT NULL,
        revision INTEGER NOT NULL DEFAULT 1,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        result VARCHAR(10),
        sampled_on DATE,
        sampled_by VARCHAR(255),
        sample_qty VARCHAR(100),
        tested_on DATE,
        lab_name VARCHAR(255),
        lab_report_no VARCHAR(100),
        notes VARCHAR(2000),
        review_notes VARCHAR(1000),
        created_by UUID NOT NULL,
        submitted_by UUID,
        submitted_at TIMESTAMPTZ (3),
        approved_by UUID,
        approved_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancel_reason VARCHAR(1000),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_lot_test_reports PRIMARY KEY (id),
        CONSTRAINT uq_lot_test_reports_number UNIQUE (report_number),
        CONSTRAINT chk_lot_test_reports_status CHECK (
            status IN ('DRAFT', 'SUBMITTED', 'APPROVED', 'CANCELLED')
        ),
        CONSTRAINT chk_lot_test_reports_result CHECK (
            result IN ('PASS', 'FAIL')
            AND (
                status NOT IN ('SUBMITTED', 'APPROVED')
                OR (
                    result IS NOT NULL
                    AND tested_on IS NOT NULL
                    AND sampled_on IS NOT NULL
                )
            )
        ),
        CONSTRAINT chk_lot_test_reports_dates CHECK (tested_on >= sampled_on),
        CONSTRAINT chk_lot_test_reports_submitted CHECK (
            (submitted_at IS NULL) = (submitted_by IS NULL)
            AND (
                status NOT IN ('SUBMITTED', 'APPROVED')
                OR submitted_at IS NOT NULL
            )
        ),
        CONSTRAINT chk_lot_test_reports_approved CHECK (
            (approved_at IS NULL) = (approved_by IS NULL)
            AND (status = 'APPROVED') = (approved_at IS NOT NULL)
        ),
        CONSTRAINT chk_lot_test_reports_approver CHECK (
            approved_by <> created_by
            AND approved_by <> submitted_by
        ),
        CONSTRAINT chk_lot_test_reports_cancelled CHECK (
            (cancelled_at IS NULL) = (cancelled_by IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_lot_test_reports_lot_id ON lot_test_reports (lot_id, approved_at DESC);

CREATE INDEX IF NOT EXISTS idx_lot_test_reports_spec_id ON lot_test_reports (spec_id);

CREATE INDEX IF NOT EXISTS idx_lot_test_reports_status ON lot_test_reports (status);

CREATE UNIQUE INDEX IF NOT EXISTS uidx_lot_test_reports_open ON lot_test_reports (lot_id)
WHERE
    status IN ('DRAFT', 'SUBMITTED');

ALTER TABLE lot_test_reports
ADD CONSTRAINT fk_lot_test_reports_lot_id FOREIGN KEY (lot_id) REFERENCES lots (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_lot_test_reports_spec_id FOREIGN KEY (spec_id) REFERENCES item_specs (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_lot_test_reports_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_lot_test_reports_submitted_by FOREIGN KEY (submitted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_lot_test_reports_approved_by FOREIGN KEY (approved_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_lot_test_reports_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON TABLE lot_test_reports IS 'Phiếu kiểm nghiệm của lô theo tiêu chuẩn đã duyệt';

CREATE TABLE IF NOT EXISTS
    lot_test_report_results (
        id UUID NOT NULL DEFAULT uuidv7 (),
        report_id UUID NOT NULL,
        line_no INTEGER NOT NULL,
        name VARCHAR(255) NOT NULL,
        method VARCHAR(255),
        kind VARCHAR(20) NOT NULL,
        min_value NUMERIC(18, 6),
        max_value NUMERIC(18, 6),
        unit VARCHAR(50),
        expected VARCHAR(500),
        value NUMERIC(18, 6),
        observed VARCHAR(500),
        passed BOOLEAN,
        CONSTRAINT pk_lot_test_report_results PRIMARY KEY (id),
        CONSTRAINT uq_lot_test_report_results_line UNIQUE (report_id, line_no),
        CONSTRAINT chk_lot_test_report_results_kind CHECK (kind IN ('NUMERIC', 'QUALITATIVE')),
        CONSTRAINT chk_lot_test_report_results_value CHECK (
            (
                kind = 'NUMERIC'
                AND (value IS NULL) = (passed IS NULL)
                AND (
                    passed IS NULL
                    OR passed = (
                        value >= COALESCE(min_value, value)
                        AND value <= COALESCE(max_value, value)
                    )
                )
            )
            OR (
                kind = 'QUALITATIVE'
                AND value IS NULL
            )
        )
    );

ALTER TABLE lot_test_report_results
ADD CONSTRAINT fk_lot_test_report_results_report_id FOREIGN KEY (report_id) REFERENCES lot_test_reports (id) ON DELETE CASCADE ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION protect_item_spec_criteria () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_spec UUID := CASE WHEN TG_OP = 'DELETE' THEN OLD.spec_id ELSE NEW.spec_id END;
BEGIN
    IF EXISTS (SELECT 1 FROM item_specs WHERE id = v_spec AND (status <> 'DRAFT' OR submitted_at IS NOT NULL)) THEN
        RAISE EXCEPTION 'chỉ tiêu chỉ sửa được khi tiêu chuẩn còn nháp'
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_item_spec_criteria_locked';
    END IF;
    RETURN CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
END;
$$;

CREATE TRIGGER trg_item_spec_criteria_locked BEFORE INSERT
OR
UPDATE
OR DELETE ON item_spec_criteria FOR EACH ROW
EXECUTE FUNCTION protect_item_spec_criteria ();

CREATE
OR REPLACE FUNCTION protect_lot_test_report_results () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_report UUID := CASE WHEN TG_OP = 'DELETE' THEN OLD.report_id ELSE NEW.report_id END;
BEGIN
    IF EXISTS (SELECT 1 FROM lot_test_reports WHERE id = v_report AND status <> 'DRAFT') THEN
        RAISE EXCEPTION 'kết quả chỉ sửa được khi phiếu kiểm nghiệm còn nháp'
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_lot_test_report_results_locked';
    END IF;
    RETURN CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
END;
$$;

CREATE TRIGGER trg_lot_test_report_results_locked BEFORE INSERT
OR
UPDATE
OR DELETE ON lot_test_report_results FOR EACH ROW
EXECUTE FUNCTION protect_lot_test_report_results ();

CREATE TABLE IF NOT EXISTS
    quality_files (
        id UUID NOT NULL DEFAULT uuidv7 (),
        document_type VARCHAR(30) NOT NULL,
        document_id UUID NOT NULL,
        file_id UUID NOT NULL,
        notes VARCHAR(500),
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_quality_files PRIMARY KEY (id),
        CONSTRAINT uq_quality_files_file_id UNIQUE (file_id),
        CONSTRAINT chk_quality_files_document_type CHECK (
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
        )
    );

CREATE INDEX IF NOT EXISTS idx_quality_files_document ON quality_files (document_type, document_id, created_at);

CREATE INDEX IF NOT EXISTS idx_quality_files_created_by ON quality_files (created_by);

ALTER TABLE quality_files
ADD CONSTRAINT fk_quality_files_file_id FOREIGN KEY (file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_quality_files_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION protect_quality_files () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'file của hồ sơ chất lượng chỉ được thêm'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_quality_files_append_only';
END;
$$;

CREATE TRIGGER trg_quality_files_append_only BEFORE
UPDATE
OR DELETE ON quality_files FOR EACH ROW
EXECUTE FUNCTION protect_quality_files ();

CREATE
OR REPLACE FUNCTION lot_test_result (p_lot_id UUID) RETURNS VARCHAR LANGUAGE sql STABLE AS $$
    SELECT x.result FROM (
        SELECT t.result, t.created_at AS decided_at, t.id FROM lot_tests t WHERE t.lot_id = p_lot_id
        UNION ALL
        SELECT r.result, r.approved_at, r.id FROM lot_test_reports r
        WHERE r.lot_id = p_lot_id AND r.status = 'APPROVED'
    ) x
    ORDER BY x.decided_at DESC, x.id DESC LIMIT 1
$$;

CREATE
OR REPLACE FUNCTION lot_report_state (p_lot_id UUID) RETURNS VARCHAR LANGUAGE sql STABLE AS $$
    SELECT CASE
        WHEN NOT EXISTS (
            SELECT 1 FROM lots l JOIN item_specs s ON s.item_id = l.item_id AND s.status = 'ACTIVE'
            WHERE l.id = p_lot_id
        ) THEN 'NOT_NEEDED'
        ELSE COALESCE((
            SELECT r.result FROM lot_test_reports r
            WHERE r.lot_id = p_lot_id AND r.status = 'APPROVED'
              AND r.approved_at >= COALESCE((
                  SELECT max(e.created_at) FROM lot_status_events e
                  WHERE e.lot_id = p_lot_id AND e.to_status = 'RETEST'), '-infinity')
            ORDER BY r.approved_at DESC, r.id DESC LIMIT 1
        ), 'MISSING')
    END
$$;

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
        'DELIVERY_PROBLEM',
        'QUALITY_PENDING_REVIEW'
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
        'DELIVERY_PROBLEM',
        'QUALITY_PENDING_REVIEW'
    )
);

INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'quality_files',
        'file của hồ sơ chất lượng append-only: bản thân đã là nhật ký (người, thời điểm)'
    )
ON CONFLICT (table_name) DO NOTHING;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
