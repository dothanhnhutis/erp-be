CREATE TABLE IF NOT EXISTS
    stock_count_packages (
        id UUID NOT NULL DEFAULT uuidv7 (),
        count_id UUID NOT NULL,
        count_line_id UUID NOT NULL,
        package_id UUID NOT NULL,
        qty_base NUMERIC(18, 6) NOT NULL,
        scanned_by UUID NOT NULL,
        scanned_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_count_packages PRIMARY KEY (id),
        CONSTRAINT uq_stock_count_packages_count_id_package_id UNIQUE (count_id, package_id),
        CONSTRAINT chk_stock_count_packages_qty_base CHECK (qty_base > 0)
    );

CREATE INDEX IF NOT EXISTS idx_stock_count_packages_count_line_id ON stock_count_packages (count_line_id);

CREATE INDEX IF NOT EXISTS idx_stock_count_packages_package_id ON stock_count_packages (package_id);

ALTER TABLE stock_count_packages
ADD CONSTRAINT fk_stock_count_packages_count_id FOREIGN KEY (count_id) REFERENCES stock_counts (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_count_packages
ADD CONSTRAINT fk_stock_count_packages_count_line_id FOREIGN KEY (count_line_id) REFERENCES stock_count_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_count_packages
ADD CONSTRAINT fk_stock_count_packages_package_id FOREIGN KEY (package_id) REFERENCES packages (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_count_packages
ADD CONSTRAINT fk_stock_count_packages_scanned_by FOREIGN KEY (scanned_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
