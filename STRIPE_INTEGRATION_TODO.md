# Stripe Checkout integration

## Values to replace

The test implementation uses one Stripe Price configured on the server. Use a one-time THB Price from the same Stripe test account as the keys.

**Files containing configurable values**

- [Environment template](.env.example)
- [Compose settings](compose.yaml)
- [Rust Checkout Session request](backend/crates/api/src/stripe_checkout.rs)

| Field | Current value | What to set |
| --- | --- | --- |
| `mode` | `payment` | Keep `payment` for this store's one-time purchases. |
| `return_url` | `${MOCK_WEB_ORIGIN}/stripe-checkout/return?session_id={CHECKOUT_SESSION_ID}` | Set `MOCK_WEB_ORIGIN` to the HTTPS origin where you test. Keep the Session ID template. The Compose default is `https://localhost:3443`. |
| `line_items[0][price]` | `price_replace_me` | Set `STRIPE_TEST_PRICE_ID` to a one-time [test Price ID](https://dashboard.stripe.com/test/prices). |

## Configured parameters

The Checkout Studio fields are in the [Rust Checkout Session request](backend/crates/api/src/stripe_checkout.rs) and the appearance is in the [Stripe test page](apps/web/src/app/stripe-checkout/page.tsx).

| Parameter | Value |
| --- | --- |
| `ui_mode` | `form` |
| `billing_address_collection` | `auto` |
| `phone_number_collection.enabled` | `false` |
| `automatic_tax.enabled` | `false` |
| `payment_method_collection` | `always` for subscriptions only. Omitted for the store's `payment` mode as required by the supplied integration rules. |
| `submit_type` | `auto` |
| `integration_identifier` | `custom_embedded_web_0001` |
| Stripe API version | `2026-03-25.dahlia` |
| Layout | `expanded`, using the supplied appearance values |

## Set up and test

1. Set `STRIPE_CHECKOUT_TEST_ENABLED=true`, `STRIPE_PUBLISHABLE_KEY=pk_test_…`, `STRIPE_SECRET_KEY=sk_test_…` and `STRIPE_TEST_PRICE_ID` in the local `.env`. Use [Stripe test keys](https://dashboard.stripe.com/test/apikeys). The API sends the publishable key to the browser with the client secret and keeps the secret key on the server. The backend container already supplies `curl` and the CA certificates it uses for HTTPS.
2. Run `docker compose up --build --wait`. Open `https://localhost:3443/stripe-checkout` or use your configured HTTPS origin. Open the test form and pay with `4242 4242 4242 4242`, any future expiration, and a test CVC. The return page checks status with Rust using your existing website session. Try [Stripe's documented decline cards](https://docs.stripe.com/testing) and a separate browser session when checking an owned return URL. Start a fresh browser session to run another payment after completing one.
3. If the return page reports that Stripe has yet to confirm payment, select **ตรวจสอบสถานะอีกครั้ง**. Verify that it reports success only after Stripe returns both a completed Session and a paid payment status.
4. Keep `PAYMENT_MODE=mock` and `PAYMENT_LIVE_ENABLED=false` for this work. The test page uses test keys and a demo Price. It creates no store order, changes no inventory, and performs no fulfillment.

The browser starts or resumes the existing website session. The create endpoint checks same origin, session and CSRF, sends the Studio settings and a session-bound idempotency key to Stripe, and returns JSON with the client secret. The return page queries the separate status endpoint. Rust retrieves the Stripe Session, checks its test-mode ownership reference and returns only status fields. The price is configured on the server. Use test card details only.

## Stripe order checkout in Test Mode

- Set `STRIPE_ORDER_TEST_ENABLED=true` on a separate seeded test stack to offer Stripe card and PromptPay on new website quotes. Keep `PAYMENT_MODE=mock` and `PAYMENT_LIVE_ENABLED=false`. Each Session uses the chosen method and the committed THB order total. The separate `/stripe-checkout` preview uses `STRIPE_TEST_PRICE_ID`.
- To test webhook delivery, configure `/api/v1/stripe/webhook` in the Stripe test account or forward events with Stripe CLI. Set `STRIPE_WEBHOOK_SECRET` to the signing secret for that endpoint or forwarding session. Verified webhook deliveries enqueue order inquiries. The worker also queries Stripe periodically so the local test flow works without a public webhook endpoint.
- Use `STRIPE_ORDER_E2E=true` with `npx playwright test stripe-order.spec.ts --project desktop` from `apps/web` and set `E2E_BASE_URL` to the isolated test stack. Run the account-backed tests for success, duplicate delivery, unpaid and mismatched results before enabling order checkout beyond the test stack.
- Set `STRIPE_EXPIRY_E2E=true` as an additional opt-in to exercise the Stripe expire endpoint on an order created by the test. Load `STRIPE_SECRET_KEY` from the local environment file into the Playwright process. This case verifies order cancellation, stock release and rejection when reopening the retired checkout.
- The order return page reports success after the store settles the order. If the worker first verifies success after the reservation deadline, it sends the order to review and preserves any stock still held. Stripe can create the Charge before card authentication completes.
- Verify PromptPay availability for the actual Stripe account and the configured form. The Stripe worker releases stock after it verifies that the Checkout Session is expired and unpaid and that Stripe either returned no PaymentIntent or confirmed it was canceled with zero funds received. An unexpanded or unresolved PaymentIntent keeps the reservation held for reconciliation.
- A new Stripe order reserves stock for 35 minutes. The website accepts a method change while more than 31 minutes remain on the original reservation. After Stripe confirms the old Session is expired with no payable PaymentIntent, the shopper reviews the same total and confirms the alternate method. The worker gives the replacement Session the original expiry. The 31-minute cutoff leaves time to meet Stripe's 30-minute minimum. [Create a Checkout Session](https://docs.stripe.com/api/checkout/sessions/create) · [Expire a Checkout Session](https://docs.stripe.com/api/checkout/sessions/expire)
- Set `STRIPE_SWITCH_E2E=true` together with `STRIPE_ORDER_E2E=true` to check the original card Session expires before the order offers a replacement, then check Stripe returns a PromptPay Session with the original total and deadline.
- Set `STRIPE_PROMPTPAY_PAY_E2E=true` as well to authorize payment on Stripe's hosted PromptPay test page and verify that the order and attempt settle. Enable `E2E_CAPTURE_EVIDENCE=true` to save videos and screenshots.
- Record an account-backed Stripe test run before requesting separate Live approval. The intended production webhook will need a server-only `STRIPE_WEBHOOK_SECRET` from the matching Stripe environment.

Resources [Stripe Support](https://support.stripe.com) · [Stripe MCP](https://docs.stripe.com/mcp) · [Create a Checkout Session](https://docs.stripe.com/api/checkout/sessions/create) · [Fulfillment](https://docs.stripe.com/checkout/fulfillment)
