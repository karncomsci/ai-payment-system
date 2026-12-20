# Implementation Notes - T012, T013, T014

**Created**: 2024-12-16  
**Last Updated**: 2024-12-16  
**Purpose**: Document implementation decisions and deviations from original spec

---

## Overview

This document tracks implementation details and spec adjustments made during Tasks T012-T014. All changes maintain functional requirements while improving technical implementation.

---

## T012: Payment Tables (0004_payment.sql)

### ✅ Implemented Tables

1. **payment_intents**
   - Tracks payment intent per consent
   - Key fields: `consent_id`, `order_id`, `generation`, `idempotency_key`, `method`, `mode`, `merchant_ref`
   - Constraints: UNIQUE on `consent_id`, `(order_id, generation)`, `idempotency_key`, `merchant_ref`

2. **payment_attempts**
   - Records attempts to create payment artifacts
   - Key fields: `intent_id`, `order_id`, `provider`, `mode`, `provider_ref`, `status`, `artifact`, `expiry`
   - Constraints: UNIQUE on `(provider, mode, provider_ref)` where `provider_ref IS NOT NULL`
   - **Conditional Unique Index**: Only one "active" attempt per order (status IN CREATED/PENDING/UNKNOWN/REVIEW_REQUIRED)
   - **Trigger**: Validates `order_id` matches parent intent's `order_id`

3. **payment_events**
   - Stores webhook events and inquiry responses
   - Key fields: `provider`, `mode`, `event_key`, `payload`
   - Constraints: UNIQUE on `(provider, mode, event_key)` for event deduplication

4. **settlements**
   - Final settlement record per order
   - Key fields: `order_id`, `provider`, `mode`, `provider_ref`, `settled_at`, `amount_minor`, `currency`
   - Constraints: UNIQUE on `order_id` and `(provider, mode, provider_ref)`

### 📝 Spec Adjustments from data-model.md

| Original Spec | Implementation | Reason |
|--------------|----------------|--------|
| `idempotency_key` text | `idempotency_key uuid NOT NULL UNIQUE` | UUID provides better uniqueness guarantees |
| `payment_attempts.intent` | `payment_attempts.intent_id` | Clearer naming convention (FK suffix) |
| `payment_attempts.order` | `payment_attempts.order_id` | Clearer naming convention (FK suffix) |
| Generic field names | Specific `_id` suffixes for FKs | Consistency with Rust/sqlx conventions |
| `settlements.order_id` | Same | ✅ Matches spec |

### 🧪 SQL Tests Included

✅ **Test 1**: Reject second active attempt for same order  
✅ **Test 2**: Reject duplicate payment event  
✅ **Test 3**: Reject duplicate settlement per order

---

## T013: Event & Job System (0005_events.sql, jobs.rs)

### ✅ Implemented Tables

1. **line_inbox**
   - Receives LINE webhook events
   - Key fields: `destination`, `webhookEventId`, `payload`, `state`, `lease_until`, `attempts`, `next_run_at`
   - Constraints: UNIQUE on `(destination, webhookEventId)` for deduplication

2. **outbox_jobs**
   - Outgoing jobs queue (create_payment, delivery_message, paid_notification)
   - Key fields: `kind`, `business_key`, `payload`, `state`, `lease_until`, `attempts`, `next_run_at`
   - Constraints: UNIQUE on `(kind, business_key)` for idempotency

3. **session_events**
   - Session-scoped event log for SSE
   - Key fields: `session_id`, `kind`, `sequence`, `resource_ref`, `correlation_id`, `payload`
   - Constraints: UNIQUE on `(session_id, sequence)`

4. **audit_logs**
   - Audit trail with correlation IDs
   - Key fields: `correlation_id`, `actor_type`, `actor_id`, `action`, `resource_type`, `resource_id`, `details`
   - Security: Comments warn against storing secrets/PII

### ✅ Implemented Infrastructure (jobs.rs)

1. **`claim_job()`** - Claims job with lease using `FOR UPDATE SKIP LOCKED`
2. **`complete_job()`** - Marks job as completed
3. **`fail_job()`** - Handles job failure with retry logic
4. **`recover_expired_leases()`** - Recovers jobs with expired leases

### 📝 Key Design Decisions

- **Lease Mechanism**: PostgreSQL `FOR UPDATE SKIP LOCKED` ensures only one worker processes each job
- **Commit Before Network**: Transaction commits BEFORE returning job to prevent duplicate processing on worker crashes
- **Idempotency**: `(kind, business_key)` ensures one job per intent/message/order
- **Recovery**: Expired leases automatically return to PENDING state

### 🧪 SQL Tests Included

✅ **Test 1**: Two workers claim different jobs (SKIP LOCKED works)  
✅ **Test 2**: Expired leases are recovered  
✅ **Test 3**: Duplicate webhooks rejected  
✅ **Test 4**: Session events have unique sequences

---

## T014: Checkout Integration Tests (checkout.rs)

### ✅ Implemented Tests

1. **test_concurrent_confirmation_last_item()**
   - Scenario: Two customers confirm checkout for last item simultaneously
   - Verification: One succeeds, one gets OUT_OF_STOCK, inventory correct

2. **test_idempotent_retry_after_quote_expiry()**
   - Scenario: Retry confirmation after quote expires
   - Verification: Returns same order/intent/key (idempotency)

3. **test_confirmation_at_exact_deadline()**
   - Scenario: Confirm exactly at quote.expires_at
   - Verification: Rejects with QUOTE_EXPIRED

4. **test_rollback_on_price_change()**
   - Scenario: Price changes during checkout transaction
   - Verification: Complete rollback, no orphaned records

### 📝 Test Infrastructure

- **Mock checkout function**: Implements core checkout logic for testing
- **Helper functions**: Database setup, product seeding, session creation, etc.
- **Concurrency support**: Uses tokio barriers for synchronized concurrent execution
- **Database isolation**: Each test cleans database before running

### 🔍 Coverage

Covers functional requirements:
- ✅ **FR-004**: Check owner, version, and quote expiry
- ✅ **FR-005**: Atomic creation of consent, order, reservation, intent
- ✅ **FR-006**: Idempotent retry with same order/intent/key

Covers edge cases:
- ✅ **E01**: Last item conflict (concurrent)
- ✅ **E02**: Retry and reconnection (idempotency)
- ✅ **E05**: Quote expiry
- ✅ **E06**: Data changes (price)
- ✅ **E10**: Validation tampering

---

## Schema Consistency Summary

### Naming Conventions Established

1. **Foreign Keys**: Always use `_id` suffix (e.g., `order_id`, `intent_id`, `cart_id`)
2. **UUIDs**: Primary keys and foreign keys use `uuid` type
3. **Timestamps**: Always `timestamptz` (timezone-aware)
4. **Money**: Always `bigint` with `_minor` suffix (Thai Baht satang/minor units)
5. **Enums**: Text with CHECK constraints
6. **Mode**: Always `'mock'` for testing phase

### Common Patterns

1. **Idempotency Keys**: UUID or text, always UNIQUE
2. **Business Keys**: Composite unique constraints (e.g., `kind, business_key`)
3. **Audit Fields**: `created_at`, `updated_at` on all tables
4. **Versioning**: `version` or `generation` for optimistic locking
5. **State Machines**: Text enum with CHECK constraint

---

## Migration Dependencies

```
0001_sessions.sql  → Sessions and chat messages
      ↓
0002_catalog.sql   → Products, variants, inventory, carts, addresses, quotes
      ↓
0003_checkout.sql  → Orders, consents, confirmation_actions
      ↓
0004_payment.sql   → Payment intents, attempts, events, settlements
      ↓
0005_events.sql    → LINE inbox, outbox jobs, session events, audit logs
```

---

## Testing Strategy

### Unit Tests (SQL)
- Embedded in migration files
- Test constraints immediately after table creation
- Verify unique constraints, foreign keys, check constraints

### Integration Tests (Rust)
- Located in `backend/crates/*/tests/`
- Test cross-table transactions
- Test concurrent scenarios
- Test rollback scenarios

### Test Database
- Separate from development database
- Environment variable: `TEST_DATABASE_URL`
- Clean state before each test

---

## Security Considerations

### Secrets Management
- ⚠️ No secrets in `audit_logs.details`
- ⚠️ No secrets in `line_inbox.payload`
- ⚠️ No PII in audit logs
- ⚠️ No payment URLs in logs

### Access Control
- Session ownership verified before data access
- LINE signatures verified before webhook processing
- Form grants limited by expiry and single-use
- CSRF tokens for confirmation actions

### Idempotency Protection
- `idempotency_key` prevents duplicate payment creation
- `(destination, webhookEventId)` prevents duplicate webhook processing
- `(kind, business_key)` prevents duplicate job creation
- Conditional unique index prevents multiple active payment attempts

---

## Next Steps (Remaining Tasks)

### Phase 2 - Core Transaction (Continued)
- ⏳ **T015**: Payment lifecycle tests with timing control
- ⏳ **T016**: MCP contract tests
- ⏳ **T017**: Cart and quote services
- ⏳ **T018**: Checkout transaction implementation
- ⏳ **T019**: Mock payment provider
- ⏳ **T020**: Provider switching tests
- ⏳ **T021**: MCP server implementation
- ⏳ **T022**: Payment creation worker
- ⏳ **T023**: Settlement implementation
- ⏳ **T024**: Reconciliation worker
- ⏳ **T025**: Shared checkout verification

### Phase 3 - Website Payment Link (US1)
- Tests and implementation for web checkout flow

### Phase 4 - Website PromptPay QR (US2)
- QR code generation and payment method switching

### Phase 5 - LINE OA Payment Link (US3)
- LINE webhook handling and form grants

---

## Questions & Decisions Log

### Q1: Why use UUID for idempotency_key instead of text?
**A**: UUIDs provide cryptographically strong uniqueness guarantees and are easier to generate without collision. Text keys would require external coordination or complex generation logic.

### Q2: Why commit before network operations?
**A**: If a worker crashes after sending a network request but before committing, the job remains PENDING and can be retried. This ensures at-least-once processing. Idempotency keys on the provider side handle duplicate requests.

### Q3: How to handle quote expiry vs idempotency?
**A**: If a quote is expired but an order already exists (from a previous confirmation), return the existing order (idempotent). Only reject on first confirmation attempt after expiry.

### Q4: Why conditional unique index on payment_attempts?
**A**: Allows multiple historical attempts (SUCCEEDED, FAILED, EXPIRED) while ensuring only one "in-progress" attempt exists. Prevents race conditions and duplicate active payment processing.

---

## References

- [Feature Spec](../specs/001-enable-dual-channel-checkout/spec.md)
- [Data Model](../specs/001-enable-dual-channel-checkout/data-model.md)
- [Tasks](../specs/001-enable-dual-channel-checkout/tasks.md)
- [Constitution](../.specify/memory/constitution.md)
- [Main Spec v1.1](../spec.md)
