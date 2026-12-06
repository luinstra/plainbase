-- One undecodable page_checkpoint row per column, each added beside a valid row: the whole load must be empty.
-- The 3-byte id is the garbage row from Plainbase 0.7's checkpoint test (under the primary root here).
INSERT INTO page_checkpoint(id, root, url_path) VALUES (x'f47ac10b58cc4372a5670e02b2c3d479', 'docs', 'a//b');
INSERT INTO page_checkpoint(id, root, url_path) VALUES (x'BADBAD', 'docs', 'docs/start');
INSERT INTO page_checkpoint(id, root, url_path) VALUES (x'f47ac10b58cc4372a5670e02b2c3d479', 'NOT A SLUG', 'guides/b');
