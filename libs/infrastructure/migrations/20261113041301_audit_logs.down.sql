DO $$
    BEGIN
        IF to_regclass('partman.part_config') IS NOT NULL THEN
            DELETE FROM partman.part_config WHERE parent_table = 'public.audit_logs';
        END IF;
    END
$$;

DROP TABLE IF EXISTS partman.template_public_audit_logs;

DROP FUNCTION IF EXISTS sync_audit_triggers (BOOLEAN);

DROP FUNCTION IF EXISTS fn_generic_audit_log () CASCADE;

DROP TABLE IF EXISTS audit_logs;

DROP TABLE IF EXISTS audit_excluded_tables;

DROP EXTENSION IF EXISTS pg_partman;

DROP SCHEMA IF EXISTS partman;
