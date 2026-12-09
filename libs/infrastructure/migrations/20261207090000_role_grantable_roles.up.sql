-- ==========================================================
-- Tách quyền "dùng" vai trò khỏi quyền "gán" vai trò (ý tưởng `bind` của Kubernetes):
-- - role_grantable_roles: người giữ vai trò role_id được gán vai trò grantable_role_id cho người
--   khác (bắc cầu theo cạnh), kể cả khi không có các quyền của vai trò đó. Super Admin bao trùm
--   mọi vai trò trong code nên không cần dòng nào. Không có vòng, không trỏ chính nó, không trỏ
--   vai trò hệ thống (trigger) → hai người cùng vai trò không quản lý được nhau.
-- - user_roles.granted_by: ai gán (gán lúc nào = created_at).
-- - Quyền USER_ROLE_ASSIGN tách khỏi USER_UPDATE (chỉ còn sửa thông tin); vai trò đang có
--   USER_UPDATE được cấp thêm, và được điền sẵn cạnh tới các vai trò có tập quyền là tập con
--   thực sự (giữ gần đúng hành vi của luật cũ "chỉ gán vai trò có quyền ⊆ quyền của mình").
-- ==========================================================

-- 1. Người gán vai trò. NULL = gán trước khi có cột, hoặc do hệ thống (seeder).
ALTER TABLE user_roles
ADD COLUMN IF NOT EXISTS granted_by UUID;

ALTER TABLE user_roles
ADD CONSTRAINT fk_user_roles_granted_by FOREIGN KEY (granted_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE INDEX IF NOT EXISTS idx_user_roles_granted_by ON user_roles (granted_by);

COMMENT ON COLUMN user_roles.granted_by IS 'Người gán vai trò; NULL = trước khi có cột hoặc do hệ thống';

COMMENT ON COLUMN user_roles.created_at IS 'Gán vai trò lúc nào';

-- 2. Vai trò nào được gán vai trò nào
CREATE TABLE IF NOT EXISTS
    role_grantable_roles (
        role_id UUID NOT NULL, -- vai trò của người gán
        grantable_role_id UUID NOT NULL, -- vai trò được phép gán cho người khác
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_role_grantable_roles PRIMARY KEY (role_id, grantable_role_id),
        CONSTRAINT chk_role_grantable_roles_not_self CHECK (role_id <> grantable_role_id),
        CONSTRAINT fk_role_grantable_roles_role_id FOREIGN KEY (role_id) REFERENCES roles (id) ON DELETE RESTRICT ON UPDATE CASCADE,
        CONSTRAINT fk_role_grantable_roles_grantable_role_id FOREIGN KEY (grantable_role_id) REFERENCES roles (id) ON DELETE RESTRICT ON UPDATE CASCADE
    );

CREATE INDEX IF NOT EXISTS idx_role_grantable_roles_grantable ON role_grantable_roles (grantable_role_id);

-- 3. Không trỏ vai trò hệ thống, không tạo vòng. Khoá advisory theo transaction: hai transaction
-- cùng thêm cạnh (A→B và B→A) chạy tuần tự → cái sau thấy cạnh của cái trước và bị chặn.
CREATE
OR REPLACE FUNCTION check_role_grantable_roles () RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    -- Cạnh cũ (khi UPDATE) không được tính là đường đi.
    v_old_role UUID;
    v_old_grantable UUID;
BEGIN
    IF TG_OP = 'UPDATE' THEN
        v_old_role := OLD.role_id;
        v_old_grantable := OLD.grantable_role_id;
    END IF;

    -- Trỏ chính nó: để CHECK chk_role_grantable_roles_not_self báo lỗi đúng tên.
    IF NEW.role_id = NEW.grantable_role_id THEN
        RETURN NEW;
    END IF;

    PERFORM pg_advisory_xact_lock(hashtext('role_grantable_roles'));

    IF EXISTS (SELECT 1 FROM roles WHERE id = NEW.grantable_role_id AND code IS NOT NULL) THEN
        RAISE EXCEPTION 'không thể cho phép gán vai trò hệ thống (role %)', NEW.grantable_role_id
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_role_grantable_roles_not_system';
    END IF;

    -- Từ vai trò được gán đi theo các cạnh hiện có mà tới được vai trò người gán → vòng.
    IF EXISTS (
        WITH RECURSIVE reach (id) AS (
            SELECT NEW.grantable_role_id
            UNION
            SELECT g.grantable_role_id
            FROM role_grantable_roles g
            JOIN reach r ON r.id = g.role_id
            WHERE (g.role_id, g.grantable_role_id) IS DISTINCT FROM (v_old_role, v_old_grantable)
        )
        SELECT 1 FROM reach WHERE id = NEW.role_id
    ) THEN
        RAISE EXCEPTION 'cạnh gán vai trò % → % tạo vòng', NEW.role_id, NEW.grantable_role_id
            USING ERRCODE = 'check_violation', CONSTRAINT = 'chk_role_grantable_roles_acyclic';
    END IF;

    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_role_grantable_roles_check BEFORE INSERT
OR
UPDATE ON role_grantable_roles FOR EACH ROW
EXECUTE FUNCTION check_role_grantable_roles ();

-- 4. Quyền gán vai trò (seeder `system` đồng bộ lại mô tả từ code)
INSERT INTO
    permissions (code, description)
VALUES
    (
        'USER_ROLE_ASSIGN',
        'Gán / bỏ vai trò của người dùng (chỉ các vai trò được phép gán)'
    )
ON CONFLICT (code) DO NOTHING;

INSERT INTO
    role_permissions (role_id, permission_id)
SELECT
    rp.role_id,
    ra.id
FROM
    role_permissions rp
    JOIN permissions pu ON pu.id = rp.permission_id
    AND pu.code = 'USER_UPDATE'
    CROSS JOIN permissions ra
WHERE
    ra.code = 'USER_ROLE_ASSIGN'
ON CONFLICT DO NOTHING;

-- 5. Điền sẵn cạnh: vai trò X (không phải hệ thống) có USER_ROLE_ASSIGN → mọi vai trò Y không phải
-- hệ thống có tập quyền ⊊ tập quyền của X. Tập con thực sự là thứ tự chặt → không có vòng.
WITH
    perms AS (
        SELECT
            r.id,
            r.code,
            COALESCE(
                array_agg(rp.permission_id) FILTER (
                    WHERE
                        rp.permission_id IS NOT NULL
                ),
                '{}'::UUID[]
            ) AS ids
        FROM
            roles r
            LEFT JOIN role_permissions rp ON rp.role_id = r.id
        GROUP BY
            r.id,
            r.code
    ),
    assigners AS (
        SELECT
            p.*
        FROM
            perms p
        WHERE
            p.code IS NULL
            AND EXISTS (
                SELECT 1
                FROM role_permissions rp
                JOIN permissions pr ON pr.id = rp.permission_id
                WHERE rp.role_id = p.id AND pr.code = 'USER_ROLE_ASSIGN'
            )
    )
INSERT INTO
    role_grantable_roles (role_id, grantable_role_id)
SELECT
    x.id,
    y.id
FROM
    assigners x
    JOIN perms y ON y.code IS NULL
    AND y.id <> x.id
    AND y.ids <@ x.ids
    AND NOT x.ids <@ y.ids
ON CONFLICT DO NOTHING;

SELECT sync_audit_triggers ();
