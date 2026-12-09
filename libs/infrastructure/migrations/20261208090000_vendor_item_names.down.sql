DROP INDEX IF EXISTS uq_vendor_items_vendor_item_code;

ALTER TABLE vendor_items
DROP CONSTRAINT IF EXISTS chk_vendor_items_vendor_item_name,
DROP CONSTRAINT IF EXISTS chk_vendor_items_vendor_item_code,
DROP COLUMN IF EXISTS vendor_item_name,
DROP COLUMN IF EXISTS vendor_item_code;
