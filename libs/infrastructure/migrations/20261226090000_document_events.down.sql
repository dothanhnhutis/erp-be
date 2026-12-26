DELETE FROM audit_excluded_tables
WHERE
    table_name = 'document_events';

DROP TABLE IF EXISTS document_events;

DROP FUNCTION IF EXISTS protect_document_events ();
