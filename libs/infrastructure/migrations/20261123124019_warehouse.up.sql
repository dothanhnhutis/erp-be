-- ==========================================================
-- KHO 3 CẤP: locations (kho) -> warehouse_zones (khu vực) -> storage_bins (vị trí)
--
-- - Mã (code): chữ hoa, số, `.`, `_`, `-`; app tự trim + viết hoa trước khi ghi.
--   Kho: duy nhất toàn hệ thống; khu vực: duy nhất trong kho; vị trí: duy nhất trong khu vực.
-- - Không chuyển cấp cha (khu vực sang kho khác...) để truy xuất ngược luôn đúng chuỗi lúc ghi.
-- - Xoá hẳn chỉ khi chưa được dùng (khoá ngoại RESTRICT chặn); đã có lịch sử thì tắt is_active.
-- - Dùng được = chính nó và mọi cấp trên đều is_active (app tính, không lưu thành cột).
-- ==========================================================
CREATE TABLE IF NOT EXISTS
    locations (
        id UUID NOT NULL DEFAULT uuidv7 (),
        code VARCHAR(20) NOT NULL,
        name VARCHAR(150) NOT NULL,
        address TEXT,
        is_active BOOLEAN NOT NULL DEFAULT TRUE,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_locations PRIMARY KEY (id),
        CONSTRAINT uq_locations_code UNIQUE (code),
        CONSTRAINT chk_locations_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._-]*$')
    );

CREATE TABLE IF NOT EXISTS
    warehouse_zones (
        id UUID NOT NULL DEFAULT uuidv7 (),
        location_id UUID NOT NULL,
        code VARCHAR(20) NOT NULL,
        name VARCHAR(150) NOT NULL,
        zone_type VARCHAR(20) NOT NULL, -- trùng items.item_type: RAW_MATERIAL | PACKAGING | FINISHED_GOOD | SEMI_FINISHED | SOLVENT
        is_active BOOLEAN NOT NULL DEFAULT TRUE,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_warehouse_zones PRIMARY KEY (id),
        CONSTRAINT uq_warehouse_zones_location_id_code UNIQUE (location_id, code),
        CONSTRAINT chk_warehouse_zones_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._-]*$'),
        CONSTRAINT chk_warehouse_zones_zone_type CHECK (
            zone_type IN (
                'RAW_MATERIAL',
                'PACKAGING',
                'FINISHED_GOOD',
                'SEMI_FINISHED',
                'SOLVENT'
            )
        )
    );

CREATE TABLE IF NOT EXISTS
    storage_bins (
        id UUID NOT NULL DEFAULT uuidv7 (),
        zone_id UUID NOT NULL,
        code VARCHAR(20) NOT NULL,
        name VARCHAR(150) NOT NULL,
        bin_type VARCHAR(20) NOT NULL, -- TEMPORARY (tạm trữ) | PRESERVATION (bảo quản) | DISPOSAL (loại bỏ) | RETURNS (hàng trả về)
        is_active BOOLEAN NOT NULL DEFAULT TRUE,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_storage_bins PRIMARY KEY (id),
        CONSTRAINT uq_storage_bins_zone_id_code UNIQUE (zone_id, code),
        CONSTRAINT chk_storage_bins_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._-]*$'),
        CONSTRAINT chk_storage_bins_bin_type CHECK (
            bin_type IN ('TEMPORARY', 'PRESERVATION', 'DISPOSAL', 'RETURNS')
        )
    );

-- ==========================================================
-- Khoá ngoại. Không cần index riêng: unique (location_id, code) / (zone_id, code)
-- đã là index có cột khoá ngoại đứng đầu.
-- ==========================================================
ALTER TABLE warehouse_zones
ADD CONSTRAINT fk_warehouse_zones_location_id FOREIGN KEY (location_id) REFERENCES locations (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE storage_bins
ADD CONSTRAINT fk_storage_bins_zone_id FOREIGN KEY (zone_id) REFERENCES warehouse_zones (id) ON DELETE RESTRICT ON UPDATE CASCADE;

-- ==========================================================
-- Gắn trigger cho các bảng hiện có (luôn đặt cuối file)
-- ==========================================================
SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
