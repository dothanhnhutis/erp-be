-- ==========================================================
-- HÀNG HOÁ + ĐƠN VỊ TÍNH
--
-- - uoms: đơn vị tính. Mỗi nhóm (dimension) có 1 đơn vị mốc, ratio_to_anchor = số đơn vị mốc
--   trong 1 đơn vị này (mốc: g, mL, mm, cái). PACK (thùng, hộp, chai...) không có tỉ lệ chung:
--   hệ số khai báo riêng từng hàng hoá trong item_uom_conversions.
-- - Đơn vị chuẩn do `erp-seeder system` tạo (is_system), trigger chặn xoá và đổi mã/nhóm/tỉ lệ.
-- - Đơn vị cùng nhóm với đơn vị chính của hàng hoá tự quy đổi theo ratio_to_anchor; bảng
--   item_uom_conversions chỉ dành cho PACK hoặc khác nhóm (vd 1 L dung môi = 0,79 kg).
-- - Mã (code): chữ hoa, số, `.`, `_`, `-`; app tự trim + viết hoa trước khi ghi.
-- - Xoá hẳn chỉ khi chưa được dùng (khoá ngoại RESTRICT chặn); đã có lịch sử thì tắt is_active.
-- ==========================================================
CREATE TABLE IF NOT EXISTS
    uoms (
        id UUID NOT NULL DEFAULT uuidv7 (),
        code VARCHAR(20) NOT NULL,
        name VARCHAR(100) NOT NULL,
        dimension VARCHAR(10) NOT NULL, -- MASS | VOLUME | LENGTH | COUNT | PACK
        ratio_to_anchor NUMERIC(18, 6), -- số đơn vị mốc trong 1 đơn vị này; PACK = NULL
        is_system BOOLEAN NOT NULL DEFAULT FALSE, -- do erp-seeder tạo, bị trigger khoá
        is_active BOOLEAN NOT NULL DEFAULT TRUE,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_uoms PRIMARY KEY (id),
        CONSTRAINT uq_uoms_code UNIQUE (code),
        CONSTRAINT chk_uoms_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._-]*$'),
        CONSTRAINT chk_uoms_dimension CHECK (
            dimension IN ('MASS', 'VOLUME', 'LENGTH', 'COUNT', 'PACK')
        ),
        CONSTRAINT chk_uoms_ratio_to_anchor CHECK (
            (
                dimension = 'PACK'
                AND ratio_to_anchor IS NULL
            )
            OR (
                dimension <> 'PACK'
                AND ratio_to_anchor IS NOT NULL -- CHECK ra NULL được coi là đạt
                AND ratio_to_anchor > 0
            )
        )
    );

CREATE TABLE IF NOT EXISTS
    items (
        id UUID NOT NULL DEFAULT uuidv7 (),
        code VARCHAR(40) NOT NULL,
        name VARCHAR(255) NOT NULL,
        alias VARCHAR(255),
        item_type VARCHAR(20) NOT NULL, -- quyết định zone lưu & yêu cầu QC
        base_uom_id UUID NOT NULL, -- ĐƠN VỊ CHÍNH để lưu kho (thường là kg); không đổi sau khi tạo
        is_lot_managed BOOLEAN NOT NULL DEFAULT TRUE, -- mỹ phẩm: bắt buộc theo lô
        requires_qc BOOLEAN NOT NULL DEFAULT TRUE, -- bắt buộc kiểm nhập (IQC) trước khi nhập kho
        -- FALSE = không nhập / xuất kho (vd nước RO tự sản xuất): không tồn kho, không lô, không
        -- kiểm nhập, không mua. Không đổi sau khi tạo.
        is_stock_tracked BOOLEAN NOT NULL DEFAULT TRUE,
        is_active BOOLEAN NOT NULL DEFAULT TRUE,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_items PRIMARY KEY (id),
        CONSTRAINT uq_items_code UNIQUE (code),
        CONSTRAINT chk_items_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._-]*$'),
        CONSTRAINT chk_items_untracked_no_lot_qc CHECK (
            is_stock_tracked
            OR (
                NOT is_lot_managed
                AND NOT requires_qc
            )
        ),
        CONSTRAINT chk_items_item_type CHECK (
            item_type IN (
                'RAW_MATERIAL',
                'PACKAGING',
                'FINISHED_GOOD',
                'SEMI_FINISHED',
                'SOLVENT'
            )
        )
    );

CREATE TABLE IF NOT EXISTS
    item_uom_conversions (
        item_id UUID NOT NULL,
        uom_id UUID NOT NULL, -- đơn vị thay thế (vd thùng)
        factor_to_base NUMERIC(18, 6) NOT NULL, -- 1 uom = factor_to_base × base_uom
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_item_uom_conversions PRIMARY KEY (item_id, uom_id),
        CONSTRAINT chk_item_uom_conversions_factor_to_base CHECK (factor_to_base > 0)
    );

-- ==========================================================
-- Khoá ngoại. Xoá hàng hoá: app xoá các dòng quy đổi trong cùng transaction.
-- ==========================================================
ALTER TABLE items
ADD CONSTRAINT fk_items_base_uom_id FOREIGN KEY (base_uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE item_uom_conversions
ADD CONSTRAINT fk_item_uom_conversions_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE item_uom_conversions
ADD CONSTRAINT fk_item_uom_conversions_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

-- ==========================================================
-- Bảo vệ đơn vị hệ thống (is_system): không xoá, không đổi mã / nhóm / tỉ lệ.
-- Vẫn đổi được tên và bật/tắt. Chặn ở tầng DB vì app không phải đường duy nhất ghi vào DB.
-- TRUNCATE không kích hoạt trigger row-level nên `erp-seeder dev --reset` vẫn chạy được.
-- ==========================================================
CREATE
OR REPLACE FUNCTION protect_system_uoms () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF NOT OLD.is_system THEN
        IF TG_OP = 'UPDATE' AND NEW.is_system THEN
            RAISE EXCEPTION 'không thể biến đơn vị do người dùng tạo thành đơn vị hệ thống (đơn vị %)', OLD.code
                USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_uoms_system_protected';
        END IF;
        IF TG_OP = 'DELETE' THEN
            RETURN OLD;
        END IF;
        RETURN NEW;
    END IF;

    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'không thể xoá đơn vị hệ thống %', OLD.code
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_uoms_system_protected';
    END IF;

    IF NEW.is_system IS DISTINCT FROM OLD.is_system
        OR NEW.code IS DISTINCT FROM OLD.code
        OR NEW.dimension IS DISTINCT FROM OLD.dimension
        OR NEW.ratio_to_anchor IS DISTINCT FROM OLD.ratio_to_anchor THEN
        RAISE EXCEPTION 'không thể đổi mã, nhóm hoặc tỉ lệ của đơn vị hệ thống %', OLD.code
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_uoms_system_protected';
    END IF;

    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_uoms_protect_system BEFORE
UPDATE
OR DELETE ON uoms FOR EACH ROW
EXECUTE FUNCTION protect_system_uoms ();

-- ==========================================================
-- Gắn trigger cho các bảng hiện có (luôn đặt cuối file)
-- ==========================================================
SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
