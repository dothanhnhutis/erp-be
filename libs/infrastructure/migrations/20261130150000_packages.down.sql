ALTER TABLE stock_opening_lines
DROP CONSTRAINT IF EXISTS chk_stock_opening_lines_package_count;

ALTER TABLE stock_opening_lines
DROP COLUMN IF EXISTS package_count;

DROP TABLE IF EXISTS label_prints;

DROP FUNCTION IF EXISTS protect_label_prints ();

DROP TABLE IF EXISTS packages;

DELETE FROM audit_excluded_tables
WHERE
    table_name = 'label_prints';
