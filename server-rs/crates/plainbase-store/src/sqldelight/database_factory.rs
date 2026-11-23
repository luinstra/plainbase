//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/DatabaseFactory.kt`.

use std::{fs, path::Path, time::Duration};

use plainbase_domain::repository::StoreError;
use rusqlite::{Connection, OpenFlags};

use super::{
    AppDb, AppDbCleanupFailure,
    rows::store_error,
    sq::{SQL_SOURCES, statement_end},
};

macro_rules! migration {
    ($version:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/com/plainbase/frameworks/sqldelight/",
            stringify!($version),
            ".sqm"
        ))
    };
}

const MIGRATIONS: [&str; DatabaseFactory::SCHEMA_VERSION as usize - 1] = [
    migration!(1),
    migration!(2),
    migration!(3),
    migration!(4),
    migration!(5),
    migration!(6),
    migration!(7),
    migration!(8),
    migration!(9),
    migration!(10),
    migration!(11),
    migration!(12),
    migration!(13),
    migration!(14),
    migration!(15),
    migration!(16),
    migration!(17),
];

/// The writable opener's refusal for an unsupported on-disk schema version.
#[derive(Debug, thiserror::Error)]
pub enum DatabaseVersionError {
    #[error(
        "database schema v{current} is NEWER than this binary understands (v{target}); a newer Plainbase wrote it. \
         Upgrade the binary; this build will not open it (opening it would corrupt per-root identity)."
    )]
    Newer { current: i64, target: i64 },
    #[error("database schema version {0} is negative")]
    Negative(i64),
}

/// Opens and initializes Plainbase's app-state SQLite database.
#[derive(Debug)]
pub struct DatabaseFactory;

impl DatabaseFactory {
    /// The schema version stored in writable database headers after initialization.
    pub const SCHEMA_VERSION: i64 = 18;

    const BUSY_TIMEOUT: Duration = Duration::from_millis(3000);

    /// Opens a writable database, creating its parent directories and bringing its schema up to date.
    pub fn create_driver(path: &Path) -> Result<AppDb, StoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(store_error)?;
        }
        let path = path.to_owned();
        Self::migrate_or_close(AppDb::new(
            move || Connection::open(&path),
            Self::BUSY_TIMEOUT,
        ))
        .map_err(store_error)
    }

    /// Migrates an acquired driver and closes it on any failure, keeping any close failure beside the original.
    pub fn migrate_or_close(db: AppDb) -> Result<AppDb, AppDbCleanupFailure<StoreError>> {
        db.initialize(Self::migrate)
    }

    /// Creates the current app schema in a private in-memory database for tests and transient reads.
    pub fn create_in_memory_driver() -> Result<AppDb, StoreError> {
        // The JVM server creates the tables without stamping a persistent schema version in memory.
        AppDb::in_memory(Self::BUSY_TIMEOUT)?
            .initialize(|db| db.autocommit(create_schema))
            .map_err(store_error)
    }

    /// Opens app state for `adopt --dry-run` without creating a database or running migrations.
    ///
    /// Missing or older files have no usable state for the current schema, so they get a
    /// private, empty stand-in. Current and newer files stay file-backed and SQLite rejects
    /// writes through their handles. The newer-schema guard protects the writable opener.
    ///
    /// Callers use bare statements. This driver still starts transactions with
    /// `BEGIN IMMEDIATE`. SQLite can allow pure reads and reject the first write in such
    /// a transaction, so a future transactional reader needs its own dry-run test.
    pub fn create_read_only_driver(path: &Path) -> Result<AppDb, StoreError> {
        // Only a confirmed absence selects memory here. If metadata fails for another reason,
        // let SQLite attempt the open and report any database access error.
        if matches!(path.try_exists(), Ok(false)) {
            return Self::create_in_memory_driver();
        }

        let open_path = path.to_owned();
        let mut current = 0;
        let db = AppDb::new(
            move || {
                Connection::open_with_flags(
                    &open_path,
                    OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )
            },
            Self::BUSY_TIMEOUT,
        )
        .initialize(|db| {
            current = db.autocommit(user_version)?;
            Ok::<_, StoreError>(())
        })
        .map_err(store_error)?;

        if current >= Self::SCHEMA_VERSION {
            return Ok(db);
        }
        // Release the inspected file before allocating its in-memory replacement.
        db.close()?;
        Self::create_in_memory_driver()
    }

    fn migrate(db: &AppDb) -> Result<(), StoreError> {
        let current = db.autocommit(user_version)?;
        let target = Self::SCHEMA_VERSION;
        if current == target {
            return Ok(());
        }
        // An older binary cannot reason about a newer schema's per-root identity and could corrupt it.
        // This guard only protects this open, so operators must also stop older running binaries before upgrading.
        if current > target {
            return Err(store_error(DatabaseVersionError::Newer { current, target }));
        }
        if current < 0 {
            return Err(store_error(DatabaseVersionError::Negative(current)));
        }

        // One immediate lease pins every statement and the header update to the same transaction.
        // Otherwise a failed table rebuild could strand a partly migrated schema under an old version.
        db.write(|connection| {
            if current == 0 {
                // A fresh file gets the current schema. Any existing table collision must fail and roll back.
                create_schema(connection)?;
            } else {
                for (version, sql) in (1..).zip(MIGRATIONS) {
                    if version >= current {
                        connection.execute_batch(sql).map_err(store_error)?;
                    }
                }
            }
            connection
                .pragma_update(None, "user_version", target)
                .map_err(store_error)
        })
    }
}

fn user_version(connection: &Connection) -> Result<i64, StoreError> {
    // The pragma returns a signed integer from SQLite's header, with no text or locale conversion.
    connection
        .pragma_query_value(None, "user_version", |row| row.get::<_, Option<i64>>(0))
        .map(|version| version.unwrap_or(0))
        .map_err(store_error)
}

fn create_schema(connection: &Connection) -> Result<(), StoreError> {
    for prefixes in [
        &["CREATE TABLE "][..],
        &["CREATE INDEX ", "CREATE UNIQUE INDEX "],
    ] {
        for (name, source) in SQL_SOURCES {
            let mut offset = 0;
            let mut consumed = 0;
            // DDL starts on its own line in the checked-in SQL. Byte offsets only slice that input;
            // extracting whole statements keeps embedded comments and excludes imports and queries.
            for line in source.split_inclusive('\n') {
                let start = offset;
                offset += line.len();
                if start < consumed
                    || !prefixes
                        .iter()
                        .any(|prefix| line.trim_start().starts_with(prefix))
                {
                    continue;
                }
                let rest = &source[start..];
                let end = statement_end(rest).ok_or_else(|| {
                    StoreError::new(format!("unterminated schema DDL in {name}.sq"))
                })?;
                consumed = start + end + 1;
                let sql: String = rest[..=end]
                    .split_inclusive('\n')
                    .map(without_column_adapter)
                    .collect();
                connection.execute_batch(&sql).map_err(store_error)?;
            }
        }
    }
    Ok(())
}

fn without_column_adapter(line: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;

    // These authored column declarations use uppercase SQLite types and a Kotlin type name.
    // Keep the SQL constraints, punctuation and comments after the type annotation.
    if let Some((column_type, adapter)) = line.split_once(" AS ")
        && !column_type.trim_start().starts_with("--")
        && matches!(
            column_type.split_ascii_whitespace().last(),
            Some("TEXT" | "BLOB" | "INTEGER")
        )
        && adapter.starts_with(|ch: char| ch.is_ascii_uppercase())
    {
        let end = adapter
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '.'))
            .unwrap_or(adapter.len());
        return Cow::Owned(format!("{column_type}{}", &adapter[end..]));
    }
    Cow::Borrowed(line)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeSet;
    use std::error::Error;
    use std::path::PathBuf;
    use std::sync::Arc;

    use plainbase_domain::content::TreePath;
    use plainbase_domain::model::{IdentityIssue, PatchRefused};
    use plainbase_domain::page::{PageId, ProposalId};
    use plainbase_domain::repository::{
        AgentMode, ApiTokenRepository, ApiTokenRow, AuditEntry, AuditRepository,
        DirtyPageRepository, IdMapRepository, PageCheckpointRepository, ProposalOperation,
        ProposalRepository, ProposalRow, ProposalStatus, RetirementRepository, Role,
        RoleRepository, SessionRepository, SessionRow, SetupTokenPurpose, SetupTokenRepository,
        SetupTokenRow, Stage, UrlAliasRepository, UserRepository, UserRow,
    };
    use plainbase_domain::root::{BindingEpoch, ObservationId, RootName, RootedPageId, RootedPath};
    use rusqlite::{Params, limits::Limit, named_params, types::Value};
    use time::OffsetDateTime;

    use super::*;
    use crate::sqldelight::{
        PageIdColumnAdapter, RootNameColumnAdapter, SqlDelightApiTokenRepository,
        SqlDelightAuditRepository, SqlDelightDirtyPageRepository, SqlDelightIdMapRepository,
        SqlDelightPageCheckpointRepository, SqlDelightProposalRepository,
        SqlDelightRetirementRepository, SqlDelightRoleRepository, SqlDelightSessionRepository,
        SqlDelightSetupTokenRepository, SqlDelightUrlAliasRepository, SqlDelightUserRepository,
        TreePathColumnAdapter, execute, query,
    };

    const BASELINES: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../server/src/main/sqldelight/schema"
    );

    macro_rules! fixture {
        ($name:literal) => {
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/db-migrate/",
                $name
            ))
        };
    }

    struct TestFile {
        dir: tempfile::TempDir,
        path: PathBuf,
    }

    impl TestFile {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("plainbase.db");
            Self { dir, path }
        }

        fn baseline(version: i64) -> Self {
            let file = Self::new();
            fs::copy(
                Path::new(BASELINES).join(format!("{version}.db")),
                &file.path,
            )
            .unwrap();
            // The committed SQLDelight baselines carry their versions in their filenames.
            file.stamp(version);
            file
        }

        fn raw(&self) -> Connection {
            Connection::open(&self.path).unwrap()
        }

        fn stamp(&self, version: i64) {
            self.raw()
                .pragma_update(None, "user_version", version)
                .unwrap();
        }

        fn migrated(&self) -> Arc<AppDb> {
            let db = DatabaseFactory::create_driver(&self.path).unwrap();
            assert_eq!(db.autocommit(user_version).unwrap(), 18);
            Arc::new(db)
        }

        fn assert_only_database_file(&self) {
            let expected = self.path.file_name().unwrap();
            let files: Vec<_> = fs::read_dir(self.dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(files, [expected]);
        }
    }

    fn scalar<T: rusqlite::types::FromSql>(connection: &Connection, sql: &str) -> T {
        connection
            .prepare_cached(sql)
            .unwrap()
            .query_row([], |row| row.get(0))
            .unwrap()
    }

    fn read<T: rusqlite::types::FromSql>(db: &AppDb, sql: &str) -> T {
        db.autocommit::<_, StoreError>(|c| Ok(scalar(c, sql)))
            .unwrap()
    }

    fn path(root: &str, path: &str) -> RootedPath {
        RootedPath {
            root: RootName::require(root).unwrap(),
            path: TreePath::require(path).unwrap(),
        }
    }

    fn page_id(byte: u8) -> PageId {
        PageId::from_byte_array(&[byte; 16]).unwrap()
    }

    #[test]
    fn v2_baseline_migrates_to_current_page_search_dropped_checkpoint_dirty_page_api_tokens_subject_role_audit_log_users_sessions_setup_tokens_proposals_created()
     {
        let file = TestFile::baseline(2);
        let db = file.migrated();
        // The tables are live because rows round-trip through the typed layer.
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap();
        let root = RootName::PRIMARY;
        let target = path(root.value(), "docs/start");
        let epoch = OffsetDateTime::UNIX_EPOCH;

        db.autocommit(|c| {
            execute(
                c,
                "PageCheckpoint",
                "insertRow",
                named_params! {
                    ":id": PageIdColumnAdapter::encode(id),
                    ":root": RootNameColumnAdapter::encode(&root),
                    ":urlPath": TreePathColumnAdapter::encode(&target.path),
                },
            )
        })
        .unwrap();

        let checkpoint = SqlDelightPageCheckpointRepository::new(Arc::clone(&db)).load();
        assert_eq!(checkpoint.len(), 1);
        assert_eq!(
            checkpoint[&RootedPageId {
                root: root.clone(),
                id
            }]
                .as_ref()
                .unwrap()
                .value(),
            "docs/start"
        );
        SqlDelightDirtyPageRepository::new(Arc::clone(&db))
            .mark(id, &target, "sha256:abc", Stage::Writing)
            .unwrap();
        let dirty = SqlDelightDirtyPageRepository::new(Arc::clone(&db))
            .all()
            .unwrap();
        assert_eq!(dirty.len(), 1);
        assert_eq!(dirty[0].page_id, id);
        assert_eq!(dirty[0].path, path(root.value(), "docs/start"));
        assert_eq!(dirty[0].stage, Stage::Writing);
        SqlDelightApiTokenRepository::new(Arc::clone(&db))
            .insert(ApiTokenRow {
                id: "00ff".into(),
                secret_hash: vec![0; 32],
                agent_label: "ci".into(),
                issuer: "agent".into(),
                external_id: "00ff".into(),
                mode: AgentMode::ReadOnly,
                created_at: epoch,
                last_used_at: None,
                expires_at: None,
                revoked_at: None,
            })
            .unwrap();
        assert_eq!(
            SqlDelightApiTokenRepository::new(Arc::clone(&db))
                .find_by_id("00ff")
                .unwrap()
                .unwrap()
                .agent_label,
            "ci"
        );
        SqlDelightRoleRepository::new(Arc::clone(&db))
            .upsert("builtin", "alice", Role::Editor, epoch)
            .unwrap();
        assert_eq!(
            SqlDelightRoleRepository::new(Arc::clone(&db))
                .role_of("builtin", "alice")
                .unwrap(),
            Some(Role::Editor)
        );
        SqlDelightAuditRepository::new(Arc::clone(&db))
            .record(AuditEntry {
                id: "a1".into(),
                ts: epoch,
                principal_kind: "human".into(),
                issuer: Some("builtin".into()),
                external_id: Some("alice".into()),
                action: "EDIT".into(),
                resource: "p".into(),
                decision: "allowed".into(),
            })
            .unwrap();
        let audit = SqlDelightAuditRepository::new(Arc::clone(&db))
            .recent(10)
            .unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].decision, "allowed");
        SqlDelightUserRepository::new(Arc::clone(&db))
            .insert(UserRow {
                id: "u1".into(),
                username: "alice".into(),
                password_hash: "$argon2id$dummy".into(),
                display_name: Some("Alice".into()),
                disabled: false,
                created_at: epoch,
                updated_at: epoch,
            })
            .unwrap();
        assert_eq!(
            SqlDelightUserRepository::new(Arc::clone(&db))
                .find_by_username("alice")
                .unwrap()
                .unwrap()
                .id,
            "u1"
        );
        SqlDelightSessionRepository::new(Arc::clone(&db))
            .insert(SessionRow {
                token_hash: vec![0; 32],
                user_id: "u1".into(),
                csrf_token: vec![1; 32],
                created_at: epoch,
                idle_expires_at: epoch + Duration::from_secs(1),
                absolute_expires_at: epoch + Duration::from_secs(2),
                revoked_at: None,
            })
            .unwrap();
        assert_eq!(
            SqlDelightSessionRepository::new(Arc::clone(&db))
                .find_by_token_hash(&[0; 32])
                .unwrap()
                .unwrap()
                .user_id,
            "u1"
        );
        SqlDelightSetupTokenRepository::new(Arc::clone(&db))
            .insert(SetupTokenRow {
                token_hash: vec![2; 32],
                purpose: SetupTokenPurpose::Bootstrap,
                user_id: None,
                created_at: epoch,
                expires_at: epoch + Duration::from_secs(1),
                used_at: None,
            })
            .unwrap();
        assert_eq!(
            SqlDelightSetupTokenRepository::new(Arc::clone(&db))
                .find_by_token_hash(&[2; 32])
                .unwrap()
                .unwrap()
                .purpose,
            SetupTokenPurpose::Bootstrap
        );
        let proposal_id = ProposalId::require("01900000-0000-7000-9000-000000000001").unwrap();
        SqlDelightProposalRepository::new(Arc::clone(&db))
            .insert(ProposalRow {
                id: proposal_id,
                operation: ProposalOperation::Edit,
                page_id: Some(id),
                root: root.clone(),
                base_hash: Some("sha256:abc".into()),
                target_path: target.path,
                proposed_content: vec![1; 3],
                rationale: "r".into(),
                diff_artifact: String::new(),
                status: ProposalStatus::Pending,
                author_issuer: "agent".into(),
                author_external_id: "00ff".into(),
                author_label: "ci".into(),
                approver_issuer: None,
                approver_external_id: None,
                decision_comment: None,
                created_at: epoch,
                decided_at: None,
                applied_commit: None,
                status_reason: None,
            })
            .unwrap();
        let proposal = SqlDelightProposalRepository::new(Arc::clone(&db))
            .find_by_id(proposal_id)
            .unwrap()
            .unwrap();
        assert_eq!(proposal.status, ProposalStatus::Pending);
        assert_eq!(proposal.root, root);
        assert_eq!(proposal.page_id, Some(id));
        assert_eq!(proposal.target_path.value(), "docs/start");
        assert!(
            !table_names(&file.raw())
                .iter()
                .any(|name| name == "page_search")
        );
        db.close().unwrap();
    }

    #[test]
    fn v10_baseline_migrates_to_v11_preserving_every_affected_tables_data_all_rows_stamped_root_main()
     {
        let file = TestFile::baseline(10);
        assert_v10_migration(&file, "guides/b.md").close().unwrap();
    }

    #[test]
    fn a_v10_database_migrates_to_the_current_schema_in_image_with_every_row_stamped_main_and_unique_id_root_enforced()
     {
        let file = TestFile::new();
        file.raw()
            .execute_batch(fixture!("v10-minimal.sql"))
            .unwrap();
        file.stamp(10);
        let db = assert_v10_migration(&file, "guides/a.md");
        let raw = file.raw();
        raw.execute(
            "INSERT INTO retired_binding(id, root, path, materialized, retired_at) VALUES (?1, 'main', 'g', 1, 1)",
            [page_id(2).as_uuid().as_bytes().as_slice()],
        )
        .unwrap();
        assert_composite_keys(&raw, fixture!("v10-keys.tsv"));
        db.close().unwrap();
    }

    fn assert_v10_migration(file: &TestFile, extra_path: &str) -> Arc<AppDb> {
        file.raw().execute_batch(fixture!("v10-seed.sql")).unwrap();
        let db = file.migrated();
        assert_eq!(read::<i64>(&db, "SELECT count(*) FROM id_map"), 1);
        assert_eq!(read::<i64>(&db, "SELECT count(*) FROM url_alias"), 1);
        let expected = path("main", "guides/a.md");
        let root = &expected.root;
        let id = page_id(1);
        let id_map = SqlDelightIdMapRepository::new(Arc::clone(&db));
        let binding = id_map.binding_in_root(root, id).unwrap().unwrap();
        assert_eq!(binding.path, expected);
        assert_eq!(binding.id, id);
        assert!(binding.materialized);
        let aliases = SqlDelightUrlAliasRepository::new(Arc::clone(&db));
        assert_eq!(
            aliases.find(&path("main", "guides/old")).unwrap(),
            Some(RootedPageId {
                root: root.clone(),
                id
            })
        );

        assert_eq!(
            id_map.issues().unwrap(),
            [IdentityIssue::PatchRefused(PatchRefused {
                root: root.clone(),
                path: expected.path.clone(),
                message: "reason".into(),
            })]
        );
        assert_eq!(
            read::<i64>(
                &db,
                "SELECT count(*) FROM identity_issue WHERE other_root = ''"
            ),
            1
        );
        let checkpoint = SqlDelightPageCheckpointRepository::new(Arc::clone(&db)).load();
        assert_eq!(checkpoint.len(), 1);
        assert_eq!(
            checkpoint[&RootedPageId {
                root: root.clone(),
                id
            }]
                .as_ref()
                .unwrap()
                .value(),
            "guides/a"
        );
        let dirty = SqlDelightDirtyPageRepository::new(Arc::clone(&db))
            .all()
            .unwrap();
        assert_eq!(dirty.len(), 1);
        assert_eq!(dirty[0].path, expected);
        assert_eq!(dirty[0].page_id, id);
        assert_eq!(dirty[0].stage, Stage::Writing);

        let proposal_id = ProposalId::from_byte_array(&[3; 16]).unwrap();
        let proposal = SqlDelightProposalRepository::new(Arc::clone(&db))
            .find_by_id(proposal_id)
            .unwrap()
            .unwrap();
        assert_eq!(proposal.status, ProposalStatus::Pending);
        assert_eq!(&proposal.root, root);
        assert_eq!(
            read::<i64>(&db, "SELECT count(*) FROM proposals WHERE root = 'main'"),
            1
        );
        assert_eq!(
            read::<String>(
                &db,
                "SELECT name FROM sqlite_schema WHERE type = 'index' AND name = 'retired_binding_id'"
            ),
            "retired_binding_id"
        );
        assert_eq!(
            read::<String>(
                &db,
                "SELECT name FROM sqlite_schema WHERE type = 'index' AND name = 'dirty_page_root_path'"
            ),
            "dirty_page_root_path"
        );
        assert_eq!(
            read::<i64>(
                &db,
                "SELECT count(*) FROM sqlite_schema WHERE name = 'dirty_page_path'"
            ),
            0
        );
        upsert_binding(&db, "extra", extra_path, page_id(2)).unwrap();
        assert!(
            id_map
                .find(&path("ghost", "guides/a.md"))
                .unwrap()
                .is_none()
        );
        upsert_binding(&db, "extra", "guides/copy.md", id).unwrap();
        assert!(
            id_map
                .binding_in_root(&RootName::require("extra").unwrap(), id)
                .unwrap()
                .is_some()
        );
        let failure = upsert_binding(&db, "main", "guides/copy2.md", id).unwrap_err();
        assert_sqlite_constraint(&failure);
        assert!(id_map.roots().unwrap().contains(root));
        db
    }

    fn upsert_binding(db: &AppDb, root: &str, path: &str, id: PageId) -> Result<usize, StoreError> {
        db.autocommit(|c| {
            c.prepare_cached(query("IdMap", "upsertBinding")?)
                .and_then(|mut statement| {
                    statement.execute(named_params! {
                        ":root": root, ":path": path, ":id": id.as_uuid().as_bytes().as_slice(),
                        ":materialized": false,
                    })
                })
                .map_err(store_error)
        })
    }

    fn assert_sqlite_constraint(error: &StoreError) {
        assert_eq!(
            error
                .source()
                .and_then(|source| source.downcast_ref::<rusqlite::Error>())
                .and_then(rusqlite::Error::sqlite_error_code),
            Some(rusqlite::ErrorCode::ConstraintViolation),
            "{error}"
        );
    }

    #[test]
    fn v14_baseline_migrates_to_v15_three_pks_re_key_to_root_id_url_alias_target_root_backfilled_from_the_ids_real_root()
     {
        let file = TestFile::baseline(14);
        file.raw().execute_batch(fixture!("v14-seed.sql")).unwrap();
        let db = file.migrated();
        let expected = path("main", "guides/a.md");
        let dirty = SqlDelightDirtyPageRepository::new(Arc::clone(&db))
            .all()
            .unwrap();
        assert_eq!(dirty.len(), 1);
        assert_eq!(dirty[0].path, expected);
        let checkpoint = SqlDelightPageCheckpointRepository::new(Arc::clone(&db)).load();
        assert_eq!(checkpoint.len(), 1);
        assert_eq!(
            checkpoint[&RootedPageId {
                root: expected.root,
                id: page_id(1)
            }]
                .as_ref()
                .unwrap()
                .value(),
            "guides/a"
        );

        let retired = SqlDelightIdMapRepository::new(Arc::clone(&db))
            .retired_bindings()
            .unwrap();
        let retired_roots: BTreeSet<_> = retired.iter().map(|row| row.path.root.value()).collect();
        assert_eq!(retired.len(), 2);
        assert_eq!(retired_roots, BTreeSet::from(["extra", "main"]));
        let aliases = SqlDelightUrlAliasRepository::new(Arc::clone(&db));
        for (alias, id) in [("old", page_id(3)), ("older", page_id(4))] {
            assert_eq!(
                aliases.find(&path("main", alias)).unwrap(),
                Some(RootedPageId {
                    root: RootName::require("extra").unwrap(),
                    id
                })
            );
        }

        assert_composite_keys(&file.raw(), fixture!("v14-keys.tsv"));
        db.close().unwrap();
    }

    fn assert_composite_keys(raw: &Connection, cases: &str) {
        // An upsert would hide a uniqueness violation. Insert the same id under another root,
        // then try it under its original root in each table.
        assert_eq!(cases.lines().count(), 3);
        for pair in cases.lines() {
            let (second_root, original_root) = pair.split_once('\t').unwrap();
            assert_eq!(raw.execute(second_root, []).unwrap(), 1);
            assert_sqlite_constraint(&store_error(raw.execute(original_root, []).unwrap_err()));
        }
    }

    #[test]
    fn v15_baseline_migrates_to_v16_the_retired_binding_id_index_is_created_rows_schema_otherwise_unchanged()
     {
        let file = TestFile::baseline(15);
        file.raw()
            .execute(
                "INSERT INTO retired_binding(id, root, path, materialized, retired_at)
             VALUES (?1, 'main', 'guides/gone.md', 1, 99)",
                [page_id(5).as_uuid().as_bytes().as_slice()],
            )
            .unwrap();
        let db = file.migrated();
        let id_map = SqlDelightIdMapRepository::new(Arc::clone(&db));
        assert_eq!(
            id_map.retired_roots_holding_id(page_id(5)).unwrap(),
            [RootName::require("main").unwrap()]
        );
        assert_eq!(
            read::<String>(
                &db,
                "SELECT name FROM sqlite_schema WHERE type = 'index' AND name = 'retired_binding_id'"
            ),
            "retired_binding_id"
        );
        db.close().unwrap();
    }

    #[test]
    fn v16_baseline_migrates_to_v17_id_map_re_keys_to_unique_id_root_the_row_survives_a_cross_root_duplicate_id_is_insertable()
     {
        assert_v16_migration(&TestFile::baseline(16));
    }

    #[test]
    fn a_v16_database_migrates_to_v17_in_image_the_row_survives_and_a_cross_root_duplicate_id_becomes_insertable()
     {
        let file = TestFile::new();
        file.raw()
            .execute_batch(fixture!("v16-minimal.sql"))
            .unwrap();
        file.stamp(16);
        assert_v16_migration(&file);
    }

    fn assert_v16_migration(file: &TestFile) {
        let id = page_id(7);
        file.raw().execute(
            "INSERT INTO id_map(root, path, id, materialized) VALUES ('main', 'guides/a.md', ?1, 1)",
            [id.as_uuid().as_bytes().as_slice()],
        ).unwrap();
        let db = file.migrated();
        let id_map = SqlDelightIdMapRepository::new(Arc::clone(&db));
        let expected = path("main", "guides/a.md");
        assert_eq!(
            id_map.roots_holding_id(id).unwrap(),
            std::slice::from_ref(&expected.root)
        );
        assert_eq!(
            id_map
                .binding_in_root(&expected.root, id)
                .unwrap()
                .unwrap()
                .path,
            expected
        );
        upsert_binding(&db, "extra", "guides/a.md", id).unwrap();
        let roots = id_map.roots_holding_id(id).unwrap();
        let names: BTreeSet<_> = roots.iter().map(RootName::value).collect();
        assert_eq!(roots.len(), 2);
        assert_eq!(names, BTreeSet::from(["extra", "main"]));
        assert!(
            id_map
                .binding_in_root(&RootName::require("extra").unwrap(), id)
                .unwrap()
                .is_some()
        );
        db.close().unwrap();
    }

    #[test]
    fn v17_baseline_migrates_to_v18_root_observation_gains_binding_epoch_defaulting_0_and_the_column_increments()
     {
        assert_v17_migration(&TestFile::baseline(17));
    }

    #[test]
    fn a_v17_database_migrates_to_v18_in_image_root_observation_gains_binding_epoch_defaulting_0_and_it_increments()
     {
        let file = TestFile::new();
        file.raw()
            .execute_batch(fixture!("v17-minimal.sql"))
            .unwrap();
        file.stamp(17);
        assert_v17_migration(&file);
    }

    fn assert_v17_migration(file: &TestFile) {
        file.raw()
            .execute(
                "INSERT INTO root_observation(root, observation_id) VALUES ('main', 5)",
                [],
            )
            .unwrap();
        let db = file.migrated();
        let retirement = SqlDelightRetirementRepository::new(Arc::clone(&db));
        let root = RootName::require("main").unwrap();
        assert_eq!(
            retirement.observation(&root).unwrap(),
            ObservationId::new(5)
        );
        assert_eq!(
            retirement.binding_epoch(&root).unwrap(),
            BindingEpoch::new(0)
        );
        assert_eq!(
            read::<i64>(
                &db,
                "SELECT binding_epoch FROM root_observation WHERE root = 'main'"
            ),
            0
        );
        db.autocommit::<_, StoreError>(|c| {
            c.prepare_cached(query("RootObservation", "incrementBindingEpoch")?)
                .and_then(|mut statement| {
                    statement.execute(named_params! { ":root": root.value() })
                })
                .map_err(store_error)
        })
        .unwrap();
        assert_eq!(
            retirement.binding_epoch(&root).unwrap(),
            BindingEpoch::new(1)
        );
        assert_eq!(
            retirement.observation(&root).unwrap(),
            ObservationId::new(5)
        );
        db.close().unwrap();
    }

    #[test]
    fn the_proposals_table_exists_in_the_migrated_native_db() {
        let baseline = TestFile::baseline(7);
        assert!(
            !table_names(&baseline.raw())
                .iter()
                .any(|name| name == "proposals")
        );
        for db in [
            Arc::new(DatabaseFactory::create_in_memory_driver().unwrap()),
            baseline.migrated(),
        ] {
            assert!(
                SqlDelightProposalRepository::new(Arc::clone(&db))
                    .all()
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(
                read::<String>(
                    &db,
                    "SELECT name FROM sqlite_schema WHERE type = 'table' AND name = 'proposals'"
                ),
                "proposals"
            );
            db.close().unwrap();
        }
    }

    const NEWER_SCHEMA_MESSAGE: &str = "database schema v999 is NEWER than this binary understands (v18); a newer Plainbase wrote it. \
         Upgrade the binary; this build will not open it (opening it would corrupt per-root identity).";

    fn newer_memory() -> AppDb {
        let db = DatabaseFactory::create_in_memory_driver().unwrap();
        db.autocommit(|c| {
            c.pragma_update(None, "user_version", 999)
                .map_err(store_error)
        })
        .unwrap();
        db
    }

    fn close_recorded(db: &AppDb, handles: &Cell<usize>) -> Result<(), StoreError> {
        db.close_with(|connection| {
            handles.set(handles.get() + 1);
            connection.close().map_err(|(_, error)| store_error(error))
        })?;
        assert_eq!(
            db.autocommit(user_version).unwrap_err().to_string(),
            "Connection is closed"
        );
        Ok(())
    }

    #[test]
    fn migrate_or_close_throws_the_downgrade_guard_and_closes_the_handle_exactly_once() {
        let calls = Cell::new(0);
        let handles = Cell::new(0);
        let error = newer_memory()
            .initialize_with(DatabaseFactory::migrate, |db| {
                calls.set(calls.get() + 1);
                close_recorded(db, &handles)
            })
            .unwrap_err();

        assert_eq!(error.to_string(), NEWER_SCHEMA_MESSAGE);
        assert!(matches!(
            error
                .primary
                .source()
                .and_then(|source| source.downcast_ref::<DatabaseVersionError>()),
            Some(DatabaseVersionError::Newer {
                current: 999,
                target: 18
            })
        ));
        assert!(error.suppressed.is_empty());
        assert_eq!((calls.get(), handles.get()), (1, 1));
    }

    #[test]
    fn migrate_or_close_preserves_the_migration_failure_when_the_acquired_driver_close_also_fails()
    {
        let handles = Cell::new(0);
        let cleanup = Arc::new(std::io::Error::other("driver close failed"));
        let error = newer_memory()
            .initialize_with(DatabaseFactory::migrate, |db| {
                close_recorded(db, &handles)?;
                Err(store_error(Arc::clone(&cleanup)))
            })
            .unwrap_err();

        assert_eq!(error.primary.to_string(), NEWER_SCHEMA_MESSAGE);
        assert_eq!(handles.get(), 1);
        assert_eq!(error.suppressed.len(), 1);
        let cause = error.suppressed[0]
            .source()
            .unwrap()
            .downcast_ref::<Arc<std::io::Error>>()
            .unwrap();
        assert!(Arc::ptr_eq(cause, &cleanup));
    }

    #[test]
    fn migrate_or_close_preserves_a_known_migration_sql_failure_and_closes_its_real_connection() {
        let db = DatabaseFactory::create_in_memory_driver().unwrap();
        db.autocommit(|c| {
            c.set_limit(Limit::SQLITE_LIMIT_SQL_LENGTH, 8)
                .map_err(store_error)
        })
        .unwrap();
        let handles = Cell::new(0);
        let cleanup = Arc::new(std::io::Error::other("real driver close failed"));
        let error = db
            .initialize_with(DatabaseFactory::migrate, |db| {
                close_recorded(db, &handles)?;
                Err(store_error(Arc::clone(&cleanup)))
            })
            .unwrap_err();

        assert_eq!(
            error
                .primary
                .source()
                .unwrap()
                .downcast_ref::<rusqlite::Error>()
                .unwrap()
                .sqlite_error_code(),
            Some(rusqlite::ErrorCode::TooBig)
        );
        assert_eq!(handles.get(), 1);
        assert_eq!(error.suppressed.len(), 1);
        let cause = error.suppressed[0]
            .source()
            .unwrap()
            .downcast_ref::<Arc<std::io::Error>>()
            .unwrap();
        assert!(Arc::ptr_eq(cause, &cleanup));
    }

    #[test]
    fn create_driver_refuses_a_newer_schema_database_in_image() {
        let file = TestFile::new();
        file.migrated().close().unwrap();
        file.stamp(999);
        let before = fs::read(&file.path).unwrap();

        let failure = DatabaseFactory::create_driver(&file.path).unwrap_err();
        assert_eq!(failure.to_string(), NEWER_SCHEMA_MESSAGE);
        assert_eq!(user_version(&file.raw()).unwrap(), 999);
        assert_eq!(fs::read(&file.path).unwrap(), before);
        file.assert_only_database_file();
    }

    #[test]
    fn writable_open_refuses_a_negative_schema_without_touching_the_file() {
        let file = TestFile::baseline(18);
        file.stamp(-1);
        let before = fs::read(&file.path).unwrap();

        let failure = DatabaseFactory::create_driver(&file.path).unwrap_err();
        assert_eq!(
            failure.to_string(),
            "database schema version -1 is negative"
        );
        let setup = failure
            .source()
            .unwrap()
            .downcast_ref::<AppDbCleanupFailure<StoreError>>()
            .unwrap();
        assert!(matches!(
            setup
                .primary
                .source()
                .and_then(|source| source.downcast_ref::<DatabaseVersionError>()),
            Some(DatabaseVersionError::Negative(-1))
        ));
        assert_eq!(user_version(&file.raw()).unwrap(), -1);
        assert_eq!(fs::read(&file.path).unwrap(), before);
        file.assert_only_database_file();

        let stand_in = DatabaseFactory::create_read_only_driver(&file.path).unwrap();
        assert_eq!(stand_in.autocommit(user_version).unwrap(), 0);
        assert_eq!(read::<i64>(&stand_in, "SELECT count(*) FROM id_map"), 0);
        assert_eq!(fs::read(&file.path).unwrap(), before);
        file.assert_only_database_file();
        stand_in.close().unwrap();
    }

    #[test]
    fn create_read_only_driver_over_a_newer_schema_file_serves_it_file_backed_in_image() {
        let file = TestFile::new();
        file.migrated().close().unwrap();
        file.stamp(999);
        let before = fs::read(&file.path).unwrap();

        let db = DatabaseFactory::create_read_only_driver(&file.path).unwrap();
        assert_eq!(db.autocommit(user_version).unwrap(), 999);
        assert_read_only(&db);
        file.assert_only_database_file();
        db.close().unwrap();
        assert_eq!(fs::read(&file.path).unwrap(), before);
        file.assert_only_database_file();
    }

    #[test]
    fn create_read_only_driver_over_a_current_schema_file_serves_a_trivial_select_in_image() {
        let file = TestFile::new();
        file.migrated().close().unwrap();
        let before = fs::read(&file.path).unwrap();

        let db = DatabaseFactory::create_read_only_driver(&file.path).unwrap();
        assert_eq!(read::<i64>(&db, "SELECT 1"), 1);
        assert_eq!(
            db.autocommit(user_version).unwrap(),
            DatabaseFactory::SCHEMA_VERSION
        );
        assert_read_only(&db);
        file.assert_only_database_file();
        db.close().unwrap();
        assert_eq!(fs::read(&file.path).unwrap(), before);
        file.assert_only_database_file();
    }

    fn assert_read_only(db: &AppDb) {
        db.autocommit::<_, StoreError>(|connection| {
            assert!(
                connection
                    .is_readonly(rusqlite::MAIN_DB)
                    .map_err(store_error)?
            );
            let failure = connection
                .execute(
                    "INSERT INTO app_meta(key, value) VALUES ('dry-run', 'test')",
                    [],
                )
                .unwrap_err();
            assert_eq!(
                failure.sqlite_error_code(),
                Some(rusqlite::ErrorCode::ReadOnly)
            );
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn an_old_schema_uses_an_empty_current_schema() {
        let file = TestFile::baseline(17);
        file.raw()
            .execute(
                "INSERT INTO app_meta(key, value) VALUES ('legacy', 'data')",
                [],
            )
            .unwrap();

        let stand_in = DatabaseFactory::create_read_only_driver(&file.path).unwrap();
        assert_eq!(read::<i64>(&stand_in, "SELECT count(*) FROM app_meta"), 0);
        assert_eq!(stand_in.autocommit(user_version).unwrap(), 0);
        let current = TestFile::baseline(18);
        stand_in
            .autocommit::<_, StoreError>(|connection| {
                assert_same_schema(connection, &current.raw(), DatabaseFactory::SCHEMA_VERSION);
                Ok(())
            })
            .unwrap();
        stand_in.close().unwrap();
    }

    #[test]
    fn an_old_schema_leaves_the_file_and_directory_unchanged() {
        let file = TestFile::baseline(17);
        let before = fs::read(&file.path).unwrap();

        let stand_in = DatabaseFactory::create_read_only_driver(&file.path).unwrap();
        assert!(
            fs::read(&file.path).unwrap() == before,
            "old file bytes changed"
        );
        file.assert_only_database_file();
        stand_in.close().unwrap();
        assert_eq!(fs::read(&file.path).unwrap(), before);
        file.assert_only_database_file();
    }

    #[test]
    fn a_missing_database_uses_memory_without_creating_its_parent() {
        let file = TestFile::new();
        let absent_parent = file.dir.path().join("missing");
        let path = absent_parent.join("plainbase.db");

        let stand_in = DatabaseFactory::create_read_only_driver(&path).unwrap();
        assert_eq!(read::<i64>(&stand_in, "SELECT count(*) FROM id_map"), 0);
        assert!(!absent_parent.exists());
        stand_in.close().unwrap();
        assert_eq!(fs::read_dir(file.dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_failed_read_only_version_query_preserves_the_sqlite_error_and_file() {
        let file = TestFile::new();
        let bytes = b"this is not a SQLite database";
        fs::write(&file.path, bytes).unwrap();

        let failure = DatabaseFactory::create_read_only_driver(&file.path).unwrap_err();
        let setup = failure
            .source()
            .unwrap()
            .downcast_ref::<AppDbCleanupFailure<StoreError>>()
            .unwrap();
        assert_eq!(
            setup
                .primary
                .source()
                .unwrap()
                .downcast_ref::<rusqlite::Error>()
                .unwrap()
                .sqlite_error_code(),
            Some(rusqlite::ErrorCode::NotADatabase)
        );
        assert!(setup.suppressed.is_empty());
        assert_eq!(fs::read(&file.path).unwrap(), bytes);
        file.assert_only_database_file();
    }

    #[test]
    fn version_zero_with_tables_rolls_back_the_ddl_collision() {
        let file = TestFile::new();
        file.raw()
            .execute_batch(
                "CREATE TABLE users (old_value TEXT); INSERT INTO users VALUES ('legacy');",
            )
            .unwrap();
        let before = fs::read(&file.path).unwrap();

        let failure = DatabaseFactory::create_driver(&file.path).unwrap_err();
        assert!(failure.to_string().contains("table users already exists"));
        let raw = file.raw();
        assert_eq!(user_version(&raw).unwrap(), 0);
        assert_eq!(table_names(&raw), ["users"]);
        assert_eq!(
            scalar::<String>(&raw, "SELECT sql FROM sqlite_schema WHERE name = 'users'"),
            "CREATE TABLE users (old_value TEXT)"
        );
        assert_eq!(
            scalar::<String>(&raw, "SELECT old_value FROM users"),
            "legacy"
        );
        assert_eq!(fs::read(&file.path).unwrap(), before);
        file.assert_only_database_file();
    }

    #[test]
    fn fresh_file_uses_current_ddl_and_leaves_the_header_untouched_on_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested").join("plainbase.db");
        let db = DatabaseFactory::create_driver(&file).unwrap();
        assert_eq!(db.autocommit(user_version).unwrap(), 18);
        // A migration renames id_map into place, which SQLite records with a quoted table name.
        assert!(
            read::<String>(&db, "SELECT sql FROM sqlite_schema WHERE name = 'id_map'")
                .starts_with("CREATE TABLE id_map (")
        );
        assert_eq!(read::<i64>(&db, "PRAGMA busy_timeout"), 3000);
        assert_eq!(read::<i64>(&db, "PRAGMA foreign_keys"), 0);
        db.close().unwrap();
        let before = fs::read(&file).unwrap();
        assert_eq!(&before[18..20], &[1, 1]);
        DatabaseFactory::create_driver(&file)
            .unwrap()
            .close()
            .unwrap();
        assert_eq!(fs::read(&file).unwrap(), before);
    }

    #[test]
    fn in_memory_open_has_current_schema_and_retains_its_bytes_across_leases() {
        let memory = DatabaseFactory::create_in_memory_driver().unwrap();
        assert_eq!(memory.autocommit(user_version).unwrap(), 0);
        assert_eq!(read::<i64>(&memory, "PRAGMA busy_timeout"), 3000);
        assert_eq!(read::<i64>(&memory, "PRAGMA foreign_keys"), 0);
        let fresh = TestFile::new();
        fresh.migrated().close().unwrap();
        let disk = fresh.raw();
        memory
            .autocommit::<_, StoreError>(|c| {
                assert_same_schema(&disk, c, 0);
                c.execute(
                    "INSERT INTO app_meta(key, value) VALUES ('test', 'retained')",
                    [],
                )
                .map_err(store_error)?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            read::<String>(&memory, "SELECT value FROM app_meta WHERE key = 'test'"),
            "retained"
        );
        memory.close().unwrap();
    }

    #[test]
    fn an_interrupted_migration_rolls_back_whole_the_db_stays_intact_at_v10_and_a_retry_after_fixing_succeeds()
     {
        let file = TestFile::baseline(10);
        file.raw()
            .execute_batch(fixture!("v10-corrupt.sql"))
            .unwrap();
        let before = fs::read(&file.path).unwrap();

        let failure = DatabaseFactory::create_driver(&file.path).unwrap_err();
        assert!(failure.to_string().contains("dirty_page_v11.stage"));

        let raw = file.raw();
        assert_eq!(user_version(&raw).unwrap(), 10);
        assert_eq!(fs::read(&file.path).unwrap(), before);
        file.assert_only_database_file();
        assert_eq!(
            scalar::<i64>(
                &raw,
                "SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name LIKE '%_v11'"
            ),
            0
        );
        assert_eq!(
            scalar::<i64>(
                &raw,
                "SELECT count(*) FROM pragma_table_info('id_map') WHERE name = 'root'"
            ),
            0
        );
        assert_eq!(scalar::<i64>(&raw, "SELECT count(*) FROM id_map"), 1);
        assert_eq!(
            scalar::<i64>(&raw, "SELECT count(*) FROM dirty_page WHERE stage IS NULL"),
            1
        );
        raw.execute(
            "UPDATE dirty_page SET stage = 'WRITING' WHERE stage IS NULL",
            [],
        )
        .unwrap();
        raw.close().unwrap();

        let db = file.migrated();
        assert_eq!(read::<i64>(&db, "SELECT count(*) FROM id_map"), 1);
        let expected = path("main", "guides/a.md");
        let id_map = SqlDelightIdMapRepository::new(Arc::clone(&db));
        let binding = id_map
            .binding_in_root(&expected.root, page_id(1))
            .unwrap()
            .unwrap();
        assert_eq!(binding.path, expected);
        let dirty = SqlDelightDirtyPageRepository::new(Arc::clone(&db))
            .all()
            .unwrap();
        assert_eq!(dirty.len(), 1);
        assert_eq!(dirty[0].path, expected);
        db.close().unwrap();
    }

    fn rows(c: &Connection, sql: &str, parameters: impl Params) -> Vec<Vec<Value>> {
        let mut stmt = c.prepare_cached(sql).unwrap();
        let width = stmt.column_count();
        stmt.query_map(parameters, |row| {
            (0..width).map(|column| row.get(column)).collect()
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    }

    fn table_names(c: &Connection) -> Vec<String> {
        c.prepare_cached("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn assert_same_schema(fresh: &Connection, migrated: &Connection, version: i64) {
        // Triggers, views, CHECK constraints, column collations, foreign keys and partial-index
        // predicates are outside this comparison because no schema file declares them.
        let tables = table_names(fresh);
        assert_eq!(tables, table_names(migrated), "baseline v{version}");
        for table in tables {
            let columns = "SELECT * FROM pragma_table_xinfo(?1) ORDER BY cid";
            assert_eq!(
                rows(fresh, columns, [&table]),
                rows(migrated, columns, [&table]),
                "baseline v{version}, columns of {table}"
            );
            // SQLite reports indexes in creation-dependent order. Compare by name and keep
            // each index's key order and direction, including DESC ties.
            let indexes = r#"SELECT name, "unique", origin, partial FROM pragma_index_list(?1) ORDER BY name"#;
            let expected = rows(fresh, indexes, [&table]);
            assert_eq!(
                expected,
                rows(migrated, indexes, [&table]),
                "baseline v{version}, indexes of {table}"
            );
            for row in expected {
                let Value::Text(index) = &row[0] else {
                    panic!("index name must be text")
                };
                for keys in [
                    "SELECT * FROM pragma_index_info(?1) ORDER BY seqno",
                    "SELECT * FROM pragma_index_xinfo(?1) ORDER BY seqno",
                ] {
                    assert_eq!(
                        rows(fresh, keys, [index]),
                        rows(migrated, keys, [index]),
                        "baseline v{version}, keys of {index}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_committed_schema_migrates_to_the_fresh_structure() {
        let fresh = TestFile::new();
        fresh.migrated().close().unwrap();
        let fresh = fresh.raw();
        let mut versions: Vec<i64> = fs::read_dir(BASELINES)
            .unwrap()
            .filter_map(|entry| {
                let path = entry.unwrap().path();
                (path.extension()? == "db")
                    .then(|| path.file_stem().unwrap().to_str().unwrap().parse().unwrap())
            })
            .collect();
        versions.sort_unstable();
        assert_eq!(versions, (1..=18).collect::<Vec<_>>());
        for version in versions {
            let file = TestFile::baseline(version);
            file.migrated().close().unwrap();
            assert_same_schema(&fresh, &file.raw(), version);
        }
    }
}
