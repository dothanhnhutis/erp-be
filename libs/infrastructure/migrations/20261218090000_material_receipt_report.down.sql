DROP TABLE IF EXISTS report_signers;

ALTER TABLE vendor_lots
DROP CONSTRAINT IF EXISTS chk_vendor_lots_coa_name,
DROP COLUMN IF EXISTS coa_name;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
