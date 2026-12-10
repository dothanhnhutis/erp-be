-- ==========================================================
-- ĐÁNH GIÁ LẠI LÔ (gia hạn hạn dùng / kết luận kiểm nghiệm lại)
--
-- - Tới hạn dùng: worker `lot.retest` chuyển lô đã duyệt sang RETEST (như khi tới ngày kiểm
--   lại). Không có cột mới cho việc này.
-- - lot_reevaluations: mỗi lần QC chốt kết quả đánh giá lại một lô = một dòng, chỉ ghi thêm.
--   Bằng chứng bắt buộc: COA mới / thư gia hạn của NCC, kết quả tự kiểm, hoặc phiếu kết quả của
--   nơi kiểm nghiệm (file PDF / ảnh, bucket private). Một file dùng chung khi áp cho nhiều lô
--   nội bộ của cùng lô NCC.
-- - Đạt + có HSD mới: HSD mới ghi vào lots.expiry_date. Lô mua về (có lô NCC) vốn không có HSD
--   riêng → bật lots.expiry_extended để CHECK cho phép; HSD gốc vẫn nằm ở vendor_lots. Mọi chỗ
--   đọc hạn dùng đã lấy COALESCE(l.expiry_date, vl.expiry_date) nên HSD mới có hiệu lực ngay.
-- ==========================================================
CREATE TABLE IF NOT EXISTS
    lot_reevaluations (
        id UUID NOT NULL DEFAULT uuidv7 (),
        lot_id UUID NOT NULL,
        method VARCHAR(20) NOT NULL, -- VENDOR_COA | IN_HOUSE | EXTERNAL_LAB
        lab_name VARCHAR(255), -- nơi kiểm nghiệm (bắt buộc khi EXTERNAL_LAB)
        report_no VARCHAR(100), -- số COA / số phiếu kết quả
        tested_on DATE NOT NULL,
        result VARCHAR(10) NOT NULL, -- PASS | FAIL
        old_expiry_date DATE, -- HSD hiệu lực trước khi đánh giá lại
        new_expiry_date DATE, -- chỉ khi PASS; NULL = giữ HSD cũ
        new_retest_date DATE, -- chỉ khi PASS
        file_id UUID NOT NULL, -- files (visibility PRIVATE)
        notes VARCHAR(1000),
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        -- CỐ Ý KHÔNG CÓ updated_at: bảng bất biến.
        CONSTRAINT pk_lot_reevaluations PRIMARY KEY (id),
        CONSTRAINT chk_lot_reevaluations_method CHECK (
            method IN ('VENDOR_COA', 'IN_HOUSE', 'EXTERNAL_LAB')
        ),
        CONSTRAINT chk_lot_reevaluations_lab_name CHECK (
            method <> 'EXTERNAL_LAB'
            OR COALESCE(btrim(lab_name), '') <> ''
        ),
        CONSTRAINT chk_lot_reevaluations_result CHECK (result IN ('PASS', 'FAIL')),
        CONSTRAINT chk_lot_reevaluations_new_dates CHECK (
            result = 'PASS'
            OR (
                new_expiry_date IS NULL
                AND new_retest_date IS NULL
            )
        ),
        CONSTRAINT chk_lot_reevaluations_extends CHECK (
            new_expiry_date IS NULL
            OR old_expiry_date IS NULL
            OR new_expiry_date > old_expiry_date
        ),
        CONSTRAINT chk_lot_reevaluations_retest_before_expiry CHECK (
            new_retest_date IS NULL
            OR new_expiry_date IS NULL
            OR new_retest_date < new_expiry_date
        )
    );

CREATE INDEX IF NOT EXISTS idx_lot_reevaluations_lot_id ON lot_reevaluations (lot_id, created_at, id);

CREATE INDEX IF NOT EXISTS idx_lot_reevaluations_file_id ON lot_reevaluations (file_id);

ALTER TABLE lot_reevaluations
ADD CONSTRAINT fk_lot_reevaluations_lot_id FOREIGN KEY (lot_id) REFERENCES lots (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE lot_reevaluations
ADD CONSTRAINT fk_lot_reevaluations_file_id FOREIGN KEY (file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE lot_reevaluations
ADD CONSTRAINT fk_lot_reevaluations_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION protect_lot_reevaluations () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'hồ sơ đánh giá lại của lô chỉ được ghi thêm'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_lot_reevaluations_append_only';
END;
$$;

CREATE TRIGGER trg_lot_reevaluations_append_only BEFORE
UPDATE
OR DELETE ON lot_reevaluations FOR EACH ROW
EXECUTE FUNCTION protect_lot_reevaluations ();

INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'lot_reevaluations',
        'hồ sơ đánh giá lại append-only: bản thân đã là nhật ký (người, thời điểm, HSD cũ → mới)'
    )
ON CONFLICT (table_name) DO NOTHING;

-- ==========================================================
-- Lô mua về được gia hạn: có HSD riêng
-- ==========================================================
ALTER TABLE lots
ADD COLUMN IF NOT EXISTS expiry_extended BOOLEAN NOT NULL DEFAULT FALSE;

COMMENT ON COLUMN lots.expiry_extended IS 'HSD của lô đã được gia hạn qua đánh giá lại (lô mua về: lots.expiry_date thay HSD của lô NCC)';

ALTER TABLE lots
DROP CONSTRAINT IF EXISTS chk_lots_own_dates;

ALTER TABLE lots
-- Lô gắn lô NCC lấy NSX / HSD từ lô NCC; riêng HSD được gia hạn qua đánh giá lại thì nằm trên lô.
ADD CONSTRAINT chk_lots_own_dates CHECK (
    vendor_lot_id IS NULL
    OR (
        mfg_date IS NULL
        AND (
            expiry_date IS NULL
            OR expiry_extended
        )
    )
);

-- ==========================================================
-- Gắn trigger cho các bảng hiện có (luôn đặt cuối file)
-- ==========================================================
SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
