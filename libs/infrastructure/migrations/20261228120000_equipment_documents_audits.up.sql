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
        'INTERNAL_AUDIT',
        'TRAINING'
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
        'INTERNAL_AUDIT',
        'TRAINING'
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
            'CONTROLLED_DOCUMENT',
            'INTERNAL_AUDIT',
            'TRAINING'
        )
    )
);

CREATE TABLE IF NOT EXISTS
    controlled_documents (
        id UUID NOT NULL DEFAULT uuidv7 (),
        doc_number VARCHAR(50) NOT NULL,
        revision INTEGER NOT NULL DEFAULT 1,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        code VARCHAR(50) NOT NULL,
        version INTEGER NOT NULL,
        category VARCHAR(20) NOT NULL,
        title VARCHAR(255) NOT NULL,
        owner VARCHAR(255),
        change_summary VARCHAR(2000),
        effective_on DATE,
        review_on DATE,
        training_required BOOLEAN NOT NULL DEFAULT TRUE,
        superseded_at TIMESTAMPTZ (3),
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
        CONSTRAINT pk_controlled_documents PRIMARY KEY (id),
        CONSTRAINT uq_controlled_documents_number UNIQUE (doc_number),
        CONSTRAINT chk_controlled_documents_status CHECK (status IN ('DRAFT', 'SUBMITTED', 'APPROVED', 'CANCELLED')),
        CONSTRAINT chk_controlled_documents_submitted CHECK (
            (submitted_at IS NULL) = (submitted_by IS NULL)
            AND (status IN ('SUBMITTED', 'APPROVED')) = (submitted_at IS NOT NULL)
        ),
        CONSTRAINT chk_controlled_documents_approved CHECK (
            (approved_at IS NULL) = (approved_by IS NULL)
            AND (status = 'APPROVED') = (approved_at IS NOT NULL)
        ),
        CONSTRAINT chk_controlled_documents_approver CHECK (
            approved_by <> created_by
            AND approved_by <> submitted_by
        ),
        CONSTRAINT chk_controlled_documents_cancelled CHECK (
            (cancelled_at IS NULL) = (cancelled_by IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        ),
        CONSTRAINT chk_controlled_documents_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._/-]*$'),
        CONSTRAINT chk_controlled_documents_version CHECK (version > 0),
        CONSTRAINT chk_controlled_documents_category CHECK (category IN ('SOP', 'INSTRUCTION', 'FORM', 'POLICY', 'OTHER')),
        CONSTRAINT chk_controlled_documents_review CHECK (review_on > effective_on),
        CONSTRAINT chk_controlled_documents_superseded CHECK (superseded_at IS NULL OR status = 'APPROVED'),
        CONSTRAINT chk_controlled_documents_complete CHECK (
            status IN ('DRAFT', 'CANCELLED')
            OR (
                change_summary IS NOT NULL
                AND effective_on IS NOT NULL
            )
        )
    );

CREATE INDEX IF NOT EXISTS idx_controlled_documents_status ON controlled_documents (status);

ALTER TABLE controlled_documents
ADD CONSTRAINT fk_controlled_documents_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_controlled_documents_submitted_by FOREIGN KEY (submitted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_controlled_documents_approved_by FOREIGN KEY (approved_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_controlled_documents_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON TABLE controlled_documents IS 'Tài liệu kiểm soát: mỗi dòng là một phiên bản';

ALTER TABLE controlled_documents
ADD CONSTRAINT uq_controlled_documents_version UNIQUE (code, version);

CREATE UNIQUE INDEX IF NOT EXISTS uq_controlled_documents_open ON controlled_documents (code)
WHERE
    status IN ('DRAFT', 'SUBMITTED');

CREATE TABLE IF NOT EXISTS
    training_records (
        id UUID NOT NULL DEFAULT uuidv7 (),
        doc_number VARCHAR(50) NOT NULL,
        revision INTEGER NOT NULL DEFAULT 1,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        title VARCHAR(255) NOT NULL,
        held_on DATE NOT NULL,
        trainer VARCHAR(255),
        controlled_document_id UUID,
        content VARCHAR(2000),
        assessment VARCHAR(1000),
        attendees JSONB NOT NULL DEFAULT '[]',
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
        CONSTRAINT pk_training_records PRIMARY KEY (id),
        CONSTRAINT uq_training_records_number UNIQUE (doc_number),
        CONSTRAINT chk_training_records_status CHECK (status IN ('DRAFT', 'SUBMITTED', 'APPROVED', 'CANCELLED')),
        CONSTRAINT chk_training_records_submitted CHECK (
            (submitted_at IS NULL) = (submitted_by IS NULL)
            AND (status IN ('SUBMITTED', 'APPROVED')) = (submitted_at IS NOT NULL)
        ),
        CONSTRAINT chk_training_records_approved CHECK (
            (approved_at IS NULL) = (approved_by IS NULL)
            AND (status = 'APPROVED') = (approved_at IS NOT NULL)
        ),
        CONSTRAINT chk_training_records_approver CHECK (
            approved_by <> created_by
            AND approved_by <> submitted_by
        ),
        CONSTRAINT chk_training_records_cancelled CHECK (
            (cancelled_at IS NULL) = (cancelled_by IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        ),
        CONSTRAINT chk_training_records_attendees CHECK (jsonb_typeof(attendees) = 'array'),
        CONSTRAINT chk_training_records_complete CHECK (
            status IN ('DRAFT', 'CANCELLED')
            OR (
                trainer IS NOT NULL
                AND content IS NOT NULL
                AND jsonb_array_length(attendees) > 0
            )
        )
    );

CREATE INDEX IF NOT EXISTS idx_training_records_status ON training_records (status);

ALTER TABLE training_records
ADD CONSTRAINT fk_training_records_controlled_document_id FOREIGN KEY (controlled_document_id) REFERENCES controlled_documents (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_training_records_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_training_records_submitted_by FOREIGN KEY (submitted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_training_records_approved_by FOREIGN KEY (approved_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_training_records_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON TABLE training_records IS 'Hồ sơ đào tạo: nội dung, người dự và kết quả từng người';

CREATE INDEX IF NOT EXISTS idx_training_records_document ON training_records (controlled_document_id)
WHERE
    controlled_document_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS
    internal_audits (
        id UUID NOT NULL DEFAULT uuidv7 (),
        doc_number VARCHAR(50) NOT NULL,
        revision INTEGER NOT NULL DEFAULT 1,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        title VARCHAR(255) NOT NULL,
        scope VARCHAR(2000) NOT NULL,
        planned_on DATE NOT NULL,
        held_on DATE,
        auditors VARCHAR(500),
        findings JSONB NOT NULL DEFAULT '[]',
        conclusion VARCHAR(2000),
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
        CONSTRAINT pk_internal_audits PRIMARY KEY (id),
        CONSTRAINT uq_internal_audits_number UNIQUE (doc_number),
        CONSTRAINT chk_internal_audits_status CHECK (status IN ('DRAFT', 'SUBMITTED', 'APPROVED', 'CANCELLED')),
        CONSTRAINT chk_internal_audits_submitted CHECK (
            (submitted_at IS NULL) = (submitted_by IS NULL)
            AND (status IN ('SUBMITTED', 'APPROVED')) = (submitted_at IS NOT NULL)
        ),
        CONSTRAINT chk_internal_audits_approved CHECK (
            (approved_at IS NULL) = (approved_by IS NULL)
            AND (status = 'APPROVED') = (approved_at IS NOT NULL)
        ),
        CONSTRAINT chk_internal_audits_approver CHECK (
            approved_by <> created_by
            AND approved_by <> submitted_by
        ),
        CONSTRAINT chk_internal_audits_cancelled CHECK (
            (cancelled_at IS NULL) = (cancelled_by IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        ),
        CONSTRAINT chk_internal_audits_findings CHECK (jsonb_typeof(findings) = 'array'),
        CONSTRAINT chk_internal_audits_complete CHECK (
            status IN ('DRAFT', 'CANCELLED')
            OR (
                held_on IS NOT NULL
                AND auditors IS NOT NULL
                AND conclusion IS NOT NULL
            )
        )
    );

CREATE INDEX IF NOT EXISTS idx_internal_audits_status ON internal_audits (status);

ALTER TABLE internal_audits
ADD CONSTRAINT fk_internal_audits_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_internal_audits_submitted_by FOREIGN KEY (submitted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_internal_audits_approved_by FOREIGN KEY (approved_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_internal_audits_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON TABLE internal_audits IS 'Đợt tự kiểm tra nội bộ: phạm vi, điểm phát hiện và khắc phục';

CREATE TABLE IF NOT EXISTS
    equipment (
        id UUID NOT NULL DEFAULT uuidv7 (),
        code VARCHAR(50) NOT NULL,
        name VARCHAR(255) NOT NULL,
        kind VARCHAR(20) NOT NULL,
        location VARCHAR(255),
        model VARCHAR(255),
        serial_no VARCHAR(100),
        limits VARCHAR(500),
        calibration_days INTEGER,
        maintenance_days INTEGER,
        notes VARCHAR(2000),
        is_active BOOLEAN NOT NULL DEFAULT TRUE,
        revision INTEGER NOT NULL DEFAULT 1,
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_equipment PRIMARY KEY (id),
        CONSTRAINT uq_equipment_code UNIQUE (code),
        CONSTRAINT chk_equipment_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._/-]*$'),
        CONSTRAINT chk_equipment_kind CHECK (kind IN ('MACHINE', 'INSTRUMENT', 'ROOM', 'UTILITY', 'OTHER')),
        CONSTRAINT chk_equipment_calibration_days CHECK (calibration_days BETWEEN 1 AND 3650),
        CONSTRAINT chk_equipment_maintenance_days CHECK (maintenance_days BETWEEN 1 AND 3650)
    );

ALTER TABLE equipment
ADD CONSTRAINT fk_equipment_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON TABLE equipment IS 'Máy, dụng cụ đo, phòng và hệ thống phụ trợ';

CREATE TABLE IF NOT EXISTS
    equipment_logs (
        id UUID NOT NULL DEFAULT uuidv7 (),
        equipment_id UUID NOT NULL,
        kind VARCHAR(20) NOT NULL,
        performed_at TIMESTAMPTZ (3) NOT NULL,
        details VARCHAR(2000) NOT NULL,
        reading VARCHAR(255),
        passed BOOLEAN NOT NULL,
        next_due_on DATE,
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        checked_by UUID,
        checked_at TIMESTAMPTZ (3),
        CONSTRAINT pk_equipment_logs PRIMARY KEY (id),
        CONSTRAINT chk_equipment_logs_kind CHECK (
            kind IN (
                'CLEANING',
                'MONITORING',
                'CALIBRATION',
                'MAINTENANCE',
                'REPAIR'
            )
        ),
        CONSTRAINT chk_equipment_logs_next_due CHECK (
            next_due_on IS NULL
            OR (
                kind IN ('CALIBRATION', 'MAINTENANCE')
                AND passed
            )
        ),
        CONSTRAINT chk_equipment_logs_checked CHECK (
            (checked_at IS NULL) = (checked_by IS NULL)
            AND checked_by <> created_by
        )
    );

CREATE INDEX IF NOT EXISTS idx_equipment_logs_equipment ON equipment_logs (equipment_id, kind, performed_at DESC);

ALTER TABLE equipment_logs
ADD CONSTRAINT fk_equipment_logs_equipment_id FOREIGN KEY (equipment_id) REFERENCES equipment (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_equipment_logs_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_equipment_logs_checked_by FOREIGN KEY (checked_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON TABLE equipment_logs IS 'Nhật ký vệ sinh, theo dõi, hiệu chuẩn, bảo trì, sửa chữa của thiết bị; chỉ thêm và ký kiểm, không sửa';

CREATE
OR REPLACE FUNCTION protect_equipment_logs () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE'
       AND OLD.checked_at IS NULL
       AND to_jsonb(NEW) - 'checked_at' - 'checked_by' = to_jsonb(OLD) - 'checked_at' - 'checked_by' THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'nhật ký thiết bị chỉ được thêm và ký kiểm một lần'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_equipment_logs_append_only';
END;
$$;

CREATE TRIGGER trg_equipment_logs_append_only BEFORE
UPDATE
OR DELETE ON equipment_logs FOR EACH ROW
EXECUTE FUNCTION protect_equipment_logs ();

CREATE
OR REPLACE FUNCTION equipment_due_on (p_equipment_id UUID, p_kind VARCHAR) RETURNS DATE LANGUAGE sql STABLE AS $$
    SELECT CASE
        WHEN (CASE p_kind WHEN 'CALIBRATION' THEN e.calibration_days ELSE e.maintenance_days END) IS NULL THEN NULL
        ELSE COALESCE((
            SELECT g.next_due_on FROM equipment_logs g
            WHERE g.equipment_id = e.id AND g.kind = p_kind AND g.passed
            ORDER BY g.performed_at DESC, g.id DESC LIMIT 1
        ), (e.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE)
    END
    FROM equipment e WHERE e.id = p_equipment_id
$$;

CREATE
OR REPLACE FUNCTION equipment_faulty (p_equipment_id UUID) RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT 1 FROM (
            SELECT DISTINCT ON (g.kind) g.passed FROM equipment_logs g
            WHERE g.equipment_id = p_equipment_id
            ORDER BY g.kind, g.performed_at DESC, g.id DESC
        ) x WHERE NOT x.passed
    )
$$;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
