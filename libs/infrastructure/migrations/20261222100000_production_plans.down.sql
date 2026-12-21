ALTER TABLE purchase_orders
DROP CONSTRAINT IF EXISTS fk_purchase_orders_production_plan_id;

DROP INDEX IF EXISTS idx_purchase_orders_production_plan_id;

ALTER TABLE purchase_orders
DROP COLUMN IF EXISTS production_plan_id;

DROP TABLE IF EXISTS production_plan_materials;

DROP TABLE IF EXISTS production_plan_lines;

DROP TABLE IF EXISTS production_plans;
