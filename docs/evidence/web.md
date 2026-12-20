# Website & LINE Form Accessibility / Responsive Evidence (T052)

## Test Environment
- **Date**: 2026-12-16
- **Stack**: Local HTTPS mock stack (`https://localhost:3443` via Caddy + Next.js 16.2.6 + Rust API/Worker + PostgreSQL 17.9)
- **Mode**: `PAYMENT_MODE=mock`, `PAYMENT_LIVE_ENABLED=false`, `LLM_PROVIDER=mock`, `LINE_MODE=fixtures`
- **Browser**: Playwright 1.58.2 (`msedge`, Desktop Chrome & Pixel 7 Mobile projects)
- **Spec**: `tests/e2e/accessibility.spec.ts`

## Verified Viewports (10 / 10 Passed — Desktop & Mobile)

| Viewport | Storefront (`/`) Overflow | LINE Address Form (`/line/address`) Overflow | Keyboard Focus & Landmark | Bilingual / TEST Notice | Result |
| --- | --- | --- | --- | --- | --- |
| `360 x 800` | None (`scrollWidth <= innerWidth + 1`) | None (`scrollWidth <= innerWidth + 1`) | `Tab` focus reaches interactive control; `main` + `role="alert"` | Mock `TEST` banner visible | PASS |
| `390 x 844` | None | None | Verified | Mock `TEST` banner visible | PASS |
| `768 x 1024` | None | None | Verified | Mock `TEST` banner visible | PASS |
| `1024 x 768` | None | None | Verified | Mock `TEST` banner visible | PASS |
| `1440 x 900` | None | None | Verified | Mock `TEST` banner visible | PASS |

## Additional UI & Privacy Checks
- **PromptPay QR & Method Change (`tests/e2e/web-qr.spec.ts`, `tests/e2e/change-method.spec.ts`)**: QR card renders cleanly on desktop and mobile with explicit `TEST` notice and no real bank transfer payload.
- **Receipt Modal & PDF (`tests/e2e/receipt.spec.ts`)**: `role="dialog"`, `aria-modal="true"`, `aria-labelledby="receipt-dialog-title"`; PDF downloads without entering email; recipient email is never persisted to PostgreSQL (verified by `receipt_contract.rs`).
- **PII Masking**: No real customer phone numbers, real addresses, real LINE tokens, or live payment credentials appear in test fixtures or logs.
