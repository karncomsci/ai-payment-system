# Infrastructure Crate

This crate provides shared infrastructure components for the AI payment system backend.

## Modules

### `jobs` - Job Lease Mechanism

Implements the inbox/outbox pattern with PostgreSQL lease mechanism for distributed job processing.

#### Key Features

- **Concurrency-safe**: Uses `FOR UPDATE SKIP LOCKED` to ensure only one worker claims a job
- **Commit before network**: Transaction commits BEFORE network operations (MCP calls, webhooks)
- **Lease recovery**: Expired leases can be recovered without duplicate processing
- **Idempotency**: Business key uniqueness prevents duplicate job creation

#### Tables

The `jobs` module works with two tables created by migration `0005_events.sql`:

1. **`line_inbox`**: Webhook events from LINE Platform
   - Deduplicates by `(destination, webhook_event_id)`
   - Processes incoming messages and postbacks

2. **`outbox_jobs`**: Deferred tasks for external operations
   - Deduplicates by `(kind, business_key)`
   - Three job kinds:
     - `create_payment`: Create payment link/QR (key: payment_intent.id)
     - `delivery_message`: Send LINE message (key: correlation ID)
     - `paid_notification`: Notify order paid (key: order.id)

#### Job Lifecycle

```
PENDING → (claim) → PROCESSING → (complete) → COMPLETED
                       ↓
                    (fail with retry)
                       ↓
                    PENDING (scheduled)
                       ↓
                    (fail exhausted)
                       ↓
                    FAILED
```

#### API

##### `claim_job<T>`

Claims a job and returns it with its payload. The transaction commits BEFORE returning.

```rust
use infrastructure::jobs::claim_job;
use chrono::Duration;

#[derive(Deserialize)]
struct PaymentPayload {
    intent_id: String,
    amount: i64,
}

let job = claim_job::<PaymentPayload>(
    &pool,
    "outbox_jobs",
    Duration::minutes(5), // lease duration
    3                     // max attempts
).await?;

if let Some(job) = job {
    // Transaction is committed - safe to perform network operations
    create_payment_via_mcp(&job.payload).await?;
    complete_job(&pool, "outbox_jobs", job.id).await?;
}
```

##### `complete_job`

Marks a job as completed.

```rust
complete_job(&pool, "outbox_jobs", job_id).await?;
```

##### `fail_job`

Marks a job as failed. Optionally schedules retry.

```rust
// Retry after backoff
let next_retry = Utc::now() + Duration::minutes(5);
fail_job(&pool, "outbox_jobs", job_id, Some(next_retry)).await?;

// Permanently failed (exhausted retries)
fail_job(&pool, "outbox_jobs", job_id, None).await?;
```

##### `recover_expired_leases`

Recovers jobs with expired leases. Run periodically by maintenance worker.

```rust
let recovered = recover_expired_leases(&pool, "outbox_jobs").await?;
println!("Recovered {} expired leases", recovered);
```

#### Safety Guarantees

**Critical**: The transaction MUST commit BEFORE network operations.

✅ **Correct**:
```rust
let job = claim_job(&pool, "outbox_jobs", lease, 3).await?;
// ↑ Transaction committed here
if let Some(job) = job {
    create_payment_via_mcp(&job.payload).await?; // Network call after commit
}
```

❌ **Incorrect**:
```rust
let mut tx = pool.begin().await?;
let job = sqlx::query("SELECT ...").fetch_one(&mut tx).await?;
create_payment_via_mcp(&job).await?; // Network call during transaction
tx.commit().await?;
```

**Why?** If the worker crashes after the network call but before commit:
- With correct pattern: Job lease expires, another worker retries with idempotent key
- With incorrect pattern: Payment created but job still PENDING, creates duplicate

#### Recovery from Failures

| Failure Point | Recovery Mechanism |
|--------------|-------------------|
| Worker crashes after claim | Lease expires → job returns to PENDING → retry |
| Worker crashes after MCP call | Idempotency key prevents duplicate payment creation |
| Network timeout | Job fails → retry with same idempotency key |
| Provider returns UNKNOWN | Inquiry with same merchant_ref to verify status |

#### Testing

Run integration tests with PostgreSQL:

```bash
# Requires test database with migrations applied
cargo test --test jobs_integration -- --test-threads=1
```

Tests verify:
- Two workers claim different jobs (SKIP LOCKED)
- Expired leases are recovered
- Complete/fail transitions work correctly
- Max attempts limit is enforced
- LINE inbox deduplication works

#### SQL Tests

The migration includes inline tests that verify:
1. Two transactions claim different jobs (SKIP LOCKED)
2. Expired leases are recovered
3. Duplicate webhook events are rejected
4. Session event sequences are unique per session

Run migration to execute tests:
```sql
psql -d test_db -f backend/migrations/0005_events.sql
```

#### Security Considerations

**Audit Logs**: The `audit_logs.details` field MUST NOT contain:
- Secrets (API keys, tokens, passwords)
- Full addresses (use references)
- Payment URLs or QR codes
- Credit card numbers
- Full LINE user IDs (use hashed/truncated)

**LINE Inbox**: The `line_inbox.payload` should only contain:
- Webhook event metadata
- Message type and minimal routing info
- NO full message text with PII
- NO user LINE IDs (use references)

Violations expose PII/secrets in logs and violate privacy requirements.

## Configuration

The `config` module provides environment-based configuration loading.

## Dependencies

- `chrono`: Date/time handling
- `serde`: Serialization
- `sqlx`: PostgreSQL async driver
- `uuid`: Unique identifiers
- `thiserror`: Error types

## Related Documentation

- [data-model.md](../../../specs/001-enable-dual-channel-checkout/data-model.md): Database schema specification
- [tasks.md](../../../specs/001-enable-dual-channel-checkout/tasks.md): Task T013 requirements
- [quickstart.md](../../../specs/001-enable-dual-channel-checkout/quickstart.md): Development guide
