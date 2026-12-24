ALTER TABLE vendor_lots
DROP CONSTRAINT IF EXISTS uq_vendor_lots_item_vendor_code,
ADD CONSTRAINT uq_vendor_lots_item_vendor_code_dates UNIQUE NULLS NOT DISTINCT (
    item_id,
    vendor_id,
    vendor_lot_code,
    mfg_date,
    expiry_date
);
