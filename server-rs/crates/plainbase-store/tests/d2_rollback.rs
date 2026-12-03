//! Real-SQLite twins of the domain's transaction-body tests, which run over an in-memory fake store. Each twin
//! wires the services exactly as its Kotlin test does: the SQL repositories over one app database file, the real
//! Argon2 hasher with fast parameters, and the real token minters. The commit decisions are read from SQLite's own
//! statement trace, so a rollback test cannot pass while the store commits.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;
use std::time::Duration;

use plainbase_domain::compat::{Clock, SystemClock};
use plainbase_domain::principal::{CredentialError, PasswordHasher};
use plainbase_domain::repository::{
    RoleRepository, SessionRepository, SessionRow, SetupTokenRepository, StoreError,
    TransactionBody, TransactionRunner, UnitOfWork, UserRepository,
};
use plainbase_domain::service::{
    BootstrapOutcome, ChangeOutcome, LoginOutcome, LoginService, SessionService, SetupService,
    SetupServicePorts, UuidV7IdProvider,
};
use plainbase_security::{
    Argon2PasswordHasher, SessionTokenMinter, SetupTokenMinter, TokenHasher, dummy_password_hash,
};
use plainbase_store::sqldelight::{
    AppDb, SQL_SOURCES, SqlDelightSessionRepository, SqlDelightSetupTokenRepository,
    SqlDelightUserRepository,
};
use rusqlite::Connection;
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use time::OffsetDateTime;

/// The four auth sources these services touch, each with its first label: the DDL is the text before it. The other
/// schema is unnecessary here; seven sources carry SQLDelight imports or type annotations SQLite rejects.
const AUTH_TABLES: [(&str, &str); 4] = [
    ("Users", "insert"),
    ("SubjectRole", "selectByIdentity"),
    ("SetupTokens", "insert"),
    ("Sessions", "insert"),
];

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

/// An app database in a fresh temporary file, with the commit decision of every transaction it ends.
struct AppFixture {
    db: Arc<AppDb>,
    decisions: Arc<Mutex<Vec<bool>>>,
    // Declared last so the pooled connections close before the directory goes.
    _dir: TempDir,
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl AppFixture {
    fn new() -> Result<Self, StoreError> {
        let dir = std::env::temp_dir().join(format!(
            "plainbase-store-d2-rollback-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).map_err(|e| StoreError::caused_by(e.to_string(), e))?;
        let dir = TempDir(dir);
        let path = dir.0.join("plainbase.db");
        let decisions = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&decisions);
        let db = Arc::new(AppDb::new(
            move || {
                let mut connection = Connection::open(&path)?;
                connection.pragma_update(None, "foreign_keys", false)?;
                let log = Arc::clone(&log);
                connection.trace_v2(
                    TraceEventCodes::SQLITE_TRACE_STMT,
                    Some(move |event: TraceEvent<'_>| {
                        if let TraceEvent::Stmt(_, sql) = event {
                            match sql {
                                "END TRANSACTION" => log.lock().unwrap().push(true),
                                "ROLLBACK TRANSACTION" => log.lock().unwrap().push(false),
                                _ => {}
                            }
                        }
                    }),
                )?;
                Ok(connection)
            },
            // The app open path's budget.
            Duration::from_millis(3000),
        ));
        // CREATE TABLE is not idempotent, and the opener runs once per pooled connection on a shared file, so the
        // schema is created once here, before any test thread can open a second connection.
        db.autocommit::<_, StoreError>(|connection| {
            for (name, label) in AUTH_TABLES {
                let source = SQL_SOURCES.iter().find(|(n, _)| *n == name).unwrap().1;
                let ddl = source.split(&format!("\n{label}:")).next().unwrap();
                connection
                    .execute_batch(ddl)
                    .map_err(|e| StoreError::caused_by(e.to_string(), e))?;
            }
            Ok(())
        })?;
        Ok(Self {
            db,
            decisions,
            _dir: dir,
        })
    }

    /// Each transaction's commit decision in order: true committed, false rolled back.
    fn decisions(&self) -> Vec<bool> {
        self.decisions.lock().unwrap().clone()
    }
}

/// Kotlin `Argon2PasswordHasher(memoryKb = 256, iterations = 1)`: fast parameters for tests.
fn argon2() -> Argon2PasswordHasher {
    Argon2PasswordHasher::with_params(256, 1, 1, 16, 32).expect("valid test Argon2 parameters")
}

/// Kotlin `"pw".toCharArray()`: the UTF-16 units.
fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn created(outcome: BootstrapOutcome) -> String {
    match outcome {
        BootstrapOutcome::Created { user_id } => user_id,
        other => panic!("expected Created, got {other:?}"),
    }
}

fn session_service_over(db: &Arc<AppDb>) -> Arc<SessionService> {
    Arc::new(SessionService::new(
        Arc::new(SessionTokenMinter::default()),
        Arc::new(TokenHasher),
        Arc::new(SqlDelightSessionRepository::new(Arc::clone(db))),
        Arc::new(SystemClock),
    ))
}

/// The production wiring of a `SetupService` over `db` and `sessions`, minus HTTP. Kotlin's `RoleRepository`
/// argument has no field: the ADMIN grant reaches roles through the unit of work.
fn ports(db: &Arc<AppDb>, sessions: &Arc<SessionService>) -> SetupServicePorts {
    SetupServicePorts {
        minter: Arc::new(SetupTokenMinter::default()),
        hasher: Arc::new(TokenHasher),
        setup_tokens: Arc::new(SqlDelightSetupTokenRepository::new(Arc::clone(db))),
        users: Arc::new(SqlDelightUserRepository::new(Arc::clone(db))),
        sessions: Arc::clone(sessions),
        password_hasher: Arc::new(argon2()),
        id_provider: Arc::new(UuidV7IdProvider),
        transactions: Arc::clone(db) as Arc<dyn TransactionRunner>,
        clock: Arc::new(SystemClock),
    }
}

/// Kotlin `setupServiceFixture`: a real `SetupService` and its `SessionService` over one shared database.
fn setup_service_fixture(db: &Arc<AppDb>) -> (SetupService, Arc<SessionService>) {
    let sessions = session_service_over(db);
    (SetupService::new(ports(db, &sessions)), sessions)
}

/// Kotlin `setupOver`: a `SetupService` over the database with the `SessionService` the test chooses.
fn setup_over(db: &Arc<AppDb>, sessions: &Arc<SessionService>) -> SetupService {
    SetupService::new(ports(db, sessions))
}

// Bootstrap conflicts must roll back token consumption.

#[test]
fn a_bootstrap_consume_with_an_already_taken_username_username_exists_409_not_a_500_and_the_token_is_not_burned_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let (setup, _) = setup_service_fixture(&fixture.db);
    let users = SqlDelightUserRepository::new(Arc::clone(&fixture.db));

    // First admin claims "alice".
    let first = setup.mint_bootstrap_token()?;
    created(setup.consume_bootstrap(&first.plaintext, "alice", &units("pw"))?);

    // A second (valid) bootstrap token consumed with the SAME username surfaces the unique violation as 409, never a
    // raw 500. The username is unchanged and only one admin exists.
    let second = setup.mint_bootstrap_token()?;
    assert_eq!(
        setup.consume_bootstrap(&second.plaintext, "alice", &units("pw"))?,
        BootstrapOutcome::UsernameExists
    );
    assert_eq!(users.count_enabled_admins()?, 1);

    // The clash rolled back mark_used, so the second token is NOT burned: retrying it with a free name succeeds.
    created(setup.consume_bootstrap(&second.plaintext, "bob", &units("pw"))?);
    assert_eq!(users.count_enabled_admins()?, 2);
    assert_eq!(fixture.decisions(), [true, false, true]);
    Ok(())
}

// A failed session revocation must roll back the password change.

/// Wraps the database's runner and hands each body a scope whose `sessions().revoke_all_for_user` fails.
// The JVM server injects the failure through a held SessionRepository on its thread-local transaction connection.
// Here only the scope's repositories join, so inject the failure into the scope.
struct FailingRevoke(Arc<AppDb>);

impl TransactionRunner for FailingRevoke {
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
    fn find_by_token_hash(&self, token_hash: &[u8]) -> Result<Option<SessionRow>, StoreError> {
        self.0.sessions().find_by_token_hash(token_hash)
    }
    fn touch_if_active(
        &self,
        token_hash: &[u8],
        now: OffsetDateTime,
        idle_ttl: Duration,
    ) -> Result<bool, StoreError> {
        self.0.sessions().touch_if_active(token_hash, now, idle_ttl)
    }
    fn revoke_by_token_hash(
        &self,
        token_hash: &[u8],
        at: OffsetDateTime,
    ) -> Result<(), StoreError> {
        self.0.sessions().revoke_by_token_hash(token_hash, at)
    }
    fn revoke_all_for_user(&self, _: &str, _: OffsetDateTime) -> Result<(), StoreError> {
        Err(StoreError::new("injected revoke failure"))
    }
    fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError> {
        self.0.sessions().prune(now)
    }
}

#[test]
fn change_password_rolls_both_writes_back_when_revoke_fails_the_old_hash_the_old_sessions_survive_b2b_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let db = &fixture.db;
    let real_sessions = session_service_over(db);
    // Seed an enabled user with a known password and two live sessions via the real path.
    let bootstrap = setup_over(db, &real_sessions);
    let token = bootstrap.mint_bootstrap_token()?;
    let user_id =
        created(bootstrap.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);
    let s1 = real_sessions.create(&user_id)?;
    let s2 = real_sessions.create(&user_id)?;

    // The change runs over a SetupService whose revoke fails: the SECOND write inside the transaction, after
    // set_password_hash has run. The transaction must roll the hash update back too.
    let failing = SetupService::new(SetupServicePorts {
        transactions: Arc::new(FailingRevoke(Arc::clone(db))),
        ..ports(db, &real_sessions)
    });
    let failure = failing.change_password(&user_id, &units("old-pw"), &units("new-pw"));
    assert_eq!(
        failure.err().map(|failure| failure.to_string()),
        Some("injected revoke failure".to_owned())
    );

    // Rolled back: the OLD password still verifies (hash unchanged) AND both sessions still authenticate.
    assert_eq!(
        setup_over(db, &real_sessions).change_password(&user_id, &units("new-pw"), &units("x"))?,
        ChangeOutcome::WrongCurrentPassword
    );
    assert!(real_sessions.authenticate(&s1.plaintext)?.is_some());
    assert!(real_sessions.authenticate(&s2.plaintext)?.is_some());
    assert_eq!(fixture.decisions(), [true, false]);
    Ok(())
}

// Disabling a user during password verification must prevent a new session.

/// Wraps the real Argon2 hasher; the first `verify` call parks on `entered` and `release` (the open verify window).
/// Later calls pass straight through, as Kotlin's spent latches let them.
struct BlockingVerifyHasher {
    delegate: Argon2PasswordHasher,
    entered: Barrier,
    release: Barrier,
    parked: AtomicBool,
}

impl BlockingVerifyHasher {
    fn over(delegate: Argon2PasswordHasher) -> Arc<Self> {
        Arc::new(Self {
            delegate,
            entered: Barrier::new(2),
            release: Barrier::new(2),
            parked: AtomicBool::new(false),
        })
    }
}

impl PasswordHasher for BlockingVerifyHasher {
    fn hash(&self, plain: &[u16]) -> Result<String, CredentialError> {
        self.delegate.hash(plain)
    }
    fn verify(&self, plain: &[u16], encoded: &str) -> Result<bool, CredentialError> {
        if !self.parked.swap(true, Ordering::SeqCst) {
            self.entered.wait(); // signal the login is inside the verify window
            self.release.wait(); // park here until the adversary has committed
        }
        self.delegate.verify(plain, encoded)
    }
}

/// A login over the database whose verify parks in `blocking`, as the Kotlin test wires it.
fn parked_login(
    db: &Arc<AppDb>,
    blocking: &Arc<BlockingVerifyHasher>,
    sessions: &Arc<SessionService>,
) -> LoginService {
    LoginService::new(
        Arc::new(SqlDelightUserRepository::new(Arc::clone(db))),
        Arc::clone(blocking) as Arc<dyn PasswordHasher>,
        Arc::clone(sessions),
        Arc::clone(db) as Arc<dyn TransactionRunner>,
        dummy_password_hash(&argon2()).expect("the test hasher hashes the dummy passphrase"),
    )
}

#[test]
fn a_disable_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let db = &fixture.db;
    let transactions: &dyn TransactionRunner = &**db;
    let session_service = session_service_over(db);

    // Seed an ENABLED user with a known password via the real bootstrap path.
    let (setup, _) = setup_service_fixture(db);
    let token = setup.mint_bootstrap_token()?;
    let user_id = created(setup.consume_bootstrap(&token.plaintext, "alice", &units("pw"))?);

    let blocking = BlockingVerifyHasher::over(argon2());
    let login = parked_login(db, &blocking, &session_service);

    let outcome = thread::scope(|scope| -> Result<LoginOutcome, StoreError> {
        let login_thread = scope.spawn(|| login.login("alice", &units("pw")));
        blocking.entered.wait(); // the login is now parked inside verify, user still enabled
        // Commit the disable and revoke entirely INSIDE the verify window (the adversary
        // GuardedAdminFacade.disableUser shape: set_disabled and revoke_all_for_user, atomic).
        // The JVM server's bare users.setDisabled joins its thread-local transaction connection.
        // A bare call here is refused on the transaction's thread, so both writes go through the scope.
        let adversary = transactions.in_transaction(|uow| {
            uow.users()
                .set_disabled(&user_id, true, SystemClock.now())?;
            session_service.revoke_all_for_user_in(uow.sessions(), &user_id)
        });
        blocking.release.wait(); // let the login proceed into its transaction; the re-read now sees disabled
        adversary?;
        login_thread.join().expect("the login thread finishes")
    })?;

    // The fixed code aborts (Disabled) and mints nothing; pre-fix code (no in-transaction re-read) would return
    // Success here, so this outcome assertion is what makes the test non-vacuous (no session is created).
    assert!(matches!(outcome, LoginOutcome::Disabled));
    Ok(())
}

#[test]
fn a_password_change_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let db = &fixture.db;
    let users = SqlDelightUserRepository::new(Arc::clone(db));
    let session_service = session_service_over(db);

    let (setup, _) = setup_service_fixture(db);
    let token = setup.mint_bootstrap_token()?;
    let user_id = created(setup.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);

    // Park ONLY the login's verify: the concurrent change below runs over a SEPARATE SetupService with its own
    // (non-parking) hasher, so its current-proof verify never reaches this decorator.
    let blocking = BlockingVerifyHasher::over(argon2());
    let login = parked_login(db, &blocking, &session_service);

    let outcome = thread::scope(|scope| -> Result<LoginOutcome, StoreError> {
        let login_thread = scope.spawn(|| login.login("alice", &units("old-pw")));
        blocking.entered.wait(); // the login is parked inside verify; the user stays ENABLED, only the hash drifts
        // Commit a password change (new hash and revoke-all) entirely INSIDE the login's verify window, over a
        // SetupService with its OWN non-parking hasher so its current-proof verify does not block.
        let adversary = setup_service_fixture(db).0.change_password(
            &user_id,
            &units("old-pw"),
            &units("new-pw"),
        );
        blocking.release.wait(); // let the login proceed into its transaction; the re-read now sees the drifted hash
        adversary?;
        login_thread.join().expect("the login thread finishes")
    })?;

    // The disabled flag is untouched (the user stays ENABLED): only the hash-drift guard can abort here, so a
    // disabled-only guard would mint a Success. The fixed code returns InvalidCredentials and mints nothing.
    assert!(matches!(outcome, LoginOutcome::InvalidCredentials));
    assert!(!users.find_by_id(&user_id)?.expect("alice exists").disabled); // non-vacuous: only the hash drifted
    Ok(())
}
