DROP TRIGGER IF EXISTS trg_stock_count_lines_bump_revision ON stock_count_lines;

DROP TRIGGER IF EXISTS trg_boms_bump_revision ON boms;

ALTER TABLE stock_count_lines
DROP COLUMN IF EXISTS revision;

ALTER TABLE boms
DROP COLUMN IF EXISTS revision;

DROP FUNCTION IF EXISTS bump_revision ();
