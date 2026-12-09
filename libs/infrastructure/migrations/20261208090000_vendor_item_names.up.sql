-- Mã hàng / tên hàng theo cách gọi của nhà cung cấp (in trên báo giá, hoá đơn của NCC).
-- Không bắt buộc; mã không trùng trong cùng một NCC (khác NCC thì được trùng).
ALTER TABLE vendor_items
ADD COLUMN vendor_item_code VARCHAR(100),
ADD COLUMN vendor_item_name VARCHAR(255),
ADD CONSTRAINT chk_vendor_items_vendor_item_code CHECK (
    vendor_item_code IS NULL
    OR btrim(vendor_item_code) <> ''
),
ADD CONSTRAINT chk_vendor_items_vendor_item_name CHECK (
    vendor_item_name IS NULL
    OR btrim(vendor_item_name) <> ''
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_vendor_items_vendor_item_code ON vendor_items (vendor_id, vendor_item_code)
WHERE
    vendor_item_code IS NOT NULL;
