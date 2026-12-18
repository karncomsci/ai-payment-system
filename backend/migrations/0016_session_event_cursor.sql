-- Deleting chat history must never recycle an SSE cursor.
ALTER TABLE sessions ADD COLUMN last_event_sequence bigint NOT NULL DEFAULT 0
    CHECK (last_event_sequence >= 0);

UPDATE sessions s SET last_event_sequence = e.last_sequence
FROM (SELECT session_id, max(sequence) AS last_sequence
      FROM session_events GROUP BY session_id) e
WHERE s.id = e.session_id;
