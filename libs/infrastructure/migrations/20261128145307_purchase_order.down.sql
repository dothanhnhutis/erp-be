-- Trigger tổng tiền, audit, updated_at mất theo bảng.
DROP TABLE IF EXISTS purchase_order_lines,
purchase_orders,
document_number_counters;

DROP FUNCTION IF EXISTS sync_purchase_order_totals ();

DELETE FROM audit_excluded_tables
WHERE
    table_name = 'document_number_counters';
