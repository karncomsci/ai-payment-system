# Integration Testing Guide for T014

## Quick Start

```bash
# Set test database connection
export DATABASE_URL="postgresql://commerce_test:local-test-only@localhost:5432/commerce_test"

# Run all checkout integration tests
cargo test --test checkout -- --test-threads=1

# Run with SQL logging
RUST_LOG=sqlx=debug cargo test --test checkout -- --test-threads=1 --nocapture
```

## What We've Built

This integration test suite for **Task T014** provides comprehensive coverage of the checkout confirmation flow's critical scenarios.

### File Structure

```
backend/crates/application/tests/
├── checkout.rs              # Main test file with 4 test scenarios
├── README.md               # Detailed documentation
├── schema_setup.sql        # Database schema reference
└── TESTING_GUIDE.md        # This file
```

### Test Scenarios Implemented

#### 1. Concurrent Confirmation - Last Item (E01)

**Test Function**: `test_concurrent_confirmation_last_item`

**What it tests:**
- Two customers attempt to buy the last item in stock simultaneously
- Uses `tokio::spawn` to create true concurrent transactions
- Verifies ACID properties under race conditions

**Assertions:**
- ✅ Exactly 1 order created (not 0, not 2)
- ✅ Exactly 1 reservation created
- ✅ Exactly 1 payment_intent created
- ✅ Exactly 1 outbox_job for winner
- ✅ Loser receives `OUT_OF_STOCK` error
- ✅ Loser has NO payment_intent
- ✅ Inventory: 0 available, 1 reserved, 0 sold
- ✅ No negative inventory values

**Supported Requirements:**
- FR-005: Atomic transaction with order, consent, intent, reservation
- FR-006: Idempotency handling
- E01: Last item race condition
- SC-002: Cross-channel inventory consistency

---

#### 2. Idempotent Retry After Quote Expiry (E02)

**Test Function**: `test_idempotent_retry_after_quote_expiry`

**What it tests:**
- Customer confirms successfully
- Same quote confirmation is retried AFTER quote.expires_at
- System returns existing order instead of creating new one

**Assertions:**
- ✅ Same `order_id` on retry
- ✅ Same `intent_id` on retry
- ✅ Same `idempotency_key` on retry
- ✅ Exactly 1 order total (not duplicated)
- ✅ Exactly 1 payment_intent total
- ✅ Exactly 1 reservation total
- ✅ Inventory reserved only once: 3 available, 2 reserved, 0 sold

**Supported Requirements:**
- FR-006: Idempotent confirmation using consent table
- E02: Reconnection and retry handling
- E06: Data validation on retry

---

#### 3. Confirmation at Exact Deadline (E05)

**Test Function**: `test_confirmation_at_exact_deadline`

**What it tests:**
- Two test cases:
  - Case A: Confirm just before `expires_at` → Should succeed
  - Case B: Confirm after `expires_at` → Should fail

**Assertions:**
- ✅ Success when `current_time < expires_at`
- ✅ Failure with `QUOTE_EXPIRED` when `current_time > expires_at`
- ✅ No order created for expired quote
- ✅ No reservation created for expired quote
- ✅ No payment_intent created for expired quote

**Supported Requirements:**
- FR-004: Validate quote expiry before creating order
- E05: Expired quote rejection

---

#### 4. Rollback on Price Change (E06)

**Test Function**: `test_rollback_on_price_change`

**What it tests:**
- Quote created with price = 10,000 satang
- During confirmation transaction, price changes to 15,000
- System detects inconsistency and rolls back
- Simulates real race condition using concurrent connection

**Assertions:**
- ✅ Transaction rolls back on price mismatch
- ✅ Zero orders created
- ✅ Zero consents created
- ✅ Zero payment_intents created
- ✅ Zero inventory_reservations created
- ✅ Zero outbox_jobs created
- ✅ Inventory unchanged: 5 available, 0 reserved, 0 sold

**Supported Requirements:**
- FR-004: Validate pricing rules during transaction
- E06: Reject confirmation when data changes
- E10: Prevent amount manipulation

---

## Test Data Model

### Bangkok Fixture (from spec.md)

All tests use the standard scenario:

| Field | Value |
|-------|-------|
| Product | Black T-shirt, size M |
| SKU | `tee-black-m` |
| Unit Price | 100 THB (10,000 satang) |
| Quantity | 2 items |
| Subtotal | 200 THB (20,000 satang) |
| Discount | 20 THB (2,000 satang) |
| Shipping | 35 THB (3,500 satang) |
| Tax | 7% inclusive (1,407 satang) |
| **Total** | **215 THB (21,500 satang)** |

### Database Flow

```
1. seed_product()           → variants + inventory
2. create_session()         → sessions
3. create_cart()            → carts + cart_items
4. create_address()         → addresses
5. create_quote()           → quotes + quote_items
6. create_confirmation_action() → confirmation_actions
7. confirm_quote()          → TRANSACTION:
                               - Lock quote (check expiry)
                               - Lock inventory (check stock)
                               - Reserve inventory
                               - Create order
                               - Create consent
                               - Create reservation
                               - Create payment_intent
                               - Create payment_attempt
                               - Create outbox_job
                               - Update quote status
                               COMMIT or ROLLBACK
```

## Helper Functions

The test file includes a comprehensive `helpers` module:

| Function | Purpose |
|----------|---------|
| `create_session()` | Create WEB or LINE session with expiry |
| `seed_product()` | Insert variant with initial inventory |
| `create_cart()` | Create cart with items for a session |
| `create_address()` | Insert Bangkok delivery address |
| `create_quote()` | Create pricing snapshot with expiry |
| `create_confirmation_action()` | Generate confirmation token |
| `confirm_quote()` | **Main business logic** - atomic checkout |
| `get_inventory()` | Fetch current inventory state |
| `count_records()` | Count rows matching condition |

## Verification Checklist (T014 Requirements)

From the tasks.md specification:

- [x] **จับการสร้างซ้ำได้** (Detect duplicate creation)
  - Test 1: Concurrent confirmation detected
  - Test 2: Idempotent retry detected
  
- [x] **เมื่อผ่านต้องคืน order/intent/key เดิมเฉพาะคำขอเดิม** (Return same IDs on retry)
  - Test 2: Verifies same order_id, intent_id, idempotency_key
  
- [x] **ไม่มีแถวค้างหรือ MCP เมื่อ rollback** (No orphaned records on rollback)
  - Test 4: Verifies zero records after rollback
  - Test 1: Verifies loser has no payment records

## Running in CI

The tests are designed to run in GitHub Actions with:

- PostgreSQL service container
- Test database: `commerce_test`
- Mock payment mode
- Serial execution (`--test-threads=1`)

### Example CI Configuration

```yaml
services:
  postgres:
    image: postgres:16
    env:
      POSTGRES_USER: commerce_test
      POSTGRES_PASSWORD: local-test-only
      POSTGRES_DB: commerce_test
    options: >-
      --health-cmd pg_isready
      --health-interval 10s
      --health-timeout 5s
      --health-retries 5

steps:
  - name: Run migrations
    run: sqlx migrate run
    env:
      DATABASE_URL: postgresql://commerce_test:local-test-only@postgres:5432/commerce_test

  - name: Run integration tests
    run: cargo test --test checkout -- --test-threads=1
    env:
      DATABASE_URL: postgresql://commerce_test:local-test-only@postgres:5432/commerce_test
```

## Troubleshooting

### "relation does not exist"
```bash
# Apply migrations first
sqlx migrate run
```

### "connection refused"
```bash
# Start PostgreSQL
docker compose up -d postgres

# Or use local PostgreSQL
psql -U postgres -c "CREATE DATABASE commerce_test;"
```

### Tests hang
```bash
# Ensure serial execution
cargo test --test checkout -- --test-threads=1

# Check for database locks
SELECT * FROM pg_locks WHERE NOT granted;
```

### Idempotency test fails
Check that the unique constraint exists:
```sql
SELECT conname, contype 
FROM pg_constraint 
WHERE conrelid = 'consents'::regclass;
```

Should have:
- `consents_quote_generation_key` UNIQUE (quote, generation)

## Expected Output

Successful test run:
```
running 4 tests
test test_concurrent_confirmation_last_item ... ok
test test_idempotent_retry_after_quote_expiry ... ok
test test_confirmation_at_exact_deadline ... ok
test test_rollback_on_price_change ... ok

test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

## Next Tasks

After T014 passes:

1. **T015**: Payment lifecycle tests
   - Timeout handling
   - Settlement with duplicate events
   - Clock-controlled tests for 14:00 and 14:15 deadlines

2. **T016**: MCP protocol tests
   - Tool discovery and schema validation
   - Permission checks (AI cannot create payment directly)
   - Contract verification before commit

3. **T017**: Cart and quote services
   - Expected version validation
   - Quote invalidation on data change

4. **T018**: Complete checkout implementation
   - Use these tests to drive development
   - Lock ordering to prevent deadlocks
   - Outbox pattern for async jobs

## References

- [T014 in tasks.md](../../../specs/001-enable-dual-channel-checkout/tasks.md#phase-2--แกนธุรกรรมร่วม)
- [Data Model](../../../specs/001-enable-dual-channel-checkout/data-model.md)
- [Feature Spec](../../../specs/001-enable-dual-channel-checkout/spec.md) - Scenarios W1-W4, Q1-Q4, L1-L4, E01-E22
- [Constitution](../../../.specify/memory/constitution.md)
