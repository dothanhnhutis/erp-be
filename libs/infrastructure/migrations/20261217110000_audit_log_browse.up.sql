CREATE INDEX IF NOT EXISTS idx_audit_logs_changed_at ON audit_logs (changed_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_audit_logs_changed_by ON audit_logs (changed_by, changed_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_audit_logs_table ON audit_logs (table_name, changed_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_audit_logs_record ON audit_logs (record_id, changed_at DESC, id DESC);

DROP INDEX IF EXISTS idx_audit_logs_table_record;

UPDATE partman.part_config
SET
    retention = '5 years'
WHERE
    parent_table = 'public.audit_logs';

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
