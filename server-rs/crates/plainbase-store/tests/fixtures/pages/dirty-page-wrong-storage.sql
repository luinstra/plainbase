-- Storage classes Plainbase 0.7's SQLite driver coerced at the dirty_page read sites: TEXT-affinity columns keep a BLOB, the BLOB id keeps
-- TEXT. Row 1 (BLOB path 'coerced.md', hash 'sha256:abc', stage 'COMMITTING') matches the rooted lookups. Row 2 (TEXT
-- id 'abcdefghijklmnop', BLOB root 'docs', BLOB path 'other.md') decodes but no TEXT/BLOB-bound lookup matches it.
INSERT INTO dirty_page(id, root, path, expected_hash, stage) VALUES (x'0197a3f28c4d7e91b3a24f8e9d1c6b5a', 'docs', x'636f65726365642e6d64', x'7368613235363a616263', x'434f4d4d495454494e47');
INSERT INTO dirty_page(id, root, path, expected_hash, stage) VALUES ('abcdefghijklmnop', x'646f6373', x'6f746865722e6d64', 'sha256:def', 'INDEXING');
