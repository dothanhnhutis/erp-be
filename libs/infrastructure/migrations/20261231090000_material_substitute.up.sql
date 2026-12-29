ALTER TABLE stock_issue_lines
ADD COLUMN IF NOT EXISTS substitute_reason VARCHAR(500),
ADD COLUMN IF NOT EXISTS substitute_for_qty NUMERIC(18, 6),
ADD COLUMN IF NOT EXISTS substitute_by UUID,
ADD COLUMN IF NOT EXISTS substitute_at TIMESTAMPTZ (3);

ALTER TABLE stock_issue_lines
ADD CONSTRAINT chk_stock_issue_lines_substitute CHECK (
    (substitute_reason IS NULL) = (substitute_for_qty IS NULL)
    AND (substitute_by IS NULL) = (substitute_at IS NULL)
    AND (
        substitute_reason IS NULL
        OR production_order_material_id IS NOT NULL
    )
    AND (
        substitute_by IS NULL
        OR substitute_reason IS NOT NULL
    )
),
ADD CONSTRAINT chk_stock_issue_lines_substitute_for_qty CHECK (substitute_for_qty > 0),
ADD CONSTRAINT fk_stock_issue_lines_substitute_by FOREIGN KEY (substitute_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON COLUMN stock_issue_lines.substitute_for_qty IS 'Lượng nguyên liệu trong định mức (đơn vị chính) mà planned_qty của dòng này thay cho';

COMMENT ON COLUMN stock_issue_lines.substitute_at IS 'Lúc người có quyền duyệt công thức cho dùng nguyên liệu thay thế';

ALTER TABLE production_return_lines
ADD COLUMN IF NOT EXISTS substitute_for_qty NUMERIC(18, 6);

ALTER TABLE production_return_lines
ADD CONSTRAINT chk_production_return_lines_substitute_for_qty CHECK (substitute_for_qty >= 0);

COMMENT ON COLUMN production_return_lines.substitute_for_qty IS 'Lượng nguyên liệu trong định mức (đơn vị chính) tương ứng với phần thay thế đem trả';
