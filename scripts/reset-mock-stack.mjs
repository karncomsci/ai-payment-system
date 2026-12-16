// Tester-only helper: restore the local Compose mock stack to a fresh seeded
// state before each browser E2E case (quickstart: start every case from a new seed).
// It only touches the local `db` service created by compose.yaml.
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const sql = `
BEGIN;
TRUNCATE TABLE
  sessions, chat_messages, carts, cart_items, addresses, form_grants,
  quotes, quote_items, orders, order_items, confirmation_actions, consents,
  inventory_reservations, payment_intents, payment_attempts, payment_events,
  settlements, method_change_requests, line_inbox, outbox_jobs, session_events, audit_logs,
  mock_provider_payments
CASCADE;
UPDATE inventory SET available = 5, reserved = 0, sold = 0, updated_at = CURRENT_TIMESTAMP;
COMMIT;
SELECT 'reset-ok';
`;

try {
  const output = execFileSync(
    "docker",
    [
      "compose", "--env-file", ".env", "exec", "-T", "db",
      "psql", "-U", "commerce", "-d", "commerce",
      "-v", "ON_ERROR_STOP=1", "-tAc", sql,
    ],
    { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] },
  ).trim();
  const lines = output.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
  if (lines.at(-1) !== "reset-ok") {
    throw new Error(`unexpected reset output: ${output}`);
  }
} catch (error) {
  console.error("Could not reset the local mock stack database. Is `docker compose up --wait` running?");
  throw error;
}
