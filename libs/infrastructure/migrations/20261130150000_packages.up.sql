CREATE TABLE IF NOT EXISTS
    packages (
        id UUID NOT NULL DEFAULT uuidv7 (),
        package_code VARCHAR(60) NOT NULL,
        lot_id UUID NOT NULL,
        item_id UUID NOT NULL,
        seq_no INT NOT NULL,
        qty_base NUMERIC(18, 6) NOT NULL,
        status VARCHAR(10) NOT NULL DEFAULT 'ACTIVE',
        gr_line_id UUID,
        opening_line_id UUID,
        created_by UUID NOT NULL,
        voided_at TIMESTAMPTZ (3),
        voided_by UUID,
        void_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_packages PRIMARY KEY (id),
        CONSTRAINT uq_packages_package_code UNIQUE (package_code),
        CONSTRAINT uq_packages_lot_id_seq_no UNIQUE (lot_id, seq_no),
        CONSTRAINT chk_packages_package_code CHECK (package_code ~ '^[A-Z0-9][A-Z0-9._/-]*$'),
        CONSTRAINT chk_packages_seq_no CHECK (seq_no > 0),
        CONSTRAINT chk_packages_qty_base CHECK (qty_base > 0),
        CONSTRAINT chk_packages_status CHECK (status IN ('ACTIVE', 'VOID')),
        CONSTRAINT chk_packages_source CHECK (num_nonnulls (gr_line_id, opening_line_id) <= 1),
        CONSTRAINT chk_packages_voided CHECK (
            (voided_at IS NULL) = (voided_by IS NULL)
            AND (voided_at IS NULL) = (void_reason IS NULL)
            AND (status = 'VOID') = (voided_at IS NOT NULL)
        )
    );

ALTER TABLE packages
ADD CONSTRAINT fk_packages_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE packages
ADD CONSTRAINT fk_packages_gr_line_id FOREIGN KEY (gr_line_id) REFERENCES goods_receipt_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE packages
ADD CONSTRAINT fk_packages_opening_line_id FOREIGN KEY (opening_line_id) REFERENCES stock_opening_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE packages
ADD CONSTRAINT fk_packages_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE packages
ADD CONSTRAINT fk_packages_voided_by FOREIGN KEY (voided_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE TABLE IF NOT EXISTS
    label_prints (
        id UUID NOT NULL DEFAULT uuidv7 (),
        label_kind VARCHAR(20) NOT NULL,
        package_id UUID,
        lot_id UUID,
        storage_bin_id UUID,
        lot_status VARCHAR(20),
        copies INT NOT NULL,
        is_reprint BOOLEAN NOT NULL,
        reason VARCHAR(500),
        printed_by UUID NOT NULL,
        printed_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_label_prints PRIMARY KEY (id),
        CONSTRAINT chk_label_prints_kind CHECK (label_kind IN ('PACKAGE', 'LOT_STATUS', 'BIN')),
        CONSTRAINT chk_label_prints_target CHECK (
            num_nonnulls (package_id, lot_id, storage_bin_id) = 1
            AND CASE label_kind
                WHEN 'PACKAGE' THEN package_id IS NOT NULL
                WHEN 'LOT_STATUS' THEN lot_id IS NOT NULL
                ELSE storage_bin_id IS NOT NULL
            END
        ),
        CONSTRAINT chk_label_prints_lot_status CHECK (
            (label_kind = 'LOT_STATUS') = (lot_status IS NOT NULL)
            AND (
                lot_status IS NULL
                OR lot_status IN ('QUARANTINE', 'RELEASED', 'REJECTED')
            )
        ),
        CONSTRAINT chk_label_prints_copies CHECK (copies BETWEEN 1 AND 100),
        CONSTRAINT chk_label_prints_reason CHECK (
            (
                reason IS NULL
                OR btrim(reason) <> ''
            )
            AND (
                NOT is_reprint
                OR reason IS NOT NULL
            )
        )
    );

CREATE INDEX IF NOT EXISTS idx_label_prints_package_id ON label_prints (package_id)
WHERE
    package_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_label_prints_lot_id ON label_prints (lot_id, lot_status)
WHERE
    lot_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_label_prints_storage_bin_id ON label_prints (storage_bin_id)
WHERE
    storage_bin_id IS NOT NULL;

ALTER TABLE label_prints
ADD CONSTRAINT fk_label_prints_package_id FOREIGN KEY (package_id) REFERENCES packages (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE label_prints
ADD CONSTRAINT fk_label_prints_lot_id FOREIGN KEY (lot_id) REFERENCES lots (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE label_prints
ADD CONSTRAINT fk_label_prints_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE label_prints
ADD CONSTRAINT fk_label_prints_printed_by FOREIGN KEY (printed_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION protect_label_prints () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'nhật ký in nhãn chỉ được ghi thêm'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_label_prints_append_only';
END;
$$;

CREATE TRIGGER trg_label_prints_append_only BEFORE
UPDATE
OR DELETE ON label_prints FOR EACH ROW
EXECUTE FUNCTION protect_label_prints ();

INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'label_prints',
        'nhật ký in nhãn append-only: bản thân đã là nhật ký (người, thời điểm, lý do in lại)'
    )
ON CONFLICT (table_name) DO NOTHING;

ALTER TABLE stock_opening_lines
ADD COLUMN IF NOT EXISTS package_count INT;

ALTER TABLE stock_opening_lines
ADD CONSTRAINT chk_stock_opening_lines_package_count CHECK (
    package_count IS NULL
    OR package_count > 0
);

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
