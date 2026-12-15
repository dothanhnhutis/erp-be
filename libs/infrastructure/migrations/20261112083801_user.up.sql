DO $$
    BEGIN
        EXECUTE format('ALTER DATABASE %I SET datestyle = %L', current_database(), 'ISO, DMY');
        EXECUTE format('ALTER DATABASE %I SET timezone = %L', current_database(), 'Asia/Ho_Chi_Minh');
    END
$$;

CREATE TABLE IF NOT EXISTS
    user_sessions (
        id UUID NOT NULL DEFAULT uuidv7 (),
        user_id UUID NOT NULL,
        refresh_token_hash CHAR(64) NOT NULL,
        previous_token_hash CHAR(64),
        rotated_at TIMESTAMPTZ (3),
        device_name VARCHAR(255),
        device_type VARCHAR(20) NOT NULL,
        app_version VARCHAR(50),
        user_agent TEXT,
        ip_address INET,
        revoked_at TIMESTAMPTZ (3),
        revoke_reason VARCHAR(20),
        last_seen_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        expires_at TIMESTAMPTZ (3) NOT NULL,
        absolute_expires_at TIMESTAMPTZ (3) NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT chk_revoke_reason CHECK (
            revoke_reason IN ('LOGOUT', 'FORCED', 'USER', 'EXPIRED', 'REUSED')
        ),
        CONSTRAINT chk_user_sessions_device_type CHECK (device_type IN ('web', 'desktop', 'mobile')),
        CONSTRAINT pk_user_sessions PRIMARY KEY (id)
    );

CREATE TABLE IF NOT EXISTS
    files (
        id UUID NOT NULL DEFAULT uuidv7 (),
        original_name TEXT NOT NULL,
        mime_type VARCHAR(100) NOT NULL,
        destination TEXT NOT NULL,
        file_name TEXT NOT NULL,
        path TEXT NOT NULL,
        size BIGINT NOT NULL,
        uploaded_by UUID NOT NULL,
        deleted_at TIMESTAMPTZ (3),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_files PRIMARY KEY (id)
    );

CREATE TABLE IF NOT EXISTS
    permissions (
        id UUID NOT NULL DEFAULT uuidv7 (),
        code VARCHAR(100) NOT NULL,
        description TEXT NOT NULL DEFAULT '',
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_permissions PRIMARY KEY (id),
        CONSTRAINT permissions_code_unique UNIQUE (code)
    );

CREATE TABLE IF NOT EXISTS
    role_permissions (
        role_id UUID NOT NULL,
        permission_id UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_role_permissions PRIMARY KEY (role_id, permission_id)
    );

CREATE TABLE IF NOT EXISTS
    roles (
        id UUID NOT NULL DEFAULT uuidv7 (),
        code VARCHAR(50),
        name VARCHAR(255) NOT NULL,
        description TEXT NOT NULL DEFAULT '',
        status VARCHAR(20) NOT NULL DEFAULT 'ACTIVE',
        deactivated_at TIMESTAMPTZ (3),
        deleted_at TIMESTAMPTZ (3),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_roles PRIMARY KEY (id),
        CONSTRAINT uq_roles_code UNIQUE (code),
        CONSTRAINT chk_roles_status CHECK (status IN ('ACTIVE', 'DEACTIVATED'))
    );

CREATE TABLE IF NOT EXISTS
    user_roles (
        user_id UUID NOT NULL,
        role_id UUID NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_user_roles PRIMARY KEY (user_id, role_id)
    );

CREATE TABLE IF NOT EXISTS
    users (
        id UUID NOT NULL DEFAULT uuidv7 (),
        email VARCHAR(255) NOT NULL,
        password_hash TEXT,
        username VARCHAR(100),
        status VARCHAR(20) NOT NULL DEFAULT 'PENDING_PASSWORD',
        deactivated_at TIMESTAMPTZ (3),
        deleted_at TIMESTAMPTZ (3),
        password_changed_at TIMESTAMPTZ (3),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_users PRIMARY KEY (id),
        CONSTRAINT chk_users_pending_password CHECK (
            status = 'PENDING_PASSWORD'
            OR password_hash IS NOT NULL
        ),
        CONSTRAINT chk_users_status CHECK (
            status IN ('ACTIVE', 'DEACTIVATED', 'PENDING_PASSWORD')
        )
    );

CREATE TABLE IF NOT EXISTS
    user_avatars (
        file_id UUID NOT NULL,
        user_id UUID NOT NULL,
        width INTEGER NOT NULL,
        height INTEGER NOT NULL,
        is_primary BOOLEAN NOT NULL DEFAULT FALSE,
        deleted_at TIMESTAMPTZ (3),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_user_avatars PRIMARY KEY (file_id, user_id)
    );

CREATE TABLE IF NOT EXISTS
    password_tokens (
        id UUID NOT NULL DEFAULT uuidv7 (),
        user_id UUID NOT NULL,
        token_hash TEXT NOT NULL,
        type VARCHAR(20) NOT NULL,
        expires_at TIMESTAMPTZ (3) NOT NULL,
        used_at TIMESTAMPTZ (3),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_password_tokens PRIMARY KEY (id),
        CONSTRAINT uq_password_tokens_token_hash UNIQUE (token_hash),
        CONSTRAINT chk_password_tokens_type CHECK (
            type IN ('INIT', 'RESET_PASSWORD')
        )
    );

CREATE INDEX idx_user_revoked ON user_sessions (user_id, revoked_at);

CREATE INDEX idx_user_sessions_active ON user_sessions (user_id, expires_at)
WHERE
    revoked_at IS NULL;

CREATE INDEX idx_files_deleted_at ON files (deleted_at)
WHERE
    deleted_at IS NULL;

CREATE UNIQUE INDEX uix_files_path ON files (path)
WHERE
    deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_roles_status ON roles (status)
WHERE
    deleted_at IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS uq_roles_name ON roles (name)
WHERE
    deleted_at IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_users_email_unique ON users (lower(email))
WHERE
    deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_users_status ON users (status)
WHERE
    deleted_at IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS uq_user_avatars_one_primary ON user_avatars (user_id)
WHERE
    is_primary IS TRUE
    AND deleted_at IS NULL;

CREATE INDEX idx_password_tokens_user_id ON password_tokens (user_id);

CREATE INDEX idx_password_tokens_expires_at ON password_tokens (expires_at);

CREATE INDEX IF NOT EXISTS idx_role_permissions_permission_id ON role_permissions (permission_id);

CREATE INDEX IF NOT EXISTS idx_user_roles_role_id ON user_roles (role_id);

CREATE INDEX IF NOT EXISTS idx_files_uploaded_by ON files (uploaded_by);

ALTER TABLE password_tokens
ADD CONSTRAINT fk_password_tokens_user_id FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE;

ALTER TABLE user_sessions
ADD CONSTRAINT fk_user_sessions_user_id FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE;

ALTER TABLE role_permissions
ADD CONSTRAINT fk_role_permissions_role_id FOREIGN KEY (role_id) REFERENCES roles (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE role_permissions
ADD CONSTRAINT fk_role_permissions_permission_id FOREIGN KEY (permission_id) REFERENCES permissions (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE user_roles
ADD CONSTRAINT fk_user_roles_user_id FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE user_roles
ADD CONSTRAINT fk_user_roles_role_id FOREIGN KEY (role_id) REFERENCES roles (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE user_avatars
ADD CONSTRAINT fk_user_avatars_user_id FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE user_avatars
ADD CONSTRAINT fk_user_avatars_file_id FOREIGN KEY (file_id) REFERENCES files (id) ON DELETE CASCADE ON UPDATE CASCADE;

ALTER TABLE files
ADD CONSTRAINT fk_files_uploaded_by FOREIGN KEY (uploaded_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

CREATE OR REPLACE VIEW
    active_user_sessions AS
SELECT
    id,
    user_id,
    rotated_at,
    device_name,
    device_type,
    app_version,
    ip_address,
    expires_at,
    absolute_expires_at,
    created_at,
    updated_at
FROM
    user_sessions
WHERE
    revoked_at IS NULL
    AND expires_at > NOW();

CREATE
OR REPLACE FUNCTION set_updated_at () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF NEW IS DISTINCT FROM OLD THEN
        NEW.updated_at := NOW();
    END IF;

    RETURN NEW;
END;
$$;

CREATE
OR REPLACE FUNCTION sync_updated_at_triggers () RETURNS INTEGER LANGUAGE plpgsql AS $$
DECLARE
    r          RECORD;
    v_trg_name TEXT;
    v_created  INTEGER := 0;
BEGIN
    FOR r IN
        SELECT c.oid, c.relname
        FROM pg_class c
                 JOIN pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = 'public'
          AND c.relkind IN ('r', 'p')
          AND NOT c.relispartition
          AND EXISTS (SELECT 1
                      FROM pg_attribute a
                      WHERE a.attrelid = c.oid
                        AND a.attname = 'updated_at'
                        AND NOT a.attisdropped)
        ORDER BY c.relname
        LOOP
            v_trg_name := left('trg_updated_at_' || r.relname, 63);

            CONTINUE WHEN EXISTS (SELECT 1
                                  FROM pg_trigger t
                                  WHERE t.tgrelid = r.oid
                                    AND t.tgname = v_trg_name);

            EXECUTE format(
                    'CREATE TRIGGER %I BEFORE UPDATE ON public.%I FOR EACH ROW EXECUTE FUNCTION set_updated_at()',
                    v_trg_name, r.relname);
            v_created := v_created + 1;
        END LOOP;

    RETURN v_created;
END;
$$;

SELECT sync_updated_at_triggers ();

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

CREATE TRIGGER trg_roles_protect_system BEFORE
UPDATE
OR DELETE ON roles FOR EACH ROW
EXECUTE FUNCTION protect_system_roles ();
