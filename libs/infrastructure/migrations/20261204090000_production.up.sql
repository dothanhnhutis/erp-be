-- ==========================================================
-- SẢN XUẤT: CÔNG THỨC (BOM) + LỆNH SẢN XUẤT + GIỮ HÀNG + NHẬP THÀNH PHẨM + TRẢ VẬT TƯ
--
-- - Hai loại sản xuất dùng chung bảng (production_type):
--     COMPOUNDING (pha chế): ra bán thành phẩm / thành phẩm dạng khối; mọi dòng thuộc một pha
--       (một chất có thể nằm ở nhiều pha).
--     PACKAGING (chiết rót – đóng gói): bán thành phẩm + bao bì → thành phẩm; không có pha.
-- - BOM: DRAFT → (gửi duyệt) → ACTIVE (người duyệt khác người tạo) → OBSOLETE. Chỉ BOM nháp
--   sửa được. Hai BOM ACTIVE của cùng một hàng không được chồng khoảng hiệu lực [from, to).
-- - Lệnh SX (`MO{YYMM}-0001`): DRAFT → RELEASED (chụp pha + định mức, giữ hàng) →
--   IN_PROGRESS (đã xuất NVL) → COMPLETED (nhập lô ra) | CANCELLED.
-- - Giữ hàng theo (lô, vị trí): stock_balances.reserved_qty_base do trigger cộng từ
--   stock_reservations ACTIVE; CHECK 0 ≤ giữ ≤ tồn → chứng từ khác lấy vào phần đã giữ bị DB
--   từ chối, kể cả khi ghi đồng thời.
-- - Xuất NVL = phiếu xuất PRODUCTION gắn lệnh (bỏ batch_ref); trả vật tư thừa = phiếu trả
--   (`RT{YYMM}-0001`, bút toán PRODUCTION_RETURN); nhập lô ra = phiếu nhập thành phẩm
--   (`PR{YYMM}-0001`, bút toán PRODUCTION_IN), một lần khi hoàn thành lệnh.
-- - Lô tự sản xuất mang NSX / HSD riêng (lots.mfg_date / expiry_date, độ chính xác ngày);
--   FEFO và cảnh báo dùng COALESCE(lô, lô NCC).
-- ==========================================================
CREATE EXTENSION IF NOT EXISTS btree_gist;

-- ==========================================================
-- Hàng hoá: số tháng hạn dùng của hàng tự sản xuất.
-- ==========================================================
ALTER TABLE items
ADD COLUMN IF NOT EXISTS shelf_life_months INTEGER;

ALTER TABLE items
ADD CONSTRAINT chk_items_shelf_life_months CHECK (shelf_life_months BETWEEN 1 AND 600),
ADD CONSTRAINT chk_items_untracked_no_shelf_life CHECK (
    is_stock_tracked
    OR shelf_life_months IS NULL
);

-- ==========================================================
-- CÔNG THỨC (BOM)
-- ==========================================================
-- Định mức tính cho `output_qty` đơn vị ra (lượng quy chiếu, vd "cho 24 hộp"). Lệnh SX nhân
-- theo lượng lệnh / (lượng quy chiếu × yield_rate), rồi chia (1 − scrap_rate) từng dòng.
CREATE TABLE IF NOT EXISTS
    boms (
        id UUID NOT NULL DEFAULT uuidv7 (),
        item_id UUID NOT NULL, -- hàng ra
        production_type VARCHAR(20) NOT NULL, -- COMPOUNDING | PACKAGING
        version INTEGER NOT NULL, -- 1, 2, 3… theo hàng
        output_qty NUMERIC(15, 3) NOT NULL,
        uom_id UUID NOT NULL,
        uom_code VARCHAR(20) NOT NULL, -- SNAPSHOT
        uom_name VARCHAR(100) NOT NULL, -- SNAPSHOT
        conversion_factor NUMERIC(18, 6) NOT NULL, -- SNAPSHOT
        output_qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (output_qty * conversion_factor) STORED,
        yield_rate NUMERIC(5, 4) NOT NULL DEFAULT 1, -- hiệu suất mẻ (0, 1]
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT', -- DRAFT | ACTIVE | OBSOLETE
        effective_from DATE NOT NULL,
        effective_to DATE, -- NULL = không hạn; hiệu lực [from, to)
        notes TEXT,
        created_by UUID NOT NULL,
        submitted_at TIMESTAMPTZ (3), -- nháp đã gửi duyệt
        submitted_by UUID,
        approved_at TIMESTAMPTZ (3),
        approved_by UUID,
        review_notes VARCHAR(1000), -- lý do trả lại gần nhất
        obsoleted_at TIMESTAMPTZ (3),
        obsoleted_by UUID,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_boms PRIMARY KEY (id),
        CONSTRAINT uq_boms_item_id_version UNIQUE (item_id, version),
        -- Để khoá ngoại (bom_id, item_id) của lệnh SX ép BOM đúng hàng ra.
        CONSTRAINT uq_boms_id_item_id UNIQUE (id, item_id),
        CONSTRAINT chk_boms_production_type CHECK (production_type IN ('COMPOUNDING', 'PACKAGING')),
        CONSTRAINT chk_boms_version CHECK (version > 0),
        CONSTRAINT chk_boms_output_qty CHECK (output_qty > 0),
        CONSTRAINT chk_boms_conversion_factor CHECK (conversion_factor > 0),
        CONSTRAINT chk_boms_yield_rate CHECK (
            yield_rate > 0
            AND yield_rate <= 1
        ),
        CONSTRAINT chk_boms_status CHECK (status IN ('DRAFT', 'ACTIVE', 'OBSOLETE')),
        CONSTRAINT chk_boms_effective CHECK (
            effective_to IS NULL
            OR effective_to > effective_from
        ),
        CONSTRAINT chk_boms_submitted CHECK (
            (submitted_at IS NULL) = (submitted_by IS NULL)
            AND (
                status = 'DRAFT'
                OR submitted_at IS NOT NULL
            )
        ),
        CONSTRAINT chk_boms_approved CHECK (
            (approved_at IS NULL) = (approved_by IS NULL)
            AND (status = 'DRAFT') = (approved_at IS NULL)
        ),
        -- Người duyệt khác người lập.
        CONSTRAINT chk_boms_approver CHECK (approved_by <> created_by),
        CONSTRAINT chk_boms_obsoleted CHECK (
            (obsoleted_at IS NULL) = (obsoleted_by IS NULL)
            AND (status = 'OBSOLETE') = (obsoleted_at IS NOT NULL)
        )
    );

ALTER TABLE boms
ADD CONSTRAINT ex_boms_active_period EXCLUDE USING gist (
    item_id
    WITH
        =,
        daterange (effective_from, effective_to, '[)')
    WITH
        &&
)
WHERE
    (status = 'ACTIVE');

CREATE INDEX IF NOT EXISTS idx_boms_status ON boms (status);

-- Pha của BOM pha chế (A, B, C…): nhiệt độ, tốc độ khuấy, thời gian ghi trong instructions.
CREATE TABLE IF NOT EXISTS
    bom_phases (
        id UUID NOT NULL DEFAULT uuidv7 (),
        bom_id UUID NOT NULL,
        seq INTEGER NOT NULL, -- thứ tự thực hiện
        code VARCHAR(10) NOT NULL,
        name VARCHAR(200) NOT NULL,
        instructions TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_bom_phases PRIMARY KEY (id),
        CONSTRAINT uq_bom_phases_bom_id_seq UNIQUE (bom_id, seq),
        CONSTRAINT uq_bom_phases_bom_id_code UNIQUE (bom_id, code),
        -- Để khoá ngoại (phase_id, bom_id) của dòng ép pha thuộc đúng BOM.
        CONSTRAINT uq_bom_phases_id_bom_id UNIQUE (id, bom_id),
        CONSTRAINT chk_bom_phases_seq CHECK (seq > 0),
        CONSTRAINT chk_bom_phases_code CHECK (code ~ '^[A-Z0-9][A-Z0-9._-]*$'),
        CONSTRAINT chk_bom_phases_name CHECK (btrim(name) <> '')
    );

-- Một thành phần có thể lặp ở nhiều dòng (nước RO ở pha A và pha C) → không UNIQUE theo hàng.
-- Lượng cần xuất = định mức / (1 − scrap_rate).
CREATE TABLE IF NOT EXISTS
    bom_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        bom_id UUID NOT NULL,
        line_no INTEGER NOT NULL,
        phase_id UUID, -- bắt buộc với pha chế, không có với chiết rót (app kiểm)
        component_item_id UUID NOT NULL,
        uom_id UUID NOT NULL,
        uom_code VARCHAR(20) NOT NULL, -- SNAPSHOT
        uom_name VARCHAR(100) NOT NULL, -- SNAPSHOT
        conversion_factor NUMERIC(18, 6) NOT NULL, -- SNAPSHOT
        qty NUMERIC(15, 3) NOT NULL,
        qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (qty * conversion_factor) STORED,
        scrap_rate NUMERIC(5, 4) NOT NULL DEFAULT 0, -- hao hụt [0, 1)
        notes VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_bom_lines PRIMARY KEY (id),
        CONSTRAINT uq_bom_lines_bom_id_line_no UNIQUE (bom_id, line_no),
        CONSTRAINT chk_bom_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_bom_lines_qty CHECK (qty > 0),
        CONSTRAINT chk_bom_lines_conversion_factor CHECK (conversion_factor > 0),
        CONSTRAINT chk_bom_lines_scrap_rate CHECK (
            scrap_rate >= 0
            AND scrap_rate < 1
        )
    );

CREATE INDEX IF NOT EXISTS idx_bom_lines_component_item_id ON bom_lines (component_item_id);

CREATE INDEX IF NOT EXISTS idx_bom_lines_phase_id ON bom_lines (phase_id)
WHERE
    phase_id IS NOT NULL;

-- ==========================================================
-- LỆNH SẢN XUẤT
-- ==========================================================
CREATE TABLE IF NOT EXISTS
    production_orders (
        id UUID NOT NULL DEFAULT uuidv7 (),
        order_number VARCHAR(20) NOT NULL, -- MO{YYMM}-0001
        production_type VARCHAR(20) NOT NULL, -- chép từ BOM
        item_id UUID NOT NULL,
        bom_id UUID NOT NULL,
        batch_no VARCHAR(50) NOT NULL, -- số lô ra = lot_code của lô nhập khi hoàn thành
        planned_qty NUMERIC(15, 3) NOT NULL,
        uom_id UUID NOT NULL,
        uom_code VARCHAR(20) NOT NULL, -- SNAPSHOT
        uom_name VARCHAR(100) NOT NULL, -- SNAPSHOT
        conversion_factor NUMERIC(18, 6) NOT NULL, -- SNAPSHOT
        planned_qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (planned_qty * conversion_factor) STORED,
        planned_start DATE NOT NULL,
        planned_end DATE NOT NULL,
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT',
        notes TEXT,
        produced_qty_base NUMERIC(18, 6), -- lượng nhập kho khi hoàn thành
        created_by UUID NOT NULL,
        released_at TIMESTAMPTZ (3),
        released_by UUID,
        completed_at TIMESTAMPTZ (3),
        completed_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_production_orders PRIMARY KEY (id),
        CONSTRAINT uq_production_orders_order_number UNIQUE (order_number),
        CONSTRAINT uq_production_orders_batch_no UNIQUE (batch_no),
        CONSTRAINT uq_production_orders_id_item_id UNIQUE (id, item_id),
        CONSTRAINT chk_production_orders_production_type CHECK (
            production_type IN ('COMPOUNDING', 'PACKAGING')
        ),
        CONSTRAINT chk_production_orders_batch_no CHECK (batch_no ~ '^[A-Z0-9][A-Z0-9._/-]*$'),
        CONSTRAINT chk_production_orders_planned_qty CHECK (planned_qty > 0),
        CONSTRAINT chk_production_orders_conversion_factor CHECK (conversion_factor > 0),
        CONSTRAINT chk_production_orders_planned_dates CHECK (planned_end >= planned_start),
        CONSTRAINT chk_production_orders_status CHECK (
            status IN ('DRAFT', 'RELEASED', 'IN_PROGRESS', 'COMPLETED', 'CANCELLED')
        ),
        -- Lệnh nháp xoá thật, không huỷ → mọi lệnh không nháp đều đã phát.
        CONSTRAINT chk_production_orders_released CHECK (
            (released_at IS NULL) = (released_by IS NULL)
            AND (status = 'DRAFT') = (released_at IS NULL)
        ),
        CONSTRAINT chk_production_orders_completed CHECK (
            (completed_at IS NULL) = (completed_by IS NULL)
            AND (status = 'COMPLETED') = (completed_at IS NOT NULL)
            AND (status = 'COMPLETED') = (produced_qty_base IS NOT NULL)
        ),
        CONSTRAINT chk_production_orders_produced_qty CHECK (produced_qty_base > 0),
        CONSTRAINT chk_production_orders_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_production_orders_status ON production_orders (status);

CREATE INDEX IF NOT EXISTS idx_production_orders_item_id ON production_orders (item_id);

CREATE INDEX IF NOT EXISTS idx_production_orders_bom_id ON production_orders (bom_id);

CREATE INDEX IF NOT EXISTS idx_production_orders_planned_start ON production_orders (planned_start DESC);

-- Pha chụp từ BOM lúc phát lệnh.
CREATE TABLE IF NOT EXISTS
    production_order_phases (
        id UUID NOT NULL DEFAULT uuidv7 (),
        order_id UUID NOT NULL,
        seq INTEGER NOT NULL,
        code VARCHAR(10) NOT NULL,
        name VARCHAR(200) NOT NULL,
        instructions TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_production_order_phases PRIMARY KEY (id),
        CONSTRAINT uq_production_order_phases_order_id_seq UNIQUE (order_id, seq),
        CONSTRAINT uq_production_order_phases_order_id_code UNIQUE (order_id, code),
        CONSTRAINT uq_production_order_phases_id_order_id UNIQUE (id, order_id)
    );

-- Định mức chụp lúc phát lệnh, đã nhân theo lượng lệnh và hao hụt (đơn vị chính). Lượng đã
-- xuất / đã trả tính từ sổ kho, không lưu ở đây. Đối chiếu bao bì lúc hoàn thành: lượng dùng
-- + hỏng; hàng không quản lý tồn (nước RO) chỉ ghi lượng dùng thực tế.
CREATE TABLE IF NOT EXISTS
    production_order_materials (
        id UUID NOT NULL DEFAULT uuidv7 (),
        order_id UUID NOT NULL,
        line_no INTEGER NOT NULL,
        phase_id UUID,
        bom_line_id UUID,
        item_id UUID NOT NULL,
        standard_qty_base NUMERIC(18, 6) NOT NULL, -- định mức cho lượng lệnh, chưa tính hao hụt
        scrap_rate NUMERIC(5, 4) NOT NULL,
        required_qty_base NUMERIC(18, 6) NOT NULL, -- lượng cần xuất (đã tính hao hụt, làm tròn lên)
        used_qty_base NUMERIC(18, 6),
        damaged_qty_base NUMERIC(18, 6),
        variance_notes VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_production_order_materials PRIMARY KEY (id),
        CONSTRAINT uq_production_order_materials_order_id_line_no UNIQUE (order_id, line_no),
        CONSTRAINT uq_production_order_materials_id_order_id UNIQUE (id, order_id),
        CONSTRAINT chk_production_order_materials_line_no CHECK (line_no > 0),
        CONSTRAINT chk_production_order_materials_standard_qty CHECK (standard_qty_base >= 0),
        CONSTRAINT chk_production_order_materials_scrap_rate CHECK (
            scrap_rate >= 0
            AND scrap_rate < 1
        ),
        CONSTRAINT chk_production_order_materials_required_qty CHECK (required_qty_base > 0),
        CONSTRAINT chk_production_order_materials_used_qty CHECK (used_qty_base >= 0),
        CONSTRAINT chk_production_order_materials_damaged_qty CHECK (damaged_qty_base >= 0)
    );

CREATE INDEX IF NOT EXISTS idx_production_order_materials_item_id ON production_order_materials (item_id);

-- ==========================================================
-- GIỮ HÀNG cho lệnh SX theo (lô, vị trí)
-- ==========================================================
-- qty_base = phần CÒN giữ: giảm dần khi xuất theo lệnh (về 0 → CONSUMED); nhả khi huỷ /
-- hoàn thành lệnh (RELEASED, giữ lại số còn giữ lúc nhả). Trigger cộng phần ACTIVE vào
-- stock_balances.reserved_qty_base.
CREATE TABLE IF NOT EXISTS
    stock_reservations (
        id UUID NOT NULL DEFAULT uuidv7 (),
        production_order_id UUID NOT NULL,
        item_id UUID NOT NULL,
        lot_id UUID NOT NULL,
        storage_bin_id UUID NOT NULL,
        qty_base NUMERIC(18, 6) NOT NULL,
        status VARCHAR(20) NOT NULL DEFAULT 'ACTIVE', -- ACTIVE | CONSUMED | RELEASED
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_stock_reservations PRIMARY KEY (id),
        CONSTRAINT chk_stock_reservations_status CHECK (status IN ('ACTIVE', 'CONSUMED', 'RELEASED')),
        CONSTRAINT chk_stock_reservations_qty CHECK (
            qty_base >= 0
            AND (
                status <> 'ACTIVE'
                OR qty_base > 0
            )
        )
    );

-- Mỗi (lệnh, lô, vị trí) chỉ một dòng đang giữ: giữ thêm thì cộng vào.
CREATE UNIQUE INDEX IF NOT EXISTS uidx_stock_reservations_active ON stock_reservations (production_order_id, lot_id, storage_bin_id)
WHERE
    status = 'ACTIVE';

CREATE INDEX IF NOT EXISTS idx_stock_reservations_lot_bin ON stock_reservations (lot_id, storage_bin_id)
WHERE
    status = 'ACTIVE';

CREATE INDEX IF NOT EXISTS idx_stock_reservations_item_id ON stock_reservations (item_id);

ALTER TABLE stock_balances
ADD COLUMN IF NOT EXISTS reserved_qty_base NUMERIC(18, 6) NOT NULL DEFAULT 0;

ALTER TABLE stock_balances
ADD CONSTRAINT chk_stock_balances_reserved CHECK (
    reserved_qty_base >= 0
    AND reserved_qty_base <= qty_base
);

-- Cộng phần đang giữ (ACTIVE) vào tồn (lô, vị trí). Dòng tồn luôn có (khoá ngoại).
CREATE
OR REPLACE FUNCTION apply_stock_reservation () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_old NUMERIC(18, 6) := 0;
    v_new NUMERIC(18, 6) := 0;
BEGIN
    IF TG_OP IN ('UPDATE', 'DELETE') AND OLD.status = 'ACTIVE' THEN
        v_old := OLD.qty_base;
        UPDATE stock_balances SET reserved_qty_base = reserved_qty_base - v_old
        WHERE lot_id = OLD.lot_id AND storage_bin_id = OLD.storage_bin_id;
    END IF;
    IF TG_OP IN ('INSERT', 'UPDATE') AND NEW.status = 'ACTIVE' THEN
        v_new := NEW.qty_base;
        UPDATE stock_balances SET reserved_qty_base = reserved_qty_base + v_new
        WHERE lot_id = NEW.lot_id AND storage_bin_id = NEW.storage_bin_id;
    END IF;
    RETURN NULL;
END;
$$;

CREATE TRIGGER trg_stock_reservations_apply
AFTER INSERT
OR
UPDATE
OR DELETE ON stock_reservations FOR EACH ROW
EXECUTE FUNCTION apply_stock_reservation ();

-- ==========================================================
-- Lô tự sản xuất: NSX / HSD riêng (ngày), lệnh sinh ra lô.
-- ==========================================================
ALTER TABLE lots
ADD COLUMN IF NOT EXISTS mfg_date DATE,
ADD COLUMN IF NOT EXISTS expiry_date DATE,
ADD COLUMN IF NOT EXISTS production_order_id UUID;

ALTER TABLE lots
-- Lô có ngày riêng không gắn lô NCC (hai nguồn hạn dùng không được chồng nhau).
ADD CONSTRAINT chk_lots_own_dates CHECK (
    vendor_lot_id IS NULL
    OR (
        mfg_date IS NULL
        AND expiry_date IS NULL
    )
),
ADD CONSTRAINT chk_lots_expiry_after_mfg CHECK (
    expiry_date IS NULL
    OR mfg_date IS NULL
    OR expiry_date > mfg_date
);

CREATE INDEX IF NOT EXISTS idx_lots_expiry_date ON lots (expiry_date)
WHERE
    expiry_date IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_lots_production_order_id ON lots (production_order_id)
WHERE
    production_order_id IS NOT NULL;

-- ==========================================================
-- Phiếu xuất sản xuất gắn lệnh (thay batch_ref). Dòng gắn định mức của lệnh + người kiểm cân
-- (khác người cân = người lập phiếu; app kiểm).
-- ==========================================================
ALTER TABLE stock_issues
ADD COLUMN IF NOT EXISTS production_order_id UUID;

ALTER TABLE stock_issues
DROP CONSTRAINT IF EXISTS chk_stock_issues_batch_ref;

ALTER TABLE stock_issues
DROP COLUMN IF EXISTS batch_ref;

ALTER TABLE stock_issues
ADD CONSTRAINT chk_stock_issues_production_order CHECK (
    (issue_type = 'PRODUCTION') = (production_order_id IS NOT NULL)
);

CREATE INDEX IF NOT EXISTS idx_stock_issues_production_order_id ON stock_issues (production_order_id)
WHERE
    production_order_id IS NOT NULL;

ALTER TABLE stock_issue_lines
ADD COLUMN IF NOT EXISTS production_order_material_id UUID,
ADD COLUMN IF NOT EXISTS verified_by UUID,
ADD COLUMN IF NOT EXISTS verified_at TIMESTAMPTZ (3);

ALTER TABLE stock_issue_lines
ADD CONSTRAINT chk_stock_issue_lines_verified CHECK ((verified_by IS NULL) = (verified_at IS NULL));

CREATE INDEX IF NOT EXISTS idx_stock_issue_lines_production_order_material_id ON stock_issue_lines (production_order_material_id)
WHERE
    production_order_material_id IS NOT NULL;

-- ==========================================================
-- NHẬP THÀNH PHẨM / BÁN THÀNH PHẨM — một phiếu mỗi lệnh (lúc hoàn thành).
-- ==========================================================
CREATE TABLE IF NOT EXISTS
    production_receipts (
        id UUID NOT NULL DEFAULT uuidv7 (),
        receipt_number VARCHAR(20) NOT NULL, -- PR{YYMM}-0001
        production_order_id UUID NOT NULL,
        item_id UUID NOT NULL,
        lot_id UUID NOT NULL,
        storage_bin_id UUID NOT NULL,
        uom_id UUID NOT NULL,
        uom_code VARCHAR(20) NOT NULL, -- SNAPSHOT
        uom_name VARCHAR(100) NOT NULL, -- SNAPSHOT
        conversion_factor NUMERIC(18, 6) NOT NULL, -- SNAPSHOT
        qty NUMERIC(15, 3) NOT NULL,
        qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (qty * conversion_factor) STORED,
        -- (giá trị NVL đã xuất − giá trị đã trả) / lượng nhập
        unit_cost_vnd NUMERIC(18, 6) NOT NULL,
        received_at TIMESTAMPTZ (3) NOT NULL,
        notes TEXT,
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_production_receipts PRIMARY KEY (id),
        CONSTRAINT uq_production_receipts_receipt_number UNIQUE (receipt_number),
        CONSTRAINT uq_production_receipts_production_order_id UNIQUE (production_order_id),
        CONSTRAINT chk_production_receipts_qty CHECK (qty > 0),
        CONSTRAINT chk_production_receipts_conversion_factor CHECK (conversion_factor > 0),
        CONSTRAINT chk_production_receipts_unit_cost_vnd CHECK (unit_cost_vnd >= 0)
    );

CREATE INDEX IF NOT EXISTS idx_production_receipts_lot_id ON production_receipts (lot_id);

-- ==========================================================
-- TRẢ VẬT TƯ THỪA về kho — ghi sổ ngay khi lập (POSTED), huỷ = đảo bút toán.
-- Chỉ trả đúng lô đã xuất cho lệnh, tối đa lượng đã xuất ròng (app kiểm).
-- ==========================================================
CREATE TABLE IF NOT EXISTS
    production_returns (
        id UUID NOT NULL DEFAULT uuidv7 (),
        return_number VARCHAR(20) NOT NULL, -- RT{YYMM}-0001
        production_order_id UUID NOT NULL,
        returned_at TIMESTAMPTZ (3) NOT NULL,
        notes TEXT,
        status VARCHAR(20) NOT NULL DEFAULT 'POSTED', -- POSTED | CANCELLED
        created_by UUID NOT NULL,
        cancelled_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_production_returns PRIMARY KEY (id),
        CONSTRAINT uq_production_returns_return_number UNIQUE (return_number),
        CONSTRAINT chk_production_returns_status CHECK (status IN ('POSTED', 'CANCELLED')),
        CONSTRAINT chk_production_returns_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_production_returns_production_order_id ON production_returns (production_order_id);

CREATE TABLE IF NOT EXISTS
    production_return_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        return_id UUID NOT NULL,
        line_no INTEGER NOT NULL,
        material_id UUID NOT NULL, -- định mức của lệnh
        item_id UUID NOT NULL,
        lot_id UUID NOT NULL,
        storage_bin_id UUID NOT NULL, -- vị trí nhận lại
        uom_id UUID NOT NULL,
        uom_code VARCHAR(20) NOT NULL, -- SNAPSHOT
        uom_name VARCHAR(100) NOT NULL, -- SNAPSHOT
        conversion_factor NUMERIC(18, 6) NOT NULL, -- SNAPSHOT
        qty NUMERIC(15, 3) NOT NULL,
        qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (qty * conversion_factor) STORED,
        notes VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_production_return_lines PRIMARY KEY (id),
        CONSTRAINT uq_production_return_lines_return_id_line_no UNIQUE (return_id, line_no),
        CONSTRAINT chk_production_return_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_production_return_lines_qty CHECK (qty > 0),
        CONSTRAINT chk_production_return_lines_conversion_factor CHECK (conversion_factor > 0)
    );

CREATE INDEX IF NOT EXISTS idx_production_return_lines_material_id ON production_return_lines (material_id);

CREATE INDEX IF NOT EXISTS idx_production_return_lines_lot_id ON production_return_lines (lot_id);

-- ==========================================================
-- Sổ kho: hai loại bút toán mới (đều là nhập, số dương) + hai cột nguồn.
-- ==========================================================
ALTER TABLE inventory_movements
ADD COLUMN IF NOT EXISTS production_receipt_id UUID,
ADD COLUMN IF NOT EXISTS production_return_line_id UUID;

ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS chk_inventory_movements_type;

ALTER TABLE inventory_movements
ADD CONSTRAINT chk_inventory_movements_type CHECK (
    movement_type IN (
        'OPENING',
        'RECEIPT',
        'TRANSFER_OUT',
        'TRANSFER_IN',
        'ISSUE',
        'RETURN_OUT',
        'SCRAP',
        'ADJUSTMENT',
        'PRODUCTION_IN',
        'PRODUCTION_RETURN'
    )
);

ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS chk_inventory_movements_direction;

ALTER TABLE inventory_movements
ADD CONSTRAINT chk_inventory_movements_direction CHECK (
    CASE
        WHEN movement_type IN (
            'OPENING',
            'RECEIPT',
            'TRANSFER_IN',
            'PRODUCTION_IN',
            'PRODUCTION_RETURN'
        ) THEN (qty_base > 0) = (reverses_movement_id IS NULL)
        WHEN movement_type IN ('TRANSFER_OUT', 'ISSUE', 'RETURN_OUT', 'SCRAP') THEN (qty_base < 0) = (reverses_movement_id IS NULL)
        ELSE TRUE
    END
);

ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS chk_inventory_movements_source;

ALTER TABLE inventory_movements
ADD CONSTRAINT chk_inventory_movements_source CHECK (
    num_nonnulls (
        opening_line_id,
        gr_line_id,
        transfer_line_id,
        issue_line_id,
        count_line_id,
        adjustment_line_id,
        production_receipt_id,
        production_return_line_id
    ) = 1
);

CREATE INDEX IF NOT EXISTS idx_inventory_movements_production_receipt_id ON inventory_movements (production_receipt_id)
WHERE
    production_receipt_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_inventory_movements_production_return_line_id ON inventory_movements (production_return_line_id)
WHERE
    production_return_line_id IS NOT NULL;

-- Bút toán đảo phải khớp cả hai cột nguồn mới.
CREATE
OR REPLACE FUNCTION check_inventory_movement () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_tracked BOOLEAN;
    v_orig inventory_movements%ROWTYPE;
BEGIN
    SELECT is_stock_tracked INTO v_tracked FROM items WHERE id = NEW.item_id;
    IF v_tracked IS FALSE THEN
        RAISE EXCEPTION 'hàng % không quản lý tồn kho, không ghi sổ kho', NEW.item_id
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_inventory_movements_stock_tracked';
    END IF;

    IF NEW.reverses_movement_id IS NOT NULL THEN
        SELECT * INTO v_orig FROM inventory_movements WHERE id = NEW.reverses_movement_id;
        IF NOT FOUND
            OR v_orig.reverses_movement_id IS NOT NULL
            OR v_orig.movement_type <> NEW.movement_type
            OR v_orig.lot_id <> NEW.lot_id
            OR v_orig.storage_bin_id <> NEW.storage_bin_id
            OR v_orig.qty_base <> -NEW.qty_base
            OR v_orig.unit_cost_vnd <> NEW.unit_cost_vnd
            OR v_orig.opening_line_id IS DISTINCT FROM NEW.opening_line_id
            OR v_orig.gr_line_id IS DISTINCT FROM NEW.gr_line_id
            OR v_orig.transfer_line_id IS DISTINCT FROM NEW.transfer_line_id
            OR v_orig.issue_line_id IS DISTINCT FROM NEW.issue_line_id
            OR v_orig.count_line_id IS DISTINCT FROM NEW.count_line_id
            OR v_orig.adjustment_line_id IS DISTINCT FROM NEW.adjustment_line_id
            OR v_orig.production_receipt_id IS DISTINCT FROM NEW.production_receipt_id
            OR v_orig.production_return_line_id IS DISTINCT FROM NEW.production_return_line_id THEN
            RAISE EXCEPTION 'bút toán đảo không khớp dòng gốc %', NEW.reverses_movement_id
                USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_inventory_movements_reversal';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;

-- ==========================================================
-- Thùng của lô thành phẩm (nhập khi hoàn thành lệnh).
-- ==========================================================
ALTER TABLE packages
ADD COLUMN IF NOT EXISTS production_receipt_id UUID;

ALTER TABLE packages
DROP CONSTRAINT IF EXISTS chk_packages_source;

ALTER TABLE packages
ADD CONSTRAINT chk_packages_source CHECK (
    num_nonnulls (gr_line_id, opening_line_id, production_receipt_id) <= 1
);

-- ==========================================================
-- CHỐNG VÒNG BOM: hàng không được chứa chính nó ở cấp dưới (kể cả tự tham chiếu).
-- Đồ thị = dòng của mọi BOM chưa OBSOLETE (cả nháp: không dựng vòng ở nháp rồi duyệt sau).
-- ==========================================================
CREATE
OR REPLACE FUNCTION assert_no_bom_cycle (p_parent UUID, p_component UUID) RETURNS VOID LANGUAGE plpgsql AS $$
DECLARE
    v_trail UUID[];
    v_codes TEXT;
BEGIN
    -- Có vòng ⇔ từ thành phần đi xuống quay lại được hàng ra. CYCLE lo việc dừng ở mọi độ sâu.
    WITH RECURSIVE down AS (
        SELECT p_component AS item_id, ARRAY[p_component] AS trail
        UNION ALL
        SELECT bl.component_item_id, d.trail || bl.component_item_id
        FROM down d
        JOIN boms b ON b.item_id = d.item_id AND b.status <> 'OBSOLETE'
        JOIN bom_lines bl ON bl.bom_id = b.id
    ) CYCLE item_id SET is_cycle USING path
    SELECT trail INTO v_trail FROM down WHERE item_id = p_parent LIMIT 1;

    IF v_trail IS NOT NULL THEN
        SELECT string_agg(i.code, ' -> ' ORDER BY p.ord) INTO v_codes
        FROM unnest(array_prepend(p_parent, v_trail)) WITH ORDINALITY AS p (item_id, ord)
        JOIN items i ON i.id = p.item_id;
        RAISE EXCEPTION 'công thức tạo vòng: %', v_codes
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_bom_lines_no_cycle';
    END IF;
END;
$$;

-- Tuần tự hoá mọi thao tác ghi đồ thị BOM: ở READ COMMITTED hai giao dịch thêm A→B và B→A
-- song song đều không thấy dòng chưa commit của nhau → đều "sạch" rồi tạo vòng.
CREATE
OR REPLACE FUNCTION check_bom_line_cycle () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_parent UUID;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtext('bom_graph'));
    SELECT item_id INTO v_parent FROM boms WHERE id = NEW.bom_id;
    PERFORM assert_no_bom_cycle(v_parent, NEW.component_item_id);
    RETURN NULL;
END;
$$;

-- Cạnh đồ thị còn do boms.item_id / boms.status quyết định: BOM OBSOLETE chứa X→Y, thêm Y→X
-- (hợp lệ) rồi bật lại BOM cũ → vòng. Đổi sang OBSOLETE chỉ bớt cạnh → khỏi quét.
CREATE
OR REPLACE FUNCTION check_bom_cycle () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    r RECORD;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtext('bom_graph'));
    IF NEW.status = 'OBSOLETE' THEN
        RETURN NULL;
    END IF;
    FOR r IN SELECT component_item_id FROM bom_lines WHERE bom_id = NEW.id LOOP
        PERFORM assert_no_bom_cycle(NEW.item_id, r.component_item_id);
    END LOOP;
    RETURN NULL;
END;
$$;

CREATE TRIGGER trg_bom_lines_no_cycle
AFTER INSERT
OR
UPDATE OF bom_id,
component_item_id ON bom_lines FOR EACH ROW
EXECUTE FUNCTION check_bom_line_cycle ();

CREATE TRIGGER trg_boms_no_cycle
AFTER
UPDATE OF item_id,
status ON boms FOR EACH ROW
EXECUTE FUNCTION check_bom_cycle ();

-- ==========================================================
-- Khoá ngoại.
-- ==========================================================
ALTER TABLE boms
ADD CONSTRAINT fk_boms_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_boms_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_boms_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_boms_submitted_by FOREIGN KEY (submitted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_boms_approved_by FOREIGN KEY (approved_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_boms_obsoleted_by FOREIGN KEY (obsoleted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE bom_phases
ADD CONSTRAINT fk_bom_phases_bom_id FOREIGN KEY (bom_id) REFERENCES boms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE bom_lines
ADD CONSTRAINT fk_bom_lines_bom_id FOREIGN KEY (bom_id) REFERENCES boms (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_bom_lines_phase FOREIGN KEY (phase_id, bom_id) REFERENCES bom_phases (id, bom_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_bom_lines_component_item_id FOREIGN KEY (component_item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_bom_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE production_orders
ADD CONSTRAINT fk_production_orders_bom FOREIGN KEY (bom_id, item_id) REFERENCES boms (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_orders_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_orders_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_orders_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_orders_released_by FOREIGN KEY (released_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_orders_completed_by FOREIGN KEY (completed_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_orders_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE production_order_phases
ADD CONSTRAINT fk_production_order_phases_order_id FOREIGN KEY (order_id) REFERENCES production_orders (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE production_order_materials
ADD CONSTRAINT fk_production_order_materials_order_id FOREIGN KEY (order_id) REFERENCES production_orders (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_order_materials_phase FOREIGN KEY (phase_id, order_id) REFERENCES production_order_phases (id, order_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_order_materials_bom_line_id FOREIGN KEY (bom_line_id) REFERENCES bom_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_order_materials_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_reservations
ADD CONSTRAINT fk_stock_reservations_production_order_id FOREIGN KEY (production_order_id) REFERENCES production_orders (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_stock_reservations_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_stock_reservations_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_stock_reservations_balance FOREIGN KEY (lot_id, storage_bin_id) REFERENCES stock_balances (lot_id, storage_bin_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_stock_reservations_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE lots
ADD CONSTRAINT fk_lots_production_order_id FOREIGN KEY (production_order_id) REFERENCES production_orders (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_issues
ADD CONSTRAINT fk_stock_issues_production_order_id FOREIGN KEY (production_order_id) REFERENCES production_orders (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE stock_issue_lines
ADD CONSTRAINT fk_stock_issue_lines_production_order_material_id FOREIGN KEY (production_order_material_id) REFERENCES production_order_materials (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_stock_issue_lines_verified_by FOREIGN KEY (verified_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE production_receipts
ADD CONSTRAINT fk_production_receipts_order FOREIGN KEY (production_order_id, item_id) REFERENCES production_orders (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_receipts_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_receipts_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_receipts_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_receipts_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE production_returns
ADD CONSTRAINT fk_production_returns_production_order_id FOREIGN KEY (production_order_id) REFERENCES production_orders (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_returns_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_returns_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE production_return_lines
ADD CONSTRAINT fk_production_return_lines_return_id FOREIGN KEY (return_id) REFERENCES production_returns (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_return_lines_material_id FOREIGN KEY (material_id) REFERENCES production_order_materials (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_return_lines_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_return_lines_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_production_return_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_production_receipt_id FOREIGN KEY (production_receipt_id) REFERENCES production_receipts (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_inventory_movements_production_return_line_id FOREIGN KEY (production_return_line_id) REFERENCES production_return_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE packages
ADD CONSTRAINT fk_packages_production_receipt_id FOREIGN KEY (production_receipt_id) REFERENCES production_receipts (id) ON DELETE RESTRICT ON UPDATE CASCADE;

-- ==========================================================
-- Loại thông báo / chứng từ mới
-- ==========================================================
ALTER TABLE notifications
DROP CONSTRAINT IF EXISTS chk_notifications_type;

ALTER TABLE notifications
ADD CONSTRAINT chk_notifications_type CHECK (
    type IN (
        'LOT_QC_PENDING',
        'PO_CONFIRMED',
        'LOT_RELEASED',
        'LOT_REJECTED',
        'STOCK_COUNT_COUNTED',
        'INVENTORY_PERIOD_REOPENED',
        'STOCK_ALERT_DIGEST',
        'BOM_PENDING_APPROVAL',
        'PRODUCTION_ORDER_RELEASED',
        'PRODUCTION_SHORTAGE'
    )
);

ALTER TABLE notifications
DROP CONSTRAINT IF EXISTS chk_notifications_entity;

ALTER TABLE notifications
ADD CONSTRAINT chk_notifications_entity CHECK (
    (entity_type IS NULL) = (entity_id IS NULL)
    AND (
        entity_type IS NULL
        OR entity_type IN (
            'LOT',
            'GOODS_RECEIPT',
            'STOCK_OPENING',
            'PURCHASE_ORDER',
            'STOCK_COUNT',
            'INVENTORY_PERIOD',
            'STOCK_ALERT',
            'BOM',
            'PRODUCTION_ORDER'
        )
    )
);

ALTER TABLE notification_preferences
DROP CONSTRAINT IF EXISTS chk_notification_preferences_type;

ALTER TABLE notification_preferences
ADD CONSTRAINT chk_notification_preferences_type CHECK (
    type IN (
        'LOT_QC_PENDING',
        'PO_CONFIRMED',
        'LOT_RELEASED',
        'LOT_REJECTED',
        'STOCK_COUNT_COUNTED',
        'INVENTORY_PERIOD_REOPENED',
        'STOCK_ALERT_DIGEST',
        'BOM_PENDING_APPROVAL',
        'PRODUCTION_ORDER_RELEASED',
        'PRODUCTION_SHORTAGE'
    )
);

-- ==========================================================
-- Gắn trigger cho các bảng hiện có (luôn đặt cuối file)
-- ==========================================================
SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
