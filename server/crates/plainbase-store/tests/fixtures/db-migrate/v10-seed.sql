INSERT INTO id_map(path, id, materialized) VALUES ('guides/a.md', x'01010101010101010101010101010101', 1);
INSERT INTO url_alias(path, id) VALUES ('guides/old', x'01010101010101010101010101010101');
INSERT INTO identity_issue(kind, path, other_path, page_id, message)
VALUES ('PATCH_REFUSED', 'guides/a.md', '', x'', 'reason');
INSERT INTO page_checkpoint(id, url_path) VALUES (x'01010101010101010101010101010101', 'guides/a');
INSERT INTO dirty_page(id, path, expected_hash, stage)
VALUES (x'01010101010101010101010101010101', 'guides/a.md', 'sha256:abc', 'WRITING');
INSERT INTO proposals(id, operation, target_path, proposed_content, rationale, diff_artifact, status,
    author_issuer, author_external_id, author_label, created_at)
VALUES (x'03030303030303030303030303030303', 'EDIT', 'guides/a.md', x'01', 'r', '', 'PENDING', 'agent', '00ff', 'ci', 0);
