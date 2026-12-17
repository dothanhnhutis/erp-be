UPDATE partman.part_config
SET
    retention = '1 year'
WHERE
    parent_table = 'public.audit_logs';

CREATE INDEX IF NOT EXISTS idx_audit_logs_table_record ON audit_logs (table_name, record_id);

DROP INDEX IF EXISTS idx_audit_logs_record;

DROP INDEX IF EXISTS idx_audit_logs_table;

DROP INDEX IF EXISTS idx_audit_logs_changed_by;

DROP INDEX IF EXISTS idx_audit_logs_changed_at;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
