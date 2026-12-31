DROP INDEX uq_vendor_invoices_vendor_number;

ALTER TABLE vendor_invoices
ADD CONSTRAINT uq_vendor_invoices_vendor_number UNIQUE NULLS NOT DISTINCT (vendor_id, series, number);
