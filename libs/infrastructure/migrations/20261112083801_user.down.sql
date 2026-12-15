DROP VIEW IF EXISTS active_user_sessions;

DROP TABLE IF EXISTS user_avatars,
password_tokens,
user_sessions,
user_roles,
role_permissions,
files,
users,
roles,
permissions;

DROP FUNCTION IF EXISTS sync_updated_at_triggers ();

DROP FUNCTION IF EXISTS set_updated_at ();

DROP FUNCTION IF EXISTS protect_system_roles ();

DO $$
    BEGIN
        EXECUTE format('ALTER DATABASE %I RESET datestyle', current_database());
        EXECUTE format('ALTER DATABASE %I RESET timezone', current_database());
    END
$$;