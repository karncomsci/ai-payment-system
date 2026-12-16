-- Validation script for 0005_events.sql
-- This script can be run to verify the migration syntax without affecting data

BEGIN;

-- Include the migration
\ir ../migrations/0005_events.sql

-- Additional validation queries
SELECT 'Validating line_inbox table...' as status;
SELECT COUNT(*) as line_inbox_count FROM line_inbox;

SELECT 'Validating outbox_jobs table...' as status;
SELECT COUNT(*) as outbox_jobs_count FROM outbox_jobs;

SELECT 'Validating session_events table...' as status;
SELECT COUNT(*) as session_events_count FROM session_events;

SELECT 'Validating audit_logs table...' as status;
SELECT COUNT(*) as audit_logs_count FROM audit_logs;

-- Check indexes exist
SELECT 'Checking indexes...' as status;
SELECT indexname FROM pg_indexes 
WHERE tablename IN ('line_inbox', 'outbox_jobs', 'session_events', 'audit_logs')
ORDER BY tablename, indexname;

-- Rollback to leave database unchanged
ROLLBACK;

SELECT 'Migration validation completed successfully!' as result;
