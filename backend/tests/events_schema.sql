\set ON_ERROR_STOP on
BEGIN;

-- SQL Tests: Job lease mechanism
--------------------------------------------------------------------------------

-- Test 1: Two workers claim different jobs (or same worker gets one job twice)
DO $$
DECLARE
    worker1_job_id uuid;
    worker2_job_id uuid;
    test_intent_id uuid := gen_random_uuid();
BEGIN
    -- Insert two pending jobs
    INSERT INTO outbox_jobs (kind, business_key, payload)
    VALUES ('create_payment', 'intent-' || gen_random_uuid()::text, '{"test": "job1"}'::jsonb);

    INSERT INTO outbox_jobs (kind, business_key, payload)
    VALUES ('create_payment', 'intent-' || gen_random_uuid()::text, '{"test": "job2"}'::jsonb);

    -- Worker 1 claims a job using SKIP LOCKED
    SELECT id INTO worker1_job_id
    FROM outbox_jobs
    WHERE state = 'PENDING'
      AND (next_run_at IS NULL OR next_run_at <= CURRENT_TIMESTAMP)
    ORDER BY created_at
    LIMIT 1
    FOR UPDATE SKIP LOCKED;

    IF worker1_job_id IS NULL THEN
        RAISE EXCEPTION 'TEST FAILED: Worker 1 did not claim a job';
    END IF;

    -- Update the claimed job to PROCESSING
    UPDATE outbox_jobs
    SET state = 'PROCESSING',
        lease_until = CURRENT_TIMESTAMP + interval '5 minutes',
        attempts = attempts + 1,
        updated_at = CURRENT_TIMESTAMP
    WHERE id = worker1_job_id;

    -- Worker 2 claims another job (should get a different job or none if only one exists)
    SELECT id INTO worker2_job_id
    FROM outbox_jobs
    WHERE state = 'PENDING'
      AND (next_run_at IS NULL OR next_run_at <= CURRENT_TIMESTAMP)
    ORDER BY created_at
    LIMIT 1
    FOR UPDATE SKIP LOCKED;

    -- Verify: either worker2 got a different job, or no job (if only one was pending)
    IF worker2_job_id IS NOT NULL AND worker2_job_id = worker1_job_id THEN
        RAISE EXCEPTION 'TEST FAILED: Both workers claimed the same job';
    END IF;

    RAISE NOTICE 'TEST PASSED: Workers claimed different jobs (worker1: %, worker2: %)',
        worker1_job_id, worker2_job_id;

    -- Cleanup
    DELETE FROM outbox_jobs WHERE id IN (worker1_job_id, worker2_job_id);
END;
$$;

-- Test 2: Recover expired leases
DO $$
DECLARE
    expired_job_id uuid;
    recovered_count int;
    job_state text;
BEGIN
    -- Insert a job with expired lease
    INSERT INTO outbox_jobs (kind, business_key, payload, state, lease_until, attempts)
    VALUES ('delivery_message', 'msg-' || gen_random_uuid()::text, '{"test": "expired"}'::jsonb,
            'PROCESSING', CURRENT_TIMESTAMP - interval '1 minute', 1)
    RETURNING id INTO expired_job_id;

    -- Simulate recovery function: reset expired leases
    UPDATE outbox_jobs
    SET state = 'PENDING',
        lease_until = NULL,
        updated_at = CURRENT_TIMESTAMP
    WHERE state = 'PROCESSING'
      AND lease_until < CURRENT_TIMESTAMP;

    GET DIAGNOSTICS recovered_count = ROW_COUNT;

    -- Verify the job is back to PENDING
    SELECT state INTO job_state
    FROM outbox_jobs
    WHERE id = expired_job_id;

    IF job_state <> 'PENDING' THEN
        RAISE EXCEPTION 'TEST FAILED: Job not recovered to PENDING (state: %)', job_state;
    END IF;

    IF recovered_count < 1 THEN
        RAISE EXCEPTION 'TEST FAILED: No jobs recovered (count: %)', recovered_count;
    END IF;

    RAISE NOTICE 'TEST PASSED: Recovered % expired lease(s), job state is PENDING', recovered_count;

    -- Cleanup
    DELETE FROM outbox_jobs WHERE id = expired_job_id;
END;
$$;

-- Test 3: Prevent duplicate webhook events
DO $$
DECLARE
    test_destination text := 'U1234567890abcdef1234567890abcdef';
    test_event_id text := '01234567890abcdef01234567890abcd';
BEGIN
    -- Insert first webhook event
    INSERT INTO line_inbox (destination, webhook_event_id, payload)
    VALUES (test_destination, test_event_id, '{"type": "message", "text": "hello"}'::jsonb);

    -- Try to insert duplicate event - should fail
    BEGIN
        INSERT INTO line_inbox (destination, webhook_event_id, payload)
        VALUES (test_destination, test_event_id, '{"type": "message", "text": "duplicate"}'::jsonb);

        RAISE EXCEPTION 'TEST FAILED: Duplicate webhook event was allowed';
    EXCEPTION
        WHEN unique_violation THEN
            RAISE NOTICE 'TEST PASSED: Duplicate webhook event rejected (unique_violation)';
    END;

    -- Cleanup
    DELETE FROM line_inbox WHERE destination = test_destination AND webhook_event_id = test_event_id;
END;
$$;

-- Test 4: Session event sequence uniqueness
DO $$
DECLARE
    test_session_id uuid := gen_random_uuid();
    test_owner_id uuid := gen_random_uuid();
BEGIN
    -- Create test session
    INSERT INTO sessions (id, owner_id, channel, cookie_hash, expires_at)
    VALUES (test_session_id, test_owner_id, 'WEB',
            sha256(convert_to(test_session_id::text, 'UTF8')),
            CURRENT_TIMESTAMP + interval '1 hour');

    -- Insert event with sequence 1
    INSERT INTO session_events (session_id, kind, sequence, payload)
    VALUES (test_session_id, 'cart_updated', 1, '{"items": 2}'::jsonb);

    -- Try to insert another event with sequence 1 - should fail
    BEGIN
        INSERT INTO session_events (session_id, kind, sequence, payload)
        VALUES (test_session_id, 'quote_ready', 1, '{"amount": 100}'::jsonb);

        RAISE EXCEPTION 'TEST FAILED: Duplicate sequence was allowed';
    EXCEPTION
        WHEN unique_violation THEN
            RAISE NOTICE 'TEST PASSED: Duplicate sequence rejected (unique_violation)';
    END;

    -- Insert with sequence 2 should succeed
    INSERT INTO session_events (session_id, kind, sequence, payload)
    VALUES (test_session_id, 'quote_ready', 2, '{"amount": 100}'::jsonb);

    -- Cleanup
    DELETE FROM session_events WHERE session_id = test_session_id;
    DELETE FROM sessions WHERE id = test_session_id;

    RAISE NOTICE 'TEST PASSED: Session event sequence constraint works correctly';
END;
$$;

ROLLBACK;
