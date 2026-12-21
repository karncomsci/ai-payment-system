# Repository Guidelines

## Project Structure & Module Organization

Start with `spec.md`, the Thai-language product specification and acceptance criteria. Spec Kit templates, workflows, and PowerShell scripts live in `.specify/`. Local agent skills live in `.agents/skills/`.

The planned monorepo puts the Next.js storefront and its assets in `apps/web/`, Rust services in `backend/crates/`, SQL migrations in `backend/migrations/`, runtime prompts in `prompts/`, OpenAPI in `contracts/`, and browser tests in `tests/e2e/`. Record layout decisions in `docs/DECISIONS.md`.

## Build, Test & Development Commands

The application, manifests, and CI are pending. Once scaffolded, use:

- `docker compose up --build` from the root to build and start the seeded mock stack.
- `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings` from `backend/` to check Rust formatting and lint.
- `cargo test --workspace` from `backend/` to run Rust tests.
- Use the package manager recorded by the lockfile to run the frontend typecheck, lint, test, and build scripts in `apps/web/`.

## Coding Style & Naming

Use rustfmt’s four-space indentation, `snake_case` for Rust functions and modules, and `PascalCase` for types and React components. Use strict TypeScript and follow the frontend formatter once configured. Keep pricing, inventory, authorization, and payment state in shared Rust services.

## Testing Guidelines

Use Rust unit and integration tests plus Playwright browser tests. Name tests for observable behavior, such as `repeated_confirmation_reuses_order`. Cover both mock payment methods, quote expiry, concurrent confirmation, cross-session access, and exactly-once stock consumption. Use a separate test database and record results or skips in `docs/PROGRESS.md`.

## Changes & Review

Git history is unavailable in this checkout. Use short imperative commit subjects. In PRs, summarize behavior, link the relevant issue or spec section, list checks run, and attach screenshots for storefront changes. Flag migrations and payment-impacting changes.

## Payment Configuration

Default to mock payments and a deterministic mock LLM. Keep credentials server-side and out of Git. Use Stripe Test Mode (`STRIPE_CHECKOUT_TEST_ENABLED` / `STRIPE_ORDER_TEST_ENABLED` with `pk_test_`/`sk_test_` keys) for payment integration testing, and require owner approval before enabling live payments.
