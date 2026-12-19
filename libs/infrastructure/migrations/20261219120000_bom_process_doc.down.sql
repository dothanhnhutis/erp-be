ALTER TABLE production_orders
DROP CONSTRAINT IF EXISTS chk_production_orders_process_doc,
DROP COLUMN IF EXISTS process_doc;

ALTER TABLE boms
DROP CONSTRAINT IF EXISTS chk_boms_process_doc,
DROP COLUMN IF EXISTS process_doc;

ALTER TABLE production_order_phases
ADD COLUMN name VARCHAR(200),
ADD COLUMN instructions TEXT;

UPDATE production_order_phases SET name = code;

ALTER TABLE production_order_phases
ALTER COLUMN name SET NOT NULL;

ALTER TABLE bom_phases
ADD COLUMN name VARCHAR(200),
ADD COLUMN instructions TEXT;

UPDATE bom_phases SET name = code;

ALTER TABLE bom_phases
ALTER COLUMN name SET NOT NULL,
ADD CONSTRAINT chk_bom_phases_name CHECK (btrim(name) <> '');
