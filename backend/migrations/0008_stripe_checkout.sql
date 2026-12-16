ALTER TABLE quotes DROP CONSTRAINT quotes_check2;
ALTER TABLE quotes ADD CONSTRAINT quotes_payment_methods_check CHECK (
    methods = ARRAY['LINK'] OR (channel = 'WEB' AND methods IN (
        ARRAY['PROMPTPAY_QR'], ARRAY['LINK', 'PROMPTPAY_QR'], ARRAY['PROMPTPAY_QR', 'LINK'], ARRAY['STRIPE']
    ))
);
ALTER TABLE confirmation_actions DROP CONSTRAINT confirmation_actions_method_check;
ALTER TABLE confirmation_actions ADD CONSTRAINT confirmation_actions_method_check CHECK (
    method IN ('LINK', 'PROMPTPAY_QR') OR (method = 'STRIPE' AND channel = 'WEB' AND purpose = 'CHECKOUT')
);
ALTER TABLE payment_intents DROP CONSTRAINT payment_intents_method_check, DROP CONSTRAINT payment_intents_mode_check;
ALTER TABLE payment_intents ADD CONSTRAINT payment_intents_method_mode_check CHECK (
    (mode = 'mock' AND method IN ('LINK', 'PROMPTPAY_QR')) OR (mode = 'stripe_test' AND method = 'STRIPE')
);
ALTER TABLE payment_attempts DROP CONSTRAINT payment_attempts_mode_check;
ALTER TABLE payment_attempts ADD CONSTRAINT payment_attempts_mode_check CHECK (
    (mode = 'mock' AND provider <> 'stripe') OR (mode = 'stripe_test' AND provider = 'stripe')
);
ALTER TABLE payment_attempts ADD COLUMN provider_payment_intent text UNIQUE;
ALTER TABLE payment_events DROP CONSTRAINT payment_events_mode_check;
ALTER TABLE payment_events ADD CONSTRAINT payment_events_mode_check CHECK (mode IN ('mock', 'stripe_test'));
ALTER TABLE settlements DROP CONSTRAINT settlements_mode_check;
ALTER TABLE settlements ADD CONSTRAINT settlements_mode_check CHECK (mode IN ('mock', 'stripe_test'));
ALTER TABLE outbox_jobs DROP CONSTRAINT outbox_jobs_kind_check;
ALTER TABLE outbox_jobs ADD CONSTRAINT outbox_jobs_kind_check CHECK (
    kind IN ('create_payment', 'create_stripe_checkout', 'reconcile_stripe_checkout', 'delivery_message', 'paid_notification')
);
