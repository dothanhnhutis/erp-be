-- Trả lại xoá mềm cho roles. Role đã xoá thật không lấy lại được (xem audit_logs).
ALTER TABLE roles
ADD COLUMN IF NOT EXISTS deleted_at TIMESTAMPTZ (3); -- xoá mềm

ALTER TABLE roles
DROP CONSTRAINT IF EXISTS uq_roles_name;

DROP INDEX IF EXISTS idx_roles_status;

CREATE UNIQUE INDEX IF NOT EXISTS uq_roles_name ON roles (name)
WHERE
    deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_roles_status ON roles (status)
WHERE
    deleted_at IS NULL;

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

    IF NEW.deleted_at IS NOT NULL OR NEW.status <> 'ACTIVE' THEN
        RAISE EXCEPTION 'không thể xoá hoặc vô hiệu hoá role hệ thống %', OLD.code
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_roles_system_protected';
    END IF;

    RETURN NEW;
END;
$$;
