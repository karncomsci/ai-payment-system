ALTER TABLE quotes DROP CONSTRAINT quotes_payment_methods_check;
ALTER TABLE quotes ADD CONSTRAINT quotes_payment_methods_check CHECK (
    methods = ARRAY['LINK'] OR (channel = 'WEB' AND methods IN (
        ARRAY['PROMPTPAY_QR'], ARRAY['LINK', 'PROMPTPAY_QR'], ARRAY['PROMPTPAY_QR', 'LINK'],
        ARRAY['STRIPE'], ARRAY['STRIPE', 'STRIPE_PROMPTPAY']
    ))
);

ALTER TABLE confirmation_actions DROP CONSTRAINT confirmation_actions_method_check;
ALTER TABLE confirmation_actions ADD CONSTRAINT confirmation_actions_method_check CHECK (
    method IN ('LINK', 'PROMPTPAY_QR') OR (channel = 'WEB' AND method IN ('STRIPE', 'STRIPE_PROMPTPAY'))
);

ALTER TABLE payment_intents DROP CONSTRAINT payment_intents_method_mode_check;
ALTER TABLE payment_intents ADD CONSTRAINT payment_intents_method_mode_check CHECK (
    (mode = 'mock' AND method IN ('LINK', 'PROMPTPAY_QR'))
    OR (mode = 'stripe_test' AND method IN ('STRIPE', 'STRIPE_PROMPTPAY'))
);

ALTER TABLE method_change_requests DROP CONSTRAINT method_change_requests_to_method_check;
ALTER TABLE method_change_requests ADD CONSTRAINT method_change_requests_to_method_check CHECK (
    to_method IN ('LINK', 'PROMPTPAY_QR', 'STRIPE', 'STRIPE_PROMPTPAY')
);
