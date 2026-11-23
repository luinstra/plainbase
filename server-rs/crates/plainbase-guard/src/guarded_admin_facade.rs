//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/GuardedAdminFacade.kt`.

use std::sync::Arc;

use plainbase_domain::kt::Clock;
use plainbase_domain::principal::{PasswordHasher, Principal};
use plainbase_domain::repository::{
    AgentMode, ApiTokenMeta, AuditEntry, AuditRepository, Role, RoleRepository, SubjectRoleRow,
    TransactionRunner, UserInsertError, UserMeta, UserRepository, UserRow,
};
use plainbase_domain::service::{
    AdminFacade, ApiTokenService, CreateUserOutcome, CreatedApiToken, IdProvider, PolicyService,
    ServiceError, SessionService, SetupService,
};

/// The frameworks-side [`AdminFacade`]: it holds the raw user and role repositories, [`SetupService`],
/// [`SessionService`] and [`PolicyService`] as PRIVATE dependencies. Every method calls
/// [`PolicyService::check_manage`] FIRST (which mints the unforgeable `ManageGrant` and records the pre-effect audit
/// row, failing with `AccessDenied` on deny), then delegates. No route can reach the raw repositories: a route reaches a
/// mutator ONLY through this manage-gated facade, and the raw repositories are never exposed on the route context.
pub struct GuardedAdminFacade {
    ports: GuardedAdminFacadePorts,
}

/// What [`GuardedAdminFacade::new`] wires together. Kotlin's named constructor arguments become fields here, because
/// that many positional parameters fail the `too_many_arguments` lint.
///
/// `users` and `roles` are the bare repositories, used outside a transaction; the create and disable transactions write
/// through the repositories their unit of work hands out instead.
pub struct GuardedAdminFacadePorts {
    pub policy: Arc<PolicyService>,
    pub users: Arc<dyn UserRepository + Send + Sync>,
    pub roles: Arc<dyn RoleRepository + Send + Sync>,
    pub setup: Arc<SetupService>,
    pub sessions: Arc<SessionService>,
    pub password_hasher: Arc<dyn PasswordHasher>,
    pub id_provider: Arc<dyn IdProvider>,
    pub transactions: Arc<dyn TransactionRunner>,
    pub clock: Arc<dyn Clock>,
    pub tokens: Arc<ApiTokenService>,
    pub audit: Arc<dyn AuditRepository>,
}

impl GuardedAdminFacade {
    pub fn new(ports: GuardedAdminFacadePorts) -> Self {
        Self { ports }
    }

    /// A throwaway high-entropy passphrase for a not-yet-activated user, never conveyed and never usable to log in.
    fn unusable_password(&self) -> Vec<u16> {
        // Passwords use the id text's UTF-16 code units, as the JVM server does.
        self.ports
            .id_provider
            .next()
            .value()
            .encode_utf16()
            .collect()
    }
}

// Store failures leave the facade as `ServiceError::Internal` through `From<StoreError>`;
// the HTTP layer answers them with a 500 `internal_error`, as the JVM server does.
impl AdminFacade for GuardedAdminFacade {
    fn create_user(
        &self,
        principal: &Principal,
        username: &str,
        display_name: Option<&str>,
        role: Role,
    ) -> Result<CreateUserOutcome, ServiceError> {
        self.ports.policy.check_manage(principal)?;
        // The preflight is only a fast 409: the `users.username UNIQUE` constraint is the real authority, so two
        // concurrent creates that both pass the preflight still resolve correctly. The loser's insert fails with
        // `DuplicateUsername` (rolling the transaction back), which maps to the SAME 409, never a 500.
        if self.ports.users.find_by_username(username)?.is_some() {
            return Ok(CreateUserOutcome::UsernameExists);
        }
        // Insert the user and grant the role in ONE transaction. The user starts with an UNUSABLE random password (no
        // plaintext exists for it), and an admin-issued reset token is the ONLY way to set a real one, so the create
        // response conveys that token ONCE and the new user logs in by consuming it. The hash runs before the
        // transaction opens: the write lock is taken at BEGIN, and an argon2 hash inside it would hold the lock.
        let password_hash = self.ports.password_hasher.hash(&self.unusable_password())?;
        // Use `uow`'s users and roles to share the transaction, as the JVM server's thread-local connection does;
        // the held repositories would be refused inside the body.
        let inserted = self.ports.transactions.in_transaction(|uow| {
            let id = self.ports.id_provider.next().value();
            let now = self.ports.clock.now();
            uow.users().insert(UserRow {
                id: id.clone(),
                username: username.to_owned(),
                password_hash,
                display_name: display_name.map(str::to_owned),
                disabled: false,
                created_at: now,
                updated_at: now,
            })?;
            uow.roles()
                .upsert(SessionService::BUILTIN_ISSUER, &id, role, now)?;
            Ok(id)
        });
        // Handle only duplicate usernames after the whole transaction has rolled back, as the JVM server does.
        // Any other failure, a failed rollback included, escapes as the store error.
        let user_id = match inserted {
            Ok(id) => id,
            Err(UserInsertError::DuplicateUsername { .. }) => {
                return Ok(CreateUserOutcome::UsernameExists);
            }
            Err(UserInsertError::Store(failure)) => return Err(failure.into()),
        };
        // `mint_reset_token` issues a RESET token and revokes sessions (none yet): the new user has no usable password
        // until they consume it.
        // A store failure or a missing user here escapes after the create committed, as in the JVM server: the user
        // exists without a conveyed token and the caller sees the 500.
        let reset_token = self
            .ports
            .setup
            .mint_reset_token(&user_id)?
            .ok_or_else(|| ServiceError::Internal("just-created user must exist".into()))?;
        Ok(CreateUserOutcome::Created {
            id: user_id,
            username: username.to_owned(),
            reset_token: reset_token.plaintext,
        })
    }

    fn list_users(&self, principal: &Principal) -> Result<Vec<UserMeta>, ServiceError> {
        self.ports.policy.check_manage(principal)?;
        // Preserve the store's `ORDER BY created_at` without an additional sort.
        Ok(self.ports.users.all()?)
    }

    fn disable_user(&self, principal: &Principal, user_id: &str) -> Result<bool, ServiceError> {
        self.ports.policy.check_manage(principal)?;
        // The existence pre-check stays OUTSIDE the transaction: it is a read, and the early `false` must
        // short-circuit before a transaction opens.
        if self.ports.users.find_by_id(user_id)?.is_none() {
            return Ok(false);
        }
        // Atomic flag and revoke: `authenticate` does NOT re-read `disabled` per request (its sole gate is the
        // session-row touch), so revocation is what kills a disabled user's live sessions. A crash between the two
        // writes would leave the user disabled with live sessions, so they MUST commit together (all or nothing): the
        // revoke's failure leaves the body as `Err`, which rolls the flag back.
        // Use `uow`'s users and sessions to share the transaction, as the JVM server's thread-local connection does.
        self.ports.transactions.in_transaction(|uow| {
            uow.users()
                .set_disabled(user_id, true, self.ports.clock.now())?;
            self.ports
                .sessions
                .revoke_all_for_user_in(uow.sessions(), user_id)?;
            Ok(true)
        })
    }

    fn reset_user(
        &self,
        principal: &Principal,
        user_id: &str,
    ) -> Result<Option<String>, ServiceError> {
        self.ports.policy.check_manage(principal)?;
        Ok(self
            .ports
            .setup
            .mint_reset_token(user_id)?
            .map(|minted| minted.plaintext))
    }

    fn revoke_sessions(&self, principal: &Principal, user_id: &str) -> Result<(), ServiceError> {
        self.ports.policy.check_manage(principal)?;
        Ok(self.ports.sessions.revoke_all_for_user(user_id)?)
    }

    fn grant_role(
        &self,
        principal: &Principal,
        issuer: &str,
        external_id: &str,
        role: Role,
    ) -> Result<(), ServiceError> {
        self.ports.policy.check_manage(principal)?;
        Ok(self
            .ports
            .roles
            .upsert(issuer, external_id, role, self.ports.clock.now())?)
    }

    fn list_tokens(&self, principal: &Principal) -> Result<Vec<ApiTokenMeta>, ServiceError> {
        self.ports.policy.check_manage(principal)?;
        // Preserve the store's `ORDER BY created_at` without an additional sort.
        Ok(self.ports.tokens.list()?)
    }

    fn mint_token(
        &self,
        principal: &Principal,
        label: &str,
        mode: AgentMode,
    ) -> Result<CreatedApiToken, ServiceError> {
        self.ports.policy.check_manage(principal)?;
        // Kotlin leaves `ttl` at its default, no expiry.
        let minted = self.ports.tokens.mint(label, mode, None)?;
        Ok(CreatedApiToken {
            id: minted.id,
            plaintext: minted.plaintext,
        })
    }

    fn revoke_token(&self, principal: &Principal, id: &str) -> Result<(), ServiceError> {
        self.ports.policy.check_manage(principal)?;
        Ok(self.ports.tokens.revoke(id)?)
    }

    fn recent_audit(
        &self,
        principal: &Principal,
        limit: i32,
    ) -> Result<Vec<AuditEntry>, ServiceError> {
        self.ports.policy.check_manage(principal)?;
        // Preserve the store's `ORDER BY ts DESC, id DESC` without an additional sort.
        Ok(self.ports.audit.recent(limit)?)
    }

    fn list_roles(&self, principal: &Principal) -> Result<Vec<SubjectRoleRow>, ServiceError> {
        self.ports.policy.check_manage(principal)?;
        // Preserve the store's `ORDER BY created_at` without an additional sort.
        Ok(self.ports.roles.all()?)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::time::Duration;

    use plainbase_domain::kt::SystemClock;
    use plainbase_domain::principal::{CredentialError, Human};
    use plainbase_domain::repository::{
        ApiTokenRepository, ApiTokenRow, SessionRepository, SessionRow, SetupTokenRepository,
        SetupTokenRow, StoreError, TransactionBody, UnitOfWork,
    };
    use plainbase_domain::service::{BootstrapOutcome, SetupServicePorts, UuidV7IdProvider};
    use plainbase_security::{
        ApiTokenMinter, Argon2PasswordHasher, SessionTokenMinter, SetupTokenMinter, TokenHasher,
    };
    use plainbase_store::sqldelight::{
        AppDb, SQL_SOURCES, SqlDelightApiTokenRepository, SqlDelightAuditRepository,
        SqlDelightRoleRepository, SqlDelightSessionRepository, SqlDelightSetupTokenRepository,
        SqlDelightUserRepository,
    };
    use rusqlite::Connection;
    use time::OffsetDateTime;

    use super::*;

    /// The app-database state every view shares, the runner's records, and the faults its unit of work injects.
    #[derive(Default)]
    struct Db {
        users: Mutex<Vec<UserRow>>,
        revoked_for: Mutex<Vec<String>>,
        inside: AtomicBool,
        begins: AtomicUsize,
        decisions: Mutex<Vec<bool>>,
        duplicate_on_insert: bool,
        hide_committed_user_from_id_lookup: bool,
        fail_revoke: bool,
    }

    /// One repository view over [`Db`]. A bare view (what services hold) refuses while a transaction is open, as the
    /// store's same-thread guard does, so a body that writes through a held repository fails instead of passing. The
    /// faults apply to the transaction's view only, as Kotlin's injection reaches only the in-transaction write.
    struct View {
        db: Arc<Db>,
        bare: bool,
    }

    impl View {
        fn check(&self) -> Result<(), StoreError> {
            if self.bare && self.db.inside.load(Ordering::SeqCst) {
                return Err(StoreError::new(
                    "same-thread app database checkout during a write",
                ));
            }
            Ok(())
        }
    }

    impl UserRepository for View {
        fn insert(&self, row: UserRow) -> Result<(), UserInsertError> {
            self.check()?;
            if !self.bare && self.db.duplicate_on_insert {
                return Err(UserInsertError::DuplicateUsername {
                    username: row.username,
                });
            }
            self.db.users.lock().unwrap().push(row);
            Ok(())
        }
        fn find_by_username(&self, username: &str) -> Result<Option<UserRow>, StoreError> {
            self.check()?;
            let users = self.db.users.lock().unwrap();
            Ok(users.iter().find(|row| row.username == username).cloned())
        }
        fn find_by_id(&self, id: &str) -> Result<Option<UserRow>, StoreError> {
            self.check()?;
            if self.bare && self.db.hide_committed_user_from_id_lookup {
                return Ok(None);
            }
            Ok(self
                .db
                .users
                .lock()
                .unwrap()
                .iter()
                .find(|row| row.id == id)
                .cloned())
        }
        fn display_name_by_id(&self, _: &str) -> Result<Option<String>, StoreError> {
            panic!("the admin facade does not read display names")
        }
        fn set_password_hash(&self, _: &str, _: &str, _: OffsetDateTime) -> Result<(), StoreError> {
            panic!("the admin facade does not set passwords")
        }
        fn set_disabled(
            &self,
            id: &str,
            disabled: bool,
            at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            self.check()?;
            for row in self
                .db
                .users
                .lock()
                .unwrap()
                .iter_mut()
                .filter(|row| row.id == id)
            {
                row.disabled = disabled;
                row.updated_at = at;
            }
            Ok(())
        }
        fn all(&self) -> Result<Vec<UserMeta>, StoreError> {
            panic!("these tests do not list users")
        }
        fn count_enabled_admins(&self) -> Result<i64, StoreError> {
            panic!("the admin facade does not count admins")
        }
    }

    impl RoleRepository for View {
        fn role_of(&self, _: &str, _: &str) -> Result<Option<Role>, StoreError> {
            self.check()?;
            Ok(None)
        }
        fn upsert(&self, _: &str, _: &str, _: Role, _: OffsetDateTime) -> Result<(), StoreError> {
            self.check()
        }
        fn all(&self) -> Result<Vec<SubjectRoleRow>, StoreError> {
            panic!("these tests do not list roles")
        }
    }

    impl SessionRepository for View {
        fn insert(&self, _: SessionRow) -> Result<(), StoreError> {
            panic!("the admin facade does not create sessions")
        }
        fn find_by_token_hash(&self, _: &[u8]) -> Result<Option<SessionRow>, StoreError> {
            panic!("the admin facade does not read sessions")
        }
        fn touch_if_active(
            &self,
            _: &[u8],
            _: OffsetDateTime,
            _: Duration,
        ) -> Result<bool, StoreError> {
            panic!("the admin facade does not authenticate")
        }
        fn revoke_by_token_hash(&self, _: &[u8], _: OffsetDateTime) -> Result<(), StoreError> {
            panic!("the admin facade does not log out")
        }
        fn revoke_all_for_user(&self, user_id: &str, _: OffsetDateTime) -> Result<(), StoreError> {
            self.check()?;
            if !self.bare && self.db.fail_revoke {
                return Err(StoreError::new("injected revoke failure"));
            }
            self.db.revoked_for.lock().unwrap().push(user_id.to_owned());
            Ok(())
        }
        fn prune(&self, _: OffsetDateTime) -> Result<(), StoreError> {
            panic!("the admin facade does not prune")
        }
    }

    impl SetupTokenRepository for View {
        fn insert(&self, _: SetupTokenRow) -> Result<(), StoreError> {
            self.check()
        }
        fn find_by_token_hash(&self, _: &[u8]) -> Result<Option<SetupTokenRow>, StoreError> {
            panic!("the admin facade does not consume tokens")
        }
        fn mark_used(&self, _: &[u8], _: OffsetDateTime) -> Result<bool, StoreError> {
            panic!("the admin facade does not consume tokens")
        }
        fn prune(&self, _: OffsetDateTime) -> Result<(), StoreError> {
            panic!("the admin facade does not prune")
        }
    }

    impl ApiTokenRepository for View {
        fn insert(&self, _: ApiTokenRow) -> Result<(), StoreError> {
            panic!("these tests mint no API token")
        }
        fn find_by_id(&self, _: &str) -> Result<Option<ApiTokenRow>, StoreError> {
            panic!("these tests read no API token")
        }
        fn mode_of(&self, _: &str, _: OffsetDateTime) -> Result<Option<AgentMode>, StoreError> {
            panic!("these tests use a human principal")
        }
        fn agent_label_by_id(&self, _: &str) -> Result<Option<String>, StoreError> {
            panic!("these tests read no API token")
        }
        fn touch_if_active(&self, _: &str, _: OffsetDateTime) -> Result<bool, StoreError> {
            panic!("these tests authenticate no API token")
        }
        fn revoke(&self, _: &str, _: OffsetDateTime) -> Result<(), StoreError> {
            panic!("these tests revoke no API token")
        }
        fn all(&self) -> Result<Vec<ApiTokenMeta>, StoreError> {
            panic!("these tests list no API token")
        }
    }

    impl AuditRepository for View {
        fn record(&self, _: AuditEntry) -> Result<(), StoreError> {
            Ok(())
        }
        fn recent(&self, _: i32) -> Result<Vec<AuditEntry>, StoreError> {
            panic!("these tests read no audit rows")
        }
    }

    /// Counts begins, flags the open transaction, records each commit decision, and restores the users on rollback,
    /// so a rolled-back write is not visible afterwards.
    struct Runner(View);

    impl UnitOfWork for Runner {
        fn users(&self) -> &dyn UserRepository {
            &self.0
        }
        fn roles(&self) -> &dyn RoleRepository {
            &self.0
        }
        fn setup_tokens(&self) -> &dyn SetupTokenRepository {
            &self.0
        }
        fn sessions(&self) -> &dyn SessionRepository {
            &self.0
        }
    }

    impl TransactionRunner for Runner {
        fn run(&self, body: TransactionBody<'_>) -> Result<(), StoreError> {
            let db = &self.0.db;
            db.begins.fetch_add(1, Ordering::SeqCst);
            let saved = db.users.lock().unwrap().clone();
            db.inside.store(true, Ordering::SeqCst);
            let commit = body(self);
            db.inside.store(false, Ordering::SeqCst);
            db.decisions.lock().unwrap().push(commit);
            if !commit {
                *db.users.lock().unwrap() = saved;
            }
            Ok(())
        }
    }

    /// Records each hash call and whether it ran inside the transaction.
    struct RecordingHasher {
        db: Arc<Db>,
        calls: AtomicUsize,
        inside_calls: AtomicUsize,
    }

    impl PasswordHasher for RecordingHasher {
        fn hash(&self, _: &[u16]) -> Result<String, CredentialError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.db.inside.load(Ordering::SeqCst) {
                self.inside_calls.fetch_add(1, Ordering::SeqCst);
            }
            Ok("$argon2id$x".to_owned())
        }
        fn verify(&self, _: &[u16], _: &str) -> Result<bool, CredentialError> {
            panic!("the admin facade verifies no password")
        }
    }

    fn hasher(db: &Arc<Db>) -> Arc<RecordingHasher> {
        Arc::new(RecordingHasher {
            db: Arc::clone(db),
            calls: AtomicUsize::new(0),
            inside_calls: AtomicUsize::new(0),
        })
    }

    fn facade(db: &Arc<Db>, password_hasher: Arc<dyn PasswordHasher>) -> GuardedAdminFacade {
        facade_with(db, password_hasher, false)
    }

    /// The facade over `db`, with the real session, setup, token and policy services on top of its views. `enforced`
    /// selects the role-checked policy, under which a role-less caller is denied at the manage gate.
    fn facade_with(
        db: &Arc<Db>,
        password_hasher: Arc<dyn PasswordHasher>,
        enforced: bool,
    ) -> GuardedAdminFacade {
        let bare = Arc::new(View {
            db: Arc::clone(db),
            bare: true,
        });
        let transactions: Arc<dyn TransactionRunner> = Arc::new(Runner(View {
            db: Arc::clone(db),
            bare: false,
        }));
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let id_provider: Arc<dyn IdProvider> = Arc::new(UuidV7IdProvider);
        let token_hasher = Arc::new(TokenHasher);
        let sessions = Arc::new(SessionService::new(
            Arc::new(SessionTokenMinter::default()),
            token_hasher.clone(),
            bare.clone(),
            clock.clone(),
        ));
        let setup = Arc::new(SetupService::new(SetupServicePorts {
            minter: Arc::new(SetupTokenMinter::default()),
            hasher: token_hasher.clone(),
            setup_tokens: bare.clone(),
            users: bare.clone(),
            sessions: sessions.clone(),
            password_hasher: password_hasher.clone(),
            id_provider: id_provider.clone(),
            transactions: transactions.clone(),
            clock: clock.clone(),
        }));
        // Kotlin mocks `checkManage` to return a test grant. `PolicyService` is a concrete service here, so a policy in
        // the requested mode runs the real gate over the fake's role lookups and audit rows.
        let policy = Arc::new(PolicyService::new(
            bare.clone(),
            bare.clone(),
            bare.clone(),
            id_provider.clone(),
            clock.clone(),
            enforced,
            |_| true,
        ));
        let tokens = Arc::new(ApiTokenService::new(
            Arc::new(ApiTokenMinter::default()),
            token_hasher,
            bare.clone(),
            clock.clone(),
        ));
        GuardedAdminFacade::new(GuardedAdminFacadePorts {
            policy,
            users: bare.clone(),
            roles: bare.clone(),
            setup,
            sessions,
            password_hasher,
            id_provider,
            transactions,
            clock,
            tokens,
            audit: bare,
        })
    }

    fn admin() -> Principal {
        Principal::Human(Human {
            issuer: "builtin".to_owned(),
            external_id: "admin".to_owned(),
        })
    }

    fn alice() -> UserRow {
        let at = OffsetDateTime::UNIX_EPOCH;
        UserRow {
            id: "u1".to_owned(),
            username: "alice".to_owned(),
            password_hash: "$argon2id$x".to_owned(),
            display_name: None,
            disabled: false,
            created_at: at,
            updated_at: at,
        }
    }

    #[test]
    fn a_username_unique_constraint_violation_on_insert_maps_to_username_exists_not_a_500_even_past_the_preflight()
     {
        // The preflight misses (no row named "taken"), simulating the concurrent-create race; the insert inside the
        // transaction then reports the duplicate, as a rolled-back unique violation would.
        let db = Arc::new(Db {
            duplicate_on_insert: true,
            ..Db::default()
        });
        let facade = facade(&db, hasher(&db));

        let outcome = facade.create_user(&admin(), "taken", None, Role::Editor);

        assert_eq!(outcome.unwrap(), CreateUserOutcome::UsernameExists);
        assert_eq!(*db.decisions.lock().unwrap(), [false]);
    }

    #[test]
    fn create_user_returns_internal_when_the_reset_lookup_cannot_see_the_committed_user() {
        let db = Arc::new(Db {
            hide_committed_user_from_id_lookup: true,
            ..Db::default()
        });
        let facade = facade(&db, hasher(&db));

        let failure = facade
            .create_user(&admin(), "fresh", None, Role::Editor)
            .unwrap_err();

        assert!(matches!(failure, ServiceError::Internal(_)));
        assert_eq!(failure.to_string(), "just-created user must exist");
        assert_eq!(*db.decisions.lock().unwrap(), [true]);
        assert_eq!(db.users.lock().unwrap()[0].username, "fresh");
    }

    // Pins the hoist, not just the current line order. The write lock is taken at BEGIN, so an Argon2id hash (m=64 MiB,
    // t=3) inside the transaction holds it for hundreds of milliseconds and eats the busy budget every other app-DB
    // transaction waits on. Moving the hash back inside reds this test.
    #[test]
    fn hashes_the_placeholder_password_outside_the_create_transaction_so_the_write_lock_is_not_held_across_argon2()
     {
        let db = Arc::new(Db::default());
        let recording = hasher(&db);
        let facade = facade(&db, recording.clone());

        let outcome = facade.create_user(&admin(), "fresh", None, Role::Editor);

        assert!(matches!(
            outcome.unwrap(),
            CreateUserOutcome::Created { .. }
        ));
        // Anti-vacuity: a hash that never ran would leave the inside count at zero and pass for the wrong reason.
        assert_eq!(recording.calls.load(Ordering::SeqCst), 1);
        assert_eq!(recording.inside_calls.load(Ordering::SeqCst), 0);
    }

    // Not in the Kotlin suite: the facade half of DisableUserAtomicTest's success row, over the fake. Both writes go
    // through the transaction's views (a held view would refuse inside the body) and commit once.
    #[test]
    fn disable_user_sets_the_flag_and_revokes_the_sessions_in_one_committed_transaction() {
        let db = Arc::new(Db::default());
        db.users.lock().unwrap().push(alice());
        let facade = facade(&db, hasher(&db));

        assert!(facade.disable_user(&admin(), "u1").unwrap());

        assert!(db.users.lock().unwrap()[0].disabled);
        assert_eq!(*db.revoked_for.lock().unwrap(), ["u1"]);
        assert_eq!(*db.decisions.lock().unwrap(), [true]);
    }

    // Not in the Kotlin suite: the facade half of DisableUserAtomicTest's rollback row, over the fake. The revoke's
    // failure must leave the body as `Err`, so the runner rolls the disabled flag back and the caller sees the failure.
    #[test]
    fn disable_user_returns_the_revoke_failure_so_the_transaction_rolls_back() {
        let db = Arc::new(Db {
            fail_revoke: true,
            ..Db::default()
        });
        db.users.lock().unwrap().push(alice());
        let facade = facade(&db, hasher(&db));

        let failure = facade.disable_user(&admin(), "u1").unwrap_err();

        assert!(matches!(failure, ServiceError::Internal(_)));
        assert_eq!(failure.to_string(), "injected revoke failure");
        assert_eq!(*db.decisions.lock().unwrap(), [false]);
        assert!(!db.users.lock().unwrap()[0].disabled);
        assert!(db.revoked_for.lock().unwrap().is_empty());
    }

    // The pre-check answers before the store is involved, so the fake stands in for Kotlin's in-memory SQLite. The
    // begin count asserts what the Kotlin test only states in its name.
    #[test]
    fn a_non_existent_user_id_returns_false_without_opening_a_transaction() {
        let db = Arc::new(Db::default());
        let facade = facade(&db, hasher(&db));

        assert!(!facade.disable_user(&admin(), "no-such-user").unwrap());
        assert_eq!(db.begins.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn every_admin_method_is_denied_when_the_manage_gate_refuses() {
        let db = Arc::new(Db::default());
        db.users.lock().unwrap().push(alice());
        let recording = hasher(&db);
        let facade = facade_with(&db, recording.clone(), true);
        let anonymous = Principal::Anonymous;

        let results = [
            (
                "create_user",
                facade
                    .create_user(&anonymous, "bob", None, Role::Editor)
                    .map(|_| ()),
            ),
            ("list_users", facade.list_users(&anonymous).map(|_| ())),
            (
                "disable_user",
                facade.disable_user(&anonymous, "u1").map(|_| ()),
            ),
            (
                "reset_user",
                facade.reset_user(&anonymous, "u1").map(|_| ()),
            ),
            ("revoke_sessions", facade.revoke_sessions(&anonymous, "u1")),
            (
                "grant_role",
                facade.grant_role(&anonymous, "builtin", "bob", Role::Editor),
            ),
            ("list_tokens", facade.list_tokens(&anonymous).map(|_| ())),
            (
                "mint_token",
                facade
                    .mint_token(&anonymous, "label", AgentMode::ReadOnly)
                    .map(|_| ()),
            ),
            ("revoke_token", facade.revoke_token(&anonymous, "token-id")),
            (
                "recent_audit",
                facade.recent_audit(&anonymous, 10).map(|_| ()),
            ),
            ("list_roles", facade.list_roles(&anonymous).map(|_| ())),
        ];
        for (method, result) in results {
            assert!(
                matches!(result, Err(ServiceError::Denied(_))),
                "{method} returned {result:?}"
            );
        }

        assert_eq!(db.users.lock().unwrap().len(), 1);
        assert!(!db.users.lock().unwrap()[0].disabled);
        assert!(db.revoked_for.lock().unwrap().is_empty());
        assert_eq!(db.begins.load(Ordering::SeqCst), 0);
        assert!(db.decisions.lock().unwrap().is_empty());
        assert_eq!(recording.calls.load(Ordering::SeqCst), 0);
    }

    static NEXT_DATABASE: AtomicU64 = AtomicU64::new(0);

    /// A temp directory holding one real app database file, removed on drop without panicking.
    struct DatabaseDir(PathBuf);

    impl DatabaseDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "plainbase-guard-test-appdb-{}-{}",
                std::process::id(),
                NEXT_DATABASE.fetch_add(1, Ordering::Relaxed)
            ));
            Self::prepare(dir)
        }

        fn prepare(dir: PathBuf) -> Self {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    #[test]
    fn database_directory_removes_stale_contents_before_reuse() {
        let original = DatabaseDir::new();
        let stale = original.0.join("plainbase.db");
        std::fs::write(&stale, b"aborted run").unwrap();
        let fresh = DatabaseDir::prepare(original.0.clone());
        assert!(!fresh.0.join("plainbase.db").exists());
    }

    impl Drop for DatabaseDir {
        fn drop(&mut self) {
            // A leftover temp directory must not turn a finished test into a panic.
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A real app database in `dir`. Its tables come from the DDL that opens each auth `.sq` source (the text before
    /// its first labeled query); the other sources carry SQLDelight imports and `AS <Type>` column annotations that
    /// SQLite refuses, and these tests touch none of their tables.
    fn app_db(dir: &DatabaseDir) -> Arc<AppDb> {
        let path = dir.0.join("plainbase.db");
        Arc::new(AppDb::new(
            move || {
                let connection = Connection::open(&path)?;
                // The pool runs the opener for every new connection; only the first finds the file empty.
                let tables: i64 =
                    connection
                        .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))?;
                if tables == 0 {
                    for (name, first_label) in [
                        ("Users", "insert"),
                        ("SubjectRole", "selectByIdentity"),
                        ("SetupTokens", "insert"),
                        ("Sessions", "insert"),
                        ("ApiTokens", "insert"),
                        ("AuditLog", "insert"),
                    ] {
                        let source = SQL_SOURCES.iter().find(|(n, _)| *n == name).unwrap().1;
                        connection.execute_batch(
                            source.split(&format!("\n{first_label}:")).next().unwrap(),
                        )?;
                    }
                }
                connection.execute_batch("PRAGMA foreign_keys = OFF")?;
                Ok(connection)
            },
            Duration::from_millis(3000),
        ))
    }

    fn sqlite_session_service(db: &Arc<AppDb>) -> SessionService {
        SessionService::new(
            Arc::new(SessionTokenMinter::default()),
            Arc::new(TokenHasher),
            Arc::new(SqlDelightSessionRepository::new(Arc::clone(db))),
            Arc::new(SystemClock),
        )
    }

    /// Kotlin's fast test parameters (m=256 KiB, t=1); the rest are the production defaults.
    fn fast_argon2() -> Arc<dyn PasswordHasher> {
        Arc::new(Argon2PasswordHasher::with_params(256, 1, 1, 16, 32).unwrap())
    }

    /// Kotlin's `setupServiceFixture`: the real setup service over the store.
    fn setup_service_fixture(db: &Arc<AppDb>) -> Arc<SetupService> {
        let transactions: Arc<dyn TransactionRunner> = db.clone();
        Arc::new(SetupService::new(SetupServicePorts {
            minter: Arc::new(SetupTokenMinter::default()),
            hasher: Arc::new(TokenHasher),
            setup_tokens: Arc::new(SqlDelightSetupTokenRepository::new(Arc::clone(db))),
            users: Arc::new(SqlDelightUserRepository::new(Arc::clone(db))),
            sessions: Arc::new(sqlite_session_service(db)),
            password_hasher: fast_argon2(),
            id_provider: Arc::new(UuidV7IdProvider),
            transactions,
            clock: Arc::new(SystemClock),
        }))
    }

    /// Kotlin's `facade(db, sessionService)` over the real store. Kotlin mocks the policy, roles, tokens and audit; here an
    /// auth-off policy runs the real gate over the store's role, token and audit repositories.
    fn sqlite_facade(
        db: &Arc<AppDb>,
        sessions: Arc<SessionService>,
        transactions: Arc<dyn TransactionRunner>,
    ) -> GuardedAdminFacade {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let id_provider: Arc<dyn IdProvider> = Arc::new(UuidV7IdProvider);
        let roles = Arc::new(SqlDelightRoleRepository::new(Arc::clone(db)));
        let api_tokens = Arc::new(SqlDelightApiTokenRepository::new(Arc::clone(db)));
        let audit = Arc::new(SqlDelightAuditRepository::new(Arc::clone(db)));
        GuardedAdminFacade::new(GuardedAdminFacadePorts {
            policy: Arc::new(PolicyService::new(
                roles.clone(),
                api_tokens.clone(),
                audit.clone(),
                id_provider.clone(),
                clock.clone(),
                false,
                |_| true,
            )),
            users: Arc::new(SqlDelightUserRepository::new(Arc::clone(db))),
            roles,
            setup: setup_service_fixture(db),
            sessions,
            password_hasher: fast_argon2(),
            id_provider,
            transactions,
            clock: clock.clone(),
            tokens: Arc::new(ApiTokenService::new(
                Arc::new(ApiTokenMinter::default()),
                Arc::new(TokenHasher),
                api_tokens,
                clock,
            )),
            audit,
        })
    }

    #[test]
    fn create_user_returns_internal_after_auditing_manage_when_hash_fails()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = DatabaseDir::new();
        let db = app_db(&dir);
        let mut facade = sqlite_facade(&db, Arc::new(sqlite_session_service(&db)), db.clone());
        let audit = Arc::clone(&facade.ports.audit);
        let failure = CredentialError::Random("injected salt failure".to_owned());
        let hash_failure = failure.clone();
        let hasher = Argon2PasswordHasher::with_params(256, 1, 1, 16, 32)?.with_random(move |_| {
            assert!(matches!(audit.recent(-1).as_deref(), Ok([entry])
                if entry.action == "MANAGE" && entry.resource == "admin" && entry.decision == "allowed"));
            Err(hash_failure.clone())
        });
        facade.ports.password_hasher = Arc::new(hasher);

        let result = facade.create_user(&admin(), "fresh", None, Role::Editor);

        assert!(
            matches!(&result, Err(ServiceError::Internal(cause))
            if cause.downcast_ref::<CredentialError>() == Some(&failure)),
            "{result:?}"
        );
        assert!(facade.ports.users.all()?.is_empty());
        assert_eq!(facade.ports.audit.recent(-1)?.len(), 1);
        Ok(())
    }

    /// Creates `alice` through the bootstrap token, as Kotlin's tests do, and returns her id.
    fn bootstrap_alice(db: &Arc<AppDb>) -> String {
        let setup = setup_service_fixture(db);
        let token = setup.mint_bootstrap_token().unwrap();
        let password: Vec<u16> = "pw".encode_utf16().collect();
        match setup
            .consume_bootstrap(&token.plaintext, "alice", &password)
            .unwrap()
        {
            BootstrapOutcome::Created { user_id } => user_id,
            outcome => panic!("the bootstrap token must create alice, got {outcome:?}"),
        }
    }

    /// Runs each body in the store's real transaction, handing it a [`ThrowingRevokeRepo`] over that transaction's unit of
    /// work.
    // The JVM server injects this failure through a held repository on its thread-local transaction connection.
    // Here the facade revokes through the unit of work's sessions, so inject the fault into the runner's scope;
    // a decorated held repository would never be called.
    struct ThrowingRevokeRunner(Arc<AppDb>);

    impl TransactionRunner for ThrowingRevokeRunner {
        fn run(&self, body: TransactionBody<'_>) -> Result<(), StoreError> {
            self.0.run(Box::new(|uow| body(&ThrowingRevokeRepo(uow))))
        }
    }

    /// Kotlin's `ThrowingRevokeRepo`: sessions whose `revoke_all_for_user` fails, the failure-after-`set_disabled`
    /// injection point. Everything else delegates to the transaction's own repositories.
    struct ThrowingRevokeRepo<'a>(&'a dyn UnitOfWork);

    impl UnitOfWork for ThrowingRevokeRepo<'_> {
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

    impl SessionRepository for ThrowingRevokeRepo<'_> {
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

    // `authenticate` does not re-read `disabled` per request (its sole gate is the session-row touch), so revocation is
    // the only thing that kills a disabled user's live sessions. Driven over a real SQLite app database so the commit
    // and the rollback are genuine, not faked.
    #[test]
    fn success_disable_sets_the_flag_and_every_pre_existing_session_fails_authenticate_no_valid_session_survives()
     {
        let dir = DatabaseDir::new();
        let db = app_db(&dir);
        let users = SqlDelightUserRepository::new(Arc::clone(&db));
        let session_service = Arc::new(sqlite_session_service(&db));
        let user_id = bootstrap_alice(&db);
        let s1 = session_service.create(&user_id).unwrap();
        let s2 = session_service.create(&user_id).unwrap();
        assert!(
            session_service
                .authenticate(&s1.plaintext)
                .unwrap()
                .is_some()
        );
        assert!(
            session_service
                .authenticate(&s2.plaintext)
                .unwrap()
                .is_some()
        );

        let facade = sqlite_facade(&db, Arc::clone(&session_service), db.clone());
        assert!(facade.disable_user(&admin(), &user_id).unwrap());

        assert!(users.find_by_id(&user_id).unwrap().unwrap().disabled);
        assert!(
            session_service
                .authenticate(&s1.plaintext)
                .unwrap()
                .is_none()
        );
        assert!(
            session_service
                .authenticate(&s2.plaintext)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rollback_a_failure_after_set_disabled_leaves_the_user_still_enabled_and_sessions_still_valid_all_or_nothing()
     {
        let dir = DatabaseDir::new();
        let db = app_db(&dir);
        let users = SqlDelightUserRepository::new(Arc::clone(&db));
        // The session service that seeds and later verifies is the real one; the facade's runner hands its body a
        // session view whose revoke fails, so the second write inside the transaction fails after `set_disabled` ran.
        let real_session_service = Arc::new(sqlite_session_service(&db));
        let user_id = bootstrap_alice(&db);
        let s1 = real_session_service.create(&user_id).unwrap();
        assert!(
            real_session_service
                .authenticate(&s1.plaintext)
                .unwrap()
                .is_some()
        );

        let throwing = Arc::new(ThrowingRevokeRunner(Arc::clone(&db)));
        let failure = sqlite_facade(&db, Arc::clone(&real_session_service), throwing)
            .disable_user(&admin(), &user_id)
            .unwrap_err();
        assert!(matches!(failure, ServiceError::Internal(_)));
        assert_eq!(failure.to_string(), "injected revoke failure");

        // The transaction rolled back: still enabled, and the pre-existing session still authenticates (intact).
        assert!(!users.find_by_id(&user_id).unwrap().unwrap().disabled);
        assert!(
            real_session_service
                .authenticate(&s1.plaintext)
                .unwrap()
                .is_some()
        );
    }
}
