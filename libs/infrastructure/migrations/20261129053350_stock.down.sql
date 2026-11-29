-- Xoá bảng kéo theo trigger của chúng; hàm trigger xoá riêng.
DROP TABLE IF EXISTS stock_balances,
inventory_movements,
stock_adjustment_lines,
stock_adjustments,
stock_count_lines,
stock_counts,
stock_issue_lines,
stock_issues,
stock_transfer_lines,
stock_transfers,
stock_opening_lines,
stock_openings;

DROP FUNCTION IF EXISTS check_inventory_movement (),
protect_inventory_movements (),
apply_inventory_movement ();

DELETE FROM audit_excluded_tables
WHERE
    table_name IN ('inventory_movements', 'stock_balances');
