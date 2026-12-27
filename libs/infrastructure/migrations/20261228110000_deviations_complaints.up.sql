CREATE TABLE IF NOT EXISTS
    deviations (
        id UUID NOT NULL DEFAULT uuidv7 (),
        doc_number VARCHAR(50) NOT NULL,
        revision INTEGER NOT NULL DEFAULT 1,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        area VARCHAR(20) NOT NULL,
        severity VARCHAR(20) NOT NULL,
        title VARCHAR(255) NOT NULL,
        occurred_on DATE NOT NULL,
        description VARCHAR(2000) NOT NULL,
        order_id UUID,
        containment VARCHAR(2000),
        impact VARCHAR(2000),
        root_cause VARCHAR(2000),
        corrective_action VARCHAR(2000),
        preventive_action VARCHAR(2000),
        disposition VARCHAR(20),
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
        CONSTRAINT pk_deviations PRIMARY KEY (id),
        CONSTRAINT uq_deviations_number UNIQUE (doc_number),
        CONSTRAINT chk_deviations_status CHECK (status IN ('DRAFT', 'SUBMITTED', 'APPROVED', 'CANCELLED')),
        CONSTRAINT chk_deviations_submitted CHECK (
            (submitted_at IS NULL) = (submitted_by IS NULL)
            AND (status IN ('SUBMITTED', 'APPROVED')) = (submitted_at IS NOT NULL)
        ),
        CONSTRAINT chk_deviations_approved CHECK (
            (approved_at IS NULL) = (approved_by IS NULL)
            AND (status = 'APPROVED') = (approved_at IS NOT NULL)
        ),
        CONSTRAINT chk_deviations_approver CHECK (
            approved_by <> created_by
            AND approved_by <> submitted_by
        ),
        CONSTRAINT chk_deviations_cancelled CHECK (
            (cancelled_at IS NULL) = (cancelled_by IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        ),
        CONSTRAINT chk_deviations_area CHECK (area IN ('RECEIVING', 'STORAGE', 'PRODUCTION', 'TESTING', 'EQUIPMENT', 'OTHER')),
        CONSTRAINT chk_deviations_severity CHECK (severity IN ('MINOR', 'MAJOR', 'CRITICAL')),
        CONSTRAINT chk_deviations_disposition CHECK (disposition IN ('ACCEPT', 'REWORK', 'REJECT', 'NOT_APPLICABLE')),
        CONSTRAINT chk_deviations_complete CHECK (
            status IN ('DRAFT', 'CANCELLED')
            OR (
                impact IS NOT NULL
                AND root_cause IS NOT NULL
                AND corrective_action IS NOT NULL
                AND disposition IS NOT NULL
            )
        )
    );

CREATE INDEX IF NOT EXISTS idx_deviations_status ON deviations (status);

ALTER TABLE deviations
ADD CONSTRAINT fk_deviations_order_id FOREIGN KEY (order_id) REFERENCES production_orders (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_deviations_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_deviations_submitted_by FOREIGN KEY (submitted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_deviations_approved_by FOREIGN KEY (approved_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_deviations_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON TABLE deviations IS 'Phiếu sai lệch: mô tả, nguyên nhân, hành động khắc phục và kết luận';

CREATE INDEX IF NOT EXISTS idx_deviations_order_id ON deviations (order_id)
WHERE
    order_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS
    deviation_lots (
        id UUID NOT NULL DEFAULT uuidv7 (),
        deviation_id UUID NOT NULL,
        lot_id UUID NOT NULL,
        CONSTRAINT pk_deviation_lots PRIMARY KEY (id),
        CONSTRAINT uq_deviation_lots_lot UNIQUE (deviation_id, lot_id)
    );

CREATE INDEX IF NOT EXISTS idx_deviation_lots_lot_id ON deviation_lots (lot_id);

ALTER TABLE deviation_lots
ADD CONSTRAINT fk_deviation_lots_deviation_id FOREIGN KEY (deviation_id) REFERENCES deviations (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_deviation_lots_lot_id FOREIGN KEY (lot_id) REFERENCES lots (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON TABLE deviation_lots IS 'Các lô bị ảnh hưởng của phiếu sai lệch';

CREATE
OR REPLACE FUNCTION protect_deviation_lots () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_deviation UUID := CASE WHEN TG_OP = 'DELETE' THEN OLD.deviation_id ELSE NEW.deviation_id END;
BEGIN
    IF EXISTS (SELECT 1 FROM deviations WHERE id = v_deviation AND status <> 'DRAFT') THEN
        RAISE EXCEPTION 'các lô của phiếu sai lệch chỉ sửa được khi phiếu đang xử lý'
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_deviation_lots_locked';
    END IF;
    RETURN CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
END;
$$;

CREATE TRIGGER trg_deviation_lots_locked BEFORE INSERT
OR
UPDATE
OR DELETE ON deviation_lots FOR EACH ROW
EXECUTE FUNCTION protect_deviation_lots ();

CREATE
OR REPLACE FUNCTION lot_deviation_state (p_lot_id UUID) RETURNS VARCHAR LANGUAGE sql STABLE AS $$
    SELECT CASE
        WHEN count(*) = 0 THEN 'NOT_NEEDED'
        WHEN bool_or(d.status <> 'APPROVED') THEN 'MISSING'
        WHEN bool_or(d.disposition = 'REJECT') THEN 'FAILED'
        ELSE 'OK'
    END
    FROM deviations d
    WHERE d.status <> 'CANCELLED'
      AND (
          EXISTS (SELECT 1 FROM deviation_lots x WHERE x.deviation_id = d.id AND x.lot_id = p_lot_id)
          OR d.order_id = (SELECT l.production_order_id FROM lots l WHERE l.id = p_lot_id)
      )
$$;

CREATE TABLE IF NOT EXISTS
    complaints (
        id UUID NOT NULL DEFAULT uuidv7 (),
        doc_number VARCHAR(50) NOT NULL,
        revision INTEGER NOT NULL DEFAULT 1,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        severity VARCHAR(20) NOT NULL,
        title VARCHAR(255) NOT NULL,
        received_on DATE NOT NULL,
        customer_id UUID,
        contact VARCHAR(500),
        item_id UUID,
        lot_id UUID,
        qty_text VARCHAR(100),
        description VARCHAR(2000) NOT NULL,
        investigation VARCHAR(2000),
        justified BOOLEAN,
        root_cause VARCHAR(2000),
        corrective_action VARCHAR(2000),
        recall_needed BOOLEAN,
        reply VARCHAR(2000),
        replied_on DATE,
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
        CONSTRAINT pk_complaints PRIMARY KEY (id),
        CONSTRAINT uq_complaints_number UNIQUE (doc_number),
        CONSTRAINT chk_complaints_status CHECK (status IN ('DRAFT', 'SUBMITTED', 'APPROVED', 'CANCELLED')),
        CONSTRAINT chk_complaints_submitted CHECK (
            (submitted_at IS NULL) = (submitted_by IS NULL)
            AND (status IN ('SUBMITTED', 'APPROVED')) = (submitted_at IS NOT NULL)
        ),
        CONSTRAINT chk_complaints_approved CHECK (
            (approved_at IS NULL) = (approved_by IS NULL)
            AND (status = 'APPROVED') = (approved_at IS NOT NULL)
        ),
        CONSTRAINT chk_complaints_approver CHECK (
            approved_by <> created_by
            AND approved_by <> submitted_by
        ),
        CONSTRAINT chk_complaints_cancelled CHECK (
            (cancelled_at IS NULL) = (cancelled_by IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        ),
        CONSTRAINT chk_complaints_severity CHECK (severity IN ('MINOR', 'MAJOR', 'CRITICAL')),
        CONSTRAINT chk_complaints_source CHECK (customer_id IS NOT NULL OR contact IS NOT NULL),
        CONSTRAINT chk_complaints_replied CHECK (replied_on >= received_on),
        CONSTRAINT chk_complaints_complete CHECK (
            status IN ('DRAFT', 'CANCELLED')
            OR (
                investigation IS NOT NULL
                AND justified IS NOT NULL
                AND corrective_action IS NOT NULL
                AND recall_needed IS NOT NULL
                AND reply IS NOT NULL
                AND replied_on IS NOT NULL
            )
        )
    );

CREATE INDEX IF NOT EXISTS idx_complaints_status ON complaints (status);

ALTER TABLE complaints
ADD CONSTRAINT fk_complaints_customer_id FOREIGN KEY (customer_id) REFERENCES customers (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_complaints_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_complaints_lot_id FOREIGN KEY (lot_id) REFERENCES lots (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_complaints_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_complaints_submitted_by FOREIGN KEY (submitted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_complaints_approved_by FOREIGN KEY (approved_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_complaints_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON TABLE complaints IS 'Khiếu nại của khách: điều tra, kết luận và trả lời';

CREATE INDEX IF NOT EXISTS idx_complaints_customer_id ON complaints (customer_id)
WHERE
    customer_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_complaints_item_id ON complaints (item_id)
WHERE
    item_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_complaints_lot_id ON complaints (lot_id)
WHERE
    lot_id IS NOT NULL;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
