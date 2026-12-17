ALTER TABLE vendor_lots
ADD COLUMN coa_name VARCHAR(255),
ADD CONSTRAINT chk_vendor_lots_coa_name CHECK (
    coa_name IS NULL
    OR btrim(coa_name) <> ''
);

CREATE TABLE IF NOT EXISTS
    report_signers (
        report VARCHAR(50) NOT NULL,
        position SMALLINT NOT NULL,
        name VARCHAR(100) NOT NULL DEFAULT '',
        updated_by UUID,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_report_signers PRIMARY KEY (report, position),
        CONSTRAINT chk_report_signers_report CHECK (report IN ('MATERIAL_RECEIPT')),
        CONSTRAINT chk_report_signers_position CHECK (position BETWEEN 1 AND 4)
    );

ALTER TABLE report_signers
ADD CONSTRAINT fk_report_signers_updated_by FOREIGN KEY (updated_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
