-- ==========================================================
-- NHẬN HÀNG (GOODS RECEIPTS) + LÔ
--
-- - Phiếu nhận là TRỤC VẬT LÝ: hàng đã về chưa, bao nhiêu, lô nào. Không phụ thuộc module hoá
--   đơn (làm sau); phiếu chỉ GHI số / ngày / file hoá đơn.
-- - 2 nguồn: PURCHASE_ORDER (dòng trỏ dòng PO, giá lấy từ PO, sửa được theo hoá đơn) và
--   DIRECT (mua trực tiếp, tiểu ngạch: có thể không có NCC trong danh mục → ghi tên người bán,
--   bắt buộc có số + ngày hoá đơn khi ghi sổ, giá nhập theo hoá đơn).
-- - MỖI DÒNG đã ghi sổ sinh MỘT lô nội bộ (lots), kể cả hàng không theo lô: giá vốn đích danh
--   nằm trên lô → không bao giờ mất giá gốc của từng lần mua (vd hàng tiểu ngạch).
--   items.is_lot_managed chỉ quyết định khi XUẤT: phải chọn lô (true) hay app tự chọn FEFO/FIFO.
--   items.requires_qc quyết định lô mới vào QUARANTINE (bin TEMPORARY) hay RELEASED ngay.
-- - Số phiếu `GR{YYMM}-0001`, mã lô `LOT{YYMM}-0001`: app cấp qua document_number_counters.
-- - Trạng thái phiếu: DRAFT → POSTED → CANCELLED. Nháp xoá thật (app xoá dòng trước); đã ghi
--   sổ chỉ huỷ được bằng bút toán đảo trong sổ kho.
-- ==========================================================
-- LÔ CỦA NCC / NHÀ SẢN XUẤT: số lô in trên bao bì / COA, kèm 1 file COA (ảnh hoặc PDF, bucket
-- private). Nhận hàng trước, COA về sau → lô nội bộ gắn vendor_lot_id sau.
-- Ngày sản xuất / hạn dùng không bắt buộc (vd cồn chỉ có số lô). COA chỉ ghi mm/yyyy → lưu
-- ngày 01 + precision = 'MONTH'. HẠN DÙNG: hết hạn TỪ ngày expiry_date (MONTH: từ ngày 01 của
-- tháng) — FEFO và cảnh báo dùng thẳng cột này.
CREATE TABLE IF NOT EXISTS
    vendor_lots (
        id UUID NOT NULL DEFAULT uuidv7 (),
        item_id UUID NOT NULL,
        vendor_id UUID, -- NULL = mua trực tiếp / tiểu ngạch, không có NCC trong danh mục
        vendor_lot_code VARCHAR(100) NOT NULL, -- số lô in trên bao bì của NCC / nhà sản xuất
        manufacturer VARCHAR(255), -- nhà sản xuất ghi trên COA (có thể khác NCC)
        mfg_date DATE,
        mfg_date_precision VARCHAR(5), -- DAY | MONTH
        expiry_date DATE, -- hết hạn TỪ ngày này
        expiry_date_precision VARCHAR(5), -- DAY | MONTH
        coa_file_id UUID, -- files (visibility PRIVATE)
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_vendor_lots PRIMARY KEY (id),
        -- Để khoá ngoại (vendor_lot_id, item_id) ép lô NCC đúng hàng hoá.
        CONSTRAINT uq_vendor_lots_id_item_id UNIQUE (id, item_id),
        -- Không có NCC (NULL) vẫn không được trùng số lô của cùng hàng hoá.
        CONSTRAINT uq_vendor_lots_item_vendor_code UNIQUE NULLS NOT DISTINCT (item_id, vendor_id, vendor_lot_code),
        CONSTRAINT chk_vendor_lots_code CHECK (btrim(vendor_lot_code) <> ''),
        CONSTRAINT chk_vendor_lots_mfg_date CHECK (
            (mfg_date IS NULL) = (mfg_date_precision IS NULL)
            AND (
                mfg_date_precision IS NULL
                OR mfg_date_precision IN ('DAY', 'MONTH')
            )
            AND (
                mfg_date_precision IS DISTINCT FROM 'MONTH'
                OR EXTRACT(DAY FROM mfg_date) = 1
            )
        ),
        CONSTRAINT chk_vendor_lots_expiry_date CHECK (
            (expiry_date IS NULL) = (expiry_date_precision IS NULL)
            AND (
                expiry_date_precision IS NULL
                OR expiry_date_precision IN ('DAY', 'MONTH')
            )
            AND (
                expiry_date_precision IS DISTINCT FROM 'MONTH'
                OR EXTRACT(DAY FROM expiry_date) = 1
            )
        ),
        CONSTRAINT chk_vendor_lots_expiry_after_mfg CHECK (
            expiry_date IS NULL
            OR mfg_date IS NULL
            OR expiry_date > mfg_date
        )
    );

-- LÔ NỘI BỘ: 1 dòng nhập đã ghi sổ (hoặc 1 lô tồn đầu kỳ) = 1 lô. Mang giá vốn đích danh.
-- TRẠNG THÁI CHẤT LƯỢNG — khác trạng thái chứng từ: phiếu đã POSTED mà lô vẫn chờ QC là bình thường.
--   QUARANTINE = ở kho TẠM TRỮ, chờ IQC (mặc định khi items.requires_qc)
--   RELEASED   = QC đạt (hoặc hàng không cần QC) → chuyển sang BẢO QUẢN, mới được xuất sản xuất
--   REJECTED   = QC không đạt → trả NCC / huỷ
-- Chuyển được qua lại (vd đã RELEASED, kiểm lại không đạt → REJECTED); người + giờ của lần
-- duyệt / loại gần nhất được giữ.
CREATE TABLE IF NOT EXISTS
    lots (
        id UUID NOT NULL DEFAULT uuidv7 (),
        lot_code VARCHAR(50) NOT NULL, -- mã lô nội bộ (in nhãn); tồn đầu kỳ được giữ mã lô cũ
        item_id UUID NOT NULL,
        vendor_lot_id UUID, -- bổ sung khi COA về
        status VARCHAR(20) NOT NULL DEFAULT 'QUARANTINE', -- QUARANTINE | RELEASED | REJECTED
        -- Giá vốn / 1 đơn vị chính, VND, gồm chi phí mua phân bổ; cố định khi tạo lô.
        unit_cost_vnd NUMERIC(18, 6) NOT NULL,
        received_at TIMESTAMPTZ (3) NOT NULL, -- lúc hàng về (phiếu nhập) / ngày chốt tồn đầu
        released_at TIMESTAMPTZ (3),
        released_by UUID,
        rejected_at TIMESTAMPTZ (3),
        rejected_by UUID,
        qc_notes VARCHAR(1000),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_lots PRIMARY KEY (id),
        CONSTRAINT uq_lots_lot_code UNIQUE (lot_code),
        -- Để khoá ngoại (lot_id, item_id) ở dòng chứng từ / sổ kho ép lô đúng hàng hoá.
        CONSTRAINT uq_lots_id_item_id UNIQUE (id, item_id),
        CONSTRAINT chk_lots_lot_code CHECK (lot_code ~ '^[A-Z0-9][A-Z0-9._/-]*$'),
        CONSTRAINT chk_lots_status CHECK (status IN ('QUARANTINE', 'RELEASED', 'REJECTED')),
        CONSTRAINT chk_lots_unit_cost_vnd CHECK (unit_cost_vnd >= 0),
        CONSTRAINT chk_lots_released CHECK (
            (released_at IS NULL) = (released_by IS NULL)
            AND (
                status <> 'RELEASED'
                OR released_at IS NOT NULL
            )
        ),
        CONSTRAINT chk_lots_rejected CHECK (
            (rejected_at IS NULL) = (rejected_by IS NULL)
            AND (
                status <> 'REJECTED'
                OR rejected_at IS NOT NULL
            )
        )
    );

CREATE TABLE IF NOT EXISTS
    goods_receipts (
        id UUID NOT NULL DEFAULT uuidv7 (),
        gr_number VARCHAR(20) NOT NULL, -- GR{YYMM}-0001
        source_type VARCHAR(20) NOT NULL, -- PURCHASE_ORDER | DIRECT
        vendor_id UUID, -- 1 phiếu = 1 NCC (dòng có thể thuộc nhiều PO của NCC đó); NULL khi tiểu ngạch
        seller_name VARCHAR(255), -- người bán / nơi mua khi không có NCC trong danh mục
        invoice_no VARCHAR(50), -- số hoá đơn đi kèm hàng
        invoice_date DATE,
        invoice_file_id UUID, -- files (visibility PRIVATE)
        delivery_note_no VARCHAR(50), -- số phiếu giao hàng của bên bán
        received_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        received_by UUID NOT NULL, -- thủ kho nhận hàng / lập phiếu
        status VARCHAR(20) NOT NULL DEFAULT 'DRAFT', -- DRAFT | POSTED | CANCELLED
        currency VARCHAR(3) NOT NULL DEFAULT 'VND', -- VND | USD; phiếu theo PO: trùng tiền của PO
        exchange_rate NUMERIC(15, 6) NOT NULL DEFAULT 1, -- 1 currency = exchange_rate VND
        -- Chi phí mua (vận chuyển, bốc xếp, thông quan...), theo currency; app phân bổ vào giá vốn
        -- các dòng lúc ghi sổ (goods_receipt_lines.allocated_cost).
        extra_cost NUMERIC(15, 2) NOT NULL DEFAULT 0,
        extra_cost_notes VARCHAR(500),
        notes TEXT,
        posted_at TIMESTAMPTZ (3),
        posted_by UUID,
        cancelled_at TIMESTAMPTZ (3),
        cancelled_by UUID,
        cancel_reason VARCHAR(500),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_goods_receipts PRIMARY KEY (id),
        CONSTRAINT uq_goods_receipts_gr_number UNIQUE (gr_number),
        CONSTRAINT chk_goods_receipts_source_type CHECK (source_type IN ('PURCHASE_ORDER', 'DIRECT')),
        CONSTRAINT chk_goods_receipts_vendor CHECK (
            source_type <> 'PURCHASE_ORDER'
            OR vendor_id IS NOT NULL
        ),
        -- Không có NCC thì phải biết mua của ai.
        CONSTRAINT chk_goods_receipts_seller CHECK (
            vendor_id IS NOT NULL
            OR COALESCE(btrim(seller_name), '') <> ''
        ),
        -- Mua trực tiếp: giá vốn lấy theo hoá đơn → ghi sổ phải có số + ngày hoá đơn.
        CONSTRAINT chk_goods_receipts_invoice CHECK (
            (
                invoice_no IS NULL
                OR btrim(invoice_no) <> ''
            )
            AND (
                source_type <> 'DIRECT'
                OR status = 'DRAFT'
                OR (
                    invoice_no IS NOT NULL
                    AND invoice_date IS NOT NULL
                )
            )
        ),
        CONSTRAINT chk_goods_receipts_status CHECK (status IN ('DRAFT', 'POSTED', 'CANCELLED')),
        CONSTRAINT chk_goods_receipts_currency CHECK (currency IN ('VND', 'USD')),
        CONSTRAINT chk_goods_receipts_exchange_rate CHECK (exchange_rate > 0),
        CONSTRAINT chk_goods_receipts_vnd_rate CHECK (
            currency <> 'VND'
            OR exchange_rate = 1
        ),
        CONSTRAINT chk_goods_receipts_extra_cost CHECK (extra_cost >= 0),
        -- Chỉ phiếu đã ghi sổ mới huỷ được (nháp thì xoá) → POSTED / CANCELLED đều có người ghi sổ.
        CONSTRAINT chk_goods_receipts_posted CHECK (
            (posted_by IS NULL) = (posted_at IS NULL)
            AND (status = 'DRAFT') = (posted_at IS NULL)
        ),
        CONSTRAINT chk_goods_receipts_cancelled CHECK (
            (cancelled_by IS NULL) = (cancelled_at IS NULL)
            AND (cancelled_at IS NULL) = (cancel_reason IS NULL)
            AND (status = 'CANCELLED') = (cancelled_at IS NOT NULL)
        )
    );

CREATE INDEX IF NOT EXISTS idx_goods_receipts_vendor_id ON goods_receipts (vendor_id);

CREATE INDEX IF NOT EXISTS idx_goods_receipts_status ON goods_receipts (status);

CREATE INDEX IF NOT EXISTS idx_goods_receipts_received_at ON goods_receipts (received_at DESC);

CREATE TABLE IF NOT EXISTS
    goods_receipt_lines (
        id UUID NOT NULL DEFAULT uuidv7 (),
        gr_id UUID NOT NULL,
        line_no INT NOT NULL, -- STT trong phiếu: app đánh max + 1
        po_line_id UUID, -- NULL khi mua trực tiếp
        item_id UUID NOT NULL,
        uom_id UUID NOT NULL, -- đơn vị nhận (một trong các đơn vị dùng được của hàng hoá)
        uom_code VARCHAR(20) NOT NULL, -- SNAPSHOT
        uom_name VARCHAR(100) NOT NULL, -- SNAPSHOT
        conversion_factor NUMERIC(18, 6) NOT NULL, -- SNAPSHOT: 1 đơn vị nhận = factor đơn vị chính
        received_qty NUMERIC(15, 3) NOT NULL, -- theo đơn vị nhận
        received_qty_base NUMERIC(18, 6) GENERATED ALWAYS AS (received_qty * conversion_factor) STORED,
        storage_bin_id UUID NOT NULL, -- cần QC → bin TEMPORARY; không → PRESERVATION (app kiểm)
        vendor_lot_id UUID, -- lô NCC; bổ sung sau được (sửa lô nội bộ)
        lot_id UUID, -- lô nội bộ, app tạo lúc ghi sổ; NULL khi phiếu còn nháp
        -- Giá theo đơn vị nhận, theo currency phiếu, chưa gồm VAT được khấu trừ. Có PO: app điền
        -- giá PO khi tạo dòng, sửa được theo hoá đơn. 0 = hàng tặng / mẫu.
        unit_cost NUMERIC(15, 4) NOT NULL DEFAULT 0,
        line_amount NUMERIC(15, 2) GENERATED ALWAYS AS (round(received_qty * unit_cost, 2)) STORED,
        allocated_cost NUMERIC(15, 2) NOT NULL DEFAULT 0, -- phần extra_cost của phiếu, gán lúc ghi sổ
        package_count INT, -- số thùng / phuy (in nhãn)
        notes TEXT,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_goods_receipt_lines PRIMARY KEY (id),
        CONSTRAINT uq_goods_receipt_lines_gr_id_line_no UNIQUE (gr_id, line_no),
        -- Một lô nội bộ sinh từ đúng một dòng nhập.
        CONSTRAINT uq_goods_receipt_lines_lot_id UNIQUE (lot_id),
        CONSTRAINT chk_goods_receipt_lines_line_no CHECK (line_no > 0),
        CONSTRAINT chk_goods_receipt_lines_received_qty CHECK (received_qty > 0),
        CONSTRAINT chk_goods_receipt_lines_conversion_factor CHECK (conversion_factor > 0),
        CONSTRAINT chk_goods_receipt_lines_unit_cost CHECK (unit_cost >= 0),
        CONSTRAINT chk_goods_receipt_lines_allocated_cost CHECK (allocated_cost >= 0),
        CONSTRAINT chk_goods_receipt_lines_package_count CHECK (
            package_count IS NULL
            OR package_count > 0
        )
    );

CREATE INDEX IF NOT EXISTS idx_vendor_lots_vendor_id ON vendor_lots (vendor_id);

CREATE INDEX IF NOT EXISTS idx_lots_item_id_status ON lots (item_id, status);

CREATE INDEX IF NOT EXISTS idx_lots_vendor_lot_id ON lots (vendor_lot_id);

CREATE INDEX IF NOT EXISTS idx_goods_receipt_lines_po_line_id ON goods_receipt_lines (po_line_id)
WHERE
    po_line_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_goods_receipt_lines_item_id ON goods_receipt_lines (item_id);

-- ==========================================================
-- Khoá ngoại. Khoá kép (x_id, item_id) ép lô / lô NCC thuộc đúng hàng hoá của dòng.
-- ==========================================================
ALTER TABLE vendor_lots
ADD CONSTRAINT fk_vendor_lots_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE vendor_lots
ADD CONSTRAINT fk_vendor_lots_vendor_id FOREIGN KEY (vendor_id) REFERENCES vendors (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE vendor_lots
ADD CONSTRAINT fk_vendor_lots_coa_file_id FOREIGN KEY (coa_file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE lots
ADD CONSTRAINT fk_lots_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE lots
ADD CONSTRAINT fk_lots_vendor_lot FOREIGN KEY (vendor_lot_id, item_id) REFERENCES vendor_lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE lots
ADD CONSTRAINT fk_lots_released_by FOREIGN KEY (released_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE lots
ADD CONSTRAINT fk_lots_rejected_by FOREIGN KEY (rejected_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipts
ADD CONSTRAINT fk_goods_receipts_vendor_id FOREIGN KEY (vendor_id) REFERENCES vendors (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipts
ADD CONSTRAINT fk_goods_receipts_invoice_file_id FOREIGN KEY (invoice_file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipts
ADD CONSTRAINT fk_goods_receipts_received_by FOREIGN KEY (received_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipts
ADD CONSTRAINT fk_goods_receipts_posted_by FOREIGN KEY (posted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipts
ADD CONSTRAINT fk_goods_receipts_cancelled_by FOREIGN KEY (cancelled_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_gr_id FOREIGN KEY (gr_id) REFERENCES goods_receipts (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_po_line_id FOREIGN KEY (po_line_id) REFERENCES purchase_order_lines (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_uom_id FOREIGN KEY (uom_id) REFERENCES uoms (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_storage_bin_id FOREIGN KEY (storage_bin_id) REFERENCES storage_bins (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_vendor_lot FOREIGN KEY (vendor_lot_id, item_id) REFERENCES vendor_lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT fk_goods_receipt_lines_lot FOREIGN KEY (lot_id, item_id) REFERENCES lots (id, item_id) ON DELETE RESTRICT ON UPDATE CASCADE;

-- ==========================================================
-- Gắn trigger cho các bảng hiện có (luôn đặt cuối file)
-- ==========================================================
SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
