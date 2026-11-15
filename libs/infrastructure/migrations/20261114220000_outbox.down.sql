DROP TRIGGER IF EXISTS trg_outbox_events_notify ON outbox_events;

DROP FUNCTION IF EXISTS notify_outbox_event ();

DROP TABLE IF EXISTS outbox_events;

DELETE FROM audit_excluded_tables
WHERE
    table_name = 'outbox_events';
