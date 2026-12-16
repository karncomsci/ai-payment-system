\set ON_ERROR_STOP on

BEGIN;

DO $$
DECLARE
    web_id uuid;
    line_id uuid;
    original_id uuid;
    repeated_id uuid;
    digest bytea := sha256(convert_to('fixture-cookie', 'UTF8'));
BEGIN
    INSERT INTO sessions (owner_id, channel, expires_at, cookie_hash)
    VALUES (gen_random_uuid(), 'WEB', CURRENT_TIMESTAMP + interval '1 hour', digest)
    RETURNING id INTO web_id;

    INSERT INTO sessions (owner_id, channel, expires_at, line_destination, line_user_id)
    VALUES (gen_random_uuid(), 'LINE', CURRENT_TIMESTAMP + interval '1 hour', 'oa-1', 'user-1')
    RETURNING id INTO line_id;

    INSERT INTO chat_messages (session_id, client_message_id, role, body)
    VALUES (web_id, 'request-1', 'USER', 'Original')
    RETURNING id INTO original_id;

    INSERT INTO chat_messages (session_id, client_message_id, role, body)
    VALUES (web_id, 'request-1', 'USER', 'Replay with a different body')
    ON CONFLICT (session_id, client_message_id) DO NOTHING
    RETURNING id INTO repeated_id;

    IF repeated_id IS NOT NULL
        OR (SELECT id FROM chat_messages
            WHERE session_id = web_id AND client_message_id = 'request-1')
            IS DISTINCT FROM original_id
        OR (SELECT body FROM chat_messages WHERE id = original_id) IS DISTINCT FROM 'Original'
    THEN
        RAISE EXCEPTION 'Repeated client message must keep the original row';
    END IF;

    INSERT INTO chat_messages (session_id, client_message_id, role, body)
    VALUES (line_id, 'request-1', 'USER', 'Other session');

    BEGIN
        INSERT INTO sessions (owner_id, channel, expires_at)
        VALUES (gen_random_uuid(), 'WEB', CURRENT_TIMESTAMP + interval '1 hour');
        RAISE EXCEPTION 'Website session without a cookie hash was accepted';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    BEGIN
        INSERT INTO sessions (owner_id, channel, expires_at, cookie_hash)
        VALUES (gen_random_uuid(), 'WEB', CURRENT_TIMESTAMP + interval '1 hour', digest);
        RAISE EXCEPTION 'Cookie hash was bound to two sessions';
    EXCEPTION WHEN unique_violation THEN
        NULL;
    END;

    BEGIN
        INSERT INTO sessions (owner_id, channel, expires_at, line_destination)
        VALUES (gen_random_uuid(), 'LINE', CURRENT_TIMESTAMP + interval '1 hour', 'oa-1');
        RAISE EXCEPTION 'LINE session without a user ID was accepted';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    BEGIN
        INSERT INTO sessions (owner_id, channel, expires_at, cookie_hash, line_destination, line_user_id)
        VALUES (gen_random_uuid(), 'LINE', CURRENT_TIMESTAMP + interval '1 hour', digest, 'oa-1', 'user-1');
        RAISE EXCEPTION 'A website cookie was accepted on LINE';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    BEGIN
        INSERT INTO chat_messages (session_id, client_message_id, role, body)
        VALUES (gen_random_uuid(), 'request-1', 'USER', 'Unknown session');
        RAISE EXCEPTION 'Message without a valid session was accepted';
    EXCEPTION WHEN foreign_key_violation THEN
        NULL;
    END;
END $$;

ROLLBACK;
