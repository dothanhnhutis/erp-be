CREATE
OR REPLACE FUNCTION bump_revision () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    NEW.revision := OLD.revision + 1;
    RETURN NEW;
END;
$$;

ALTER TABLE boms
ADD COLUMN IF NOT EXISTS revision INTEGER NOT NULL DEFAULT 1;

ALTER TABLE stock_count_lines
ADD COLUMN IF NOT EXISTS revision INTEGER NOT NULL DEFAULT 1;

CREATE TRIGGER trg_boms_bump_revision BEFORE
UPDATE ON boms FOR EACH ROW
EXECUTE FUNCTION bump_revision ();

CREATE TRIGGER trg_stock_count_lines_bump_revision BEFORE
UPDATE ON stock_count_lines FOR EACH ROW
EXECUTE FUNCTION bump_revision ();

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
