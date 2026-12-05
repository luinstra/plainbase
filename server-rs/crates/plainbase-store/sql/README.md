# App database schema and migrations

- Schema and queries: the `.sq` files here. `src/app_db/sq.rs` embeds them in the binary, and the repositories run
  their labeled queries by name.
- Migrations: `<version>.sqm` files here (`1.sqm` migrates schema v1 to v2, and so on). `DatabaseFactory` embeds them
  and applies them in order using SQLite's `user_version` pragma. `DatabaseFactory::SCHEMA_VERSION` is the current
  version.
- Schema baselines: `../schema/<version>.db`, one database per schema version. The Plainbase 0.7 build generated
  versions 1 to 18. `every_committed_schema_migrates_to_the_fresh_structure` in `src/app_db/database_factory.rs`
  migrates each baseline and checks that it matches a freshly created database.
- There is no baseline generator. A new migration bumps `SCHEMA_VERSION`, adds its `.sqm` here and to `MIGRATIONS`,
  adds a baseline for the new version (a database freshly created by the new build), and extends the version list
  that the baseline test expects.
- The search index lives in its own `DATA_DIR/search.db`, a separate file that can be deleted and rebuilt, not in
  this schema. `2.sqm` dropped an early full-text spike table from this one.
