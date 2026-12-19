ALTER TABLE bom_phases
DROP CONSTRAINT IF EXISTS chk_bom_phases_name,
DROP COLUMN name,
DROP COLUMN instructions;

ALTER TABLE production_order_phases
DROP COLUMN name,
DROP COLUMN instructions;

ALTER TABLE boms
ADD COLUMN process_doc JSONB,
ADD CONSTRAINT chk_boms_process_doc CHECK (
    process_doc IS NULL
    OR jsonb_typeof(process_doc) = 'object'
);

ALTER TABLE production_orders
ADD COLUMN process_doc JSONB,
ADD CONSTRAINT chk_production_orders_process_doc CHECK (
    process_doc IS NULL
    OR jsonb_typeof(process_doc) = 'object'
);
