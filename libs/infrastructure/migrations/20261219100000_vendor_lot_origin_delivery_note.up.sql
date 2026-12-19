ALTER TABLE vendor_lots
ADD COLUMN origin VARCHAR(100),
ADD CONSTRAINT chk_vendor_lots_origin CHECK (
    origin IS NULL
    OR btrim(origin) <> ''
);

ALTER TABLE goods_receipt_lines
ADD COLUMN delivery_note_no VARCHAR(50),
ADD CONSTRAINT chk_goods_receipt_lines_delivery_note_no CHECK (
    delivery_note_no IS NULL
    OR btrim(delivery_note_no) <> ''
);

UPDATE goods_receipt_lines gl
SET delivery_note_no = g.delivery_note_no
FROM goods_receipts g
WHERE g.id = gl.gr_id
    AND btrim(COALESCE(g.delivery_note_no, '')) <> '';
