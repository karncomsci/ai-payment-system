-- Local mock stack least-privilege runtime role.
-- The compose owner/migration connection runs as `commerce` and provisions the
-- API/worker login role. Other environments manage their own runtime role and
-- grants externally; this block is a no-op there.
DO $migration$
BEGIN
    IF current_user = 'commerce' AND current_database() = 'commerce' THEN
        IF NOT EXISTS (
            SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = 'commerce_app'
        ) THEN
            CREATE ROLE commerce_app LOGIN PASSWORD 'local-app-only'
                NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT
                NOREPLICATION NOBYPASSRLS;
        ELSE
            ALTER ROLE commerce_app LOGIN PASSWORD 'local-app-only'
                NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT
                NOREPLICATION NOBYPASSRLS;
        END IF;

        EXECUTE format('GRANT CONNECT ON DATABASE %I TO commerce_app', current_database());
        GRANT USAGE ON SCHEMA public TO commerce_app;
        GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO commerce_app;
        GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO commerce_app;
        GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA public TO commerce_app;

        ALTER DEFAULT PRIVILEGES IN SCHEMA public
            GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO commerce_app;
        ALTER DEFAULT PRIVILEGES IN SCHEMA public
            GRANT USAGE, SELECT ON SEQUENCES TO commerce_app;
        ALTER DEFAULT PRIVILEGES IN SCHEMA public
            GRANT EXECUTE ON FUNCTIONS TO commerce_app;
    END IF;
END
$migration$;
