ALTER TABLE vendor_invoices
DROP CONSTRAINT uq_vendor_invoices_vendor_number;

CREATE UNIQUE INDEX uq_vendor_invoices_vendor_number ON vendor_invoices (vendor_id, series, number) NULLS NOT DISTINCT
WHERE
    status <> 'CANCELLED';
