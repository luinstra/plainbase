CREATE TABLE id_map (path TEXT NOT NULL PRIMARY KEY, id BLOB NOT NULL UNIQUE, materialized INTEGER NOT NULL);
CREATE TABLE identity_issue (
  kind TEXT NOT NULL, path TEXT NOT NULL, other_path TEXT NOT NULL, page_id BLOB NOT NULL, message TEXT,
  UNIQUE(kind, path, other_path, page_id)
);
CREATE TABLE url_alias (path TEXT NOT NULL PRIMARY KEY, id BLOB NOT NULL);
CREATE TABLE page_checkpoint (id BLOB NOT NULL PRIMARY KEY, url_path TEXT);
CREATE TABLE dirty_page (id BLOB NOT NULL PRIMARY KEY, path TEXT NOT NULL, expected_hash TEXT NOT NULL, stage TEXT NOT NULL);
CREATE INDEX dirty_page_path ON dirty_page(path);
CREATE TABLE proposals (
  id BLOB NOT NULL PRIMARY KEY, operation TEXT NOT NULL, page_id BLOB, base_hash TEXT, target_path TEXT NOT NULL,
  proposed_content BLOB NOT NULL, rationale TEXT NOT NULL, diff_artifact TEXT NOT NULL, status TEXT NOT NULL,
  author_issuer TEXT NOT NULL, author_external_id TEXT NOT NULL, author_label TEXT NOT NULL, approver_issuer TEXT,
  approver_external_id TEXT, decision_comment TEXT, created_at INTEGER NOT NULL, decided_at INTEGER,
  applied_commit TEXT, status_reason TEXT
);
CREATE INDEX proposals_created_at ON proposals(created_at DESC, id DESC);
