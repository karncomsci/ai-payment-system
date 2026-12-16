ALTER TABLE outbox_jobs DROP CONSTRAINT outbox_jobs_kind_check;
ALTER TABLE outbox_jobs ADD CONSTRAINT outbox_jobs_kind_check CHECK (
    kind IN ('create_payment', 'create_stripe_checkout', 'reconcile_stripe_checkout',
             'delivery_message', 'paid_notification', 'admin_reconcile_payment')
);
