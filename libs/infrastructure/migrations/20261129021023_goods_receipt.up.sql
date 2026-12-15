CREATE TABLE IF NOT EXISTS
    vendor_lots (
        id UUID NOT NULL DEFAULT uuidv7 (),
        item_id UUID NOT NULL,
        vendor_id UUID,
        vendor_lot_code VARCHAR(100) NOT NULL,
        manufacturer VARCHAR(255),
        mfg_date DATE,
        mfg_date_precision VARCHAR(5),
        expiry_date DATE,
        expiry_date_precision VARCHAR(5),
        coa_file_id UUID,
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_vendor_lots PRIMARY KEY (id),
        CONSTRAINT uq_vendor_lots_id_item_id UNIQUE (id, item_id),
        CONSTRAINT uq_vendor_lots_item_vendor_code UNIQUE NULLS NOT DISTINCT (item_id, vendor_id, vendor_lot_code),
        CONSTRAINT chk_vendor_lots_code CHECK (btrim(vendor_lot_code) <> ''),
        CONSTRAINT chk_vendor_lots_mfg_date CHECK (
            (mfg_date IS NULL) = (mfg_date_precision IS NULL)
            AND (
                mfg_date_precision IS NULL
                OR mfg_date_precision IN ('DAY', 'MONTH')
            )
            AND (
                mfg_date_precision IS DISTINCT FROM 'MONTH'
                OR EXTRACT(DAY FROM mfg_date) = 1
            )
        ),
        CONSTRAINT chk_vendor_lots_expiry_date CHECK (
            (expiry_date IS NULL) = (expiry_date_precision IS NULL)
            AND (
                expiry_date_precision IS NULL
                OR expiry_date_precision IN ('DAY', 'MONTH')
            )
            AND (
                expiry_date_precision IS DISTINCT FROM 'MONTH'
                OR EXTRACT(DAY FROM expiry_date) = 1
            )
        ),
        CONSTRAINT chk_vendor_lots_expiry_after_mfg CHECK (
            expiry_date IS NULL
            OR mfg_date IS NULL
            OR expiry_date > mfg_date
        )
    );

CREATE TABLE IF NOT EXISTS
    lots (
        id UUID NOT NULL DEFAULT uuidv7 (),
        lot_code VARCHAR(50) NOT NULL,
        item_id UUID NOT NULL,
        vendor_lot_id UUID,
        status VARCHAR(20) NOT NULL DEFAULT 'QUARANTINE',
        unit_cost_vnd NUMERIC(18, 6) NOT NULL,
        received_at TIMESTAMPTZ (3) NOT NULL,
        released_at TIMESTAMPTZ (3),
        released_by UUID,
        rejected_at TIMESTAMPTZ (3),
        rejected_by UUID,
        qc_notes VARCHAR(1000),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_lots PRIMARY KEY (id),
        CONSTRAINT uq_lots_lot_code UNIQUE (lot_code),
        CONSTRAINT uq_lots_id_item_id UNIQUE (id, item_id),
        CONSTRAINT chk_lots_lot_code CHECK (lot_code ~ '^[A-Z0-9][A-Z0-9._/-]*$'),
        CONSTRAINT chk_lots_status CHECK (status IN ('QUARANTINE', 'RELEASED', 'REJECTED')),
        CONSTRAINT chk_lots_unit_cost_vnd CHECK (unit_cost_vnd >= 0),
        CONSTRAINT chk_lots_released CHECK (
            (released_at IS NULL) = (released_by IS NULL)
            AND (
                status <> 'RELEASED'
                OR released_at IS NOT NULL
            )
        ),
        CONSTRAINT chk_lots_rejected CHECK (
            (rejected_at IS NULL) = (rejected_by IS NULL)
            AND (
                status <> 'REJECTED'
                OR rejected_at IS NOT NULL
            )
        )
    );

CREATE TABLE IF NOT EXISTS
    goods_receipts (
        id UUID NOT NULL DEFAULT uuidv7 (),
        gr_number VARCHAR(20) NOT NULL,
        source_type VARCHAR(20) NOT NULL,
        vendor_id UUID,
        seller_name VARCHAR(255),
        invoice_no VARCHAR(50),
        invoice_date DATE,
        invoice_file_id UUID,
        delivery_note_no VARCHAR(50),
        received_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        received_by UUID NOT NULL,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        currency VARCHAR(3) NOT NULL DEFAULT 'VND',
        exchange_rate NUMERIC(15, 6) NOT NULL DEFAULT 1,
        extra_cost NUMERIC(15, 2) NOT NULL DEFAULT 0,
        extra_cost_notes VARCHAR(500),
        notes TEXT,
        posted_at TIMESTAMPTZ (3),
        posted_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_goods_receipts PRIMARY KEY (id),
        CONSTRAINT uq_goods_receipts_gr_number UNIQUE (gr_number),
        CONSTRAINT chk_goods_receipts_source_type CHECK (source_type IN ('PURCHASE_ORDER', 'DIRECT')),
        CONSTRAINT chk_goods_receipts_vendor CHECK (
            source_type <> 'PURCHASE_ORDER'
            OR vendor_id IS NOT NULL
        ),
        CONSTRAINT chk_goods_receipts_seller CHECK (
            vendor_id IS NOT NULL
            OR COALESCE(btrim(seller_name), '') <> ''
        ),
        CONSTRAINT chk_goods_receipts_invoice CHECK (
            (
                invoice_no IS NULL
                OR btrim(invoice_no) <> ''
            )
            AND (
                source_type <> 'DIRECT'
                OR status = 'DRAFT'
                OR (
                    invoice_no IS NOT NULL
                    AND invoice_date IS NOT NULL
                )
            )
        ),
        CONSTRAINT chk_goods_receipts_status CHECK (status IN ('DRAFT', 'POSTED', 'CANCELLED')),
        CONSTRAINT chk_goods_receipts_currency CHECK (currency IN ('VND', 'USD')),
        CONSTRAINT chk_goods_receipts_exchange_rate CHECK (exchange_rate > 0),
        CONSTRAINT chk_goods_receipts_vnd_rate CHECK (
            currency <> 'VND'
            OR exchange_rate = 1
        ),
        CONSTRAINT chk_goods_receipts_extra_cost CHECK (extra_cost >= 0),
        CONSTRAINT chk_goods_receipts_posted CHECK (
            (posted_by IS NULL) = (posted_at IS NULL)
            AND (status = 'DRAFT') = (posted_at IS NULL)
        ),
        CONSTRAINT chk_goods_receipts_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_goods_receipts_vendor_id ON goods_receipts (vendor_id);

CREATE INDEX IF NOT EXISTS idx_goods_receipts_status ON goods_receipts (status);

CREATE INDEX IF NOT EXISTS idx_goods_receipts_received_at ON goods_receipts (received_at DESC);

CREATE TABLE IF NOT EXISTS
    goods_receipt_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        gr_id UUID NOT NULL,
        line_no INT NOT NULL,
        po_line_id UUID,
        item_id UUID NOT NULL,
        uom_id UUID NOT NULL,
        uom_code VARCHAR(20) NOT NULL,
        uom_name VARCHAR(100) NOT NULL,
        conversion_factor NUMERIC(18, 6) NOT NULL,
        received_qty NUMERIC(15, 3) NOT NULL,
        received_qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (received_qty * conversion_factor) STORED,
        storage_bin_id UUID NOT NULL,
        vendor_lot_id UUID,
        lot_id UUID,
        unit_cost NUMERIC(15, 4) NOT NULL DEFAULT 0,
        line_amount NUMERIC(15, 2) GENERATED ALWAYS AS (round(received_qty * unit_cost, 2)) STORED,
        allocated_cost NUMERIC(15, 2) NOT NULL DEFAULT 0,
        package_count INT,
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_goods_receipt_lines PRIMARY KEY (id),
        CONSTRAINT uq_goods_receipt_lines_gr_id_line_no UNIQUE (gr_id, line_no),
        CONSTRAINT uq_goods_receipt_lines_lot_id UNIQUE (lot_id),
        CONSTRAINT chk_goods_receipt_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_goods_receipt_lines_received_qty CHECK (received_qty > 0),
        CONSTRAINT chk_goods_receipt_lines_conversion_factor CHECK (conversion_factor > 0),
        CONSTRAINT chk_goods_receipt_lines_unit_cost CHECK (unit_cost >= 0),
        CONSTRAINT chk_goods_receipt_lines_allocated_cost CHECK (allocated_cost >= 0),
        CONSTRAINT chk_goods_receipt_lines_package_count CHECK (
            package_count IS NULL
            OR package_count > 0
        )
    );

CREATE INDEX IF NOT EXISTS idx_vendor_lots_vendor_id ON vendor_lots (vendor_id);

CREATE INDEX IF NOT EXISTS idx_lots_item_id_status ON lots (item_id, status);

CREATE INDEX IF NOT EXISTS idx_lots_vendor_lot_id ON lots (vendor_lot_id);

CREATE INDEX IF NOT EXISTS idx_goods_receipt_lines_po_line_id ON goods_receipt_lines (po_line_id)
WHERE
    po_line_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_goods_receipt_lines_item_id ON goods_receipt_lines (item_id);

ALTER TABLE vendor_lots
ADD CONSTRAINT fk_vendor_lots_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE vendor_lots
ADD CONSTRAINT fk_vendor_lots_vendor_id FOREIGN KEY (vendor_id) REFERENCES vendors (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE vendor_lots
ADD CONSTRAINT fk_vendor_lots_coa_file_id FOREIGN KEY (coa_file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE lots
ADD CONSTRAINT fk_lots_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE lots
ADD CONSTRAINT fk_lots_vendor_lot FOREIGN KEY (vendor_lot_id, item_id) REFERENCES vendor_lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE lots
ADD CONSTRAINT fk_lots_released_by FOREIGN KEY (released_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE lots
ADD CONSTRAINT fk_lots_rejected_by FOREIGN KEY (rejected_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipts
ADD CONSTRAINT fk_goods_receipts_vendor_id FOREIGN KEY (vendor_id) REFERENCES vendors (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipts
ADD CONSTRAINT fk_goods_receipts_invoice_file_id FOREIGN KEY (invoice_file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipts
ADD CONSTRAINT fk_goods_receipts_received_by FOREIGN KEY (received_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipts
ADD CONSTRAINT fk_goods_receipts_posted_by FOREIGN KEY (posted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipts
ADD CONSTRAINT fk_goods_receipts_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_gr_id FOREIGN KEY (gr_id) REFERENCES goods_receipts (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_po_line_id FOREIGN KEY (po_line_id) REFERENCES purchase_order_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_vendor_lot FOREIGN KEY (vendor_lot_id, item_id) REFERENCES vendor_lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
