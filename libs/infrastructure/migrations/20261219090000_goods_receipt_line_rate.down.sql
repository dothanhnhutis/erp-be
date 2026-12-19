ALTER TABLE goods_receipt_lines
DROP CONSTRAINT IF EXISTS chk_goods_receipt_lines_exchange_rate,
DROP COLUMN IF EXISTS exchange_rate;
