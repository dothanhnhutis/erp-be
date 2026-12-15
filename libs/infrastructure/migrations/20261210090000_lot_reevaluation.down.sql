UPDATE lots
SET
    expiry_date = NULL
WHERE
    vendor_lot_id IS NOT NULL
    AND expiry_date IS NOT NULL;

ALTER TABLE lots
DROP CONSTRAINT IF EXISTS chk_lots_own_dates;

ALTER TABLE lots
ADD CONSTRAINT chk_lots_own_dates CHECK (
    vendor_lot_id IS NULL
    OR (
        mfg_date IS NULL
        AND expiry_date IS NULL
    )
);

ALTER TABLE lots
DROP COLUMN IF EXISTS expiry_extended;

DROP TABLE IF EXISTS lot_reevaluations;

DROP FUNCTION IF EXISTS protect_lot_reevaluations ();

DELETE FROM audit_excluded_tables
WHERE
    table_name = 'lot_reevaluations';
