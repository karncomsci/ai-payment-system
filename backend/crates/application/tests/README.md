# Application Integration Tests (T014)

## Overview

This directory contains integration tests for the checkout confirmation flow, verifying critical scenarios from the Feature Specification 001.

## Test Coverage

### `checkout.rs`

Tests the core transaction flow from quote confirmation through payment intent creation:

1. **Concurrent Confirmation (`test_concurrent_confirmation_last_item`)**
   - **Scenario**: E01 - Two customers attempt to purchase the last item simultaneously
   - **Verifies**: 
     - Only one order succeeds
     - Loser receives `OUT_OF_STOCK` error
     - Exactly one payment_intent created
     - No orphaned reservations
     - Inventory never goes negative
   - **Requirements**: FR-005, FR-006, E01

2. **Idempotent Retry After Expiry (`test_idempotent_retry_after_quote_expiry`)**
   - **Scenario**: E02 - Customer retries confirmation after quote expires
   - **Verifies**:
     - Same order_id returned
     - Same intent_id and idempotency_key returned
     - No duplicate orders or reservations
     - Inventory reserved only once
   - **Requirements**: FR-006, E02

3. **Confirmation at Deadline (`test_confirmation_at_exact_deadline`)**
   - **Scenario**: E05 - Confirmation attempted at exact expiry time
   - **Verifies**:
     - Accepts confirmation before `expires_at`
     - Rejects with `QUOTE_EXPIRED` after deadline
     - No order or reservation created for expired quotes
   - **Requirements**: FR-004, E05

4. **Rollback on Price Change (`test_rollback_on_price_change`)**
   - **Scenario**: E06 - Pricing data changes during transaction
   - **Verifies**:
     - Transaction rolls back on data inconsistency
     - No orphaned orders, consents, intents, or reservations
     - No outbox_jobs created for failed transaction
     - Inventory remains unchanged
   - **Requirements**: FR-004, E06, E10

## Prerequisites

### Database Setup

1. **PostgreSQL test database** must be running
2. **Migrations applied** through 0004_payment.sql:
   - 0001_sessions.sql
   - 0002_catalog.sql
   - 0003_checkout.sql
   - 0004_payment.sql

3. **Environment variable** for test database:
   ```bash
   export DATABASE_URL="postgresql://user:pass@localhost:5432/commerce_test"
   ```

### Configuration

- Tests run in **Mock Mode** only (no live payment credentials)
- Each test uses a fresh database state via `#[sqlx::test]` macro
- Tests must run serially to avoid database conflicts

## Running Tests

### Run all checkout tests:
```bash
cargo test --test checkout -- --test-threads=1
```

### Run a specific test:
```bash
cargo test --test checkout test_concurrent_confirmation_last_item -- --test-threads=1
```

### Run with output:
```bash
cargo test --test checkout -- --test-threads=1 --nocapture
```

### Run with SQL query logging:
```bash
RUST_LOG=sqlx=debug cargo test --test checkout -- --test-threads=1
```

## Test Data

All tests use the Bangkok fixture scenario from spec.md:

- **Product**: Black T-shirt, size M
- **SKU**: `tee-black-m`
- **Unit Price**: 100 THB (10,000 satang)
- **Quantity**: 2 items
- **Subtotal**: 200 THB
- **Discount**: 20 THB (pair promotion)
- **Shipping**: 35 THB (Bangkok)
- **Tax**: Inclusive 7% (1,407 satang)
- **Total**: 215 THB (21,500 satang)

## Verification Criteria (from T014)

✅ **Idempotency detection works** - Retry tests verify same IDs returned  
✅ **Same order/intent/key on retry** - Only original request creates new records  
✅ **No orphaned records on rollback** - Price change test ensures clean rollback  

## Database Schema Dependencies

The tests rely on the following tables and constraints:

- `sessions` - Channel and owner tracking
- `variants` - Product SKU and pricing
- `inventory` - available/reserved/sold tracking
- `carts` - Shopping cart state
- `addresses` - Delivery information
- `quotes` - Pricing snapshots with expiry
- `confirmation_actions` - User consent tracking
- `consents` - Confirmed purchase intent
- `orders` - Order records
- `inventory_reservations` - Stock holds
- `payment_intents` - Payment processing state
- `payment_attempts` - Payment provider interactions
- `outbox_jobs` - Async job queue

## Expected Results

Each test validates:

1. **Correct record counts** - Exactly the expected number of orders, intents, etc.
2. **Inventory consistency** - available + reserved + sold = initial stock
3. **No negative inventory** - All inventory columns ≥ 0
4. **Proper error codes** - OUT_OF_STOCK, QUOTE_EXPIRED returned when appropriate
5. **Idempotency guarantees** - Retry produces identical results
6. **Transaction atomicity** - Rollback leaves no partial state

## Troubleshooting

### Test fails with "connection refused"
- Ensure PostgreSQL is running
- Check DATABASE_URL environment variable
- Verify test database exists and is accessible

### Test fails with "relation does not exist"
- Run migrations: `sqlx migrate run`
- Ensure migration files are in `backend/migrations/`

### Tests hang or timeout
- Check for deadlocks in concurrent tests
- Ensure `--test-threads=1` flag is used
- Verify database isn't locked by another process

### Idempotency test fails
- Check unique constraints on consents table
- Verify `(quote, generation)` uniqueness is enforced
- Check order_id foreign key in consents

## Next Steps

After T014 passes, proceed to:

- **T015**: Payment lifecycle tests (timeout, retries, settlement)
- **T016**: MCP protocol tests (tool permissions, schema validation)
- **T017**: Cart and quote service implementation
- **T018**: Complete checkout flow with locking and reservation

## References

- [Feature Spec](../../../specs/001-enable-dual-channel-checkout/spec.md)
- [Data Model](../../../specs/001-enable-dual-channel-checkout/data-model.md)
- [Tasks](../../../specs/001-enable-dual-channel-checkout/tasks.md) - T014
- [Constitution](../../../.specify/memory/constitution.md)
