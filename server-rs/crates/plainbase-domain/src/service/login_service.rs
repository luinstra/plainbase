//! Credential verification and session creation.

use std::sync::Arc;

use crate::principal::{MintedSession, PasswordHasher};
use crate::repository::{StoreError, TransactionRunner, UserRepository};
use crate::service::SessionService;

/// Verifies a username and password against `users.password_hash` and, on success, creates a FRESH session.
/// Anti-enumeration: an unknown OR disabled user still runs ONE argon2 `verify` against a fixed `dummy_hash` (the
/// constant-time-parity discipline the agent-token path uses, transposed to argon2), so "this username exists" is not
/// observable in the response timing. The route maps both [`LoginOutcome::Disabled`] and
/// [`LoginOutcome::InvalidCredentials`] to the SAME 401, so the disabled state is not an oracle either.
///
/// Pure domain (the rate limit and the throttle delay live at the route: they need the socket peer and an async
/// runtime). The caller owns and zeroes the password buffer after [`login`](Self::login) returns.
///
/// Disable-during-login TOCTOU: the argon2 `verify` window (~100ms) is long enough for an admin to disable and revoke
/// the user; without an atomic re-check the post-verify session create would mint a fresh session the revoke-all
/// already passed over. The session is therefore minted INSIDE one transaction that first RE-READS the user: a
/// concurrent disable either commits before the re-read (login aborts, no session) or after the insert (its revoke-all
/// covers the just-inserted session). The same re-read also guards password-hash drift: a change or reset committing in
/// the verify window already revoked all sessions, so a hash mismatch aborts the login too. The verify stays OUTSIDE
/// the transaction because argon2-class work must not hold BEGIN IMMEDIATE's write lock or consume the busy budget
/// needed by every other app-DB writer.
pub struct LoginService {
    users: Arc<dyn UserRepository + Send + Sync>,
    password_hasher: Arc<dyn PasswordHasher>,
    sessions: Arc<SessionService>,
    transactions: Arc<dyn TransactionRunner>,
    dummy_hash: String,
}

impl std::fmt::Debug for LoginService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginService").finish_non_exhaustive()
    }
}

impl LoginService {
    pub fn new(
        users: Arc<dyn UserRepository + Send + Sync>,
        password_hasher: Arc<dyn PasswordHasher>,
        sessions: Arc<SessionService>,
        transactions: Arc<dyn TransactionRunner>,
        dummy_hash: String,
    ) -> Self {
        Self {
            users,
            password_hasher,
            sessions,
            transactions,
            dummy_hash,
        }
    }

    /// Looks up `username`; if absent OR disabled, verifies `password` against the dummy hash (timing parity) and
    /// returns the failure; if present and enabled, verifies against the real hash (OUTSIDE the transaction) and on
    /// success mints a fresh session ([`SessionService::create_in`]) inside ONE transaction that re-reads the user
    /// first, so a disable racing the verify window cannot leave a surviving session. The `password` buffer is the
    /// caller's to zero.
    // Repository and hasher failures propagate to the HTTP layer's 500 internal_error response; a hasher
    // failure is never a rejected password. The route still zeroes the password buffer when login fails.
    pub fn login(&self, username: &str, password: &[u16]) -> Result<LoginOutcome, StoreError> {
        let user = match self.users.find_by_username(username)? {
            Some(user) if !user.disabled => user,
            other => {
                // Run the same argon2 work the real path does, then return the failure: no early-out, no timing leak.
                self.password_hasher
                    .verify(password, &self.dummy_hash)
                    .map_err(StoreError::credential)?;
                return Ok(match other {
                    None => LoginOutcome::InvalidCredentials,
                    Some(_) => LoginOutcome::Disabled,
                });
            }
        };
        if !self
            .password_hasher
            .verify(password, &user.password_hash)
            .map_err(StoreError::credential)?
        {
            return Ok(LoginOutcome::InvalidCredentials);
        }
        // Only uow repositories join this transaction; held repositories do not. The JVM server instead joins
        // repositories through the driver's thread-local connection.
        self.transactions.in_transaction(|uow| {
            // Re-read inside the transaction: a disable that commits before this read aborts the login (no session
            // minted); one that commits after the insert is covered by its revoke-all. A user vanished mid-login is
            // NOT distinguished from a bad credential (no existence leak): same 401 as InvalidCredentials.
            let Some(current) = uow.users().find_by_id(&user.id)? else {
                return Ok(LoginOutcome::InvalidCredentials);
            };
            if current.disabled {
                return Ok(LoginOutcome::Disabled);
            }
            // Hash-drift guard (same TOCTOU class as disable): a password change or reset that committed during the
            // argon2 verify window already revoked all sessions, so the just-verified hash is stale; minting now would
            // resurrect a session the revoke-all passed over. Both hashes are server-side stored values (no attacker
            // secret), so plain `!=` is correct: do NOT route this through the password hasher.
            if current.password_hash != user.password_hash {
                return Ok(LoginOutcome::InvalidCredentials);
            }
            Ok(LoginOutcome::Success(
                self.sessions.create_in(uow.sessions(), &user.id)?,
            ))
        })
    }
}

/// The outcome of [`LoginService::login`]. The route maps [`Disabled`](Self::Disabled) to the SAME 401 as
/// [`InvalidCredentials`](Self::InvalidCredentials). Debug output omits the minted session's secrets.
pub enum LoginOutcome {
    /// Credentials verified; the session is freshly minted (the cookie and CSRF token ride out once).
    Success(MintedSession),
    /// Unknown user or wrong password: indistinguishable to the client (one 401, after the dummy or real verify).
    InvalidCredentials,
    /// A known but disabled user: mapped to the SAME 401 as `InvalidCredentials` at the route (not an oracle).
    Disabled,
}

impl std::fmt::Debug for LoginOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Success(_) => f.debug_struct("Success").finish_non_exhaustive(),
            Self::InvalidCredentials => f.write_str("InvalidCredentials"),
            Self::Disabled => f.write_str("Disabled"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Barrier, Mutex};
    use std::thread;

    use time::OffsetDateTime;

    use super::*;
    use crate::compat::{Clock, SystemClock};
    use crate::principal::CredentialError;
    use crate::repository::{UserInsertError, UserRow};
    use crate::service::ServiceError;
    use crate::service::setup_service::tests::{
        FakeArgon2, FakeStore, FindById, Injecting, created, session_service_over,
        setup_service_fixture, units,
    };

    // Credential verification.

    const DUMMY: &str = "$argon2id$v=19$m=65536,t=3,p=1$ZHVtbXk$ZHVtbXloYXNo";
    const REAL: &str = "$argon2id$real";

    fn user_row(disabled: bool) -> UserRow {
        UserRow {
            id: "u1".to_owned(),
            username: "alice".to_owned(),
            password_hash: REAL.to_owned(),
            display_name: None,
            disabled,
            created_at: OffsetDateTime::UNIX_EPOCH,
            updated_at: OffsetDateTime::UNIX_EPOCH,
        }
    }

    /// The MockK hasher: `verify` is true only for the encoded hash it accepts, and every call is logged by its encoded
    /// argument, so a test can count the dummy verify. A MockK mock without a `hash` answer throws, so `hash` panics.
    struct ScriptedHasher {
        accepts: Option<&'static str>,
        verified: Mutex<Vec<String>>,
    }

    impl ScriptedHasher {
        fn accepting(accepts: Option<&'static str>) -> Arc<Self> {
            Arc::new(Self {
                accepts,
                verified: Mutex::default(),
            })
        }

        fn verified(&self) -> Vec<String> {
            self.verified.lock().unwrap().clone()
        }
    }

    impl PasswordHasher for ScriptedHasher {
        fn hash(&self, _plain: &[u16]) -> Result<String, CredentialError> {
            panic!("login never hashes a password")
        }
        fn verify(&self, _plain: &[u16], encoded: &str) -> Result<bool, CredentialError> {
            self.verified.lock().unwrap().push(encoded.to_owned());
            Ok(self.accepts == Some(encoded))
        }
    }

    /// A store holding `row`, the mocked `find_by_username` answer. The Kotlin tests mock the repository; here the
    /// held repository and the transaction's re-read both read the store unless a test injects the re-read.
    fn store_with(row: UserRow) -> Result<Arc<FakeStore>, UserInsertError> {
        let store = FakeStore::new();
        let users: &dyn UserRepository = &*store;
        users.insert(row)?;
        Ok(store)
    }

    /// A re-read that answers `row` for `u1`, as the MockK `findById("u1")` stub does.
    fn re_read(row: Option<UserRow>) -> FindById {
        Arc::new(move |_, id| {
            assert_eq!(id, "u1");
            Ok(row.clone())
        })
    }

    fn login_over(
        store: &Arc<FakeStore>,
        hasher: Arc<ScriptedHasher>,
        transactions: Arc<dyn TransactionRunner>,
    ) -> LoginService {
        LoginService::new(
            Arc::clone(store) as Arc<dyn UserRepository + Send + Sync>,
            hasher,
            Arc::new(session_service_over(store)),
            transactions,
            DUMMY.to_owned(),
        )
    }

    fn injecting(store: &Arc<FakeStore>, find_by_id: FindById) -> Arc<dyn TransactionRunner> {
        Arc::new(Injecting {
            store: Arc::clone(store),
            find_by_id: Some(find_by_id),
            fail_revoke_all: false,
        })
    }

    #[test]
    fn correct_credentials_success_with_a_minted_session_re_read_inside_the_txn_still_enabled()
    -> Result<(), UserInsertError> {
        // find_by_username and the in-transaction re-read both see the user still enabled.
        let store = store_with(user_row(false))?;
        let hasher = ScriptedHasher::accepting(Some(REAL));
        let service = login_over(
            &store,
            Arc::clone(&hasher),
            Arc::clone(&store) as Arc<dyn TransactionRunner>,
        );

        let outcome = service.login("alice", &units("pw"))?;
        assert!(matches!(outcome, LoginOutcome::Success(_)));
        assert_eq!(store.session_user_ids(), ["u1"]); // exactly one session created, for u1
        assert_eq!(hasher.verified(), [REAL]);
        Ok(())
    }

    #[test]
    fn disabled_between_the_verify_and_the_txn_re_read_disabled_no_session_b2a()
    -> Result<(), UserInsertError> {
        // The initial find_by_username sees the user enabled (the verify window opens); the in-transaction re-read sees
        // it disabled: login aborts WITHOUT minting. This is the unit-level shape of the disable-during-login race.
        let store = store_with(user_row(false))?;
        let hasher = ScriptedHasher::accepting(Some(REAL));
        let service = login_over(
            &store,
            hasher,
            injecting(&store, re_read(Some(user_row(true)))),
        );

        assert!(matches!(
            service.login("alice", &units("pw"))?,
            LoginOutcome::Disabled
        ));
        assert!(store.session_user_ids().is_empty()); // no session created
        assert_eq!(store.decisions(), [true]); // the early outcome commits
        Ok(())
    }

    #[test]
    fn user_vanished_between_the_verify_and_the_txn_re_read_invalid_credentials_no_session_no_existence_leak()
    -> Result<(), UserInsertError> {
        let store = store_with(user_row(false))?;
        let hasher = ScriptedHasher::accepting(Some(REAL));
        let service = login_over(&store, hasher, injecting(&store, re_read(None)));

        assert!(matches!(
            service.login("alice", &units("pw"))?,
            LoginOutcome::InvalidCredentials
        ));
        assert!(store.session_user_ids().is_empty()); // no session created
        assert_eq!(store.decisions(), [true]); // the early outcome commits
        Ok(())
    }

    #[test]
    fn wrong_password_invalid_credentials_no_session() -> Result<(), UserInsertError> {
        let store = store_with(user_row(false))?;
        let hasher = ScriptedHasher::accepting(None);
        let service = login_over(
            &store,
            Arc::clone(&hasher),
            Arc::clone(&store) as Arc<dyn TransactionRunner>,
        );

        assert!(matches!(
            service.login("alice", &units("bad"))?,
            LoginOutcome::InvalidCredentials
        ));
        assert!(store.session_user_ids().is_empty()); // no session created
        // The MockK repository has no find_by_id answer, so the Kotlin test also proves no re-read ran.
        assert_eq!(store.begins(), 0);
        assert_eq!(hasher.verified(), [REAL]);
        Ok(())
    }

    #[test]
    fn a_disabled_user_disabled_and_the_dummy_hash_is_still_verified_timing_parity()
    -> Result<(), UserInsertError> {
        let store = store_with(user_row(true))?;
        let hasher = ScriptedHasher::accepting(None);
        let service = login_over(
            &store,
            Arc::clone(&hasher),
            Arc::clone(&store) as Arc<dyn TransactionRunner>,
        );

        assert!(matches!(
            service.login("alice", &units("pw"))?,
            LoginOutcome::Disabled
        ));
        assert_eq!(hasher.verified(), [DUMMY]); // ran the same argon2 work as the real path, exactly once
        assert!(store.session_user_ids().is_empty()); // no session created
        assert_eq!(store.begins(), 0);
        Ok(())
    }

    #[test]
    fn an_unknown_user_invalid_credentials_and_the_dummy_hash_is_verified_exactly_once_anti_enumeration()
    -> Result<(), UserInsertError> {
        let store = FakeStore::new();
        let hasher = ScriptedHasher::accepting(None);
        let service = login_over(
            &store,
            Arc::clone(&hasher),
            Arc::clone(&store) as Arc<dyn TransactionRunner>,
        );

        assert!(matches!(
            service.login("ghost", &units("pw"))?,
            LoginOutcome::InvalidCredentials
        ));
        assert_eq!(hasher.verified(), [DUMMY]); // no early-out: the unknown path does the verify work
        assert_eq!(store.begins(), 0);
        Ok(())
    }

    /// A hasher whose `verify` cannot run, as when argon2 cannot allocate its work memory.
    struct FailingVerifyHasher;

    impl PasswordHasher for FailingVerifyHasher {
        fn hash(&self, _plain: &[u16]) -> Result<String, CredentialError> {
            panic!("login never hashes a password")
        }
        fn verify(&self, _plain: &[u16], _encoded: &str) -> Result<bool, CredentialError> {
            Err(CredentialError::PasswordHash("out of memory".to_owned()))
        }
    }

    #[test]
    fn a_verify_failure_is_an_internal_error_not_a_rejected_password() -> Result<(), UserInsertError>
    {
        // The known user reaches the real verify; the unknown one reaches the dummy verify.
        for (store, username) in [
            (store_with(user_row(false))?, "alice"),
            (FakeStore::new(), "ghost"),
        ] {
            let service = LoginService::new(
                Arc::clone(&store) as Arc<dyn UserRepository + Send + Sync>,
                Arc::new(FailingVerifyHasher),
                Arc::new(session_service_over(&store)),
                Arc::clone(&store) as Arc<dyn TransactionRunner>,
                DUMMY.to_owned(),
            );
            let failure = service
                .login(username, &units("pw"))
                .expect_err("a hasher failure is not a login outcome");
            let cause = std::error::Error::source(&failure)
                .and_then(|cause| cause.downcast_ref::<CredentialError>());
            assert_eq!(
                cause,
                Some(&CredentialError::PasswordHash("out of memory".to_owned())),
                "{username}"
            );
            assert!(matches!(
                ServiceError::from(failure),
                ServiceError::Internal(_)
            ));
            assert!(store.session_user_ids().is_empty());
            assert_eq!(store.begins(), 0);
        }
        Ok(())
    }

    // Concurrent login and account changes.

    /// Wraps the fake argon2 hasher; the first `verify` call parks on `entered` and `release` (the open verify window).
    struct BlockingVerifyHasher {
        delegate: FakeArgon2,
        entered: Barrier,
        release: Barrier,
        parked: AtomicBool,
    }

    impl BlockingVerifyHasher {
        fn over(delegate: FakeArgon2) -> Arc<Self> {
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
                self.release.wait(); // park here until the disable and revoke have committed
            }
            self.delegate.verify(plain, encoded)
        }
    }

    /// A login over the store whose verify parks in `blocking`, as the Kotlin test wires it.
    fn parked_login(
        store: &Arc<FakeStore>,
        blocking: &Arc<BlockingVerifyHasher>,
        sessions: &Arc<SessionService>,
    ) -> LoginService {
        // Kotlin `dummyPasswordHash(argon2)`.
        let dummy = FakeArgon2::over(store)
            .hash(&units("plainbase-anti-enumeration-dummy"))
            .unwrap();
        LoginService::new(
            Arc::clone(store) as Arc<dyn UserRepository + Send + Sync>,
            Arc::clone(blocking) as Arc<dyn PasswordHasher>,
            Arc::clone(sessions),
            Arc::clone(store) as Arc<dyn TransactionRunner>,
            dummy,
        )
    }

    #[test]
    fn a_disable_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user()
    -> Result<(), UserInsertError> {
        let store = FakeStore::new();
        let transactions: Arc<dyn TransactionRunner> =
            Arc::clone(&store) as Arc<dyn TransactionRunner>;
        let session_service = Arc::new(session_service_over(&store));

        // Seed an ENABLED user with a known password via the real bootstrap path.
        let (setup, _) = setup_service_fixture(&store);
        let token = setup.mint_bootstrap_token()?;
        let user_id = created(setup.consume_bootstrap(&token.plaintext, "alice", &units("pw"))?);

        let blocking = BlockingVerifyHasher::over(FakeArgon2::over(&store));
        let login = parked_login(&store, &blocking, &session_service);

        let outcome = thread::scope(|scope| -> Result<LoginOutcome, StoreError> {
            let login_thread = scope.spawn(|| login.login("alice", &units("pw")));
            blocking.entered.wait(); // the login is now parked inside verify, user still enabled
            // Commit the disable and revoke entirely INSIDE the verify window (the adversary
            // GuardedAdminFacade.disableUser shape: set_disabled and revoke_all_for_user, atomic).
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
    fn a_password_change_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user()
    -> Result<(), UserInsertError> {
        let store = FakeStore::new();
        let users: &dyn UserRepository = &*store;
        let session_service = Arc::new(session_service_over(&store));

        let (setup, _) = setup_service_fixture(&store);
        let token = setup.mint_bootstrap_token()?;
        let user_id =
            created(setup.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);

        // Park ONLY the login's verify: the concurrent change below runs over a SEPARATE SetupService with its own
        // (non-parking) hasher, so its current-proof verify never reaches this decorator.
        let blocking = BlockingVerifyHasher::over(FakeArgon2::over(&store));
        let login = parked_login(&store, &blocking, &session_service);

        let outcome = thread::scope(|scope| -> Result<LoginOutcome, StoreError> {
            let login_thread = scope.spawn(|| login.login("alice", &units("old-pw")));
            blocking.entered.wait(); // the login is parked inside verify; the user stays ENABLED, only the hash drifts
            // Commit a password change (new hash and revoke-all) entirely INSIDE the login's verify window, over a
            // SetupService with its OWN non-parking hasher so its current-proof verify does not block.
            let adversary = setup_service_fixture(&store).0.change_password(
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
}
