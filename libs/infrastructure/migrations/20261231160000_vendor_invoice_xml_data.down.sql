ALTER TABLE vendor_invoices DROP CONSTRAINT chk_vendor_invoices_xml_data;

ALTER TABLE vendor_invoices DROP COLUMN xml_data;
