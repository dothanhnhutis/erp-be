ALTER TABLE goods_receipt_lines
ADD COLUMN exchange_rate NUMERIC(15, 6);

UPDATE goods_receipt_lines gl
SET exchange_rate = COALESCE(
        CASE
            WHEN g.status = 'DRAFT' THEN (
                SELECT po.exchange_rate
                FROM purchase_order_lines pol
                    JOIN purchase_orders po ON po.id = pol.po_id
                WHERE pol.id = gl.po_line_id
            )
        END,
        g.exchange_rate
    )
FROM goods_receipts g
WHERE g.id = gl.gr_id;

ALTER TABLE goods_receipt_lines
ALTER COLUMN exchange_rate SET NOT NULL,
ADD CONSTRAINT chk_goods_receipt_lines_exchange_rate CHECK (exchange_rate > 0);
