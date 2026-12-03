-- ==========================================================
-- ĐỢT 12: HOÁ ĐƠN NCC, ĐỐI CHIẾU 3 BÊN, ĐIỀU CHỈNH GIÁ VỐN
--
-- - vendor_invoices + vendor_invoice_lines: hoá đơn của NCC (trục tài chính). Dòng hàng (GOODS)
--   trỏ dòng phiếu nhập đã ghi sổ theo PO; dòng FREIGHT (chi phí mua NCC tính thêm) phân bổ vào
--   giá vốn các dòng hàng; dòng OTHER không vào giá vốn.
-- - Trạng thái: DRAFT → (PENDING_APPROVAL khi lệch, chờ người duyệt) → POSTED → CANCELLED.
--   Lệch giá / lượng mà chưa có người duyệt (khác người lập) thì DB không cho POSTED.
-- - Ghi sổ hoá đơn: mỗi lô có dòng hàng → một dòng lot_cost_adjustments (giá cũ → giá mới) + bút
--   toán COST_ADJUSTMENT CHỈ CÓ GIÁ TRỊ (lượng 0) cho từng (lô, vị trí) còn tồn. Báo cáo / khoá
--   sổ cộng giá trị từ sổ kho nên tự gồm phần điều chỉnh. Phần đã xuất chỉ ghi số liệu (kế toán
--   xử lý), không sửa bút toán cũ. Huỷ hoá đơn = điều chỉnh ngược.
-- - inventory_movements.value_vnd thôi là cột generated: trigger tính round(qty × giá, 2) cho
--   mọi loại khác COST_ADJUSTMENT; CHECK vẫn ép đúng công thức đó.
-- ==========================================================
CREATE TABLE IF NOT EXISTS
    vendor_invoices (
        id UUID NOT NULL DEFAULT uuidv7 (),
        invoice_number VARCHAR(20) NOT NULL, -- số nội bộ VI{YYMM}-0001 (số của NCC có thể trùng giữa các NCC)
        vendor_id UUID NOT NULL,
        series VARCHAR(20), -- ký hiệu hoá đơn, vd 1C26TAA
        number VARCHAR(50) NOT NULL, -- số hoá đơn của NCC
        invoice_date DATE NOT NULL,
        received_date DATE, -- ngày mình nhận được hoá đơn
        due_date DATE, -- hạn thanh toán
        currency VARCHAR(3) NOT NULL DEFAULT 'VND', -- VND | USD; trùng tiền của phiếu nhập
        exchange_rate NUMERIC(15, 6) NOT NULL DEFAULT 1, -- 1 currency = exchange_rate VND
        subtotal NUMERIC(15, 2) NOT NULL DEFAULT 0, -- = SUM(line_amount) (trigger)
        tax_amount NUMERIC(15, 2) NOT NULL DEFAULT 0, -- = SUM(line_vat_amount) (trigger)
        total_amount NUMERIC(15, 2) GENERATED ALWAYS AS (subtotal + tax_amount) STORED,
        total_amount_vnd NUMERIC(20, 2) GENERATED ALWAYS AS ((subtotal + tax_amount) * exchange_rate) STORED,
        file_id UUID, -- PDF / ảnh hoá đơn (files, PRIVATE)
        xml_file_id UUID, -- XML hoá đơn điện tử (files, PRIVATE)
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT', -- DRAFT | PENDING_APPROVAL | POSTED | CANCELLED
        -- Kết quả đối chiếu lần gửi ghi sổ gần nhất: MATCHED | VARIANCE; nháp thì NULL.
        match_status VARCHAR(20),
        notes TEXT,
        created_by UUID NOT NULL,
        submitted_at TIMESTAMPTZ (3), -- lần gửi ghi sổ gần nhất
        submitted_by UUID,
        approved_at TIMESTAMPTZ (3), -- người duyệt phần lệch
        approved_by UUID,
        rejected_at TIMESTAMPTZ (3), -- lần trả lại gần nhất
        rejected_by UUID,
        reject_reason VARCHAR(500),
        posted_at TIMESTAMPTZ (3),
        posted_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_vendor_invoices PRIMARY KEY (id),
        CONSTRAINT uq_vendor_invoices_invoice_number UNIQUE (invoice_number),
        -- Ký hiệu bỏ trống vẫn không lách được trùng.
        CONSTRAINT uq_vendor_invoices_vendor_number UNIQUE NULLS NOT DISTINCT (vendor_id, series, number),
        CONSTRAINT chk_vendor_invoices_number CHECK (
            btrim(number) <> ''
            AND (
                series IS NULL
                OR btrim(series) <> ''
            )
        ),
        CONSTRAINT chk_vendor_invoices_status CHECK (
            status IN ('DRAFT', 'PENDING_APPROVAL', 'POSTED', 'CANCELLED')
        ),
        CONSTRAINT chk_vendor_invoices_match_status CHECK (
            (status = 'DRAFT') = (match_status IS NULL)
            AND (
                match_status IS NULL
                OR match_status IN ('MATCHED', 'VARIANCE')
            )
        ),
        CONSTRAINT chk_vendor_invoices_currency CHECK (currency IN ('VND', 'USD')),
        CONSTRAINT chk_vendor_invoices_exchange_rate CHECK (exchange_rate > 0),
        CONSTRAINT chk_vendor_invoices_vnd_rate CHECK (
            currency <> 'VND'
            OR exchange_rate = 1
        ),
        CONSTRAINT chk_vendor_invoices_amounts CHECK (
            subtotal >= 0
            AND tax_amount >= 0
        ),
        CONSTRAINT chk_vendor_invoices_due_date CHECK (
            due_date IS NULL
            OR due_date >= invoice_date
        ),
        CONSTRAINT chk_vendor_invoices_submitted CHECK (
            (submitted_at IS NULL) = (submitted_by IS NULL)
            AND (
                status = 'DRAFT'
                OR submitted_at IS NOT NULL
            )
        ),
        -- Hoá đơn lệch chỉ ghi sổ được khi có người duyệt, và người duyệt khác người lập.
        CONSTRAINT chk_vendor_invoices_approved CHECK (
            (approved_at IS NULL) = (approved_by IS NULL)
            AND (approved_at IS NOT NULL) = (
                match_status = 'VARIANCE'
                AND status IN ('POSTED', 'CANCELLED')
            )
            AND approved_by IS DISTINCT FROM created_by
        ),
        CONSTRAINT chk_vendor_invoices_rejected CHECK (
            (rejected_at IS NULL) = (rejected_by IS NULL)
            AND (rejected_at IS NULL) = (reject_reason IS NULL)
        ),
        CONSTRAINT chk_vendor_invoices_posted CHECK (
            (posted_by IS NULL) = (posted_at IS NULL)
            AND (status IN ('POSTED', 'CANCELLED')) = (posted_at IS NOT NULL)
        ),
        CONSTRAINT chk_vendor_invoices_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_vendor_invoices_status ON vendor_invoices (status);

CREATE INDEX IF NOT EXISTS idx_vendor_invoices_invoice_date ON vendor_invoices (invoice_date DESC);

CREATE INDEX IF NOT EXISTS idx_vendor_invoices_file_id ON vendor_invoices (file_id)
WHERE
    file_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_vendor_invoices_xml_file_id ON vendor_invoices (xml_file_id)
WHERE
    xml_file_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS
    vendor_invoice_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        invoice_id UUID NOT NULL,
        line_no INT NOT NULL, -- STT trong hoá đơn: app đánh max + 1
        line_type VARCHAR(10) NOT NULL, -- GOODS | FREIGHT | OTHER
        -- Dòng hàng: dòng phiếu nhập + hàng + đơn vị (chụp từ dòng phiếu nhập).
        gr_line_id UUID,
        item_id UUID,
        uom_id UUID,
        uom_code VARCHAR(20), -- SNAPSHOT
        uom_name VARCHAR(100), -- SNAPSHOT
        conversion_factor NUMERIC(18, 6), -- SNAPSHOT
        -- Dòng phí / khác: nội dung.
        description VARCHAR(255),
        qty NUMERIC(15, 3) NOT NULL, -- dòng hàng: theo đơn vị nhận
        qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (qty * conversion_factor) STORED,
        unit_price NUMERIC(15, 4) NOT NULL, -- theo tiền hoá đơn, chưa VAT
        vat_rate_pct NUMERIC(5, 2) NOT NULL DEFAULT 0,
        line_amount NUMERIC(15, 2) GENERATED ALWAYS AS (qty * unit_price) STORED,
        line_vat_amount NUMERIC(15, 2) GENERATED ALWAYS AS (qty * unit_price * vat_rate_pct / 100) STORED,
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_vendor_invoice_lines PRIMARY KEY (id),
        CONSTRAINT uq_vendor_invoice_lines_invoice_id_line_no UNIQUE (invoice_id, line_no),
        -- Một dòng phiếu nhập chỉ một dòng trong mỗi hoá đơn.
        CONSTRAINT uq_vendor_invoice_lines_invoice_id_gr_line_id UNIQUE (invoice_id, gr_line_id),
        CONSTRAINT chk_vendor_invoice_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_vendor_invoice_lines_line_type CHECK (line_type IN ('GOODS', 'FREIGHT', 'OTHER')),
        CONSTRAINT chk_vendor_invoice_lines_target CHECK (
            CASE line_type
                WHEN 'GOODS' THEN gr_line_id IS NOT NULL
                AND item_id IS NOT NULL
                AND uom_id IS NOT NULL
                AND uom_code IS NOT NULL
                AND uom_name IS NOT NULL
                AND conversion_factor IS NOT NULL
                AND description IS NULL
                ELSE num_nonnulls (
                    gr_line_id,
                    item_id,
                    uom_id,
                    uom_code,
                    uom_name,
                    conversion_factor
                ) = 0
                AND COALESCE(btrim(description), '') <> ''
            END
        ),
        CONSTRAINT chk_vendor_invoice_lines_qty CHECK (qty > 0),
        CONSTRAINT chk_vendor_invoice_lines_conversion_factor CHECK (
            conversion_factor IS NULL
            OR conversion_factor > 0
        ),
        CONSTRAINT chk_vendor_invoice_lines_unit_price CHECK (unit_price >= 0),
        CONSTRAINT chk_vendor_invoice_lines_vat_rate_pct CHECK (
            vat_rate_pct >= 0
            AND vat_rate_pct <= 100
        )
    );

CREATE INDEX IF NOT EXISTS idx_vendor_invoice_lines_gr_line_id ON vendor_invoice_lines (gr_line_id)
WHERE
    gr_line_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_vendor_invoice_lines_item_id ON vendor_invoice_lines (item_id)
WHERE
    item_id IS NOT NULL;

ALTER TABLE vendor_invoices
ADD CONSTRAINT fk_vendor_invoices_vendor_id FOREIGN KEY (vendor_id) REFERENCES vendors (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_invoices_file_id FOREIGN KEY (file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_invoices_xml_file_id FOREIGN KEY (xml_file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_invoices_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_invoices_submitted_by FOREIGN KEY (submitted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_invoices_approved_by FOREIGN KEY (approved_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_invoices_rejected_by FOREIGN KEY (rejected_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_invoices_posted_by FOREIGN KEY (posted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_invoices_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE INDEX IF NOT EXISTS idx_vendor_invoices_vendor_id ON vendor_invoices (vendor_id);

ALTER TABLE vendor_invoice_lines
ADD CONSTRAINT fk_vendor_invoice_lines_invoice_id FOREIGN KEY (invoice_id) REFERENCES vendor_invoices (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_invoice_lines_gr_line FOREIGN KEY (gr_line_id) REFERENCES goods_receipt_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_invoice_lines_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_vendor_invoice_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

-- Tổng tiền hoá đơn = tổng các dòng (cùng khuôn với PO). Chỉ ghi khi giá trị đổi.
CREATE
OR REPLACE FUNCTION sync_vendor_invoice_totals () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    v_id UUID := CASE WHEN TG_OP = 'DELETE' THEN OLD.invoice_id ELSE NEW.invoice_id END;
BEGIN
    UPDATE vendor_invoices v
    SET subtotal   = t.subtotal,
        tax_amount = t.tax_amount
    FROM (SELECT COALESCE(SUM(l.line_amount), 0)     AS subtotal,
                 COALESCE(SUM(l.line_vat_amount), 0) AS tax_amount
          FROM vendor_invoice_lines l
          WHERE l.invoice_id = v_id) t
    WHERE v.id = v_id
      AND (v.subtotal, v.tax_amount) IS DISTINCT FROM (t.subtotal, t.tax_amount);
    RETURN NULL;
END;
$$;

CREATE TRIGGER trg_vendor_invoice_lines_sync_totals
AFTER INSERT
OR DELETE
OR
UPDATE OF qty,
unit_price,
vat_rate_pct ON vendor_invoice_lines FOR EACH ROW
EXECUTE FUNCTION sync_vendor_invoice_totals ();

-- ==========================================================
-- ĐIỀU CHỈNH GIÁ VỐN LÔ (chỉ ghi thêm)
-- ==========================================================
-- Mỗi (hoá đơn, lô) một dòng lúc ghi sổ hoá đơn; huỷ hoá đơn thêm một dòng đảo (−chênh lệch).
--   amount_vnd          = tổng chênh lệch của lô (giá HĐ − giá phiếu nhập, kể cả tỷ giá; + phí
--                         vận chuyển phân bổ)
--   unit_cost_delta_vnd = round(amount_vnd / lot_qty_base, 6); giá mới = giá cũ + chênh lệch
--   remaining_*         = phần còn tồn lúc điều chỉnh (đã ghi bút toán COST_ADJUSTMENT)
--   consumed_value_vnd  = amount_vnd − remaining_value_vnd: phần của hàng đã ra khỏi lô, kế toán xử lý
CREATE TABLE IF NOT EXISTS
    lot_cost_adjustments (
        id UUID NOT NULL DEFAULT uuidv7 (),
        lot_id UUID NOT NULL,
        item_id UUID NOT NULL,
        invoice_id UUID NOT NULL,
        reverses_adjustment_id UUID,
        adjusted_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        lot_qty_base NUMERIC(18, 6) NOT NULL, -- lượng nhập của lô (mẫu số)
        amount_vnd NUMERIC(20, 2) NOT NULL,
        unit_cost_delta_vnd NUMERIC(18, 6) NOT NULL,
        old_unit_cost_vnd NUMERIC(18, 6) NOT NULL,
        new_unit_cost_vnd NUMERIC(18, 6) NOT NULL,
        remaining_qty_base NUMERIC(18, 6) NOT NULL,
        remaining_value_vnd NUMERIC(20, 2) NOT NULL,
        consumed_qty_base NUMERIC(18, 6) NOT NULL,
        consumed_value_vnd NUMERIC(20, 2) NOT NULL,
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        -- CỐ Ý KHÔNG CÓ updated_at: bảng bất biến.
        CONSTRAINT pk_lot_cost_adjustments PRIMARY KEY (id),
        CONSTRAINT uq_lot_cost_adjustments_reverses UNIQUE (reverses_adjustment_id),
        CONSTRAINT chk_lot_cost_adjustments_qty CHECK (
            lot_qty_base > 0
            AND remaining_qty_base >= 0
            AND consumed_qty_base = lot_qty_base - remaining_qty_base
        ),
        CONSTRAINT chk_lot_cost_adjustments_cost CHECK (
            old_unit_cost_vnd >= 0
            AND new_unit_cost_vnd >= 0
            AND new_unit_cost_vnd = old_unit_cost_vnd + unit_cost_delta_vnd
        ),
        CONSTRAINT chk_lot_cost_adjustments_value CHECK (
            consumed_value_vnd = amount_vnd - remaining_value_vnd
        )
    );

-- Mỗi hoá đơn điều chỉnh một lô đúng một lần (chưa tính dòng đảo).
CREATE UNIQUE INDEX IF NOT EXISTS uq_lot_cost_adjustments_invoice_lot ON lot_cost_adjustments (invoice_id, lot_id)
WHERE
    reverses_adjustment_id IS NULL;

CREATE INDEX IF NOT EXISTS idx_lot_cost_adjustments_lot_id ON lot_cost_adjustments (lot_id, adjusted_at);

CREATE INDEX IF NOT EXISTS idx_lot_cost_adjustments_item_id ON lot_cost_adjustments (item_id);

CREATE INDEX IF NOT EXISTS idx_lot_cost_adjustments_adjusted_at ON lot_cost_adjustments (adjusted_at);

ALTER TABLE lot_cost_adjustments
ADD CONSTRAINT fk_lot_cost_adjustments_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_lot_cost_adjustments_invoice_id FOREIGN KEY (invoice_id) REFERENCES vendor_invoices (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_lot_cost_adjustments_reverses FOREIGN KEY (reverses_adjustment_id) REFERENCES lot_cost_adjustments (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_lot_cost_adjustments_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION protect_lot_cost_adjustments () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'điều chỉnh giá vốn chỉ được ghi thêm; sửa sai bằng điều chỉnh ngược'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_lot_cost_adjustments_append_only';
END;
$$;

CREATE TRIGGER trg_lot_cost_adjustments_append_only BEFORE
UPDATE
OR DELETE ON lot_cost_adjustments FOR EACH ROW
EXECUTE FUNCTION protect_lot_cost_adjustments ();

-- Ngày điều chỉnh không được rơi vào kỳ kho đã khoá (cùng khoá advisory với sổ kho).
CREATE
OR REPLACE FUNCTION check_lot_cost_adjustment_period () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    PERFORM assert_inventory_period_open(NEW.adjusted_at, 'chk_lot_cost_adjustments_period_closed');
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_lot_cost_adjustments_period BEFORE INSERT ON lot_cost_adjustments FOR EACH ROW
EXECUTE FUNCTION check_lot_cost_adjustment_period ();

INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'lot_cost_adjustments',
        'điều chỉnh giá vốn append-only: bản thân đã là nhật ký (người, thời điểm, hoá đơn)'
    )
ON CONFLICT (table_name) DO NOTHING;

-- ==========================================================
-- Sổ kho: bút toán COST_ADJUSTMENT chỉ có giá trị (lượng 0) + cột nguồn cost_adjustment_id.
-- ==========================================================
ALTER TABLE inventory_movements
ADD COLUMN IF NOT EXISTS cost_adjustment_id UUID;

-- Giữ nguyên dữ liệu; từ nay trigger check_inventory_movement tính giá trị.
ALTER TABLE inventory_movements
ALTER COLUMN value_vnd
DROP EXPRESSION;

ALTER TABLE inventory_movements
ALTER COLUMN value_vnd
SET NOT NULL;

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
        'PRODUCTION_RETURN',
        'COST_ADJUSTMENT'
    )
);

-- Lượng 0 chỉ cho điều chỉnh giá; mọi loại khác phải có lượng.
ALTER TABLE inventory_movements
DROP CONSTRAINT IF EXISTS chk_inventory_movements_qty;

ALTER TABLE inventory_movements
ADD CONSTRAINT chk_inventory_movements_qty CHECK ((qty_base = 0) = (movement_type = 'COST_ADJUSTMENT'));

-- Giá trị = lượng × giá (làm tròn 2 số) với mọi loại trừ điều chỉnh giá; điều chỉnh giá không
-- đảo (huỷ hoá đơn = điều chỉnh ngược) và phải khác 0.
ALTER TABLE inventory_movements
ADD CONSTRAINT chk_inventory_movements_value CHECK (
    CASE
        WHEN movement_type = 'COST_ADJUSTMENT' THEN value_vnd <> 0
        AND reverses_movement_id IS NULL
        ELSE value_vnd = round(qty_base * unit_cost_vnd, 2)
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
        production_return_line_id,
        cost_adjustment_id
    ) = 1
    AND (cost_adjustment_id IS NOT NULL) = (movement_type = 'COST_ADJUSTMENT')
);

CREATE INDEX IF NOT EXISTS idx_inventory_movements_cost_adjustment_id ON inventory_movements (cost_adjustment_id)
WHERE
    cost_adjustment_id IS NOT NULL;

ALTER TABLE inventory_movements
ADD CONSTRAINT fk_inventory_movements_cost_adjustment_id FOREIGN KEY (cost_adjustment_id) REFERENCES lot_cost_adjustments (id) ON DELETE RESTRICT ON UPDATE CASCADE;

-- Tính giá trị (trừ điều chỉnh giá) + bút toán đảo phải khớp cả cột nguồn mới.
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

    IF NEW.movement_type <> 'COST_ADJUSTMENT' THEN
        NEW.value_vnd := round(NEW.qty_base * NEW.unit_cost_vnd, 2);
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
            OR v_orig.production_return_line_id IS DISTINCT FROM NEW.production_return_line_id
            OR v_orig.cost_adjustment_id IS DISTINCT FROM NEW.cost_adjustment_id THEN
            RAISE EXCEPTION 'bút toán đảo không khớp dòng gốc %', NEW.reverses_movement_id
                USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_inventory_movements_reversal';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;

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
        'PRODUCTION_SHORTAGE',
        'VENDOR_INVOICE_VARIANCE'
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
            'PRODUCTION_ORDER',
            'VENDOR_INVOICE'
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
        'PRODUCTION_SHORTAGE',
        'VENDOR_INVOICE_VARIANCE'
    )
);

-- ==========================================================
-- Gắn trigger cho các bảng hiện có (luôn đặt cuối file)
-- ==========================================================
SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
