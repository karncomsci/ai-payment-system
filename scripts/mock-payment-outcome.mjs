// Tester-only helper for local mock payments (FR-009): simulates a provider-side
// outcome for the local mock stack. It only updates the simulator ledger
// `mock_provider_payments`; the application still has to verify through inquiry
// and settle the order itself. No HTTP endpoint exposes this control.
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const uuidPattern = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;
const outcomes = {
  succeeded: { status: "SUCCEEDED", paidAt: "now()" },
  failed: { status: "FAILED", paidAt: "NULL" },
  cancelled: { status: "CANCELLED", paidAt: "NULL" },
};
const orderId = process.argv[2];
const outcome = outcomes[process.argv[3] ?? "succeeded"];

if (!orderId || !uuidPattern.test(orderId) || !outcome) {
  console.error("usage: node scripts/mock-payment-outcome.mjs <order_id> <succeeded|failed|cancelled>");
  process.exit(2);
}

const sql = `
WITH updated AS (
  UPDATE mock_provider_payments mp
  SET status = '${outcome.status}',
      paid_at = ${outcome.paidAt}
  FROM payment_intents i
  WHERE i.order_id = '${orderId}'
    AND i.merchant_ref = mp.merchant_ref
    AND mp.status = 'PENDING'
    AND now() >= mp.created_at
    AND now() < mp.expires_at
  RETURNING mp.provider_ref
)
SELECT count(*) FROM updated;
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

if (raw !== "1") {
  console.error(`expected one pending provider payment for order ${orderId}, updated ${raw || "none"}`);
  process.exit(1);
}
process.stdout.write("updated\n");
