CREATE TABLE discussion_meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
INSERT INTO discussion_meta VALUES ('schema_version', '0');
CREATE TABLE "old""table"(value TEXT);
INSERT INTO "old""table" VALUES ('retained until the rebuild commits');
