-- Restrict least-privilege runtime role `commerce_app` so append-only audit and
-- financial tables cannot be modified or deleted at runtime, and migration
-- metadata is inaccessible to the application role.
DO $migration$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = 'commerce_app') THEN
        IF to_regclass('public.audit_logs') IS NOT NULL THEN
            REVOKE UPDATE, DELETE ON TABLE public.audit_logs FROM commerce_app;
        END IF;
        IF to_regclass('public.payment_events') IS NOT NULL THEN
            REVOKE UPDATE, DELETE ON TABLE public.payment_events FROM commerce_app;
        END IF;
        IF to_regclass('public.settlements') IS NOT NULL THEN
            REVOKE UPDATE, DELETE ON TABLE public.settlements FROM commerce_app;
        END IF;
        IF to_regclass('public.consents') IS NOT NULL THEN
            REVOKE UPDATE, DELETE ON TABLE public.consents FROM commerce_app;
        END IF;
        IF to_regclass('public._sqlx_migrations') IS NOT NULL THEN
            REVOKE ALL PRIVILEGES ON TABLE public._sqlx_migrations FROM commerce_app;
        END IF;
    END IF;
END
$migration$;
