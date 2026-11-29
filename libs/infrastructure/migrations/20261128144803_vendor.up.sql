-- ==========================================================
-- NHÀ CUNG CẤP (VENDORS)
--
-- - vendors: nhà cung cấp. Mã (code): chữ hoa, số, `.`, `_`, `-`; app tự trim + viết hoa.
-- - vendor_items: danh sách hàng mỗi nhà cung cấp được phép cung cấp (danh sách NCC được duyệt).
--   Dòng phiếu mua hàng chỉ được chọn hàng nằm trong danh sách của NCC trên phiếu.
-- - Xoá hẳn chỉ khi chưa có phiếu mua hàng (khoá ngoại RESTRICT chặn); đã có thì tắt is_active.
--   Xoá NCC / hàng hoá thì repo xoá các dòng vendor_items của nó trong cùng transaction.
-- ==========================================================
CREATE TABLE IF NOT EXISTS
    vendors (
        id UUID NOT NULL DEFAULT uuidv7 (),
        code VARCHAR(50) NOT NULL,
        name VARCHAR(255) NOT NULL,
        alias VARCHAR(255),
        tax_code VARCHAR(50), -- mã số thuế; không ràng buộc định dạng (NCC nước ngoài)
        address VARCHAR(255),
        phone VARCHAR(50),
        email VARCHAR(255), -- app chuyển chữ thường
        notes TEXT,
        is_active BOOLEAN NOT NULL DEFAULT TRUE,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_vendors PRIMARY KEY (id),
        CONSTRAINT uq_vendors_code UNIQUE (code),
        CONSTRAINT chk_vendors_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._-]*$')
    );

CREATE TABLE IF NOT EXISTS
    vendor_items (
        vendor_id UUID NOT NULL,
        item_id UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_vendor_items PRIMARY KEY (vendor_id, item_id)
    );

-- Tra ngược "hàng này mua của NCC nào" (khoá chính đã phủ chiều vendor_id).
CREATE INDEX IF NOT EXISTS idx_vendor_items_item_id ON vendor_items (item_id);

-- ==========================================================
-- Khoá ngoại
-- ==========================================================
ALTER TABLE vendor_items
ADD CONSTRAINT fk_vendor_items_vendor_id FOREIGN KEY (vendor_id) REFERENCES vendors (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE vendor_items
ADD CONSTRAINT fk_vendor_items_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

-- ==========================================================
-- Gắn trigger cho các bảng hiện có (luôn đặt cuối file)
-- ==========================================================
SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
