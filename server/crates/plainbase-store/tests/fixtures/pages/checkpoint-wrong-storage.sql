-- Storage classes Plainbase 0.7's SQLite driver coerced at the page_checkpoint read site: TEXT-affinity columns keep a BLOB, the BLOB id
-- keeps TEXT. Row 1: TEXT root 'docs', BLOB url_path 'guides/a'. Row 2: TEXT id 'abcdefghijklmnop', BLOB root 'extra',
-- NULL url_path. Row 3 is row 1's (root, id) with a BLOB root, a distinct primary key that decodes to the same key.
INSERT INTO page_checkpoint(id, root, url_path) VALUES (x'0197a3f28c4d7e91b3a24f8e9d1c6b5a', 'docs', x'6775696465732f61');
INSERT INTO page_checkpoint(id, root, url_path) VALUES ('abcdefghijklmnop', x'6578747261', NULL);
INSERT INTO page_checkpoint(id, root, url_path) VALUES (x'0197a3f28c4d7e91b3a24f8e9d1c6b5a', x'646f6373', 'guides/b');
