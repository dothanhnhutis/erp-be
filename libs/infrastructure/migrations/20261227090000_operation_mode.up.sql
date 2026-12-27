CREATE TABLE IF NOT EXISTS
    operation_mode_changes (
        id UUID NOT NULL DEFAULT uuidv7 (),
        mode VARCHAR(10) NOT NULL,
        reason VARCHAR(500) NOT NULL,
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_operation_mode_changes PRIMARY KEY (id),
        CONSTRAINT chk_operation_mode_changes_mode CHECK (mode IN ('BASIC', 'GMP')),
        CONSTRAINT chk_operation_mode_changes_reason CHECK (btrim(reason) <> '')
    );

CREATE INDEX IF NOT EXISTS idx_operation_mode_changes_created_at ON operation_mode_changes (created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_operation_mode_changes_created_by ON operation_mode_changes (created_by);

ALTER TABLE operation_mode_changes
ADD CONSTRAINT fk_operation_mode_changes_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION protect_operation_mode_changes () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'lịch sử đổi chế độ vận hành chỉ được ghi thêm'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_operation_mode_changes_append_only';
END;
$$;

CREATE TRIGGER trg_operation_mode_changes_append_only BEFORE
UPDATE
OR DELETE ON operation_mode_changes FOR EACH ROW
EXECUTE FUNCTION protect_operation_mode_changes ();

CREATE TABLE IF NOT EXISTS
    lot_tests (
        id UUID NOT NULL DEFAULT uuidv7 (),
        lot_id UUID NOT NULL,
        result VARCHAR(10) NOT NULL,
        lab_name VARCHAR(255),
        report_no VARCHAR(100),
        tested_on DATE NOT NULL,
        file_id UUID NOT NULL,
        notes VARCHAR(1000),
        created_by UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_lot_tests PRIMARY KEY (id),
        CONSTRAINT chk_lot_tests_result CHECK (result IN ('PASS', 'FAIL')),
        CONSTRAINT chk_lot_tests_fail_notes CHECK (
            result = 'PASS'
            OR COALESCE(btrim(notes), '') <> ''
        )
    );

CREATE INDEX IF NOT EXISTS idx_lot_tests_lot_id ON lot_tests (lot_id, created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_lot_tests_file_id ON lot_tests (file_id);

CREATE INDEX IF NOT EXISTS idx_lot_tests_created_by ON lot_tests (created_by);

ALTER TABLE lot_tests
ADD CONSTRAINT fk_lot_tests_lot_id FOREIGN KEY (lot_id) REFERENCES lots (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_lot_tests_file_id FOREIGN KEY (file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE,
ADD CONSTRAINT fk_lot_tests_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE
OR REPLACE FUNCTION protect_lot_tests () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'kết quả kiểm nghiệm của lô chỉ được ghi thêm'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_lot_tests_append_only';
END;
$$;

CREATE TRIGGER trg_lot_tests_append_only BEFORE
UPDATE
OR DELETE ON lot_tests FOR EACH ROW
EXECUTE FUNCTION protect_lot_tests ();

ALTER TABLE lots
ADD COLUMN IF NOT EXISTS release_basis VARCHAR(20);

ALTER TABLE lots
ADD CONSTRAINT chk_lots_release_basis CHECK (release_basis IN ('QC', 'WAREHOUSE'));

COMMENT ON COLUMN lots.release_basis IS 'Căn cứ cho dùng lô: QC đã duyệt hay kho tự tiếp nhận (chưa qua QC)';

SELECT
    set_config('ich_app.current_user_id', 'SYSTEM', TRUE);

UPDATE lots l
SET
    release_basis = CASE
        WHEN EXISTS (
            SELECT
                1
            FROM
                lot_status_events e
            WHERE
                e.lot_id = l.id
                AND e.from_status IS NOT NULL
                AND e.to_status = 'RELEASED'
        ) THEN 'QC'
        ELSE 'WAREHOUSE'
    END
WHERE
    l.released_at IS NOT NULL;

ALTER TABLE goods_receipt_lines
ADD COLUMN IF NOT EXISTS check_method VARCHAR(20),
ADD COLUMN IF NOT EXISTS check_matched BOOLEAN NOT NULL DEFAULT TRUE,
ADD COLUMN IF NOT EXISTS check_notes VARCHAR(500);

ALTER TABLE goods_receipt_lines
ADD CONSTRAINT chk_goods_receipt_lines_check_method CHECK (check_method IN ('LABEL', 'COA_PAPER', 'COA_EMAIL')),
ADD CONSTRAINT chk_goods_receipt_lines_check_mismatch CHECK (
    check_matched
    OR (
        check_method IS NOT NULL
        AND COALESCE(btrim(check_notes), '') <> ''
    )
);

COMMENT ON COLUMN goods_receipt_lines.check_method IS 'Kho đối chiếu hàng bằng gì khi nhận: nhãn phụ, COA giấy, COA qua mail';

ALTER TABLE stock_issue_lines
ADD COLUMN IF NOT EXISTS expired_use_reason VARCHAR(500),
ADD COLUMN IF NOT EXISTS expired_use_expiry DATE,
ADD COLUMN IF NOT EXISTS expired_use_by UUID,
ADD COLUMN IF NOT EXISTS expired_use_at TIMESTAMPTZ (3);

ALTER TABLE stock_issue_lines
ADD CONSTRAINT chk_stock_issue_lines_expired_use CHECK (
    (expired_use_at IS NULL) = (expired_use_by IS NULL)
    AND (expired_use_at IS NULL) = (expired_use_reason IS NULL)
),
ADD CONSTRAINT fk_stock_issue_lines_expired_use_by FOREIGN KEY (expired_use_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE INDEX IF NOT EXISTS idx_stock_issue_lines_expired_use ON stock_issue_lines (lot_id)
WHERE
    expired_use_at IS NOT NULL;

COMMENT ON COLUMN stock_issue_lines.expired_use_at IS 'Dòng xuất sản xuất được cho phép dùng lô hết hạn / chờ đánh giá lại';

CREATE
OR REPLACE FUNCTION lot_open_expired_input (p_lot_id UUID) RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
    WITH RECURSIVE used AS (
        SELECT gil.lot_id, gil.expired_use_at
        FROM lots l
        JOIN stock_issues gi ON gi.production_order_id = l.production_order_id AND gi.status = 'POSTED'
        JOIN stock_issue_lines gil ON gil.issue_id = gi.id
        WHERE l.id = p_lot_id
        UNION
        SELECT gil.lot_id, gil.expired_use_at
        FROM used u
        JOIN lots l ON l.id = u.lot_id
        JOIN stock_issues gi ON gi.production_order_id = l.production_order_id AND gi.status = 'POSTED'
        JOIN stock_issue_lines gil ON gil.issue_id = gi.id
    )
    SELECT EXISTS (
        SELECT 1 FROM used u
        WHERE u.expired_use_at IS NOT NULL
          AND NOT EXISTS (SELECT 1 FROM lot_reevaluations r
                          WHERE r.lot_id = u.lot_id AND r.result = 'PASS'
                            AND r.created_at >= u.expired_use_at)
    )
$$;

CREATE
OR REPLACE FUNCTION lot_test_result (p_lot_id UUID) RETURNS VARCHAR LANGUAGE sql STABLE AS $$
    SELECT t.result FROM lot_tests t WHERE t.lot_id = p_lot_id
    ORDER BY t.created_at DESC, t.id DESC LIMIT 1
$$;

CREATE
OR REPLACE FUNCTION lot_sale_blocked (p_lot_id UUID) RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
    SELECT COALESCE(lot_test_result(p_lot_id), '') <> 'PASS' AND lot_open_expired_input(p_lot_id)
$$;

INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'operation_mode_changes',
        'lịch sử đổi chế độ vận hành append-only: bản thân đã là nhật ký (người, thời điểm, lý do)'
    ),
    (
        'lot_tests',
        'kết quả kiểm nghiệm append-only: bản thân đã là nhật ký (người, thời điểm, kết quả)'
    )
ON CONFLICT (table_name) DO NOTHING;

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
