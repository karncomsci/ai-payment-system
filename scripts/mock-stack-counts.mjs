// Tester-only helper: returns counts of commerce rows in the local mock stack.
// It is read-only and used to prove that selecting a method before confirming
// does not create orders, reservations, payments, or provider artifacts.
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const sql = `
SELECT json_build_object(
  'orders', (SELECT count(*) FROM orders),
  'inventory_reservations', (SELECT count(*) FROM inventory_reservations),
  'payment_intents', (SELECT count(*) FROM payment_intents),
  'payment_attempts', (SELECT count(*) FROM payment_attempts),
  'consents', (SELECT count(*) FROM consents),
  'outbox_jobs', (SELECT count(*) FROM outbox_jobs),
  'mock_provider_payments', (SELECT count(*) FROM mock_provider_payments),
  'method_change_requests', (SELECT count(*) FROM method_change_requests)
)::text;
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

process.stdout.write(raw);
