INSERT INTO sessions (token_hash, user_id, csrf_token, created_at, idle_expires_at, absolute_expires_at)
VALUES (zeroblob(32), 'expired-user', zeroblob(32), 0, 0, 0);

CREATE TRIGGER fail_session_prune BEFORE DELETE ON sessions
BEGIN
    SELECT RAISE(ABORT, 'post-return session prune failure');
END;
