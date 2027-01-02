ALTER TABLE stock_issues
ADD COLUMN IF NOT EXISTS weighing_closed_at TIMESTAMPTZ (3),
ADD COLUMN IF NOT EXISTS weighing_closed_by UUID;

ALTER TABLE stock_issues
DROP CONSTRAINT chk_stock_issues_posted,
ADD CONSTRAINT chk_stock_issues_posted CHECK (
    (posted_by IS NULL) = (posted_at IS NULL)
    AND (
        status <> 'DRAFT'
        OR posted_at IS NULL
    )
    AND (
        status <> 'POSTED'
        OR posted_at IS NOT NULL
    )
),
ADD CONSTRAINT chk_stock_issues_weighing_closed CHECK (
    (weighing_closed_by IS NULL) = (weighing_closed_at IS NULL)
    AND (
        weighing_closed_at IS NULL
        OR issue_type = 'PRODUCTION'
    )
),
ADD CONSTRAINT fk_stock_issues_weighing_closed_by FOREIGN KEY (weighing_closed_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

COMMENT ON COLUMN stock_issues.weighing_closed_at IS 'Lúc kết thúc đợt cân; lần cân sau của lệnh tạo phiếu xuất mới';

ALTER TABLE stock_reservations
ADD COLUMN IF NOT EXISTS weighed_qty_base NUMERIC(18, 6) NOT NULL DEFAULT 0;

ALTER TABLE stock_reservations
ADD CONSTRAINT chk_stock_reservations_weighed_qty CHECK (
    weighed_qty_base >= 0
    AND weighed_qty_base <= qty_base
);

COMMENT ON COLUMN stock_reservations.weighed_qty_base IS 'Phần giữ tự động thêm vào cho hàng đã cân mà phiếu xuất chưa ghi sổ';

CREATE TABLE IF NOT EXISTS
    production_order_losses (
        id UUID NOT NULL DEFAULT uuidv7 (),
        production_order_id UUID NOT NULL,
        issue_line_id UUID NOT NULL,
        item_id UUID NOT NULL,
        lot_id UUID NOT NULL,
        qty_base NUMERIC(18, 6) NOT NULL,
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_production_order_losses PRIMARY KEY (id),
        CONSTRAINT uq_production_order_losses_issue_line_id UNIQUE (issue_line_id),
        CONSTRAINT chk_production_order_losses_qty CHECK (qty_base > 0)
    );

COMMENT ON TABLE production_order_losses IS 'Nguyên liệu đã xuất cho lệnh nhưng hỏng bỏ khi huỷ mẻ giữa chừng';

CREATE INDEX IF NOT EXISTS idx_production_order_losses_production_order_id ON production_order_losses (production_order_id);

CREATE INDEX IF NOT EXISTS idx_production_order_losses_lot_id ON production_order_losses (lot_id);

ALTER TABLE production_order_losses
ADD CONSTRAINT fk_production_order_losses_production_order_id FOREIGN KEY (production_order_id) REFERENCES production_orders (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_order_losses_issue_line_id FOREIGN KEY (issue_line_id) REFERENCES stock_issue_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_order_losses_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_order_losses_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

SELECT
    sync_updated_at_triggers ();

SELECT
    sync_audit_triggers ();
