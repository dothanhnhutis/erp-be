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

DROP INDEX IF EXISTS uq_roles_name;

DROP INDEX IF EXISTS idx_roles_status;

ALTER TABLE roles
DROP COLUMN IF EXISTS deleted_at;

ALTER TABLE roles
ADD CONSTRAINT uq_roles_name UNIQUE (name);

CREATE INDEX IF NOT EXISTS idx_roles_status ON roles (status);
