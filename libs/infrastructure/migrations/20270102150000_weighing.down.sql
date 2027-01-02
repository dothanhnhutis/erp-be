DROP TABLE IF EXISTS production_order_losses;

ALTER TABLE stock_reservations
DROP CONSTRAINT IF EXISTS chk_stock_reservations_weighed_qty,
DROP COLUMN IF EXISTS weighed_qty_base;

ALTER TABLE stock_issues
DROP CONSTRAINT IF EXISTS fk_stock_issues_weighing_closed_by,
DROP CONSTRAINT IF EXISTS chk_stock_issues_weighing_closed,
DROP COLUMN IF EXISTS weighing_closed_by,
DROP COLUMN IF EXISTS weighing_closed_at;

ALTER TABLE stock_issues
DROP CONSTRAINT chk_stock_issues_posted,
ADD CONSTRAINT chk_stock_issues_posted CHECK (
    (posted_by IS NULL) = (posted_at IS NULL)
    AND (status = 'DRAFT') = (posted_at IS NULL)
) NOT VALID;
