// Tester-only helper for T032/T037 evidence: reads the local mock-stack database and
// returns the persisted trace for one order (timestamps, counts, inventory, method changes).
// It never mutates commerce state.
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const uuidPattern = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;
const orderId = process.argv[2];

if (!orderId || !uuidPattern.test(orderId)) {
  console.error("usage: node scripts/mock-payment-trace.mjs <order_id>");
  process.exit(2);
}

const sql = `
SELECT json_build_object(
  'order_id', o.id,
  'order_status', o.status,
  'order_generation', o.generation,
  'order_amount_minor', o.amount_minor,
  'order_currency', o.currency,
  'order_channel', o.channel,
  'order_created_at', o.created_at,
  'order_count', (SELECT count(*) FROM orders),
  'consent_count', (SELECT count(*) FROM consents WHERE order_id = o.id),
  'consent_confirmed_at', (
    SELECT confirmed_at FROM consents WHERE order_id = o.id
    ORDER BY generation ASC, confirmed_at ASC LIMIT 1
  ),
  'consent_details', (
    SELECT coalesce(json_agg(json_build_object(
      'id', c.id, 'generation', c.generation, 'method', c.method,
      'confirmed_at', c.confirmed_at, 'expires_at', c.expires_at
    ) ORDER BY c.generation, c.confirmed_at), '[]'::json)
    FROM consents c WHERE c.order_id = o.id
  ),
  'intent_count', (SELECT count(*) FROM payment_intents WHERE order_id = o.id),
  'intent_methods', (
    SELECT coalesce(json_agg(method ORDER BY method), '[]'::json)
    FROM payment_intents WHERE order_id = o.id
  ),
  'intent_details', (
    SELECT coalesce(json_agg(json_build_object(
      'id', i.id, 'generation', i.generation, 'method', i.method,
      'merchant_ref', i.merchant_ref, 'idempotency_key', i.idempotency_key,
      'created_at', i.created_at
    ) ORDER BY i.generation, i.created_at), '[]'::json)
    FROM payment_intents i WHERE i.order_id = o.id
  ),
  'attempt_count', (SELECT count(*) FROM payment_attempts WHERE order_id = o.id),
  'active_attempt_count', (
    SELECT count(*) FROM payment_attempts
    WHERE order_id = o.id
      AND status IN ('CREATED', 'PENDING', 'UNKNOWN', 'REVIEW_REQUIRED')
  ),
  'attempt_status', (
    SELECT p.status FROM payment_attempts p JOIN payment_intents i ON i.id = p.intent_id
    WHERE p.order_id = o.id
    ORDER BY i.generation DESC, p.created_at DESC, p.id DESC LIMIT 1
  ),
  'attempt_created_at', (
    SELECT p.created_at FROM payment_attempts p JOIN payment_intents i ON i.id = p.intent_id
    WHERE p.order_id = o.id
    ORDER BY i.generation DESC, p.created_at DESC, p.id DESC LIMIT 1
  ),
  'attempt_verified_at', (
    SELECT p.verified_at FROM payment_attempts p JOIN payment_intents i ON i.id = p.intent_id
    WHERE p.order_id = o.id
    ORDER BY i.generation DESC, p.created_at DESC, p.id DESC LIMIT 1
  ),
  'attempt_details', (
    SELECT coalesce(json_agg(json_build_object(
      'id', p.id, 'intent_id', p.intent_id, 'generation', i.generation,
      'method', i.method, 'status', p.status, 'provider_ref', p.provider_ref,
      'artifact', p.artifact, 'expiry', p.expiry, 'created_at', p.created_at,
      'verified_at', p.verified_at
    ) ORDER BY i.generation, p.created_at, p.id), '[]'::json)
    FROM payment_attempts p
    JOIN payment_intents i ON i.id = p.intent_id
    WHERE p.order_id = o.id
  ),
  'outbox_create_count', (
    SELECT count(*) FROM outbox_jobs j
    JOIN payment_intents i ON j.business_key = i.id::text
    WHERE j.kind = 'create_payment' AND i.order_id = o.id
  ),
  'outbox_created_at', (
    SELECT j.created_at FROM outbox_jobs j
    JOIN payment_intents i ON j.business_key = i.id::text
    WHERE j.kind = 'create_payment' AND i.order_id = o.id
    ORDER BY j.created_at DESC, j.id DESC LIMIT 1
  ),
  'outbox_attempts', (
    SELECT j.attempts FROM outbox_jobs j
    JOIN payment_intents i ON j.business_key = i.id::text
    WHERE j.kind = 'create_payment' AND i.order_id = o.id
    ORDER BY j.created_at DESC, j.id DESC LIMIT 1
  ),
  'outbox_create_details', (
    SELECT coalesce(json_agg(json_build_object(
      'id', j.id, 'business_key', j.business_key, 'state', j.state,
      'attempts', j.attempts, 'created_at', j.created_at, 'updated_at', j.updated_at
    ) ORDER BY j.created_at, j.id), '[]'::json)
    FROM outbox_jobs j
    JOIN payment_intents i ON j.business_key = i.id::text
    WHERE j.kind = 'create_payment' AND i.order_id = o.id
  ),
  'provider_count', (
    SELECT count(*) FROM mock_provider_payments mp
    JOIN payment_intents i ON i.merchant_ref = mp.merchant_ref
    WHERE i.order_id = o.id
  ),
  'provider_method', (
    SELECT mp.method FROM mock_provider_payments mp
    JOIN payment_intents i ON i.merchant_ref = mp.merchant_ref
    WHERE i.order_id = o.id
    ORDER BY mp.created_at DESC, mp.provider_ref DESC LIMIT 1
  ),
  'provider_status', (
    SELECT mp.status FROM mock_provider_payments mp
    JOIN payment_intents i ON i.merchant_ref = mp.merchant_ref
    WHERE i.order_id = o.id
    ORDER BY mp.created_at DESC, mp.provider_ref DESC LIMIT 1
  ),
  'provider_created_at', (
    SELECT mp.created_at FROM mock_provider_payments mp
    JOIN payment_intents i ON i.merchant_ref = mp.merchant_ref
    WHERE i.order_id = o.id
    ORDER BY mp.created_at DESC, mp.provider_ref DESC LIMIT 1
  ),
  'provider_paid_at', (
    SELECT mp.paid_at FROM mock_provider_payments mp
    JOIN payment_intents i ON i.merchant_ref = mp.merchant_ref
    WHERE i.order_id = o.id
    ORDER BY mp.created_at DESC, mp.provider_ref DESC LIMIT 1
  ),
  'provider_details', (
    SELECT coalesce(json_agg(json_build_object(
      'provider_ref', mp.provider_ref, 'merchant_ref', mp.merchant_ref,
      'method', mp.method, 'status', mp.status, 'checkout_url', mp.checkout_url,
      'created_at', mp.created_at, 'expires_at', mp.expires_at, 'paid_at', mp.paid_at
    ) ORDER BY mp.created_at, mp.provider_ref), '[]'::json)
    FROM mock_provider_payments mp
    JOIN payment_intents i ON i.merchant_ref = mp.merchant_ref
    WHERE i.order_id = o.id
  ),
  'method_change_count', (SELECT count(*) FROM method_change_requests WHERE order_id = o.id),
  'method_change_details', (
    SELECT coalesce(json_agg(json_build_object(
      'id', m.id, 'generation', m.generation, 'from_attempt_id', m.from_attempt_id,
      'to_method', m.to_method, 'state', m.state,
      'resolved_at', m.resolved_at, 'created_at', m.created_at
    ) ORDER BY m.generation, m.created_at), '[]'::json)
    FROM method_change_requests m WHERE m.order_id = o.id
  ),
  'settlement_count', (SELECT count(*) FROM settlements WHERE order_id = o.id),
  'settled_at', (SELECT settled_at FROM settlements WHERE order_id = o.id LIMIT 1),
  'reservations', (
    SELECT coalesce(json_agg(json_build_object('state', state, 'qty', qty) ORDER BY variant_id), '[]'::json)
    FROM inventory_reservations WHERE order_id = o.id
  ),
  'inventory_tee_black_m', (
    SELECT json_build_object('available', i.available, 'reserved', i.reserved, 'sold', i.sold)
    FROM inventory i JOIN variants v ON v.id = i.variant_id
    WHERE v.sku = 'tee-black-m'
  ),
  'confirmation_correlation_id', (
    SELECT correlation_id FROM session_events
    WHERE kind = 'order.updated' AND resource_ref = o.id::text
    ORDER BY sequence DESC LIMIT 1
  )
)::text
FROM orders o
WHERE o.id = '${orderId}';
`;

const raw = execFileSync(
  "docker",
  [
    "compose", "--env-file", ".env", "exec", "-T", "db",
    "psql", "-U", "commerce", "-d", "commerce",
    "-v", "ON_ERROR_STOP=1", "-tAc", sql,
  ],
  { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] },
).trim();

if (!raw) {
  console.error(`order ${orderId} was not found in the local mock stack database`);
  process.exit(1);
}
process.stdout.write(raw);
