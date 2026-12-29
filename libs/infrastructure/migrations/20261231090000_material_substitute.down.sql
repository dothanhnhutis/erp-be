ALTER TABLE production_return_lines
DROP CONSTRAINT IF EXISTS chk_production_return_lines_substitute_for_qty,
DROP COLUMN IF EXISTS substitute_for_qty;

ALTER TABLE stock_issue_lines
DROP CONSTRAINT IF EXISTS fk_stock_issue_lines_substitute_by,
DROP CONSTRAINT IF EXISTS chk_stock_issue_lines_substitute_for_qty,
DROP CONSTRAINT IF EXISTS chk_stock_issue_lines_substitute,
DROP COLUMN IF EXISTS substitute_at,
DROP COLUMN IF EXISTS substitute_by,
DROP COLUMN IF EXISTS substitute_for_qty,
DROP COLUMN IF EXISTS substitute_reason;
