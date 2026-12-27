CREATE TABLE IF NOT EXISTS
    bom_steps (
        id UUID NOT NULL DEFAULT uuidv7 (),
        bom_id UUID NOT NULL,
        line_no INTEGER NOT NULL,
        section VARCHAR(20) NOT NULL,
        name VARCHAR(255) NOT NULL,
        method VARCHAR(255),
        kind VARCHAR(20) NOT NULL,
        min_value NUMERIC(18, 6),
        max_value NUMERIC(18, 6),
        unit VARCHAR(50),
        expected VARCHAR(500),
        CONSTRAINT pk_bom_steps PRIMARY KEY (id),
        CONSTRAINT uq_bom_steps_line UNIQUE (bom_id, line_no),
        CONSTRAINT chk_bom_steps_section CHECK (section IN ('CLEARANCE', 'STEP', 'IN_PROCESS')),
        CONSTRAINT chk_bom_steps_kind CHECK (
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

ALTER TABLE bom_steps
ADD CONSTRAINT fk_bom_steps_bom_id FOREIGN KEY (bom_id) REFERENCES boms (id) ON DELETE CASCADE ON UPDATE CASCADE;

COMMENT ON TABLE bom_steps IS 'Các bước của hồ sơ lô gốc, duyệt cùng công thức';

CREATE
OR REPLACE FUNCTION protect_bom_steps () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_bom UUID := CASE WHEN TG_OP = 'DELETE' THEN OLD.bom_id ELSE NEW.bom_id END;
BEGIN
    IF EXISTS (SELECT 1 FROM boms WHERE id = v_bom AND (status <> 'DRAFT' OR submitted_at IS NOT NULL)) THEN
        RAISE EXCEPTION 'các bước sản xuất chỉ sửa được khi công thức còn nháp'
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_bom_steps_locked';
    END IF;
    RETURN CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
END;
$$;

CREATE TRIGGER trg_bom_steps_locked BEFORE INSERT
OR
UPDATE
OR DELETE ON bom_steps FOR EACH ROW
EXECUTE FUNCTION protect_bom_steps ();

CREATE TABLE IF NOT EXISTS
    batch_records (
        id UUID NOT NULL DEFAULT uuidv7 (),
        record_number VARCHAR(50) NOT NULL,
        order_id UUID NOT NULL,
        revision INTEGER NOT NULL DEFAULT 1,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        notes VARCHAR(2000),
        yield_notes VARCHAR(1000),
        review_notes VARCHAR(1000),
        created_by UUID NOT NULL,
        submitted_by UUID,
        submitted_at TIMESTAMPTZ (3),
        approved_by UUID,
        approved_at TIMESTAMPTZ (3),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_batch_records PRIMARY KEY (id),
        CONSTRAINT uq_batch_records_number UNIQUE (record_number),
        CONSTRAINT uq_batch_records_order_id UNIQUE (order_id),
        CONSTRAINT chk_batch_records_status CHECK (status IN ('DRAFT', 'SUBMITTED', 'APPROVED')),
        CONSTRAINT chk_batch_records_submitted CHECK (
            (submitted_at IS NULL) = (submitted_by IS NULL)
            AND (status = 'DRAFT') = (submitted_at IS NULL)
        ),
        CONSTRAINT chk_batch_records_approved CHECK (
            (approved_at IS NULL) = (approved_by IS NULL)
            AND (status = 'APPROVED') = (approved_at IS NOT NULL)
        ),
        CONSTRAINT chk_batch_records_approver CHECK (
            approved_by <> created_by
            AND approved_by <> submitted_by
        )
    );

CREATE INDEX IF NOT EXISTS idx_batch_records_status ON batch_records (status);

ALTER TABLE batch_records
ADD CONSTRAINT fk_batch_records_order_id FOREIGN KEY (order_id) REFERENCES production_orders (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_batch_records_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_batch_records_submitted_by FOREIGN KEY (submitted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_batch_records_approved_by FOREIGN KEY (approved_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON TABLE batch_records IS 'Hồ sơ lô sản xuất, mỗi lệnh sản xuất một hồ sơ';

CREATE TABLE IF NOT EXISTS
    batch_record_steps (
        id UUID NOT NULL DEFAULT uuidv7 (),
        record_id UUID NOT NULL,
        line_no INTEGER NOT NULL,
        section VARCHAR(20) NOT NULL,
        name VARCHAR(255) NOT NULL,
        method VARCHAR(255),
        kind VARCHAR(20) NOT NULL,
        min_value NUMERIC(18, 6),
        max_value NUMERIC(18, 6),
        unit VARCHAR(50),
        expected VARCHAR(500),
        from_bom BOOLEAN NOT NULL,
        value NUMERIC(18, 6),
        observed VARCHAR(500),
        passed BOOLEAN,
        equipment VARCHAR(255),
        started_at TIMESTAMPTZ (3),
        ended_at TIMESTAMPTZ (3),
        done_by UUID,
        done_at TIMESTAMPTZ (3),
        checked_by UUID,
        checked_at TIMESTAMPTZ (3),
        correction_reason VARCHAR(1000),
        CONSTRAINT pk_batch_record_steps PRIMARY KEY (id),
        CONSTRAINT uq_batch_record_steps_line UNIQUE (record_id, line_no),
        CONSTRAINT chk_batch_record_steps_done CHECK (
            (done_at IS NULL) = (done_by IS NULL)
            AND (done_at IS NULL) = (passed IS NULL)
            AND (
                passed IS NULL
                OR passed
                OR observed IS NOT NULL
            )
        ),
        CONSTRAINT chk_batch_record_steps_value CHECK (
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
        ),
        CONSTRAINT chk_batch_record_steps_checked CHECK (
            (checked_at IS NULL) = (checked_by IS NULL)
            AND (
                checked_at IS NULL
                OR done_at IS NOT NULL
            )
        ),
        CONSTRAINT chk_batch_record_steps_checker CHECK (checked_by <> done_by),
        CONSTRAINT chk_batch_record_steps_times CHECK (ended_at >= started_at),
        CONSTRAINT chk_batch_record_steps_section CHECK (section IN ('CLEARANCE', 'STEP', 'IN_PROCESS')),
        CONSTRAINT chk_batch_record_steps_kind CHECK (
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

ALTER TABLE batch_record_steps
ADD CONSTRAINT fk_batch_record_steps_record_id FOREIGN KEY (record_id) REFERENCES batch_records (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_batch_record_steps_done_by FOREIGN KEY (done_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_batch_record_steps_checked_by FOREIGN KEY (checked_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON TABLE batch_record_steps IS 'Từng bước của hồ sơ lô: kết quả, người làm, người kiểm';

CREATE
OR REPLACE FUNCTION protect_batch_record_steps () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_record UUID := CASE WHEN TG_OP = 'DELETE' THEN OLD.record_id ELSE NEW.record_id END;
BEGIN
    IF EXISTS (SELECT 1 FROM batch_records WHERE id = v_record AND status <> 'DRAFT') THEN
        RAISE EXCEPTION 'các bước chỉ sửa được khi hồ sơ lô đang ghi'
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_batch_record_steps_locked';
    END IF;
    IF TG_OP = 'DELETE' THEN
        IF OLD.done_at IS NOT NULL OR OLD.from_bom THEN
            RAISE EXCEPTION 'không xoá được bước đã ghi hoặc bước của công thức'
                USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_batch_record_steps_kept';
        END IF;
        RETURN OLD;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_batch_record_steps_locked BEFORE INSERT
OR
UPDATE
OR DELETE ON batch_record_steps FOR EACH ROW
EXECUTE FUNCTION protect_batch_record_steps ();

CREATE
OR REPLACE FUNCTION lot_batch_record_state (p_lot_id UUID) RETURNS VARCHAR LANGUAGE sql STABLE AS $$
    SELECT CASE
        WHEN l.production_order_id IS NULL THEN 'NOT_NEEDED'
        WHEN EXISTS (
            SELECT 1 FROM batch_records r
            WHERE r.order_id = l.production_order_id AND r.status = 'APPROVED'
        ) THEN 'OK'
        ELSE 'MISSING'
    END
    FROM lots l WHERE l.id = p_lot_id
$$;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
