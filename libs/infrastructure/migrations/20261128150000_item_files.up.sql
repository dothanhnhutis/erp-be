CREATE TABLE IF NOT EXISTS
    item_images (
        file_id UUID NOT NULL,
        item_id UUID NOT NULL,
        width INTEGER NOT NULL,
        height INTEGER NOT NULL,
        is_primary BOOLEAN NOT NULL DEFAULT FALSE,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_item_images PRIMARY KEY (file_id),
        CONSTRAINT chk_item_images_size CHECK (
            width > 0
            AND height > 0
        )
    );

CREATE TABLE IF NOT EXISTS
    item_documents (
        file_id UUID NOT NULL,
        item_id UUID NOT NULL,
        doc_type VARCHAR(20) NOT NULL,
        vendor_id UUID,
        title VARCHAR(255) NOT NULL,
        version VARCHAR(50),
        issued_on DATE,
        expires_on DATE,
        notes VARCHAR(1000),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_item_documents PRIMARY KEY (file_id),
        CONSTRAINT chk_item_documents_doc_type CHECK (
            doc_type IN (
                'MSDS',
                'TDS',
                'COMPOSITION',
                'SPECIFICATION',
                'CERTIFICATE',
                'OTHER'
            )
        ),
        CONSTRAINT chk_item_documents_title CHECK (btrim(title) <> ''),
        CONSTRAINT chk_item_documents_expires_on CHECK (
            expires_on IS NULL
            OR issued_on IS NULL
            OR expires_on >= issued_on
        )
    );

CREATE UNIQUE INDEX IF NOT EXISTS uq_item_images_one_primary ON item_images (item_id)
WHERE
    is_primary;

CREATE INDEX IF NOT EXISTS idx_item_images_item_id ON item_images (item_id);

CREATE INDEX IF NOT EXISTS idx_item_documents_item_id_doc_type ON item_documents (item_id, doc_type);

CREATE INDEX IF NOT EXISTS idx_item_documents_vendor_id ON item_documents (vendor_id);

ALTER TABLE item_images
ADD CONSTRAINT fk_item_images_file_id FOREIGN KEY (file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE item_images
ADD CONSTRAINT fk_item_images_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE item_documents
ADD CONSTRAINT fk_item_documents_file_id FOREIGN KEY (file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE item_documents
ADD CONSTRAINT fk_item_documents_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE item_documents
ADD CONSTRAINT fk_item_documents_vendor_id FOREIGN KEY (vendor_id) REFERENCES vendors (id) ON DELETE RESTRICT ON UPDATE CASCADE;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
