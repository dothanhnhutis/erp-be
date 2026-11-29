-- ==========================================================
-- Vai trò: bỏ xoá mềm, chuyển sang xoá thật khi không còn tham chiếu.
-- Lịch sử vẫn còn trong audit_logs (trigger audit ghi nguyên dòng bị DELETE).
-- App chặn xoá khi còn user (chưa xoá) được gán; role_permissions và lượt gán của user
-- đã xoá mềm bị xoá cùng role.
-- ==========================================================

-- 1. Xoá hẳn các role đã xoá mềm (role hệ thống không thể xoá mềm nên không có ở đây)
DELETE FROM user_roles
WHERE
    role_id IN (
        SELECT id FROM roles WHERE deleted_at IS NOT NULL
    );

DELETE FROM role_permissions
WHERE
    role_id IN (
        SELECT id FROM roles WHERE deleted_at IS NOT NULL
    );

DELETE FROM roles
WHERE
    deleted_at IS NOT NULL;

-- 2. Hàm bảo vệ role hệ thống: bỏ điều kiện deleted_at.
-- Phải thay TRƯỚC khi xoá cột: Postgres không theo dõi cột mà hàm plpgsql dùng.
CREATE
OR REPLACE FUNCTION protect_system_roles () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.code IS NULL THEN
        IF TG_OP = 'UPDATE' AND NEW.code IS NOT NULL THEN
            RAISE EXCEPTION 'không thể gán code cho role do người dùng tạo (role %)', OLD.id
                USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_roles_system_protected';
        END IF;
        IF TG_OP = 'DELETE' THEN
            RETURN OLD;
        END IF;
        RETURN NEW;
    END IF;

    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'không thể xoá role hệ thống %', OLD.code
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_roles_system_protected';
    END IF;

    IF NEW.code IS DISTINCT FROM OLD.code THEN
        RAISE EXCEPTION 'không thể đổi code của role hệ thống %', OLD.code
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_roles_system_protected';
    END IF;

    IF NEW.status <> 'ACTIVE' THEN
        RAISE EXCEPTION 'không thể vô hiệu hoá role hệ thống %', OLD.code
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_roles_system_protected';
    END IF;

    RETURN NEW;
END;
$$;

-- 3. Bỏ cột + index partial theo deleted_at
DROP INDEX IF EXISTS uq_roles_name;

DROP INDEX IF EXISTS idx_roles_status;

ALTER TABLE roles
DROP COLUMN IF EXISTS deleted_at;

-- 4. Tên duy nhất trên toàn bảng (giữ tên uq_roles_name: app dịch lỗi theo tên này)
ALTER TABLE roles
ADD CONSTRAINT uq_roles_name UNIQUE (name);

CREATE INDEX IF NOT EXISTS idx_roles_status ON roles (status);
