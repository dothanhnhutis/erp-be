-- Gỡ quyền gán vai trò riêng: quay về luật "chỉ gán vai trò có quyền ⊆ quyền của mình".
DELETE FROM role_permissions
WHERE
    permission_id IN (
        SELECT id FROM permissions WHERE code = 'USER_ROLE_ASSIGN'
    );

DELETE FROM permissions
WHERE
    code = 'USER_ROLE_ASSIGN';

DROP TABLE IF EXISTS role_grantable_roles;

DROP FUNCTION IF EXISTS check_role_grantable_roles ();

COMMENT ON COLUMN user_roles.created_at IS NULL;

DROP INDEX IF EXISTS idx_user_roles_granted_by;

ALTER TABLE user_roles
DROP CONSTRAINT IF EXISTS fk_user_roles_granted_by;

ALTER TABLE user_roles
DROP COLUMN IF EXISTS granted_by;
