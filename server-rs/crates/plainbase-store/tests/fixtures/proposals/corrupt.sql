UPDATE proposals SET operation = 'edit';
UPDATE proposals SET status = 'pending';
UPDATE proposals SET page_id = X'00';
UPDATE proposals SET target_path = '../bad.md';
UPDATE proposals SET root = 'INVALID/';
UPDATE proposals SET created_at = 9223372036854775807;
