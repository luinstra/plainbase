-- Storage classes Plainbase 0.7's SQLite driver coerced at the url_alias read sites: TEXT-affinity columns keep a BLOB, the BLOB id keeps
-- TEXT. Row 1 (TEXT root 'docs', TEXT path 'guides/a', TEXT id 'abcdefghijklmnop', BLOB target_root 'extra') matches
-- the TEXT-bound (root, path) lookups. Row 2 (BLOB root 'docs', BLOB path 'guides/b') decodes but no lookup matches it.
INSERT INTO url_alias(root, path, id, target_root) VALUES ('docs', 'guides/a', 'abcdefghijklmnop', x'6578747261');
INSERT INTO url_alias(root, path, id, target_root) VALUES (x'646f6373', x'6775696465732f62', x'0197a3f28c4d7e91b3a24f8e9d1c6b5a', 'docs');
