//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightTransactionRunner.kt`.

use plainbase_domain::kt;
use plainbase_domain::repository::{StoreError, TransactionBody, TransactionRunner, UnitOfWork};
use rusqlite::{Connection, Params, Row, types::ValueRef};
use time::OffsetDateTime;

use super::{AppDb, query};

/// All four repository views borrow the same connection, so bootstrap consumes the token, inserts the user and
/// grants ADMIN atomically. A failed body rolls every write back.
// hazard 12: Kotlin joins through a thread-local connection; the borrowed scope cannot escape this transaction.
pub struct Bound<'a> {
    pub connection: &'a Connection,
}

impl std::fmt::Debug for Bound<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bound").finish_non_exhaustive()
    }
}

impl UnitOfWork for Bound<'_> {
    fn users(&self) -> &dyn plainbase_domain::repository::UserRepository {
        self
    }
    fn roles(&self) -> &dyn plainbase_domain::repository::RoleRepository {
        self
    }
    fn setup_tokens(&self) -> &dyn plainbase_domain::repository::SetupTokenRepository {
        self
    }
    fn sessions(&self) -> &dyn plainbase_domain::repository::SessionRepository {
        self
    }
}

impl TransactionRunner for AppDb {
    // hazard 11: Kotlin throws; SetupService.kt:88 and GuardedAdminFacade.kt:76 catch duplicates after rollback.
    // Other failures reach KtorServer.kt:605-614 as internal_error. AppDb also rolls back during unwind.
    fn run(&self, body: TransactionBody<'_>) -> Result<(), StoreError> {
        enum End {
            Rollback,
            Store(StoreError),
        }
        impl From<StoreError> for End {
            fn from(error: StoreError) -> Self {
                Self::Store(error)
            }
        }
        match self.write(|connection| {
            if body(&Bound { connection }) {
                Ok(())
            } else {
                Err(End::Rollback)
            }
        }) {
            Ok(()) | Err(End::Rollback) => Ok(()),
            Err(End::Store(error)) => Err(error),
        }
    }
}

pub(crate) fn sql_error(error: rusqlite::Error) -> StoreError {
    // hazard 11: Kotlin throws; KtorServer.kt:605-614, PlainbaseMcpServer.kt:346-356 and
    // AdminCommand.kt:86-97 contain SQL failures. Keep the capability error and original source until then.
    StoreError::caused_by(error.to_string(), error)
}

pub(crate) fn execute(
    c: &Connection,
    source: &str,
    label: &str,
    params: impl Params,
) -> Result<usize, StoreError> {
    c.prepare_cached(query(source, label)?)
        .map_err(sql_error)?
        .execute(params)
        .map_err(sql_error)
}

pub(crate) fn read_all<T>(
    c: &Connection,
    source: &str,
    label: &str,
    params: impl Params,
    mut decode: impl FnMut(&Row<'_>) -> Result<T, StoreError>,
) -> Result<Vec<T>, StoreError> {
    let mut statement = c.prepare_cached(query(source, label)?).map_err(sql_error)?;
    let mut rows = statement.query(params).map_err(sql_error)?;
    let mut result = Vec::new();
    // hazard 2: preserve SQLite's ORDER BY and its unspecified order for equal timestamps, without a Rust sort.
    while let Some(row) = rows.next().map_err(sql_error)? {
        result.push(decode(row)?);
    }
    Ok(result)
}

pub(crate) fn read_one<T>(
    c: &Connection,
    source: &str,
    label: &str,
    params: impl Params,
    decode: impl FnMut(&Row<'_>) -> Result<T, StoreError>,
) -> Result<Option<T>, StoreError> {
    let mut result = read_all(c, source, label, params, decode)?;
    // hazard 11: Kotlin's executeAsOneOrNull check throws; KtorServer.kt:605-614 contains it as internal_error.
    // Every caller selects by a primary key, a unique column or an aggregate, so no input yields a second row.
    if result.len() > 1 {
        return Err(StoreError::new("ResultSet returned more than 1 row"));
    }
    Ok(result.pop())
}

// xerial reads through SQLite's column conversions, including wrong storage classes. CAST delegates numeric
// formatting and integer-prefix parsing to SQLite too, rather than introducing Rust parsing differences.
pub(crate) fn text(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<Option<String>, StoreError> {
    let value = row.get_ref(name).map_err(sql_error)?;
    let bytes = match value {
        ValueRef::Null => return Ok(None),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => bytes.to_vec(),
        _ => c
            .prepare_cached("SELECT CAST(?1 AS BLOB)")
            .map_err(sql_error)?
            .query_row([rusqlite::types::ToSqlOutput::Borrowed(value)], |r| {
                r.get(0)
            })
            .map_err(sql_error)?,
    };
    Ok(Some(kt::decode_to_string(&bytes)))
}

pub(crate) fn required_text(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<String, StoreError> {
    text(c, row, name)?.ok_or_else(|| StoreError::new(format!("NULL {name}")))
}

pub(crate) fn bytes(c: &Connection, row: &Row<'_>, name: &str) -> Result<Vec<u8>, StoreError> {
    match row.get_ref(name).map_err(sql_error)? {
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => Ok(bytes.to_vec()),
        ValueRef::Null => Err(StoreError::new(format!("NULL {name}"))),
        value => c
            .prepare_cached("SELECT CAST(?1 AS BLOB)")
            .map_err(sql_error)?
            .query_row([rusqlite::types::ToSqlOutput::Borrowed(value)], |r| {
                r.get(0)
            })
            .map_err(sql_error),
    }
}

pub(crate) fn long(c: &Connection, row: &Row<'_>, name: &str) -> Result<i64, StoreError> {
    match row.get_ref(name).map_err(sql_error)? {
        ValueRef::Integer(value) => Ok(value),
        ValueRef::Null => Ok(0),
        // hazard 8: xerial getLong uses SQLite coercion, including numeric prefixes and nonnumeric text as zero.
        value => c
            .prepare_cached("SELECT CAST(?1 AS INTEGER)")
            .map_err(sql_error)?
            .query_row([rusqlite::types::ToSqlOutput::Borrowed(value)], |r| {
                r.get(0)
            })
            .map_err(sql_error),
    }
}

pub(crate) fn millis(at: OffsetDateTime) -> i64 {
    // hazard 14: epoch milliseconds floor before the epoch, rather than truncating the signed quotient toward zero.
    i64::try_from(at.unix_timestamp_nanos().div_euclid(1_000_000))
        .expect("time range fits epoch milliseconds")
}

pub(crate) fn instant(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<OffsetDateTime, StoreError> {
    // hazard 14: Kotlin Instant.fromEpochMilliseconds reads every Long (Long.MAX_VALUE is year 292278994); time
    // ends at year 9999, so a wider stored value is a StoreError here. Writes are clock time plus fixed TTLs.
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(long(c, row, name)?) * 1_000_000)
        .map_err(|e| StoreError::caused_by(e.to_string(), e))
}

pub(crate) fn optional_instant(
    c: &Connection,
    row: &Row<'_>,
    name: &str,
) -> Result<Option<OffsetDateTime>, StoreError> {
    if row.get_ref(name).map_err(sql_error)? == ValueRef::Null {
        Ok(None)
    } else {
        instant(c, row, name).map(Some)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::sql_delight_session_repository::tests::{at, row as session};
    use super::super::sql_delight_setup_token_repository::tests::row as token;
    use super::super::sql_delight_user_repository::tests::row as user;
    use super::super::{
        SQL_SOURCES, SqlDelightRoleRepository, SqlDelightSessionRepository,
        SqlDelightSetupTokenRepository, SqlDelightUserRepository,
    };
    use super::*;
    use plainbase_domain::repository::{
        Role, RoleRepository, SessionRepository, SessionRow, SetupTokenPurpose,
        SetupTokenRepository, UserRepository,
    };
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;
    use std::time::Duration;

    pub(crate) fn memory_db() -> Arc<AppDb> {
        Arc::new(AppDb::new(
            || {
                let connection = Connection::open_in_memory()?;
                for (name, label) in [
                    ("Users", "insert"),
                    ("SubjectRole", "selectByIdentity"),
                    ("SetupTokens", "insert"),
                    ("Sessions", "insert"),
                ] {
                    let source = SQL_SOURCES.iter().find(|(n, _)| *n == name).unwrap().1;
                    connection
                        .execute_batch(source.split(&format!("\n{label}:")).next().unwrap())?;
                }
                Ok(connection)
            },
            Duration::from_millis(1000),
        ))
    }

    #[test]
    fn true_commits_all_four_bound_repositories_on_the_same_connection() {
        let file =
            super::super::begin_immediate_sqlite_driver::tests::DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        let db = Arc::new(AppDb::new(
            move || Connection::open(&path),
            Duration::from_millis(1000),
        ));
        let runner: &dyn TransactionRunner = &*db;
        runner
            .in_transaction::<_, StoreError>(|uow| {
                uow.users()
                    .insert(user("u1", "alice"))
                    .map_err(|e| StoreError::new(e.to_string()))?;
                assert_eq!(uow.users().find_by_id("u1")?.unwrap().username, "alice");
                uow.roles().upsert("builtin", "u1", Role::Admin, at(0))?;
                uow.setup_tokens()
                    .insert(token(1, SetupTokenPurpose::Bootstrap, None, at(24)))?;
                assert!(uow.setup_tokens().mark_used(&[1; 32], at(1))?);
                uow.sessions().insert(session(2, "u1", at(0)))?;
                assert!(uow.sessions().touch_if_active(
                    &[2; 32],
                    at(1),
                    Duration::from_secs(3600)
                )?);
                Ok(())
            })
            .unwrap();
        assert_eq!(
            SqlDelightUserRepository::new(Arc::clone(&db))
                .count_enabled_admins()
                .unwrap(),
            1
        );
        assert_eq!(
            SqlDelightRoleRepository::new(Arc::clone(&db))
                .role_of("builtin", "u1")
                .unwrap(),
            Some(Role::Admin)
        );
        assert_eq!(
            SqlDelightSetupTokenRepository::new(Arc::clone(&db))
                .find_by_token_hash(&[1; 32])
                .unwrap()
                .unwrap()
                .used_at,
            Some(at(1))
        );
        assert_eq!(
            SqlDelightSessionRepository::new(Arc::clone(&db))
                .find_by_token_hash(&[2; 32])
                .unwrap()
                .unwrap()
                .idle_expires_at,
            at(2)
        );
    }

    #[test]
    fn false_rolls_back_all_four_bound_repositories() {
        let db = memory_db();
        db.run(Box::new(|uow| {
            uow.users().insert(user("u1", "alice")).unwrap();
            uow.roles()
                .upsert("builtin", "u1", Role::Admin, at(0))
                .unwrap();
            uow.setup_tokens()
                .insert(token(1, SetupTokenPurpose::Bootstrap, None, at(24)))
                .unwrap();
            uow.sessions().insert(session(2, "u1", at(0))).unwrap();
            false
        }))
        .unwrap();
        assert!(
            SqlDelightUserRepository::new(Arc::clone(&db))
                .all()
                .unwrap()
                .is_empty()
        );
        assert!(
            SqlDelightRoleRepository::new(Arc::clone(&db))
                .all()
                .unwrap()
                .is_empty()
        );
        assert!(
            SqlDelightSetupTokenRepository::new(Arc::clone(&db))
                .find_by_token_hash(&[1; 32])
                .unwrap()
                .is_none()
        );
        assert!(
            SqlDelightSessionRepository::new(db)
                .find_by_token_hash(&[2; 32])
                .unwrap()
                .is_none()
        );
    }

    struct FailingRevoke<'a>(&'a dyn TransactionRunner);
    impl TransactionRunner for FailingRevoke<'_> {
        fn run(&self, body: TransactionBody<'_>) -> Result<(), StoreError> {
            self.0.run(Box::new(|uow| body(&FailingScope(uow))))
        }
    }
    struct FailingScope<'a>(&'a dyn UnitOfWork);
    impl UnitOfWork for FailingScope<'_> {
        fn users(&self) -> &dyn UserRepository {
            self.0.users()
        }
        fn roles(&self) -> &dyn RoleRepository {
            self.0.roles()
        }
        fn setup_tokens(&self) -> &dyn SetupTokenRepository {
            self.0.setup_tokens()
        }
        fn sessions(&self) -> &dyn SessionRepository {
            self
        }
    }
    impl SessionRepository for FailingScope<'_> {
        fn insert(&self, row: SessionRow) -> Result<(), StoreError> {
            self.0.sessions().insert(row)
        }
        fn find_by_token_hash(&self, hash: &[u8]) -> Result<Option<SessionRow>, StoreError> {
            self.0.sessions().find_by_token_hash(hash)
        }
        fn touch_if_active(
            &self,
            hash: &[u8],
            now: OffsetDateTime,
            ttl: Duration,
        ) -> Result<bool, StoreError> {
            self.0.sessions().touch_if_active(hash, now, ttl)
        }
        fn revoke_by_token_hash(&self, hash: &[u8], at: OffsetDateTime) -> Result<(), StoreError> {
            self.0.sessions().revoke_by_token_hash(hash, at)
        }
        fn revoke_all_for_user(&self, _: &str, _: OffsetDateTime) -> Result<(), StoreError> {
            Err(StoreError::new("injected revoke failure"))
        }
        fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError> {
            self.0.sessions().prune(now)
        }
    }

    #[test]
    fn a_decorated_scopes_failure_rolls_back_the_prior_password_write() {
        let db = memory_db();
        let users = SqlDelightUserRepository::new(Arc::clone(&db));
        let sessions = SqlDelightSessionRepository::new(Arc::clone(&db));
        users.insert(user("u1", "alice")).unwrap();
        sessions.insert(session(1, "u1", at(0))).unwrap();
        let decorated = FailingRevoke(&*db);
        let runner: &dyn TransactionRunner = &decorated;
        let error = runner
            .in_transaction::<_, StoreError>(|uow| {
                uow.users().set_password_hash("u1", "new hash", at(1))?;
                uow.sessions().revoke_all_for_user("u1", at(1))
            })
            .unwrap_err();
        assert_eq!(error.to_string(), "injected revoke failure");
        assert_eq!(
            users.find_by_id("u1").unwrap().unwrap().password_hash,
            "$argon2id$x"
        );
        assert_eq!(
            sessions
                .find_by_token_hash(&[1; 32])
                .unwrap()
                .unwrap()
                .revoked_at,
            None
        );
    }

    #[test]
    fn bare_repositories_and_nested_runner_return_errors_inside_a_body() {
        let db = memory_db();
        let users = SqlDelightUserRepository::new(Arc::clone(&db));
        let roles = SqlDelightRoleRepository::new(Arc::clone(&db));
        let tokens = SqlDelightSetupTokenRepository::new(Arc::clone(&db));
        let sessions = SqlDelightSessionRepository::new(Arc::clone(&db));
        db.run(Box::new(|_| {
            assert!(users.find_by_id("u1").is_err());
            assert!(users.insert(user("u1", "alice")).is_err());
            assert!(roles.role_of("builtin", "u1").is_err());
            assert!(tokens.mark_used(&[1; 32], at(0)).is_err());
            assert!(sessions.revoke_all_for_user("u1", at(0)).is_err());
            assert!(
                db.run(Box::new(|_| panic!("nested body must not run")))
                    .is_err()
            );
            true
        }))
        .unwrap();
        users.insert(user("u1", "alice")).unwrap();
    }

    #[test]
    fn duplicate_username_rolls_back_token_consumption_and_panic_rolls_back_then_releases_the_guard()
     {
        use plainbase_domain::repository::UserInsertError;
        let db = memory_db();
        let users = SqlDelightUserRepository::new(Arc::clone(&db));
        let tokens = SqlDelightSetupTokenRepository::new(Arc::clone(&db));
        users.insert(user("u1", "alice")).unwrap();
        tokens
            .insert(token(1, SetupTokenPurpose::Bootstrap, None, at(24)))
            .unwrap();
        let runner: &dyn TransactionRunner = &*db;
        let error = runner
            .in_transaction(|uow| {
                assert!(uow.setup_tokens().mark_used(&[1; 32], at(1))?);
                uow.users().insert(user("u2", "alice"))
            })
            .unwrap_err();
        assert!(matches!(error, UserInsertError::DuplicateUsername { .. }));
        assert_eq!(
            tokens
                .find_by_token_hash(&[1; 32])
                .unwrap()
                .unwrap()
                .used_at,
            None
        );
        let panic = catch_unwind(AssertUnwindSafe(|| {
            db.run(Box::new(|uow| {
                uow.users().set_disabled("u1", true, at(1)).unwrap();
                panic!("body panic")
            }))
        }));
        assert_eq!(
            *panic.unwrap_err().downcast::<&str>().unwrap(),
            "body panic"
        );
        assert!(!users.find_by_id("u1").unwrap().unwrap().disabled);
        db.run(Box::new(|_| true)).unwrap();
    }

    #[test]
    fn epoch_milliseconds_floor_negative_fractional_instants() {
        assert_eq!(
            millis(OffsetDateTime::UNIX_EPOCH - time::Duration::nanoseconds(1)),
            -1
        );
        assert_eq!(
            millis(OffsetDateTime::UNIX_EPOCH + time::Duration::microseconds(999)),
            0
        );
    }

    #[test]
    fn column_coercions_match_the_pinned_xerial_oracle() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/joinable/xerial-columns.tsv"
        ));
        let db = memory_db();
        let mut count = 0;
        for line in corpus
            .split('\n')
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            let fields: Vec<_> = line.split('\t').collect();
            assert_eq!(fields.len(), 4);
            let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
            db.read::<_, StoreError>(|c| {
                let mut statement = c
                    .prepare(&format!("SELECT {} AS value", fields[0]))
                    .map_err(sql_error)?;
                let mut rows = statement.query([]).map_err(sql_error)?;
                let row = rows.next().map_err(sql_error)?.unwrap();
                assert_eq!(
                    text(c, row, "value")?
                        .as_deref()
                        .map(|v| hex(v.as_bytes()))
                        .as_deref()
                        .unwrap_or("null"),
                    fields[1],
                    "{} text",
                    fields[0]
                );
                if fields[2] == "null" {
                    assert!(bytes(c, row, "value").is_err());
                } else {
                    assert_eq!(
                        hex(&bytes(c, row, "value")?),
                        fields[2],
                        "{} blob",
                        fields[0]
                    );
                }
                assert_eq!(
                    long(c, row, "value")?.to_string(),
                    fields[3],
                    "{} long",
                    fields[0]
                );
                Ok(())
            })
            .unwrap();
            count += 1;
        }
        assert_eq!(count, 11);
    }
}
