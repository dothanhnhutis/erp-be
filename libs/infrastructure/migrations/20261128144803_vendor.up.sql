CREATE TABLE IF NOT EXISTS
    vendors (
        id UUID NOT NULL DEFAULT uuidv7 (),
        code VARCHAR(50) NOT NULL,
        name VARCHAR(255) NOT NULL,
        alias VARCHAR(255),
        tax_code VARCHAR(50),
        address VARCHAR(255),
        phone VARCHAR(50),
        email VARCHAR(255),
        notes TEXT,
        is_active BOOLEAN NOT NULL DEFAULT TRUE,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_vendors PRIMARY KEY (id),
        CONSTRAINT uq_vendors_code UNIQUE (code),
        CONSTRAINT chk_vendors_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._-]*$')
    );

CREATE TABLE IF NOT EXISTS
    vendor_items (
        vendor_id UUID NOT NULL,
        item_id UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_vendor_items PRIMARY KEY (vendor_id, item_id)
    );

CREATE INDEX IF NOT EXISTS idx_vendor_items_item_id ON vendor_items (item_id);

ALTER TABLE vendor_items
ADD CONSTRAINT fk_vendor_items_vendor_id FOREIGN KEY (vendor_id) REFERENCES vendors (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE vendor_items
ADD CONSTRAINT fk_vendor_items_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
