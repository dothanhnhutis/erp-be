ALTER TABLE vendor_lots
DROP CONSTRAINT IF EXISTS uq_vendor_lots_item_vendor_code_dates,
ADD CONSTRAINT uq_vendor_lots_item_vendor_code UNIQUE NULLS NOT DISTINCT (item_id, vendor_id, vendor_lot_code);
