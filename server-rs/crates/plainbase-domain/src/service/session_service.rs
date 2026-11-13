//! Port of `server/src/main/kotlin/com/plainbase/domain/service/SessionService.kt`.

use std::sync::Arc;
use std::time::Duration;

use crate::kt::Clock;
use crate::principal::{HashCookie, Human, MintedSession, SessionTokenMinter, TokenSecretHasher};
use crate::repository::{SessionRepository, SessionRow, StoreError};

/// The single mint, authenticate and revoke path for server-side human sessions. The cookie-extraction seam (the
/// [`authenticate`](Self::authenticate) read), the login, logout and admin routes ([`create`](Self::create) and
/// [`revoke`](Self::revoke)), and the password change and reset path
/// ([`revoke_all_for_user`](Self::revoke_all_for_user)) all share it. Composes the [`SessionTokenMinter`]
/// (SecureRandom), the raw-SHA-256 [`TokenSecretHasher`], the [`SessionRepository`], an injectable [`Clock`], and the
/// idle and absolute TTLs.
///
/// Transport-agnostic (the `ApiTokenService` discipline): the secure-context refusal is the HTTP extraction point's
/// job, not the service's; this service never sees a socket peer. The cookie is hashed HERE on read, so the plaintext
/// never reaches the repository or the database.
///
/// Every [`create`](Self::create) mints a fresh opaque token. Login creates without revoking existing sessions;
/// password change and reset revoke all of the user's sessions without creating one. An inbound attacker-supplied
/// cookie value is NEVER adopted, which kills session fixation.
///
/// The `_in` methods write through the repository a transaction body hands them, so the write joins that transaction.
/// Their bare forms write through the held repository, each statement on its own.
pub struct SessionService {
    minter: Arc<dyn SessionTokenMinter>,
    hasher: Arc<dyn TokenSecretHasher>,
    sessions: Arc<dyn SessionRepository + Send + Sync>,
    clock: Arc<dyn Clock>,
    idle_ttl: Duration,
    absolute_ttl: Duration,
}

impl std::fmt::Debug for SessionService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionService")
            .field("idle_ttl", &self.idle_ttl)
            .field("absolute_ttl", &self.absolute_ttl)
            .finish_non_exhaustive()
    }
}

impl SessionService {
    /// The login subject's issuer: the `subject_role` and `Principal::Human` key the builtin login produces.
    pub const BUILTIN_ISSUER: &'static str = "builtin";

    /// Build default: sliding idle TTL (7 days). A restart-only knob if it is ever surfaced in config.
    pub const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

    /// Build default: absolute hard cap (30 days), never extended by activity.
    pub const DEFAULT_ABSOLUTE_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);

    /// A service with the default TTLs.
    pub fn new(
        minter: Arc<dyn SessionTokenMinter>,
        hasher: Arc<dyn TokenSecretHasher>,
        sessions: Arc<dyn SessionRepository + Send + Sync>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self::with_ttls(
            minter,
            hasher,
            sessions,
            clock,
            Self::DEFAULT_IDLE_TTL,
            Self::DEFAULT_ABSOLUTE_TTL,
        )
    }

    /// A service with explicit idle and absolute TTLs, Kotlin's `idleTtl` and `absoluteTtl` arguments.
    pub fn with_ttls(
        minter: Arc<dyn SessionTokenMinter>,
        hasher: Arc<dyn TokenSecretHasher>,
        sessions: Arc<dyn SessionRepository + Send + Sync>,
        clock: Arc<dyn Clock>,
        idle_ttl: Duration,
        absolute_ttl: Duration,
    ) -> Self {
        Self {
            minter,
            hasher,
            sessions,
            clock,
            idle_ttl,
            absolute_ttl,
        }
    }

    /// Mints and persists a fresh session for `user_id`, returning the one-time cookie plaintext and the CSRF token in
    /// [`MintedSession`]. `created_at = now`, `idle_expires_at = now + idle`, `absolute_expires_at = now + absolute`.
    // hazard 11: Kotlin lets a repository exception escape. SetupRoutes.kt:52 (the login after a bootstrap) does not
    // catch it; KtorServer.kt:605-614 contains it as a 500 `internal_error`.
    pub fn create(&self, user_id: &str) -> Result<MintedSession, StoreError> {
        self.create_in(&*self.sessions, user_id)
    }

    /// [`create`](Self::create), inserting through `sessions`: the repository a transaction body hands out, so the insert
    /// joins that transaction.
    // hazard 11: Kotlin throws inside the login transaction (LoginService.kt:61), which rolls it back and rethrows;
    // AuthRoutes.kt:74-78 only zeroes the password in a `finally`, and KtorServer.kt:605-614 contains it as a 500
    // `internal_error`. The `Err` here takes the same path through `in_transaction`.
    pub fn create_in(
        &self,
        sessions: &dyn SessionRepository,
        user_id: &str,
    ) -> Result<MintedSession, StoreError> {
        let minted = self.minter.mint();
        let now = self.clock.now();
        sessions.insert(SessionRow {
            token_hash: minted.token_hash.to_vec(),
            user_id: user_id.to_owned(),
            csrf_token: minted.csrf_token.to_vec(),
            created_at: now,
            // hazard 14: Kotlin `Instant + Duration` does not throw: past year 9999 the sum is still an `Instant`
            // (9999-12-31T23:59:59Z plus 30 days is +10000-01-30T23:59:59Z, kotlin-stdlib 2.4.20 on the JVM). These
            // sums panic there, so they do not match. Production passes only the default TTLs and the system clock
            // (RestModule.kt:117, AdminCommand.kt:378), so only a clock within 30 days of year 10000 reaches them.
            idle_expires_at: now + self.idle_ttl,
            absolute_expires_at: now + self.absolute_ttl,
            revoked_at: None,
        })?;
        Ok(minted)
    }

    /// Resolves a presented session cookie to an [`Authenticated`], or `None` when there is no valid session. The atomic
    /// touch IS the sole validity gate: hash the raw cookie (SERVICE layer), call
    /// [`SessionRepository::touch_if_active`] (the ONE conditional UPDATE: slides idle, re-checks revoked and both
    /// expiries); iff it returns true, read the now-validated row for `user_id` and `csrf_token`. The follow-up read
    /// never decides validity: it cannot resurrect a row the conditional UPDATE just failed, and a revoke committing
    /// AFTER a successful touch is the next request's concern (this in-flight request was correctly granted). NO
    /// skip-window.
    // hazard 11: Kotlin lets a repository exception escape. The cookie seam does not catch it (PrincipalExtraction.kt:105
    // and :116, called at :202); KtorServer.kt:605-614 contains it as a 500 `internal_error`, so the seam's port must
    // not turn this `Err` into `Anonymous`.
    pub fn authenticate(&self, raw_cookie: &str) -> Result<Option<Authenticated>, StoreError> {
        let token_hash = self.hasher.hash_cookie(raw_cookie);
        if !self
            .sessions
            .touch_if_active(&token_hash, self.clock.now(), self.idle_ttl)?
        {
            return Ok(None);
        }
        let Some(row) = self.sessions.find_by_token_hash(&token_hash)? else {
            return Ok(None);
        };
        Ok(Some(Authenticated {
            principal: Human {
                issuer: Self::BUILTIN_ISSUER.to_owned(),
                external_id: row.user_id,
            },
            csrf_token: row.csrf_token,
        }))
    }

    /// Revoke the session a cookie names (logout), overwriting a prior revocation time; hashes the cookie here.
    // hazard 11: Kotlin lets a repository exception escape. The logout route (AuthRoutes.kt:96) does not catch it;
    // KtorServer.kt:605-614 contains it as a 500 `internal_error`.
    pub fn revoke(&self, raw_cookie: &str) -> Result<(), StoreError> {
        self.sessions
            .revoke_by_token_hash(&self.hasher.hash_cookie(raw_cookie), self.clock.now())
    }

    /// Revoke EVERY active session for `user_id`: the password change, reset and admin revoke hook.
    // hazard 11: Kotlin lets a repository exception escape. SetupService.kt:127 (reset issue) and
    // GuardedAdminFacade.kt:112 (revoke sessions) do not catch it; KtorServer.kt:605-614 contains it as a 500
    // `internal_error` on the admin routes.
    pub fn revoke_all_for_user(&self, user_id: &str) -> Result<(), StoreError> {
        self.revoke_all_for_user_in(&*self.sessions, user_id)
    }

    /// [`revoke_all_for_user`](Self::revoke_all_for_user), writing through `sessions`: the repository a transaction
    /// body hands out, so the revoke joins that transaction.
    // hazard 11: Kotlin throws inside a transaction (SetupService.kt:115 and :156, GuardedAdminFacade.kt:100), which
    // rolls it back and rethrows to KtorServer.kt:605-614, a 500 `internal_error`. The `Err` here takes the same path
    // through `in_transaction`.
    pub fn revoke_all_for_user_in(
        &self,
        sessions: &dyn SessionRepository,
        user_id: &str,
    ) -> Result<(), StoreError> {
        sessions.revoke_all_for_user(user_id, self.clock.now())
    }
}

/// A resolved human session: the principal and the secret CSRF token for the CSRF guard.
pub struct Authenticated {
    pub principal: Human,
    pub csrf_token: Vec<u8>,
}

impl std::fmt::Debug for Authenticated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Authenticated")
            .field("principal", &self.principal)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn authenticated_debug_omits_the_csrf_token() {
        let secret = b"private-csrf-token";
        let authenticated = super::Authenticated {
            principal: crate::principal::Human {
                issuer: "builtin".to_owned(),
                external_id: "user-1".to_owned(),
            },
            csrf_token: secret.to_vec(),
        };
        let debug = format!("{authenticated:?}");
        assert!(debug.contains("user-1"));
        assert!(!debug.contains("private-csrf-token"));
        assert!(!debug.contains(&format!("{secret:?}")));
    }

    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    use time::OffsetDateTime;

    use super::*;
    use crate::kt::SystemClock;
    use crate::service::setup_service::tests::{FakeSessionMinter, FakeStore, Sha256Hasher};

    const HOUR: Duration = Duration::from_secs(60 * 60);
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    /// A clock whose `now` the test moves forward: deterministic expiry assertions.
    struct SessionMutableClock(Arc<Mutex<OffsetDateTime>>);

    impl Clock for SessionMutableClock {
        fn now(&self) -> OffsetDateTime {
            *self.0.lock().unwrap()
        }
    }

    fn t0() -> OffsetDateTime {
        // Kotlin `Instant.fromEpochMilliseconds(1_700_000_000_000)`.
        OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap()
    }

    /// Kotlin `withService`: the service with 7-day idle and 30-day absolute TTLs over a fresh store, the store, and the
    /// handle that moves the clock.
    fn with_service(
        start: OffsetDateTime,
    ) -> (SessionService, Arc<FakeStore>, Arc<Mutex<OffsetDateTime>>) {
        let instant = Arc::new(Mutex::new(start));
        let repo = FakeStore::new();
        let service = SessionService::with_ttls(
            Arc::new(FakeSessionMinter),
            Arc::new(Sha256Hasher),
            Arc::clone(&repo) as Arc<dyn SessionRepository + Send + Sync>,
            Arc::new(SessionMutableClock(Arc::clone(&instant))),
            7 * DAY,
            30 * DAY,
        );
        (service, repo, instant)
    }

    // SessionServiceTest.kt

    #[test]
    fn mint_then_authenticate_resolves_to_human_builtin_user_id() -> Result<(), StoreError> {
        let (service, _, clock) = with_service(t0());
        let minted = service.create("u1")?;
        *clock.lock().unwrap() = t0() + HOUR;
        let auth = service
            .authenticate(&minted.plaintext)?
            .expect("the session authenticates");
        assert_eq!(
            auth.principal,
            Human {
                issuer: "builtin".to_owned(),
                external_id: "u1".to_owned()
            }
        );
        assert!(auth.csrf_token == minted.csrf_token);
        Ok(())
    }

    #[test]
    fn a_revoked_session_authenticates_to_null() -> Result<(), StoreError> {
        let (service, _, _) = with_service(t0());
        let minted = service.create("u1")?;
        service.revoke(&minted.plaintext)?;
        assert!(service.authenticate(&minted.plaintext)?.is_none());
        Ok(())
    }

    #[test]
    fn an_idle_expired_session_authenticates_to_null() -> Result<(), StoreError> {
        let (service, _, clock) = with_service(t0());
        let minted = service.create("u1")?;
        *clock.lock().unwrap() = t0() + 8 * DAY; // past the 7-day idle window
        assert!(service.authenticate(&minted.plaintext)?.is_none());
        Ok(())
    }

    #[test]
    fn an_absolute_expired_session_authenticates_to_null_even_when_kept_active()
    -> Result<(), StoreError> {
        let (service, _, clock) = with_service(t0());
        let minted = service.create("u1")?;
        let mut now = t0();
        for _ in 0..40 {
            now += DAY;
            *clock.lock().unwrap() = now;
            service.authenticate(&minted.plaintext)?; // slides idle but never extends absolute
        }
        *clock.lock().unwrap() = t0() + 31 * DAY;
        assert!(service.authenticate(&minted.plaintext)?.is_none());
        Ok(())
    }

    #[test]
    fn the_db_stores_the_sha_256_hash_never_the_plaintext_cookie() -> Result<(), StoreError> {
        let (service, repo, _) = with_service(t0());
        let minted = service.create("u1")?;
        let sessions: &dyn SessionRepository = &*repo;
        // The row keyed by the SHA-256 hash exists; the plaintext bytes are NOT a key (a row under them is None).
        assert!(sessions.find_by_token_hash(&minted.token_hash)?.is_some());
        assert!(
            sessions
                .find_by_token_hash(minted.plaintext.as_bytes())?
                .is_none()
        );
        Ok(())
    }

    // ConcurrentRevokeSessionTest.kt

    /// A repository whose `touch_if_active` always reports "no longer active": the lost-race linearization point.
    struct RaceLosingRepo(Arc<FakeStore>);

    impl RaceLosingRepo {
        fn delegate(&self) -> &dyn SessionRepository {
            &*self.0
        }
    }

    impl SessionRepository for RaceLosingRepo {
        fn insert(&self, row: SessionRow) -> Result<(), StoreError> {
            self.delegate().insert(row)
        }
        fn find_by_token_hash(&self, token_hash: &[u8]) -> Result<Option<SessionRow>, StoreError> {
            self.delegate().find_by_token_hash(token_hash)
        }
        fn touch_if_active(
            &self,
            _token_hash: &[u8],
            _now: OffsetDateTime,
            _idle_ttl: Duration,
        ) -> Result<bool, StoreError> {
            Ok(false)
        }
        fn revoke_by_token_hash(
            &self,
            token_hash: &[u8],
            at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            self.delegate().revoke_by_token_hash(token_hash, at)
        }
        fn revoke_all_for_user(&self, user_id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
            self.delegate().revoke_all_for_user(user_id, at)
        }
        fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError> {
            self.delegate().prune(now)
        }
    }

    fn service_over(sessions: Arc<dyn SessionRepository + Send + Sync>) -> SessionService {
        SessionService::with_ttls(
            Arc::new(FakeSessionMinter),
            Arc::new(Sha256Hasher),
            sessions,
            Arc::new(SystemClock),
            7 * DAY,
            30 * DAY,
        )
    }

    #[test]
    fn authenticate_routes_success_through_the_conditional_update_a_lost_race_yields_null()
    -> Result<(), StoreError> {
        let real_repo = FakeStore::new();
        let service = service_over(Arc::new(RaceLosingRepo(Arc::clone(&real_repo))));

        let minted = service.create("u1")?;
        // A stale read WOULD see the active row, but the conditional UPDATE reports it inactive, so None.
        let sessions: &dyn SessionRepository = &*real_repo;
        let row = sessions
            .find_by_token_hash(&minted.token_hash)?
            .expect("the row exists");
        assert_eq!(row.revoked_at, None);
        assert!(service.authenticate(&minted.plaintext)?.is_none());
        Ok(())
    }

    #[test]
    fn a_real_revoke_authenticate_race_never_grants_after_the_revoke_commits()
    -> Result<(), StoreError> {
        let repo = FakeStore::new();
        let service = service_over(repo);
        let minted = service.create("u1")?;

        let revoked = AtomicBool::new(false);
        let granted_after_revoke = AtomicBool::new(false);

        thread::scope(|scope| {
            let revoker = scope.spawn(|| -> Result<(), StoreError> {
                service.revoke(&minted.plaintext)?;
                revoked.store(true, Ordering::SeqCst);
                Ok(())
            });
            let auther = scope.spawn(|| -> Result<(), StoreError> {
                for _ in 0..200 {
                    // Read the revoke flag BEFORE authenticating. If it is already set, the revoke has committed and
                    // (atomic store then load happens-before) this authenticate's conditional UPDATE runs strictly
                    // after it, so a grant here is a REAL linearization violation. Reading it AFTER misattributes a
                    // legitimate pre-revoke grant to "after revoke" whenever the revoker sets the flag in the gap
                    // between authenticate returning and the check: a false positive that flaked the assert below.
                    let already_revoked = revoked.load(Ordering::SeqCst);
                    let ok = service.authenticate(&minted.plaintext)?.is_some();
                    if already_revoked && ok {
                        granted_after_revoke.store(true, Ordering::SeqCst);
                    }
                }
                Ok(())
            });
            revoker.join().expect("the revoker finishes")?;
            auther.join().expect("the authenticator finishes")
        })?;
        // A final authenticate after the revoke definitely committed must be None.
        assert!(service.authenticate(&minted.plaintext)?.is_none());
        assert!(!granted_after_revoke.load(Ordering::SeqCst));
        Ok(())
    }
}
