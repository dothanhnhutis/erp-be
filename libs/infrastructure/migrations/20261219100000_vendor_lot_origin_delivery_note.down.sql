ALTER TABLE goods_receipt_lines
DROP CONSTRAINT IF EXISTS chk_goods_receipt_lines_delivery_note_no,
DROP COLUMN IF EXISTS delivery_note_no;

ALTER TABLE vendor_lots
DROP CONSTRAINT IF EXISTS chk_vendor_lots_origin,
DROP COLUMN IF EXISTS origin;
