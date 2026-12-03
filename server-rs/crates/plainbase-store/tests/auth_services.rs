//! Auth services over a temporary app database file, real SQL repositories and real security adapters.

#[path = "support/log_capture.rs"]
mod log_capture;

use std::fs;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use plainbase_domain::compat::{Clock, SystemClock};
use plainbase_domain::principal::{CredentialError, Human, PasswordHasher};
use plainbase_domain::repository::{
    Role, RoleRepository, SessionRepository, SessionRow, SetupTokenRepository, StoreError,
    TransactionBody, TransactionRunner, UnitOfWork, UserInsertError, UserMeta, UserRepository,
    UserRow,
};
use plainbase_domain::service::{
    BootstrapOutcome, ChangeOutcome, ResetOutcome, SessionService, SetupService, SetupServicePorts,
    UuidV7IdProvider,
};
use plainbase_security::{Argon2PasswordHasher, SessionTokenMinter, SetupTokenMinter, TokenHasher};
use plainbase_store::sqldelight::{
    AppDb, SQL_SOURCES, SqlDelightRoleRepository, SqlDelightSessionRepository,
    SqlDelightSetupTokenRepository, SqlDelightUserRepository,
};
use rusqlite::Connection;
use time::OffsetDateTime;
use zeroize::Zeroizing;

const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

struct AppFixture {
    db: Arc<AppDb>,
    // Connections must close before the directory is removed.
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
            "plainbase-store-auth-services-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).map_err(|e| StoreError::caused_by(e.to_string(), e))?;
        let dir = TempDir(dir);
        let path = dir.0.join("plainbase.db");
        let db = Arc::new(AppDb::new(
            move || {
                let connection = Connection::open(&path)?;
                // The JVM driver leaves foreign keys disabled, including for session-only fixtures.
                connection.pragma_update(None, "foreign_keys", false)?;
                Ok(connection)
            },
            Duration::from_millis(3000),
        ));
        // CREATE TABLE is not idempotent. Initialize once before worker threads open pooled connections.
        db.autocommit::<_, StoreError>(|connection| {
            for (name, label) in [
                ("Users", "insert"),
                ("SubjectRole", "selectByIdentity"),
                ("SetupTokens", "insert"),
                ("Sessions", "insert"),
            ] {
                let source = SQL_SOURCES.iter().find(|(n, _)| *n == name).unwrap().1;
                let ddl = source.split(&format!("\n{label}:")).next().unwrap();
                connection
                    .execute_batch(ddl)
                    .map_err(|e| StoreError::caused_by(e.to_string(), e))?;
            }
            Ok(())
        })?;
        Ok(Self { db, _dir: dir })
    }
}

fn argon2() -> Argon2PasswordHasher {
    Argon2PasswordHasher::with_params(256, 1, 1, 16, 32).expect("valid test Argon2 parameters")
}

fn units(text: &str) -> Zeroizing<Vec<u16>> {
    // Password ports take UTF-16 units, just as JVM character arrays do; clear owned buffers on drop.
    Zeroizing::new(text.encode_utf16().collect())
}

fn created(outcome: BootstrapOutcome) -> String {
    match outcome {
        BootstrapOutcome::Created { user_id } => user_id,
        other => panic!("expected Created, got {other:?}"),
    }
}

fn session_service(
    repo: Arc<dyn SessionRepository + Send + Sync>,
    clock: Arc<dyn Clock>,
) -> SessionService {
    SessionService::with_ttls(
        Arc::new(SessionTokenMinter::default()),
        Arc::new(TokenHasher),
        repo,
        clock,
        7 * DAY,
        30 * DAY,
    )
}

fn sessions_over(db: &Arc<AppDb>) -> Arc<SessionService> {
    Arc::new(session_service(
        Arc::new(SqlDelightSessionRepository::new(Arc::clone(db))),
        Arc::new(SystemClock),
    ))
}

// The production wiring, minus HTTP.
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

fn setup_over(db: &Arc<AppDb>, sessions: &Arc<SessionService>) -> SetupService {
    SetupService::new(ports(db, sessions))
}

#[test]
fn bootstrap_creates_a_user_a_builtin_admin_grant_and_marks_the_token_used_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let setup = setup_over(&fixture.db, &sessions_over(&fixture.db));
    let users = SqlDelightUserRepository::new(Arc::clone(&fixture.db));
    let roles = SqlDelightRoleRepository::new(Arc::clone(&fixture.db));
    let token = setup.mint_bootstrap_token()?;
    let user_id =
        created(setup.consume_bootstrap(&token.plaintext, "alice", &units("secret-pw"))?);
    assert_eq!(users.find_by_username("alice")?.unwrap().id, user_id);
    assert_eq!(roles.role_of("builtin", &user_id)?, Some(Role::Admin));
    assert_eq!(users.count_enabled_admins()?, 1);
    Ok(())
}

#[test]
fn mint_consume_and_login_never_log_the_setup_token_or_the_session_cookie_plaintext_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let sessions = sessions_over(&fixture.db);
    let setup = setup_over(&fixture.db, &sessions);
    let capture = log_capture::Capture::default();
    let (setup_plaintext, cookie_plaintext) = capture.capture(|| -> Result<_, StoreError> {
        let token = setup.mint_bootstrap_token()?;
        let user_id = created(setup.consume_bootstrap(&token.plaintext, "alice", &units("pw"))?);
        let session = sessions.create(&user_id)?;
        // A successful read, the path that touches the stored hash.
        assert!(sessions.authenticate(&session.plaintext)?.is_some());
        Ok((token.plaintext, session.plaintext))
    })?;
    let leaks: Vec<_> = capture
        .lines()
        .into_iter()
        .filter(|line| line.contains(&setup_plaintext) || line.contains(&cookie_plaintext))
        .collect();
    assert!(leaks.is_empty(), "{leaks:?}");
    Ok(())
}

#[test]
fn a_second_consume_of_the_same_token_fails_single_use_on_sqlite() -> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let setup = setup_over(&fixture.db, &sessions_over(&fixture.db));
    let token = setup.mint_bootstrap_token()?;
    created(setup.consume_bootstrap(&token.plaintext, "alice", &units("pw"))?);
    assert_eq!(
        setup.consume_bootstrap(&token.plaintext, "bob", &units("pw"))?,
        BootstrapOutcome::TokenInvalid
    );
    Ok(())
}

#[test]
fn consume_bootstrap_rejects_a_reset_token_no_cross_purpose_privilege_escalation_to_a_new_admin_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let setup = setup_over(&fixture.db, &sessions_over(&fixture.db));
    let users = SqlDelightUserRepository::new(Arc::clone(&fixture.db));
    // Provision a real admin before issuing a reset token for that user.
    let bootstrap = setup.mint_bootstrap_token()?;
    let admin = created(setup.consume_bootstrap(&bootstrap.plaintext, "alice", &units("pw"))?);
    let reset = setup.mint_reset_token(&admin)?.unwrap();
    // A reset must not authorize creation of another admin.
    assert_eq!(
        setup.consume_bootstrap(&reset.plaintext, "attacker", &units("pw"))?,
        BootstrapOutcome::TokenInvalid
    );
    assert!(users.find_by_username("attacker")?.is_none());
    assert_eq!(users.count_enabled_admins()?, 1);
    Ok(())
}

#[test]
fn consume_reset_rejects_a_bootstrap_token_purpose_bound_symmetry_cant_regress_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let setup = setup_over(&fixture.db, &sessions_over(&fixture.db));
    let bootstrap = setup.mint_bootstrap_token()?;
    assert_eq!(
        setup.consume_reset(&bootstrap.plaintext, &units("pw"))?,
        ResetOutcome::TokenInvalid
    );
    Ok(())
}

// Counts Argon2 hash calls so the cheap token check is observably ordered before the expensive hash.
struct CountingPasswordHasher {
    delegate: Argon2PasswordHasher,
    hashes: AtomicUsize,
}

impl PasswordHasher for CountingPasswordHasher {
    fn hash(&self, plain: &[u16]) -> Result<String, CredentialError> {
        self.hashes.fetch_add(1, Ordering::SeqCst);
        self.delegate.hash(plain)
    }

    fn verify(&self, plain: &[u16], encoded: &str) -> Result<bool, CredentialError> {
        self.delegate.verify(plain, encoded)
    }
}

#[test]
fn expired_bootstrap_token_is_rejected_before_hashing_without_writes_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let counter = Arc::new(CountingPasswordHasher {
        delegate: argon2(),
        hashes: AtomicUsize::new(0),
    });
    let setup = SetupService::new(SetupServicePorts {
        password_hasher: Arc::clone(&counter) as Arc<dyn PasswordHasher>,
        ..ports(&fixture.db, &sessions_over(&fixture.db))
    });
    let token = setup.mint_bootstrap_token()?;
    fixture.db.autocommit::<_, StoreError>(|connection| {
        let updated = connection
            .execute(
                "UPDATE setup_tokens SET expires_at = 0 WHERE token_hash = ?1",
                [token.token_hash.as_slice()],
            )
            .map_err(|err| StoreError::caused_by(err.to_string(), err))?;
        assert_eq!(updated, 1);
        Ok(())
    })?;
    let tokens = SqlDelightSetupTokenRepository::new(Arc::clone(&fixture.db));
    let stored = tokens.find_by_token_hash(&token.token_hash)?.unwrap();

    assert_eq!(
        setup.consume_bootstrap(&token.plaintext, "expired", &units("pw"))?,
        BootstrapOutcome::TokenInvalid
    );
    assert_eq!(
        counter.hashes.load(Ordering::SeqCst),
        0,
        "expired token was hashed"
    );
    let after = tokens.find_by_token_hash(&token.token_hash)?.unwrap();
    assert_eq!(after.used_at, None);
    assert_eq!(after.expires_at, stored.expires_at);
    fixture.db.autocommit::<_, StoreError>(|connection| {
        for table in ["users", "subject_role", "sessions"] {
            let count: i64 = connection
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .map_err(|err| StoreError::caused_by(err.to_string(), err))?;
            assert_eq!(count, 0, "unexpected write to {table}");
        }
        Ok(())
    })
}

#[test]
fn the_argon2_hash_is_not_run_for_a_bogus_cross_purpose_token_but_is_for_a_valid_one_fix_e_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let counter = Arc::new(CountingPasswordHasher {
        delegate: argon2(),
        hashes: AtomicUsize::new(0),
    });
    let setup = SetupService::new(SetupServicePorts {
        password_hasher: Arc::clone(&counter) as Arc<dyn PasswordHasher>,
        ..ports(&fixture.db, &sessions_over(&fixture.db))
    });
    // Public bogus-token requests must not amplify into expensive password hashes.
    assert_eq!(
        setup.consume_bootstrap("pb_bogus_token", "alice", &units("pw"))?,
        BootstrapOutcome::TokenInvalid
    );
    assert_eq!(counter.hashes.load(Ordering::SeqCst), 0);
    let bootstrap = setup.mint_bootstrap_token()?;
    let admin = created(setup.consume_bootstrap(&bootstrap.plaintext, "alice", &units("pw"))?);
    let hashes_after_real_bootstrap = counter.hashes.load(Ordering::SeqCst);
    assert_eq!(hashes_after_real_bootstrap, 1);
    let reset = setup.mint_reset_token(&admin)?.unwrap();
    // Cross-purpose tokens must also reject before hashing, while valid tokens hash exactly once.
    assert_eq!(
        setup.consume_bootstrap(&reset.plaintext, "attacker", &units("pw"))?,
        BootstrapOutcome::TokenInvalid
    );
    assert_eq!(
        counter.hashes.load(Ordering::SeqCst),
        hashes_after_real_bootstrap
    );
    Ok(())
}

#[test]
fn a_concurrent_double_consume_of_one_token_admits_exactly_one_atomic_mark_used_txn_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let setup = setup_over(&fixture.db, &sessions_over(&fixture.db));
    let token = setup.mint_bootstrap_token()?;
    // Single-use consumption and admin creation must be one atomic transaction across connections.
    let outcomes = thread::scope(|scope| {
        let t1 = scope.spawn(|| setup.consume_bootstrap(&token.plaintext, "alice", &units("pw")));
        let t2 = scope.spawn(|| setup.consume_bootstrap(&token.plaintext, "bob", &units("pw")));
        (t1.join().unwrap(), t2.join().unwrap())
    });
    let created_count = usize::from(matches!(outcomes.0?, BootstrapOutcome::Created { .. }))
        + usize::from(matches!(outcomes.1?, BootstrapOutcome::Created { .. }));
    assert_eq!(created_count, 1);
    assert_eq!(
        SqlDelightUserRepository::new(Arc::clone(&fixture.db)).count_enabled_admins()?,
        1
    );
    Ok(())
}

#[test]
fn change_password_revokes_all_of_the_users_sessions_a_wrong_current_password_leaves_them_intact_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let sessions = sessions_over(&fixture.db);
    let setup = setup_over(&fixture.db, &sessions);
    let token = setup.mint_bootstrap_token()?;
    let user_id = created(setup.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);
    let s1 = sessions.create(&user_id)?;
    let s2 = sessions.create(&user_id)?;
    assert!(sessions.authenticate(&s1.plaintext)?.is_some());
    assert!(sessions.authenticate(&s2.plaintext)?.is_some());
    // Incorrect proof must leave both the stored password and sessions untouched.
    assert_eq!(
        setup.change_password(&user_id, &units("wrong"), &units("new-pw"))?,
        ChangeOutcome::WrongCurrentPassword
    );
    assert!(sessions.authenticate(&s1.plaintext)?.is_some());
    assert_eq!(
        setup.change_password(&user_id, &units("old-pw"), &units("new-pw"))?,
        ChangeOutcome::Changed
    );
    assert!(sessions.authenticate(&s1.plaintext)?.is_none());
    assert!(sessions.authenticate(&s2.plaintext)?.is_none());
    Ok(())
}

#[test]
fn consume_reset_revokes_all_of_the_users_sessions_on_sqlite() -> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let sessions = sessions_over(&fixture.db);
    let setup = setup_over(&fixture.db, &sessions);
    let token = setup.mint_bootstrap_token()?;
    let user_id = created(setup.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);
    // Reset issuance already revokes sessions. A newly created one must also be revoked on consumption.
    let reset = setup.mint_reset_token(&user_id)?.unwrap();
    let live = sessions.create(&user_id)?;
    assert!(sessions.authenticate(&live.plaintext)?.is_some());
    assert!(matches!(
        setup.consume_reset(&reset.plaintext, &units("reset-pw"))?,
        ResetOutcome::Reset { .. }
    ));
    assert!(sessions.authenticate(&live.plaintext)?.is_none());
    Ok(())
}

type AfterRead = Arc<dyn Fn(Option<UserRow>) -> Result<Option<UserRow>, StoreError> + Send + Sync>;

struct ReadingUsers<R> {
    delegate: R,
    after_read: AfterRead,
}

impl<R: Deref<Target: UserRepository>> UserRepository for ReadingUsers<R> {
    fn insert(&self, row: UserRow) -> Result<(), UserInsertError> {
        self.delegate.insert(row)
    }
    fn find_by_username(&self, username: &str) -> Result<Option<UserRow>, StoreError> {
        self.delegate.find_by_username(username)
    }
    fn find_by_id(&self, id: &str) -> Result<Option<UserRow>, StoreError> {
        (self.after_read)(self.delegate.find_by_id(id)?)
    }
    fn display_name_by_id(&self, id: &str) -> Result<Option<String>, StoreError> {
        self.delegate.display_name_by_id(id)
    }
    fn set_password_hash(
        &self,
        id: &str,
        hash: &str,
        at: OffsetDateTime,
    ) -> Result<(), StoreError> {
        self.delegate.set_password_hash(id, hash, at)
    }
    fn set_disabled(&self, id: &str, disabled: bool, at: OffsetDateTime) -> Result<(), StoreError> {
        self.delegate.set_disabled(id, disabled, at)
    }
    fn all(&self) -> Result<Vec<UserMeta>, StoreError> {
        self.delegate.all()
    }
    fn count_enabled_admins(&self) -> Result<i64, StoreError> {
        self.delegate.count_enabled_admins()
    }
}

struct ReadingTransaction {
    db: Arc<AppDb>,
    after_read: AfterRead,
}

impl TransactionRunner for ReadingTransaction {
    fn run(&self, body: TransactionBody<'_>) -> Result<(), StoreError> {
        self.db.run(Box::new(|inner| {
            body(&ReadingScope {
                inner,
                users: ReadingUsers {
                    delegate: inner.users(),
                    after_read: Arc::clone(&self.after_read),
                },
            })
        }))
    }
}

struct ReadingScope<'a> {
    inner: &'a dyn UnitOfWork,
    users: ReadingUsers<&'a dyn UserRepository>,
}

impl UnitOfWork for ReadingScope<'_> {
    fn users(&self) -> &dyn UserRepository {
        &self.users
    }
    fn roles(&self) -> &dyn RoleRepository {
        self.inner.roles()
    }
    fn setup_tokens(&self) -> &dyn SetupTokenRepository {
        self.inner.setup_tokens()
    }
    fn sessions(&self) -> &dyn SessionRepository {
        self.inner.sessions()
    }
}

#[test]
fn a_user_deleted_between_the_verify_and_the_txn_body_user_not_found_no_rows_mutated_b2b_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let sessions = sessions_over(&fixture.db);
    let setup = setup_over(&fixture.db, &sessions);
    let token = setup.mint_bootstrap_token()?;
    let user_id = created(setup.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);
    let live = sessions.create(&user_id)?;
    // Model disappearance on the second lookup without deleting the stored row: no writes may occur.
    // Held repositories do not join Rust transactions, so the same counter must decorate the scope's read too.
    let calls = Arc::new(AtomicUsize::new(0));
    let vanishing: AfterRead = {
        let calls = Arc::clone(&calls);
        Arc::new(move |row| Ok(row.filter(|_| calls.fetch_add(1, Ordering::SeqCst) == 0)))
    };
    let service = SetupService::new(SetupServicePorts {
        users: Arc::new(ReadingUsers {
            delegate: Arc::new(SqlDelightUserRepository::new(Arc::clone(&fixture.db))),
            after_read: Arc::clone(&vanishing),
        }),
        transactions: Arc::new(ReadingTransaction {
            db: Arc::clone(&fixture.db),
            after_read: vanishing,
        }),
        ..ports(&fixture.db, &sessions)
    });
    assert_eq!(
        service.change_password(&user_id, &units("old-pw"), &units("new-pw"))?,
        ChangeOutcome::UserNotFound
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    // No rows mutated: the session is still live (revoke never ran) and the old password still verifies.
    assert!(sessions.authenticate(&live.plaintext)?.is_some());
    assert_eq!(
        setup.change_password(&user_id, &units("new-pw"), &units("x"))?,
        ChangeOutcome::WrongCurrentPassword
    );
    Ok(())
}

#[test]
fn a_concurrent_password_change_committed_before_the_txn_body_wrong_current_password_the_newer_hash_survives_b2b_drift_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let sessions = sessions_over(&fixture.db);
    let setup = Arc::new(setup_over(&fixture.db, &sessions));
    let token = setup.mint_bootstrap_token()?;
    let user_id = created(setup.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);
    sessions.create(&user_id)?;
    // Return the original row, but commit the winning reset before the service verifies that stale proof.
    let racing: AfterRead = {
        let setup = Arc::clone(&setup);
        let user_id = user_id.clone();
        let calls = AtomicUsize::new(0);
        Arc::new(move |row| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                let reset = setup.mint_reset_token(&user_id)?.unwrap();
                assert!(matches!(
                    setup.consume_reset(&reset.plaintext, &units("winner-pw"))?,
                    ResetOutcome::Reset { .. }
                ));
            }
            Ok(row)
        })
    };
    let service = SetupService::new(SetupServicePorts {
        users: Arc::new(ReadingUsers {
            delegate: Arc::new(SqlDelightUserRepository::new(Arc::clone(&fixture.db))),
            after_read: racing,
        }),
        ..ports(&fixture.db, &sessions)
    });
    // The hash drift makes the old proof lose, preserving the winner's password.
    assert_eq!(
        service.change_password(&user_id, &units("old-pw"), &units("loser-pw"))?,
        ChangeOutcome::WrongCurrentPassword
    );
    // The newer winner-pw hash survives: the stale change did not clobber it.
    assert_eq!(
        setup.change_password(&user_id, &units("winner-pw"), &units("x"))?,
        ChangeOutcome::Changed
    );
    // The stale loser-pw never took effect.
    assert_eq!(
        setup.change_password(&user_id, &units("loser-pw"), &units("y"))?,
        ChangeOutcome::WrongCurrentPassword
    );
    Ok(())
}

// A clock the test moves forward, for deterministic expiry assertions.
struct SessionMutableClock(Mutex<OffsetDateTime>);

impl Clock for SessionMutableClock {
    fn now(&self) -> OffsetDateTime {
        *self.0.lock().unwrap()
    }
}

fn t0() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap()
}

fn timed_service(db: &Arc<AppDb>) -> (SessionService, Arc<SessionMutableClock>) {
    let clock = Arc::new(SessionMutableClock(Mutex::new(t0())));
    let service = session_service(
        Arc::new(SqlDelightSessionRepository::new(Arc::clone(db))),
        Arc::clone(&clock) as Arc<dyn Clock>,
    );
    (service, clock)
}

#[test]
fn mint_then_authenticate_resolves_to_human_builtin_user_id_on_sqlite() -> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let (service, clock) = timed_service(&fixture.db);
    let minted = service.create("u1")?;
    *clock.0.lock().unwrap() = t0() + HOUR;
    let auth = service.authenticate(&minted.plaintext)?.unwrap();
    assert_eq!(
        auth.principal,
        Human {
            issuer: "builtin".to_owned(),
            external_id: "u1".to_owned()
        }
    );
    assert_eq!(auth.csrf_token, minted.csrf_token);
    Ok(())
}

#[test]
fn a_revoked_session_authenticates_to_null_on_sqlite() -> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let (service, _) = timed_service(&fixture.db);
    let minted = service.create("u1")?;
    service.revoke(&minted.plaintext)?;
    assert!(service.authenticate(&minted.plaintext)?.is_none());
    Ok(())
}

#[test]
fn an_idle_expired_session_authenticates_to_null_on_sqlite() -> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let (service, clock) = timed_service(&fixture.db);
    let minted = service.create("u1")?;
    // Past the 7-day idle window.
    *clock.0.lock().unwrap() = t0() + 8 * DAY;
    assert!(service.authenticate(&minted.plaintext)?.is_none());
    Ok(())
}

#[test]
fn an_absolute_expired_session_authenticates_to_null_even_when_kept_active_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let (service, clock) = timed_service(&fixture.db);
    let minted = service.create("u1")?;
    // Daily activity slides idle expiry, but must never extend the absolute lifetime.
    let mut now = t0();
    for _ in 0..40 {
        now += DAY;
        *clock.0.lock().unwrap() = now;
        service.authenticate(&minted.plaintext)?;
    }
    *clock.0.lock().unwrap() = t0() + 31 * DAY;
    assert!(service.authenticate(&minted.plaintext)?.is_none());
    Ok(())
}

#[test]
fn the_db_stores_the_sha_256_hash_never_the_plaintext_cookie_on_sqlite() -> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let (service, _) = timed_service(&fixture.db);
    let repo = SqlDelightSessionRepository::new(Arc::clone(&fixture.db));
    let minted = service.create("u1")?;
    // The row keyed by the SHA-256 hash exists; the plaintext bytes are not a key.
    assert!(repo.find_by_token_hash(&minted.token_hash)?.is_some());
    assert!(
        repo.find_by_token_hash(minted.plaintext.as_bytes())?
            .is_none()
    );
    Ok(())
}

// A repository whose touch_if_active always reports no longer active: the lost-race linearization point.
struct RaceLosingRepo(SqlDelightSessionRepository);

impl SessionRepository for RaceLosingRepo {
    fn insert(&self, row: SessionRow) -> Result<(), StoreError> {
        self.0.insert(row)
    }
    fn find_by_token_hash(&self, token_hash: &[u8]) -> Result<Option<SessionRow>, StoreError> {
        self.0.find_by_token_hash(token_hash)
    }
    fn touch_if_active(
        &self,
        _: &[u8],
        _: OffsetDateTime,
        _: Duration,
    ) -> Result<bool, StoreError> {
        Ok(false)
    }
    fn revoke_by_token_hash(
        &self,
        token_hash: &[u8],
        at: OffsetDateTime,
    ) -> Result<(), StoreError> {
        self.0.revoke_by_token_hash(token_hash, at)
    }
    fn revoke_all_for_user(&self, user_id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
        self.0.revoke_all_for_user(user_id, at)
    }
    fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError> {
        self.0.prune(now)
    }
}

#[test]
fn authenticate_routes_success_through_the_conditional_update_a_lost_race_yields_null_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let real_repo = SqlDelightSessionRepository::new(Arc::clone(&fixture.db));
    let service = session_service(
        Arc::new(RaceLosingRepo(SqlDelightSessionRepository::new(
            Arc::clone(&fixture.db),
        ))),
        Arc::new(SystemClock),
    );
    let minted = service.create("u1")?;
    // A stale read sees an active row; only the failed conditional update may decide validity.
    assert!(
        real_repo
            .find_by_token_hash(&minted.token_hash)?
            .unwrap()
            .revoked_at
            .is_none()
    );
    assert!(service.authenticate(&minted.plaintext)?.is_none());
    Ok(())
}

// The conditional touch linearizes a revoke and an authenticate: a revoke committed first leaves it updating no row.
#[test]
fn a_real_revoke_authenticate_race_never_grants_after_the_revoke_commits_on_sqlite()
-> Result<(), StoreError> {
    let fixture = AppFixture::new()?;
    let service = sessions_over(&fixture.db);
    let minted = service.create("u1")?;
    let revoked = AtomicBool::new(false);
    let granted_after_revoke = AtomicBool::new(false);
    let results = thread::scope(|scope| {
        let revoker = scope.spawn(|| -> Result<(), StoreError> {
            service.revoke(&minted.plaintext)?;
            revoked.store(true, Ordering::SeqCst);
            Ok(())
        });
        let auther = scope.spawn(|| -> Result<(), StoreError> {
            for _ in 0..200 {
                // Read before authenticating: a flag observed afterward could misattribute a valid earlier grant.
                // Observing true here means the revoke committed before this conditional update began.
                let already_revoked = revoked.load(Ordering::SeqCst);
                let ok = service.authenticate(&minted.plaintext)?.is_some();
                if already_revoked && ok {
                    granted_after_revoke.store(true, Ordering::SeqCst);
                }
            }
            Ok(())
        });
        (revoker.join().unwrap(), auther.join().unwrap())
    });
    results.0?;
    results.1?;
    // This request is definitely after the revoke committed, regardless of the thread schedule.
    assert!(service.authenticate(&minted.plaintext)?.is_none());
    assert!(!granted_after_revoke.load(Ordering::SeqCst));
    Ok(())
}
