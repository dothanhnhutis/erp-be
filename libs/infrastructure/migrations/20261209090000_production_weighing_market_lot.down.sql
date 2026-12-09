ALTER TABLE goods_receipt_lines
ALTER COLUMN line_amount
SET EXPRESSION AS (round(received_qty * unit_cost, 2));

ALTER TABLE goods_receipt_lines
DROP COLUMN IF EXISTS invoice_qty_base,
DROP COLUMN IF EXISTS invoice_qty;

ALTER TABLE stock_issue_lines
DROP CONSTRAINT IF EXISTS fk_stock_issue_lines_weighed_by,
DROP CONSTRAINT IF EXISTS chk_stock_issue_lines_verified_after_weighed,
DROP CONSTRAINT IF EXISTS chk_stock_issue_lines_weighed,
DROP CONSTRAINT IF EXISTS chk_stock_issue_lines_planned_qty,
DROP COLUMN IF EXISTS weighed_at,
DROP COLUMN IF EXISTS weighed_by,
DROP COLUMN IF EXISTS planned_qty;

DROP INDEX IF EXISTS idx_lots_market_lot_code;

ALTER TABLE lots
DROP CONSTRAINT IF EXISTS chk_lots_market_lot_code,
DROP COLUMN IF EXISTS market_lot_code;

ALTER TABLE production_orders
DROP CONSTRAINT IF EXISTS chk_production_orders_market_lot_code,
DROP COLUMN IF EXISTS market_lot_code;
