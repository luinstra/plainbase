INSERT INTO dirty_page(id, root, path, expected_hash, stage)
VALUES (x'01010101010101010101010101010101', 'main', 'guides/a.md', 'sha256:abc', 'WRITING');
INSERT INTO page_checkpoint(id, root, url_path) VALUES (x'01010101010101010101010101010101', 'main', 'guides/a');
INSERT INTO retired_binding(id, root, path, materialized, retired_at)
VALUES (x'02020202020202020202020202020202', 'main', 'guides/gone.md', 1, 123);
INSERT INTO id_map(root, path, id, materialized)
VALUES ('extra', 'guides/y.md', x'03030303030303030303030303030303', 1);
INSERT INTO url_alias(root, path, id) VALUES ('main', 'old', x'03030303030303030303030303030303');
INSERT INTO retired_binding(id, root, path, materialized, retired_at)
VALUES (x'04040404040404040404040404040404', 'extra', 'guides/z.md', 0, 456);
INSERT INTO url_alias(root, path, id) VALUES ('main', 'older', x'04040404040404040404040404040404');
