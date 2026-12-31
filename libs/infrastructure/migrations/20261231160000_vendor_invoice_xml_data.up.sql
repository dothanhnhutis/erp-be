ALTER TABLE vendor_invoices ADD COLUMN xml_data JSONB;

ALTER TABLE vendor_invoices ADD CONSTRAINT chk_vendor_invoices_xml_data CHECK (
    xml_data IS NULL
    OR xml_file_id IS NOT NULL
);
