DROP FUNCTION IF EXISTS lot_sale_blocked (UUID);

DROP FUNCTION IF EXISTS lot_test_result (UUID);

DROP FUNCTION IF EXISTS lot_open_expired_input (UUID);

DROP INDEX IF EXISTS idx_stock_issue_lines_expired_use;

ALTER TABLE stock_issue_lines
DROP CONSTRAINT IF EXISTS fk_stock_issue_lines_expired_use_by,
DROP CONSTRAINT IF EXISTS chk_stock_issue_lines_expired_use,
DROP COLUMN IF EXISTS expired_use_reason,
DROP COLUMN IF EXISTS expired_use_expiry,
DROP COLUMN IF EXISTS expired_use_by,
DROP COLUMN IF EXISTS expired_use_at;

ALTER TABLE goods_receipt_lines
DROP CONSTRAINT IF EXISTS chk_goods_receipt_lines_check_mismatch,
DROP CONSTRAINT IF EXISTS chk_goods_receipt_lines_check_method,
DROP COLUMN IF EXISTS check_notes,
DROP COLUMN IF EXISTS check_matched,
DROP COLUMN IF EXISTS check_method;

ALTER TABLE lots
DROP CONSTRAINT IF EXISTS chk_lots_release_basis,
DROP COLUMN IF EXISTS release_basis;

DELETE FROM audit_excluded_tables
WHERE
    table_name IN ('operation_mode_changes', 'lot_tests');

DROP TABLE IF EXISTS lot_tests;

DROP FUNCTION IF EXISTS protect_lot_tests ();

DROP TABLE IF EXISTS operation_mode_changes;

DROP FUNCTION IF EXISTS protect_operation_mode_changes ();
