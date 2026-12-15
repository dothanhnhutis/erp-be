CREATE TABLE IF NOT EXISTS
    stock_openings (
        id UUID NOT NULL DEFAULT uuidv7 (),
        opening_number VARCHAR(20) NOT NULL,
        opening_date DATE NOT NULL,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        notes TEXT,
        created_by UUID NOT NULL,
        posted_at TIMESTAMPTZ (3),
        posted_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_openings PRIMARY KEY (id),
        CONSTRAINT uq_stock_openings_opening_number UNIQUE (opening_number),
        CONSTRAINT chk_stock_openings_status CHECK (status IN ('DRAFT', 'POSTED', 'CANCELLED')),
        CONSTRAINT chk_stock_openings_posted CHECK (
            (posted_by IS NULL) = (posted_at IS NULL)
            AND (status = 'DRAFT') = (posted_at IS NULL)
        ),
        CONSTRAINT chk_stock_openings_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE TABLE IF NOT EXISTS
    stock_opening_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        opening_id UUID NOT NULL,
        line_no INT NOT NULL,
        item_id UUID NOT NULL,
        storage_bin_id UUID NOT NULL,
        uom_id UUID NOT NULL,
        uom_code VARCHAR(20) NOT NULL,
        uom_name VARCHAR(100) NOT NULL,
        conversion_factor NUMERIC(18, 6) NOT NULL,
        qty NUMERIC(15, 3) NOT NULL,
        qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (qty * conversion_factor) STORED,
        lot_code VARCHAR(50),
        vendor_lot_id UUID,
        lot_status VARCHAR(20) NOT NULL DEFAULT 'RELEASED',
        unit_cost_vnd NUMERIC(18, 6) NOT NULL,
        lot_id UUID,
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_opening_lines PRIMARY KEY (id),
        CONSTRAINT uq_stock_opening_lines_opening_id_line_no UNIQUE (opening_id, line_no),
        CONSTRAINT chk_stock_opening_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_stock_opening_lines_qty CHECK (qty > 0),
        CONSTRAINT chk_stock_opening_lines_conversion_factor CHECK (conversion_factor > 0),
        CONSTRAINT chk_stock_opening_lines_lot_code CHECK (
            lot_code IS NULL
            OR lot_code ~ '^[A-Z0-9][A-Z0-9._/-]*$'
        ),
        CONSTRAINT chk_stock_opening_lines_lot_status CHECK (
            lot_status IN ('QUARANTINE', 'RELEASED', 'REJECTED')
        ),
        CONSTRAINT chk_stock_opening_lines_unit_cost_vnd CHECK (unit_cost_vnd >= 0)
    );

CREATE TABLE IF NOT EXISTS
    stock_transfers (
        id UUID NOT NULL DEFAULT uuidv7 (),
        transfer_number VARCHAR(20) NOT NULL,
        transferred_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        reason VARCHAR(255),
        notes TEXT,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        created_by UUID NOT NULL,
        posted_at TIMESTAMPTZ (3),
        posted_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_transfers PRIMARY KEY (id),
        CONSTRAINT uq_stock_transfers_transfer_number UNIQUE (transfer_number),
        CONSTRAINT chk_stock_transfers_status CHECK (status IN ('DRAFT', 'POSTED', 'CANCELLED')),
        CONSTRAINT chk_stock_transfers_posted CHECK (
            (posted_by IS NULL) = (posted_at IS NULL)
            AND (status = 'DRAFT') = (posted_at IS NULL)
        ),
        CONSTRAINT chk_stock_transfers_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE TABLE IF NOT EXISTS
    stock_transfer_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        transfer_id UUID NOT NULL,
        line_no INT NOT NULL,
        item_id UUID NOT NULL,
        lot_id UUID NOT NULL,
        from_bin_id UUID NOT NULL,
        to_bin_id UUID NOT NULL,
        uom_id UUID NOT NULL,
        uom_code VARCHAR(20) NOT NULL,
        uom_name VARCHAR(100) NOT NULL,
        conversion_factor NUMERIC(18, 6) NOT NULL,
        qty NUMERIC(15, 3) NOT NULL,
        qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (qty * conversion_factor) STORED,
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_transfer_lines PRIMARY KEY (id),
        CONSTRAINT uq_stock_transfer_lines_transfer_id_line_no UNIQUE (transfer_id, line_no),
        CONSTRAINT chk_stock_transfer_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_stock_transfer_lines_qty CHECK (qty > 0),
        CONSTRAINT chk_stock_transfer_lines_conversion_factor CHECK (conversion_factor > 0),
        CONSTRAINT chk_stock_transfer_lines_bins_differ CHECK (from_bin_id <> to_bin_id)
    );

CREATE TABLE IF NOT EXISTS
    stock_issues (
        id UUID NOT NULL DEFAULT uuidv7 (),
        issue_number VARCHAR(20) NOT NULL,
        issue_type VARCHAR(20) NOT NULL,
        batch_ref VARCHAR(50),
        vendor_id UUID,
        counterparty VARCHAR(255),
        issued_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        reason VARCHAR(255),
        notes TEXT,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        created_by UUID NOT NULL,
        posted_at TIMESTAMPTZ (3),
        posted_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_issues PRIMARY KEY (id),
        CONSTRAINT uq_stock_issues_issue_number UNIQUE (issue_number),
        CONSTRAINT chk_stock_issues_issue_type CHECK (
            issue_type IN ('PRODUCTION', 'QC_SAMPLE', 'SALE', 'RETURN_VENDOR', 'SCRAP')
        ),
        CONSTRAINT chk_stock_issues_batch_ref CHECK (
            issue_type <> 'PRODUCTION'
            OR COALESCE(btrim(batch_ref), '') <> ''
        ),
        CONSTRAINT chk_stock_issues_return_vendor CHECK (
            issue_type <> 'RETURN_VENDOR'
            OR vendor_id IS NOT NULL
            OR COALESCE(btrim(counterparty), '') <> ''
        ),
        CONSTRAINT chk_stock_issues_status CHECK (status IN ('DRAFT', 'POSTED', 'CANCELLED')),
        CONSTRAINT chk_stock_issues_posted CHECK (
            (posted_by IS NULL) = (posted_at IS NULL)
            AND (status = 'DRAFT') = (posted_at IS NULL)
        ),
        CONSTRAINT chk_stock_issues_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE TABLE IF NOT EXISTS
    stock_issue_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        issue_id UUID NOT NULL,
        line_no INT NOT NULL,
        item_id UUID NOT NULL,
        lot_id UUID NOT NULL,
        storage_bin_id UUID NOT NULL,
        uom_id UUID NOT NULL,
        uom_code VARCHAR(20) NOT NULL,
        uom_name VARCHAR(100) NOT NULL,
        conversion_factor NUMERIC(18, 6) NOT NULL,
        qty NUMERIC(15, 3) NOT NULL,
        qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (qty * conversion_factor) STORED,
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_issue_lines PRIMARY KEY (id),
        CONSTRAINT uq_stock_issue_lines_issue_id_line_no UNIQUE (issue_id, line_no),
        CONSTRAINT chk_stock_issue_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_stock_issue_lines_qty CHECK (qty > 0),
        CONSTRAINT chk_stock_issue_lines_conversion_factor CHECK (conversion_factor > 0)
    );

CREATE TABLE IF NOT EXISTS
    stock_counts (
        id UUID NOT NULL DEFAULT uuidv7 (),
        count_number VARCHAR(20) NOT NULL,
        location_id UUID NOT NULL,
        zone_id UUID,
        storage_bin_id UUID,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        started_at TIMESTAMPTZ (3),
        started_by UUID,
        notes TEXT,
        created_by UUID NOT NULL,
        posted_at TIMESTAMPTZ (3),
        posted_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_counts PRIMARY KEY (id),
        CONSTRAINT uq_stock_counts_count_number UNIQUE (count_number),
        CONSTRAINT chk_stock_counts_scope CHECK (
            storage_bin_id IS NULL
            OR zone_id IS NOT NULL
        ),
        CONSTRAINT chk_stock_counts_status CHECK (
            status IN ('DRAFT', 'COUNTING', 'POSTED', 'CANCELLED')
        ),
        CONSTRAINT chk_stock_counts_started CHECK (
            (started_by IS NULL) = (started_at IS NULL)
            AND CASE status
                WHEN 'DRAFT' THEN started_at IS NULL
                WHEN 'CANCELLED' THEN TRUE
                ELSE started_at IS NOT NULL
            END
        ),
        CONSTRAINT chk_stock_counts_posted CHECK (
            (posted_by IS NULL) = (posted_at IS NULL)
            AND CASE status
                WHEN 'POSTED' THEN posted_at IS NOT NULL
                WHEN 'CANCELLED' THEN TRUE
                ELSE posted_at IS NULL
            END
        ),
        CONSTRAINT chk_stock_counts_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE TABLE IF NOT EXISTS
    stock_count_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        count_id UUID NOT NULL,
        line_no INT NOT NULL,
        item_id UUID NOT NULL,
        lot_id UUID NOT NULL,
        storage_bin_id UUID NOT NULL,
        system_qty_base NUMERIC(18, 6) NOT NULL,
        counted_qty_base NUMERIC(18, 6),
        diff_qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (counted_qty_base - system_qty_base) STORED,
        counted_at TIMESTAMPTZ (3),
        counted_by UUID,
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_count_lines PRIMARY KEY (id),
        CONSTRAINT uq_stock_count_lines_count_id_line_no UNIQUE (count_id, line_no),
        CONSTRAINT uq_stock_count_lines_count_id_lot_bin UNIQUE (count_id, lot_id, storage_bin_id),
        CONSTRAINT chk_stock_count_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_stock_count_lines_system_qty CHECK (system_qty_base >= 0),
        CONSTRAINT chk_stock_count_lines_counted_qty CHECK (
            counted_qty_base IS NULL
            OR counted_qty_base >= 0
        ),
        CONSTRAINT chk_stock_count_lines_counted CHECK (
            (counted_qty_base IS NULL) = (counted_at IS NULL)
            AND (counted_at IS NULL) = (counted_by IS NULL)
        )
    );

CREATE TABLE IF NOT EXISTS
    stock_adjustments (
        id UUID NOT NULL DEFAULT uuidv7 (),
        adjustment_number VARCHAR(20) NOT NULL,
        adjusted_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        reason_code VARCHAR(20) NOT NULL,
        reason VARCHAR(255),
        notes TEXT,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        created_by UUID NOT NULL,
        posted_at TIMESTAMPTZ (3),
        posted_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_adjustments PRIMARY KEY (id),
        CONSTRAINT uq_stock_adjustments_adjustment_number UNIQUE (adjustment_number),
        CONSTRAINT chk_stock_adjustments_reason_code CHECK (
            reason_code IN ('DAMAGE', 'LOSS', 'FOUND', 'EXPIRED', 'OTHER')
        ),
        CONSTRAINT chk_stock_adjustments_status CHECK (status IN ('DRAFT', 'POSTED', 'CANCELLED')),
        CONSTRAINT chk_stock_adjustments_posted CHECK (
            (posted_by IS NULL) = (posted_at IS NULL)
            AND (status = 'DRAFT') = (posted_at IS NULL)
        ),
        CONSTRAINT chk_stock_adjustments_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE TABLE IF NOT EXISTS
    stock_adjustment_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        adjustment_id UUID NOT NULL,
        line_no INT NOT NULL,
        item_id UUID NOT NULL,
        lot_id UUID NOT NULL,
        storage_bin_id UUID NOT NULL,
        qty_delta_base NUMERIC(18, 6) NOT NULL,
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_adjustment_lines PRIMARY KEY (id),
        CONSTRAINT uq_stock_adjustment_lines_adjustment_id_line_no UNIQUE (adjustment_id, line_no),
        CONSTRAINT chk_stock_adjustment_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_stock_adjustment_lines_qty_delta CHECK (qty_delta_base <> 0)
    );

CREATE TABLE IF NOT EXISTS
    inventory_movements (
        id UUID NOT NULL DEFAULT uuidv7 (),
        movement_type VARCHAR(20) NOT NULL,
        movement_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        item_id UUID NOT NULL,
        lot_id UUID NOT NULL,
        storage_bin_id UUID NOT NULL,
        qty_base NUMERIC(18, 6) NOT NULL,
        unit_cost_vnd NUMERIC(18, 6) NOT NULL,
        value_vnd NUMERIC(20, 2) GENERATED ALWAYS AS (round(qty_base * unit_cost_vnd, 2)) STORED,
        opening_line_id UUID,
        gr_line_id UUID,
        transfer_line_id UUID,
        issue_line_id UUID,
        count_line_id UUID,
        adjustment_line_id UUID,
        reverses_movement_id UUID,
        created_by UUID NOT NULL,
        notes VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_inventory_movements PRIMARY KEY (id),
        CONSTRAINT uq_inventory_movements_reverses UNIQUE (reverses_movement_id),
        CONSTRAINT chk_inventory_movements_type CHECK (
            movement_type IN (
                'OPENING',
                'RECEIPT',
                'TRANSFER_OUT',
                'TRANSFER_IN',
                'ISSUE',
                'RETURN_OUT',
                'SCRAP',
                'ADJUSTMENT'
            )
        ),
        CONSTRAINT chk_inventory_movements_qty CHECK (qty_base <> 0),
        CONSTRAINT chk_inventory_movements_direction CHECK (
            CASE
                WHEN movement_type IN ('OPENING', 'RECEIPT', 'TRANSFER_IN') THEN (qty_base > 0) = (reverses_movement_id IS NULL)
                WHEN movement_type IN ('TRANSFER_OUT', 'ISSUE', 'RETURN_OUT', 'SCRAP') THEN (qty_base < 0) = (reverses_movement_id IS NULL)
                ELSE TRUE
            END
        ),
        CONSTRAINT chk_inventory_movements_unit_cost_vnd CHECK (unit_cost_vnd >= 0),
        CONSTRAINT chk_inventory_movements_source CHECK (
            num_nonnulls (
                opening_line_id,
                gr_line_id,
                transfer_line_id,
                issue_line_id,
                count_line_id,
                adjustment_line_id
            ) = 1
        )
    );

CREATE INDEX IF NOT EXISTS idx_inventory_movements_item_id_movement_at ON inventory_movements (item_id, movement_at, id);

CREATE INDEX IF NOT EXISTS idx_inventory_movements_lot_id_movement_at ON inventory_movements (lot_id, movement_at);

CREATE INDEX IF NOT EXISTS idx_inventory_movements_storage_bin_id ON inventory_movements (storage_bin_id);

CREATE INDEX IF NOT EXISTS idx_inventory_movements_opening_line_id ON inventory_movements (opening_line_id)
WHERE
    opening_line_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_inventory_movements_gr_line_id ON inventory_movements (gr_line_id)
WHERE
    gr_line_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_inventory_movements_transfer_line_id ON inventory_movements (transfer_line_id)
WHERE
    transfer_line_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_inventory_movements_issue_line_id ON inventory_movements (issue_line_id)
WHERE
    issue_line_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_inventory_movements_count_line_id ON inventory_movements (count_line_id)
WHERE
    count_line_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_inventory_movements_adjustment_line_id ON inventory_movements (adjustment_line_id)
WHERE
    adjustment_line_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS
    stock_balances (
        lot_id UUID NOT NULL,
        storage_bin_id UUID NOT NULL,
        item_id UUID NOT NULL,
        qty_base NUMERIC(18, 6) NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_balances PRIMARY KEY (lot_id, storage_bin_id),
        CONSTRAINT chk_stock_balances_qty CHECK (qty_base >= 0)
    );

CREATE INDEX IF NOT EXISTS idx_stock_balances_item_id ON stock_balances (item_id);

CREATE INDEX IF NOT EXISTS idx_stock_balances_storage_bin_id ON stock_balances (storage_bin_id);

INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'inventory_movements',
        'sổ kho append-only: bản thân đã là nhật ký (người tạo, thời điểm, chứng từ)'
    ),
    (
        'stock_balances',
        'tồn hiện tại dẫn xuất từ sổ kho, chỉ trigger ghi'
    )
ON CONFLICT (table_name) DO NOTHING;

ALTER TABLE stock_openings
ADD CONSTRAINT fk_stock_openings_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_openings
ADD CONSTRAINT fk_stock_openings_posted_by FOREIGN KEY (posted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_openings
ADD CONSTRAINT fk_stock_openings_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_opening_lines
ADD CONSTRAINT fk_stock_opening_lines_opening_id FOREIGN KEY (opening_id) REFERENCES stock_openings (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_opening_lines
ADD CONSTRAINT fk_stock_opening_lines_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_opening_lines
ADD CONSTRAINT fk_stock_opening_lines_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_opening_lines
ADD CONSTRAINT fk_stock_opening_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_opening_lines
ADD CONSTRAINT fk_stock_opening_lines_vendor_lot FOREIGN KEY (vendor_lot_id, item_id) REFERENCES vendor_lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_opening_lines
ADD CONSTRAINT fk_stock_opening_lines_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_transfers
ADD CONSTRAINT fk_stock_transfers_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_transfers
ADD CONSTRAINT fk_stock_transfers_posted_by FOREIGN KEY (posted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_transfers
ADD CONSTRAINT fk_stock_transfers_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_transfer_lines
ADD CONSTRAINT fk_stock_transfer_lines_transfer_id FOREIGN KEY (transfer_id) REFERENCES stock_transfers (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_transfer_lines
ADD CONSTRAINT fk_stock_transfer_lines_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_transfer_lines
ADD CONSTRAINT fk_stock_transfer_lines_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_transfer_lines
ADD CONSTRAINT fk_stock_transfer_lines_from_bin_id FOREIGN KEY (from_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_transfer_lines
ADD CONSTRAINT fk_stock_transfer_lines_to_bin_id FOREIGN KEY (to_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_transfer_lines
ADD CONSTRAINT fk_stock_transfer_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_issues
ADD CONSTRAINT fk_stock_issues_vendor_id FOREIGN KEY (vendor_id) REFERENCES vendors (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_issues
ADD CONSTRAINT fk_stock_issues_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_issues
ADD CONSTRAINT fk_stock_issues_posted_by FOREIGN KEY (posted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_issues
ADD CONSTRAINT fk_stock_issues_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_issue_lines
ADD CONSTRAINT fk_stock_issue_lines_issue_id FOREIGN KEY (issue_id) REFERENCES stock_issues (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_issue_lines
ADD CONSTRAINT fk_stock_issue_lines_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_issue_lines
ADD CONSTRAINT fk_stock_issue_lines_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_issue_lines
ADD CONSTRAINT fk_stock_issue_lines_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_issue_lines
ADD CONSTRAINT fk_stock_issue_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_counts
ADD CONSTRAINT fk_stock_counts_location_id FOREIGN KEY (location_id) REFERENCES locations (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_counts
ADD CONSTRAINT fk_stock_counts_zone_id FOREIGN KEY (zone_id) REFERENCES warehouse_zones (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_counts
ADD CONSTRAINT fk_stock_counts_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_counts
ADD CONSTRAINT fk_stock_counts_started_by FOREIGN KEY (started_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_counts
ADD CONSTRAINT fk_stock_counts_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_counts
ADD CONSTRAINT fk_stock_counts_posted_by FOREIGN KEY (posted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_counts
ADD CONSTRAINT fk_stock_counts_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_count_lines
ADD CONSTRAINT fk_stock_count_lines_count_id FOREIGN KEY (count_id) REFERENCES stock_counts (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_count_lines
ADD CONSTRAINT fk_stock_count_lines_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_count_lines
ADD CONSTRAINT fk_stock_count_lines_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_count_lines
ADD CONSTRAINT fk_stock_count_lines_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_count_lines
ADD CONSTRAINT fk_stock_count_lines_counted_by FOREIGN KEY (counted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_adjustments
ADD CONSTRAINT fk_stock_adjustments_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_adjustments
ADD CONSTRAINT fk_stock_adjustments_posted_by FOREIGN KEY (posted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_adjustments
ADD CONSTRAINT fk_stock_adjustments_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_adjustment_lines
ADD CONSTRAINT fk_stock_adjustment_lines_adjustment_id FOREIGN KEY (adjustment_id) REFERENCES stock_adjustments (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_adjustment_lines
ADD CONSTRAINT fk_stock_adjustment_lines_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_adjustment_lines
ADD CONSTRAINT fk_stock_adjustment_lines_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_adjustment_lines
ADD CONSTRAINT fk_stock_adjustment_lines_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_opening_line_id FOREIGN KEY (opening_line_id) REFERENCES stock_opening_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_gr_line_id FOREIGN KEY (gr_line_id) REFERENCES goods_receipt_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_transfer_line_id FOREIGN KEY (transfer_line_id) REFERENCES stock_transfer_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_issue_line_id FOREIGN KEY (issue_line_id) REFERENCES stock_issue_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_count_line_id FOREIGN KEY (count_line_id) REFERENCES stock_count_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_adjustment_line_id FOREIGN KEY (adjustment_line_id) REFERENCES stock_adjustment_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_reverses_movement_id FOREIGN KEY (reverses_movement_id) REFERENCES inventory_movements (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_balances
ADD CONSTRAINT fk_stock_balances_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_balances
ADD CONSTRAINT fk_stock_balances_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION check_inventory_movement () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_tracked BOOLEAN;
    v_orig inventory_movements%ROWTYPE;
BEGIN
    SELECT is_stock_tracked INTO v_tracked FROM items WHERE id = NEW.item_id;
    IF v_tracked IS FALSE THEN
        RAISE EXCEPTION 'hàng % không quản lý tồn kho, không ghi sổ kho', NEW.item_id
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_inventory_movements_stock_tracked';
    END IF;

    IF NEW.reverses_movement_id IS NOT NULL THEN
        SELECT * INTO v_orig FROM inventory_movements WHERE id = NEW.reverses_movement_id;
        IF NOT FOUND
            OR v_orig.reverses_movement_id IS NOT NULL
            OR v_orig.movement_type <> NEW.movement_type
            OR v_orig.lot_id <> NEW.lot_id
            OR v_orig.storage_bin_id <> NEW.storage_bin_id
            OR v_orig.qty_base <> -NEW.qty_base
            OR v_orig.unit_cost_vnd <> NEW.unit_cost_vnd
            OR v_orig.opening_line_id IS DISTINCT FROM NEW.opening_line_id
            OR v_orig.gr_line_id IS DISTINCT FROM NEW.gr_line_id
            OR v_orig.transfer_line_id IS DISTINCT FROM NEW.transfer_line_id
            OR v_orig.issue_line_id IS DISTINCT FROM NEW.issue_line_id
            OR v_orig.count_line_id IS DISTINCT FROM NEW.count_line_id
            OR v_orig.adjustment_line_id IS DISTINCT FROM NEW.adjustment_line_id THEN
            RAISE EXCEPTION 'bút toán đảo không khớp dòng gốc %', NEW.reverses_movement_id
                USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_inventory_movements_reversal';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_inventory_movements_check BEFORE INSERT ON inventory_movements FOR EACH ROW
EXECUTE FUNCTION check_inventory_movement ();

CREATE
OR REPLACE FUNCTION protect_inventory_movements () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'sổ kho chỉ được ghi thêm; sửa sai bằng bút toán đảo'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_inventory_movements_append_only';
END;
$$;

CREATE TRIGGER trg_inventory_movements_append_only BEFORE
UPDATE
OR DELETE ON inventory_movements FOR EACH ROW
EXECUTE FUNCTION protect_inventory_movements ();

CREATE
OR REPLACE FUNCTION apply_inventory_movement () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    LOOP
        UPDATE stock_balances
        SET qty_base = qty_base + NEW.qty_base
        WHERE lot_id = NEW.lot_id AND storage_bin_id = NEW.storage_bin_id;
        IF FOUND THEN
            RETURN NULL;
        END IF;
        BEGIN
            INSERT INTO stock_balances (lot_id, storage_bin_id, item_id, qty_base)
            VALUES (NEW.lot_id, NEW.storage_bin_id, NEW.item_id, NEW.qty_base);
            RETURN NULL;
        EXCEPTION WHEN unique_violation THEN
        END;
    END LOOP;
END;
$$;

CREATE TRIGGER trg_inventory_movements_apply
AFTER INSERT ON inventory_movements FOR EACH ROW
EXECUTE FUNCTION apply_inventory_movement ();

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
