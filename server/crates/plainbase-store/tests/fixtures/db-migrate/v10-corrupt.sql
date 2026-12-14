INSERT INTO id_map(path, id, materialized) VALUES ('guides/a.md', x'01010101010101010101010101010101', 1);
CREATE TABLE dirty_page_corrupt (id BLOB PRIMARY KEY, path TEXT, expected_hash TEXT, stage TEXT);
INSERT INTO dirty_page_corrupt SELECT * FROM dirty_page;
DROP TABLE dirty_page;
ALTER TABLE dirty_page_corrupt RENAME TO dirty_page;
INSERT INTO dirty_page(id, path, expected_hash, stage)
VALUES (x'01010101010101010101010101010101', 'guides/a.md', 'sha256:abc', NULL);
