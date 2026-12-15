CREATE TABLE IF NOT EXISTS
    outbox_events (
        id UUID NOT NULL DEFAULT uuidv7 (),
        topic VARCHAR(100) NOT NULL,
        payload JSONB NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 0,
        last_error TEXT,
        available_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        published_at TIMESTAMPTZ (3),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_outbox_events PRIMARY KEY (id)
    );

CREATE INDEX IF NOT EXISTS idx_outbox_events_pending ON outbox_events (available_at)
WHERE
    published_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_outbox_events_published ON outbox_events (published_at)
WHERE
    published_at IS NOT NULL;

CREATE
OR REPLACE FUNCTION notify_outbox_event () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify('outbox_events', NEW.id::TEXT);
    RETURN NULL;
END;
$$;

DROP TRIGGER IF EXISTS trg_outbox_events_notify ON outbox_events;

CREATE TRIGGER trg_outbox_events_notify
AFTER INSERT ON outbox_events FOR EACH ROW
EXECUTE FUNCTION notify_outbox_event ();

INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'outbox_events',
        'hàng đợi kỹ thuật (transactional outbox), ghi/xoá liên tục'
    )
ON CONFLICT (table_name) DO NOTHING;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
