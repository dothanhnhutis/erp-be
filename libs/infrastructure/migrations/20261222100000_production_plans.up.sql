CREATE TABLE IF NOT EXISTS
    production_plans (
        id UUID NOT NULL DEFAULT uuidv7 (),
        plan_number VARCHAR(50) NOT NULL,
        title VARCHAR(200),
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        include_incoming BOOLEAN NOT NULL DEFAULT TRUE,
        include_min_stock BOOLEAN NOT NULL DEFAULT TRUE,
        notes TEXT,
        stock_date DATE,
        computed_at TIMESTAMPTZ (3),
        created_by UUID NOT NULL,
        confirmed_by UUID,
        confirmed_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        revision INTEGER NOT NULL DEFAULT 1,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_production_plans PRIMARY KEY (id),
        CONSTRAINT uq_production_plans_plan_number UNIQUE (plan_number),
        CONSTRAINT chk_production_plans_status CHECK (status IN ('DRAFT', 'CONFIRMED', 'CANCELLED')),
        CONSTRAINT chk_production_plans_title CHECK (
            title IS NULL
            OR btrim(title) <> ''
        ),
        CONSTRAINT chk_production_plans_confirmed CHECK (
            (confirmed_at IS NULL) = (confirmed_by IS NULL)
            AND (status = 'DRAFT') = (confirmed_at IS NULL)
            AND (confirmed_at IS NULL) = (computed_at IS NULL)
        ),
        CONSTRAINT chk_production_plans_cancelled CHECK (
            (cancelled_at IS NULL) = (cancelled_by IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_production_plans_status ON production_plans (status);

CREATE TABLE IF NOT EXISTS
    production_plan_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        plan_id UUID NOT NULL,
        line_no INTEGER NOT NULL,
        item_id UUID NOT NULL,
        bom_id UUID NOT NULL,
        qty NUMERIC(15, 3) NOT NULL,
        uom_id UUID NOT NULL,
        uom_code VARCHAR(20) NOT NULL,
        uom_name VARCHAR(100) NOT NULL,
        conversion_factor NUMERIC(18, 6) NOT NULL,
        qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (qty * conversion_factor) STORED,
        planned_date DATE NOT NULL,
        notes VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_production_plan_lines PRIMARY KEY (id),
        CONSTRAINT uq_production_plan_lines_plan_id_line_no UNIQUE (plan_id, line_no),
        CONSTRAINT chk_production_plan_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_production_plan_lines_qty CHECK (qty > 0),
        CONSTRAINT chk_production_plan_lines_conversion_factor CHECK (conversion_factor > 0)
    );

CREATE INDEX IF NOT EXISTS idx_production_plan_lines_bom_id ON production_plan_lines (bom_id);

CREATE TABLE IF NOT EXISTS
    production_plan_materials (
        id UUID NOT NULL DEFAULT uuidv7 (),
        plan_id UUID NOT NULL,
        item_id UUID NOT NULL,
        action VARCHAR(20) NOT NULL,
        bom_id UUID,
        level INTEGER NOT NULL,
        required_qty_base NUMERIC(18, 6) NOT NULL,
        available_qty_base NUMERIC(18, 6) NOT NULL,
        quarantine_qty_base NUMERIC(18, 6) NOT NULL,
        incoming_qty_base NUMERIC(18, 6) NOT NULL,
        min_stock_qty_base NUMERIC(18, 6) NOT NULL,
        shortage_qty_base NUMERIC(18, 6) NOT NULL,
        suggested_qty_base NUMERIC(18, 6) NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_production_plan_materials PRIMARY KEY (id),
        CONSTRAINT uq_production_plan_materials_plan_id_item_id UNIQUE (plan_id, item_id),
        CONSTRAINT chk_production_plan_materials_action CHECK (action IN ('BUY', 'MAKE', 'NO_BOM')),
        CONSTRAINT chk_production_plan_materials_bom CHECK ((action = 'MAKE') = (bom_id IS NOT NULL)),
        CONSTRAINT chk_production_plan_materials_level CHECK (level > 0)
    );

ALTER TABLE purchase_orders
ADD COLUMN IF NOT EXISTS production_plan_id UUID;

CREATE INDEX IF NOT EXISTS idx_purchase_orders_production_plan_id ON purchase_orders (production_plan_id)
WHERE
    production_plan_id IS NOT NULL;

ALTER TABLE production_plans
ADD CONSTRAINT fk_production_plans_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_plans_confirmed_by FOREIGN KEY (confirmed_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_plans_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE production_plan_lines
ADD CONSTRAINT fk_production_plan_lines_plan_id FOREIGN KEY (plan_id) REFERENCES production_plans (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_plan_lines_bom FOREIGN KEY (bom_id, item_id) REFERENCES boms (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_plan_lines_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_plan_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE production_plan_materials
ADD CONSTRAINT fk_production_plan_materials_plan_id FOREIGN KEY (plan_id) REFERENCES production_plans (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_plan_materials_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_plan_materials_bom_id FOREIGN KEY (bom_id) REFERENCES boms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE purchase_orders
ADD CONSTRAINT fk_purchase_orders_production_plan_id FOREIGN KEY (production_plan_id) REFERENCES production_plans (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE TRIGGER trg_production_plans_bump_revision BEFORE
UPDATE ON production_plans FOR EACH ROW
EXECUTE FUNCTION bump_revision ();

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
