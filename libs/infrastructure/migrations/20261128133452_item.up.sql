CREATE TABLE IF NOT EXISTS
    uoms (
        id UUID NOT NULL DEFAULT uuidv7 (),
        code VARCHAR(20) NOT NULL,
        name VARCHAR(100) NOT NULL,
        dimension VARCHAR(10) NOT NULL,
        ratio_to_anchor NUMERIC(18, 6),
        is_system BOOLEAN NOT NULL DEFAULT FALSE,
        is_active BOOLEAN NOT NULL DEFAULT TRUE,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_uoms PRIMARY KEY (id),
        CONSTRAINT uq_uoms_code UNIQUE (code),
        CONSTRAINT chk_uoms_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._-]*$'),
        CONSTRAINT chk_uoms_dimension CHECK (
            dimension IN ('MASS', 'VOLUME', 'LENGTH', 'COUNT', 'PACK')
        ),
        CONSTRAINT chk_uoms_ratio_to_anchor CHECK (
            (
                dimension = 'PACK'
                AND ratio_to_anchor IS NULL
            )
            OR (
                dimension <> 'PACK'
                AND ratio_to_anchor IS NOT NULL
                AND ratio_to_anchor > 0
            )
        )
    );

CREATE TABLE IF NOT EXISTS
    items (
        id UUID NOT NULL DEFAULT uuidv7 (),
        code VARCHAR(40) NOT NULL,
        name VARCHAR(255) NOT NULL,
        alias VARCHAR(255),
        item_type VARCHAR(20) NOT NULL,
        base_uom_id UUID NOT NULL,
        is_lot_managed BOOLEAN NOT NULL DEFAULT TRUE,
        requires_qc BOOLEAN NOT NULL DEFAULT TRUE,
        is_stock_tracked BOOLEAN NOT NULL DEFAULT TRUE,
        is_active BOOLEAN NOT NULL DEFAULT TRUE,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_items PRIMARY KEY (id),
        CONSTRAINT uq_items_code UNIQUE (code),
        CONSTRAINT chk_items_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._-]*$'),
        CONSTRAINT chk_items_untracked_no_lot_qc CHECK (
            is_stock_tracked
            OR (
                NOT is_lot_managed
                AND NOT requires_qc
            )
        ),
        CONSTRAINT chk_items_item_type CHECK (
            item_type IN (
                'RAW_MATERIAL',
                'PACKAGING',
                'FINISHED_GOOD',
                'SEMI_FINISHED',
                'SOLVENT'
            )
        )
    );

CREATE TABLE IF NOT EXISTS
    item_uom_conversions (
        item_id UUID NOT NULL,
        uom_id UUID NOT NULL,
        factor_to_base NUMERIC(18, 6) NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_item_uom_conversions PRIMARY KEY (item_id, uom_id),
        CONSTRAINT chk_item_uom_conversions_factor_to_base CHECK (factor_to_base > 0)
    );

ALTER TABLE items
ADD CONSTRAINT fk_items_base_uom_id FOREIGN KEY (base_uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE item_uom_conversions
ADD CONSTRAINT fk_item_uom_conversions_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE item_uom_conversions
ADD CONSTRAINT fk_item_uom_conversions_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION protect_system_uoms () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF NOT OLD.is_system THEN
        IF TG_OP = 'UPDATE' AND NEW.is_system THEN
            RAISE EXCEPTION 'không thể biến đơn vị do người dùng tạo thành đơn vị hệ thống (đơn vị %)', OLD.code
                USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_uoms_system_protected';
        END IF;
        IF TG_OP = 'DELETE' THEN
            RETURN OLD;
        END IF;
        RETURN NEW;
    END IF;

    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'không thể xoá đơn vị hệ thống %', OLD.code
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_uoms_system_protected';
    END IF;

    IF NEW.is_system IS DISTINCT FROM OLD.is_system
        OR NEW.code IS DISTINCT FROM OLD.code
        OR NEW.dimension IS DISTINCT FROM OLD.dimension
        OR NEW.ratio_to_anchor IS DISTINCT FROM OLD.ratio_to_anchor THEN
        RAISE EXCEPTION 'không thể đổi mã, nhóm hoặc tỉ lệ của đơn vị hệ thống %', OLD.code
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_uoms_system_protected';
    END IF;

    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_uoms_protect_system BEFORE
UPDATE
OR DELETE ON uoms FOR EACH ROW
EXECUTE FUNCTION protect_system_uoms ();

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
