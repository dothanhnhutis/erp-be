-- ==========================================================
-- 1. SỐ LÔ THỊ TRƯỜNG: in trên sản phẩm; một số lô thị trường gồm nhiều mẻ (nhiều lô nội bộ)
--    → không unique. Đặt trên lệnh (sửa được tới khi hoàn thành), chép sang lô làm ra.
-- ==========================================================
ALTER TABLE production_orders
ADD COLUMN market_lot_code VARCHAR(50),
ADD CONSTRAINT chk_production_orders_market_lot_code CHECK (market_lot_code ~ '^[A-Z0-9][A-Z0-9._/-]*$');

ALTER TABLE lots
ADD COLUMN market_lot_code VARCHAR(50),
ADD CONSTRAINT chk_lots_market_lot_code CHECK (market_lot_code ~ '^[A-Z0-9][A-Z0-9._/-]*$');

CREATE INDEX IF NOT EXISTS idx_lots_market_lot_code ON lots (market_lot_code, item_id)
WHERE
    market_lot_code IS NOT NULL;

-- ==========================================================
-- 2. CÂN XUẤT: kho lập dòng với SL theo công thức (planned_qty); người cân nhập số cân thực tế
--    (thay qty — số được ghi sổ); người khác người cân xác nhận (verified_*).
-- ==========================================================
ALTER TABLE stock_issue_lines
ADD COLUMN planned_qty NUMERIC(15, 3),
ADD COLUMN weighed_by UUID,
ADD COLUMN weighed_at TIMESTAMPTZ (3);

UPDATE stock_issue_lines
SET
    planned_qty = qty;

-- Dòng cũ đã kiểm cân: coi người lập phiếu là người cân (đúng quy ước cũ).
UPDATE stock_issue_lines l
SET
    weighed_by = i.created_by,
    weighed_at = l.verified_at
FROM
    stock_issues i
WHERE
    i.id = l.issue_id
    AND l.verified_at IS NOT NULL;

ALTER TABLE stock_issue_lines
ALTER COLUMN planned_qty
SET NOT NULL,
ADD CONSTRAINT chk_stock_issue_lines_planned_qty CHECK (planned_qty > 0),
ADD CONSTRAINT chk_stock_issue_lines_weighed CHECK ((weighed_by IS NULL) = (weighed_at IS NULL)),
ADD CONSTRAINT chk_stock_issue_lines_verified_after_weighed CHECK (
    verified_by IS NULL
    OR weighed_by IS NOT NULL
),
ADD CONSTRAINT fk_stock_issue_lines_weighed_by FOREIGN KEY (weighed_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

-- ==========================================================
-- 3. PHIẾU NHẬP: SL theo hoá đơn (tiền, PO, hoá đơn NCC) ≠ SL thực nhận khi kiểm lại (tồn, lô).
-- ==========================================================
ALTER TABLE goods_receipt_lines
ADD COLUMN invoice_qty NUMERIC(15, 3);

UPDATE goods_receipt_lines
SET
    invoice_qty = received_qty;

ALTER TABLE goods_receipt_lines
ALTER COLUMN invoice_qty
SET NOT NULL,
ADD CONSTRAINT chk_goods_receipt_lines_invoice_qty CHECK (invoice_qty > 0),
ADD COLUMN invoice_qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (invoice_qty * conversion_factor) STORED;

ALTER TABLE goods_receipt_lines
ALTER COLUMN line_amount
SET EXPRESSION AS (round(invoice_qty * unit_cost, 2));
