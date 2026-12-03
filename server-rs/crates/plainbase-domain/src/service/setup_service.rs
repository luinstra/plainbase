//! Port of `server/src/main/kotlin/com/plainbase/domain/service/SetupService.kt`.

use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;

use crate::compat::Clock;
use crate::principal::{
    HashCookie, MintedSetupToken, PasswordHasher, SetupTokenMinter, TokenSecretHasher,
};
use crate::repository::{
    Role, SetupTokenPurpose, SetupTokenRepository, SetupTokenRow, StoreError, TransactionRunner,
    UserInsertError, UserRepository, UserRow,
};
use crate::service::{IdProvider, SessionService};

/// Setup and reset tokens are short-lived and single-use (default 24h): enough to convey out of band, not to linger.
const DEFAULT_TOKEN_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// The setup-token and reset machinery: first-admin bootstrap, admin-issued reset, and the self-service password
/// change, all timestamps on the injectable [`Clock`]. The bootstrap is ONE atomic transaction (kills the
/// count-then-insert TOCTOU); every password change or reset REVOKES ALL of the user's sessions (the force-re-login).
/// Pure domain: the BUILTIN-mode gate and the CLI and route surface live above.
#[derive(Debug)]
pub struct SetupService {
    ports: SetupServicePorts,
    token_ttl: Duration,
}

/// What [`SetupService::new`] wires together. Kotlin's named constructor arguments become fields here, because that
/// many positional parameters fail the `too_many_arguments` lint.
///
/// Kotlin also takes a `RoleRepository`. Its one use is the ADMIN grant inside the bootstrap transaction, which reaches
/// roles through the unit of work, so there is no field for it.
pub struct SetupServicePorts {
    pub minter: Arc<dyn SetupTokenMinter>,
    pub hasher: Arc<dyn TokenSecretHasher>,
    pub setup_tokens: Arc<dyn SetupTokenRepository + Send + Sync>,
    pub users: Arc<dyn UserRepository + Send + Sync>,
    pub sessions: Arc<SessionService>,
    pub password_hasher: Arc<dyn PasswordHasher>,
    pub id_provider: Arc<dyn IdProvider>,
    pub transactions: Arc<dyn TransactionRunner>,
    pub clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for SetupServicePorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SetupServicePorts").finish_non_exhaustive()
    }
}

impl SetupService {
    /// A service with the default 24h token TTL.
    pub fn new(ports: SetupServicePorts) -> Self {
        Self {
            ports,
            token_ttl: DEFAULT_TOKEN_TTL,
        }
    }

    /// Replaces the token TTL, Kotlin's `tokenTtl` argument.
    pub fn with_token_ttl(self, token_ttl: Duration) -> Self {
        Self { token_ttl, ..self }
    }

    /// Mints a BOOTSTRAP setup token (no user yet), hashed at rest; returns the plaintext ONCE (the CLI surfaces it).
    // Repository failures propagate through token minting to the admin command, which reports
    // `admin: unexpected failure`.
    pub fn mint_bootstrap_token(&self) -> Result<MintedSetupToken, StoreError> {
        self.mint_token(SetupTokenPurpose::Bootstrap, None)
    }

    /// Consumes a bootstrap token to create the first admin, in ONE transaction: the token's purpose MUST be BOOTSTRAP.
    /// The shared `setup_tokens` table also holds RESET tokens (admin-issued for any user, any role), and without this
    /// check a RESET token would mint a brand-new ADMIN (privilege escalation). Then atomically mark it used (iff it
    /// returns true the token was unused and unexpired, else [`BootstrapOutcome::TokenInvalid`]), insert the user
    /// (argon2-hashed password), and grant `builtin/<id>=ADMIN`. The purpose check, the mark-first conditional and the
    /// single transaction are what kill both the cross-purpose escalation and the count-then-insert TOCTOU: the token's
    /// single-use consume IS the gate, never an "is the DB empty?" check. The caller owns and zeroes `password`.
    ///
    /// The CHEAP token pre-check (hash, lookup, purpose, expiry, unused) runs BEFORE the expensive argon2 password hash:
    /// the public `/setup/consume` endpoint is not behind the login rate limiter, so an attacker POSTing bogus tokens
    /// must not force an argon2 per request. The pre-check is only an optimization: the ATOMIC `mark_used` inside the
    /// transaction remains the authority (single-use and purpose-bound), so a token racing valid between the pre-check
    /// and the transaction is still admitted exactly once.
    // Repository failures propagate after the setup route zeroes the password; HTTP answers 500 `internal_error`.
    pub fn consume_bootstrap(
        &self,
        raw_token: &str,
        username: &str,
        password: &[u16],
    ) -> Result<BootstrapOutcome, StoreError> {
        let now = self.ports.clock.now();
        let token_hash = self.ports.hasher.hash_cookie(raw_token);
        if !self.looks_consumable(&token_hash, SetupTokenPurpose::Bootstrap, now)? {
            return Ok(BootstrapOutcome::TokenInvalid);
        }
        let password_hash = self
            .ports
            .password_hasher
            .hash(password)
            .map_err(StoreError::credential)?;
        // A duplicate username comes back from `insert` as `Err(DuplicateUsername)`. It stays an `Err` OUT of the
        // transaction so `mark_used` rolls back too (the token is NOT burned; the admin retries with a free name), and
        // only then maps to the 409 outcome here (the class: every `insert` path maps the unique violation).
        // Only the repositories supplied by `uow` join this transaction; held repositories do not.
        // The JVM server instead joins its token, user and role repositories through a thread-local connection.
        let consumed = self.ports.transactions.in_transaction(|uow| {
            let row = uow.setup_tokens().find_by_token_hash(&token_hash)?;
            if row.is_none_or(|row| row.purpose != SetupTokenPurpose::Bootstrap) {
                return Ok(BootstrapOutcome::TokenInvalid);
            }
            if !uow.setup_tokens().mark_used(&token_hash, now)? {
                return Ok(BootstrapOutcome::TokenInvalid);
            }
            let user_id = self.ports.id_provider.next().value();
            uow.users().insert(UserRow {
                id: user_id.clone(),
                username: username.to_owned(),
                password_hash,
                display_name: None,
                disabled: false,
                created_at: now,
                updated_at: now,
            })?;
            uow.roles()
                .upsert(SessionService::BUILTIN_ISSUER, &user_id, Role::Admin, now)?;
            Ok(BootstrapOutcome::Created { user_id })
        });
        // Map duplicate usernames only after the transaction rolls back. Any other failure, including a failed
        // rollback, propagates as a store error.
        match consumed {
            Ok(outcome) => Ok(outcome),
            Err(UserInsertError::DuplicateUsername { .. }) => Ok(BootstrapOutcome::UsernameExists),
            Err(UserInsertError::Store(failure)) => Err(failure),
        }
    }

    /// Self-service change: verify `current` against the stored hash FIRST; on success set the new hash THEN revoke ALL
    /// the user's sessions (force re-login). A wrong current password leaves the hash and sessions untouched. A
    /// concurrent change or reset that lands during the verify window is detected by an in-transaction hash-drift
    /// re-read and reported as [`ChangeOutcome::WrongCurrentPassword`] (the stale proof loses, the newer hash is never
    /// clobbered). The caller owns and zeroes both arrays.
    // Repository failures propagate after the setup route zeroes both passwords; HTTP answers 500 `internal_error`.
    pub fn change_password(
        &self,
        user_id: &str,
        current: &[u16],
        new: &[u16],
    ) -> Result<ChangeOutcome, StoreError> {
        let Some(user) = self.ports.users.find_by_id(user_id)? else {
            return Ok(ChangeOutcome::UserNotFound);
        };
        if !self
            .ports
            .password_hasher
            .verify(current, &user.password_hash)
            .map_err(StoreError::credential)?
        {
            return Ok(ChangeOutcome::WrongCurrentPassword);
        }
        // argon2 OUTSIDE the transaction (keeps BEGIN IMMEDIATE's write lock short)
        let new_hash = self
            .ports
            .password_hasher
            .hash(new)
            .map_err(StoreError::credential)?;
        // The hash update and the revoke-all are ONE transaction: a crash between them would leave the new password
        // active but the old sessions un-revoked (a stolen session surviving a password change). Re-read inside the
        // transaction so a concurrent delete is reported, not silently mis-reported as Changed.
        // Only `uow`'s user and session repositories join this transaction; held repositories do not.
        // The JVM server joins them through a thread-local connection.
        self.ports.transactions.in_transaction(|uow| {
            let Some(fresh) = uow.users().find_by_id(user_id)? else {
                return Ok(ChangeOutcome::UserNotFound);
            };
            // Hash-drift guard (same class as the login one): a change or reset that committed during the argon2 verify
            // window already won; the `current` proof was verified against a now-stale hash. Treat the stale proof as a
            // wrong current password rather than clobbering the newer hash. Both are server-side stored hashes (no
            // attacker secret), so plain `!=` is correct: do NOT route this through the password hasher.
            if fresh.password_hash != user.password_hash {
                return Ok(ChangeOutcome::WrongCurrentPassword);
            }
            uow.users()
                .set_password_hash(user_id, &new_hash, self.ports.clock.now())?;
            self.ports
                .sessions
                .revoke_all_for_user_in(uow.sessions(), user_id)?;
            Ok(ChangeOutcome::Changed)
        })
    }

    /// Admin-issued reset: mint a RESET token for `user_id` AND revoke the user's sessions on issue (an admin reset is a
    /// suspected compromise). Returns `None` when the user is unknown.
    // Token insertion and session revocation are separate operations, so a failed revocation leaves the token
    // inserted. The admin facade propagates either failure from create-user and reset-user calls;
    // HTTP answers 500 `internal_error`.
    pub fn mint_reset_token(&self, user_id: &str) -> Result<Option<MintedSetupToken>, StoreError> {
        if self.ports.users.find_by_id(user_id)?.is_none() {
            return Ok(None);
        }
        let minted = self.mint_token(SetupTokenPurpose::Reset, Some(user_id))?;
        self.ports.sessions.revoke_all_for_user(user_id)?;
        Ok(Some(minted))
    }

    /// Consumes a reset token: atomically mark it used (single-use), set the new hash for the token's `user_id`, then
    /// revoke ALL the user's sessions. The caller owns and zeroes `new_password`.
    ///
    /// Like [`consume_bootstrap`](Self::consume_bootstrap), the CHEAP token pre-check runs BEFORE the argon2 hash: the
    /// public `/setup/consume` reset path must not force an argon2 per bogus token. The atomic `mark_used` in the
    /// transaction stays the authority.
    ///
    /// No hash-drift guard here (unlike login and [`change_password`](Self::change_password)): a reset proves no
    /// current password; it is authorized solely by the single-use token, whose atomic `mark_used` already serializes
    /// consumers. An admin reset is a suspected-compromise override and is meant to WIN over a racing self-service
    /// change, so writing the reset hash over a hash that drifted under it is the intended outcome, not a race to
    /// defend against.
    // Repository failures propagate after the setup route zeroes the password; HTTP answers 500 `internal_error`.
    pub fn consume_reset(
        &self,
        raw_token: &str,
        new_password: &[u16],
    ) -> Result<ResetOutcome, StoreError> {
        let now = self.ports.clock.now();
        let token_hash = self.ports.hasher.hash_cookie(raw_token);
        if !self.looks_consumable(&token_hash, SetupTokenPurpose::Reset, now)? {
            return Ok(ResetOutcome::TokenInvalid);
        }
        let new_hash = self
            .ports
            .password_hasher
            .hash(new_password)
            .map_err(StoreError::credential)?;
        // Only `uow`'s token, user and session repositories join this transaction; held repositories do not.
        // The JVM server joins them through a thread-local connection.
        self.ports.transactions.in_transaction(|uow| {
            let row = uow.setup_tokens().find_by_token_hash(&token_hash)?;
            // A RESET row without a user is refused before `mark_used`, so the token is not burned.
            let Some(user_id) = row
                .filter(|row| row.purpose == SetupTokenPurpose::Reset)
                .and_then(|row| row.user_id)
            else {
                return Ok(ResetOutcome::TokenInvalid);
            };
            if !uow.setup_tokens().mark_used(&token_hash, now)? {
                return Ok(ResetOutcome::TokenInvalid);
            }
            uow.users().set_password_hash(&user_id, &new_hash, now)?;
            self.ports
                .sessions
                .revoke_all_for_user_in(uow.sessions(), &user_id)?;
            Ok(ResetOutcome::Reset { user_id })
        })
    }

    /// The CHEAP pre-check: a token by `token_hash` exists, has the expected `purpose`, is unused, and is unexpired at
    /// `now`, matching the atomic `mark_used` guard (`used_at IS NULL AND expires_at > now`). Not the authority (that is
    /// the atomic [`SetupTokenRepository::mark_used`] in the transaction): it only avoids the argon2 hash for an
    /// obviously-bad token before the real consume.
    fn looks_consumable(
        &self,
        token_hash: &[u8],
        purpose: SetupTokenPurpose,
        now: OffsetDateTime,
    ) -> Result<bool, StoreError> {
        let Some(row) = self.ports.setup_tokens.find_by_token_hash(token_hash)? else {
            return Ok(false);
        };
        Ok(row.purpose == purpose && row.used_at.is_none() && row.expires_at > now)
    }

    fn mint_token(
        &self,
        purpose: SetupTokenPurpose,
        user_id: Option<&str>,
    ) -> Result<MintedSetupToken, StoreError> {
        let minted = self.ports.minter.mint().map_err(StoreError::credential)?;
        let now = self.ports.clock.now();
        self.ports.setup_tokens.insert(SetupTokenRow {
            token_hash: minted.token_hash.to_vec(),
            purpose,
            user_id: user_id.map(str::to_owned),
            created_at: now,
            // The JVM server can represent 9999-12-31T23:59:59Z plus one day as +10000-01-01T23:59:59Z
            // (kotlin-stdlib 2.4.20), while this addition panics beyond year 9999. Production HTTP and admin
            // callers use the system clock and 24h default, so only a clock within a day of year 10000 reaches it.
            expires_at: now + self.token_ttl,
            used_at: None,
        })?;
        Ok(minted)
    }
}

/// The outcome of [`SetupService::consume_bootstrap`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BootstrapOutcome {
    /// The first admin was created; `user_id` is the new builtin user id (also its `external_id`).
    Created { user_id: String },
    /// The chosen username is already taken: the `users.username UNIQUE` violation, mapped to 409 (never a 500).
    UsernameExists,
    /// The token was unknown, already used, or expired: the single-use consume failed.
    TokenInvalid,
}

/// The outcome of [`SetupService::change_password`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeOutcome {
    Changed,
    WrongCurrentPassword,
    UserNotFound,
}

/// The outcome of [`SetupService::consume_reset`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ResetOutcome {
    Reset { user_id: String },
    TokenInvalid,
}

#[cfg(test)]
pub(super) mod tests {
    //! Besides this file's tests, the in-test fakes that the `session_service` and `login_service` tests share, as the
    //! Kotlin tests share `setupServiceFixture`. [`FakeStore`] stands in for the app database (the Kotlin tests run on
    //! in-memory SQLite); the fake minters and hashers stand in for the security adapters, none of which is ported.

    use std::cell::RefCell;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread::{self, ThreadId};

    use sha2::{Digest, Sha256};

    use super::*;
    use crate::compat::SystemClock;
    use crate::principal::{CredentialError, MintedSession, SessionTokenMinter};
    use crate::repository::{
        RoleRepository, SessionRepository, SessionRow, SubjectRoleRow, TransactionBody, UnitOfWork,
        UserMeta,
    };
    use crate::service::{ServiceError, UuidV7IdProvider};

    /// The app database's auth tables. `SetupTokenRow` and `SessionRow` derive nothing, so their fields live in records.
    #[derive(Clone, Default)]
    pub(crate) struct State {
        users: Vec<UserRow>,
        roles: Vec<SubjectRoleRow>,
        setup_tokens: Vec<TokenRecord>,
        sessions: Vec<SessionRecord>,
    }

    #[derive(Clone)]
    struct TokenRecord {
        token_hash: Vec<u8>,
        purpose: SetupTokenPurpose,
        user_id: Option<String>,
        created_at: OffsetDateTime,
        expires_at: OffsetDateTime,
        used_at: Option<OffsetDateTime>,
    }

    impl TokenRecord {
        fn of(row: SetupTokenRow) -> Self {
            Self {
                token_hash: row.token_hash,
                purpose: row.purpose,
                user_id: row.user_id,
                created_at: row.created_at,
                expires_at: row.expires_at,
                used_at: row.used_at,
            }
        }

        fn row(&self) -> SetupTokenRow {
            let record = self.clone();
            SetupTokenRow {
                token_hash: record.token_hash,
                purpose: record.purpose,
                user_id: record.user_id,
                created_at: record.created_at,
                expires_at: record.expires_at,
                used_at: record.used_at,
            }
        }
    }

    #[derive(Clone)]
    struct SessionRecord {
        token_hash: Vec<u8>,
        user_id: String,
        csrf_token: Vec<u8>,
        created_at: OffsetDateTime,
        idle_expires_at: OffsetDateTime,
        absolute_expires_at: OffsetDateTime,
        revoked_at: Option<OffsetDateTime>,
    }

    impl SessionRecord {
        fn of(row: SessionRow) -> Self {
            Self {
                token_hash: row.token_hash,
                user_id: row.user_id,
                csrf_token: row.csrf_token,
                created_at: row.created_at,
                idle_expires_at: row.idle_expires_at,
                absolute_expires_at: row.absolute_expires_at,
                revoked_at: row.revoked_at,
            }
        }

        fn row(&self) -> SessionRow {
            let record = self.clone();
            SessionRow {
                token_hash: record.token_hash,
                user_id: record.user_id,
                csrf_token: record.csrf_token,
                created_at: record.created_at,
                idle_expires_at: record.idle_expires_at,
                absolute_expires_at: record.absolute_expires_at,
                revoked_at: record.revoked_at,
            }
        }
    }

    /// One view of the state: the committed state (bare calls) or one transaction's copy (a body's scope).
    pub(crate) trait Access {
        fn read<T>(&self, f: impl FnOnce(&State) -> T) -> Result<T, StoreError>;
        fn write<T>(&self, f: impl FnOnce(&mut State) -> T) -> Result<T, StoreError>;
    }

    /// The app database in memory, one transaction at a time as `BEGIN IMMEDIATE` allows. A body works on a copy of the
    /// committed state that replaces it only when the body commits, so a rolled-back body leaves nothing behind and a
    /// rollback test cannot pass vacuously. Bare calls see committed state only, and a bare write waits for an open
    /// transaction on another thread. A bare call or a nested transaction on the thread that holds the open transaction
    /// fails, as the store refuses a same-thread checkout. Timestamps are compared at full precision; the store keeps
    /// epoch milliseconds, and every instant a test sets is a whole millisecond.
    #[derive(Default)]
    pub(crate) struct FakeStore {
        committed: Mutex<State>,
        writer: Mutex<()>,
        holder: Mutex<Option<ThreadId>>,
        begins: AtomicUsize,
        decisions: Mutex<Vec<bool>>,
    }

    impl FakeStore {
        pub(crate) fn new() -> Arc<Self> {
            Arc::default()
        }

        /// How many transactions have begun.
        pub(crate) fn begins(&self) -> usize {
            self.begins.load(Ordering::SeqCst)
        }

        /// Each transaction's commit decision in order: true committed, false rolled back.
        pub(crate) fn decisions(&self) -> Vec<bool> {
            self.decisions.lock().unwrap().clone()
        }

        /// Whether the calling thread holds an open transaction.
        pub(crate) fn holds_transaction(&self) -> bool {
            *self.holder.lock().unwrap() == Some(thread::current().id())
        }

        /// The user id of every committed session row, in insertion order.
        pub(crate) fn session_user_ids(&self) -> Vec<String> {
            let state = self.committed.lock().unwrap();
            state
                .sessions
                .iter()
                .map(|session| session.user_id.clone())
                .collect()
        }

        fn refuse_inside(&self) -> Result<(), StoreError> {
            if self.holds_transaction() {
                return Err(StoreError::new(
                    "a bare repository call on the thread that holds the open transaction",
                ));
            }
            Ok(())
        }
    }

    impl Access for FakeStore {
        fn read<T>(&self, f: impl FnOnce(&State) -> T) -> Result<T, StoreError> {
            self.refuse_inside()?;
            Ok(f(&self.committed.lock().unwrap()))
        }

        fn write<T>(&self, f: impl FnOnce(&mut State) -> T) -> Result<T, StoreError> {
            self.refuse_inside()?;
            let _writer = self.writer.lock().unwrap();
            Ok(f(&mut self.committed.lock().unwrap()))
        }
    }

    impl TransactionRunner for FakeStore {
        fn run(&self, body: TransactionBody<'_>) -> Result<(), StoreError> {
            self.refuse_inside()?;
            let _writer = self.writer.lock().unwrap();
            self.begins.fetch_add(1, Ordering::SeqCst);
            let scope = FakeScope(RefCell::new(self.committed.lock().unwrap().clone()));
            *self.holder.lock().unwrap() = Some(thread::current().id());
            let commit = body(&scope);
            *self.holder.lock().unwrap() = None;
            self.decisions.lock().unwrap().push(commit);
            if commit {
                *self.committed.lock().unwrap() = scope.0.into_inner();
            }
            Ok(())
        }
    }

    /// The repositories one transaction body sees, over that transaction's copy of the state.
    struct FakeScope(RefCell<State>);

    impl Access for FakeScope {
        fn read<T>(&self, f: impl FnOnce(&State) -> T) -> Result<T, StoreError> {
            Ok(f(&self.0.borrow()))
        }

        fn write<T>(&self, f: impl FnOnce(&mut State) -> T) -> Result<T, StoreError> {
            Ok(f(&mut self.0.borrow_mut()))
        }
    }

    impl UnitOfWork for FakeScope {
        fn users(&self) -> &dyn UserRepository {
            self
        }
        fn roles(&self) -> &dyn RoleRepository {
            self
        }
        fn setup_tokens(&self) -> &dyn SetupTokenRepository {
            self
        }
        fn sessions(&self) -> &dyn SessionRepository {
            self
        }
    }

    // Each method mirrors its query in `Users.sq`, `SubjectRole.sq`, `SetupTokens.sq` or `Sessions.sq`.

    impl<A: Access> UserRepository for A {
        fn insert(&self, row: UserRow) -> Result<(), UserInsertError> {
            self.write(|state| {
                if state.users.iter().any(|user| user.username == row.username) {
                    return Err(UserInsertError::DuplicateUsername {
                        username: row.username,
                    });
                }
                state.users.push(row);
                Ok(())
            })?
        }
        fn find_by_username(&self, username: &str) -> Result<Option<UserRow>, StoreError> {
            self.read(|state| {
                state
                    .users
                    .iter()
                    .find(|user| user.username == username)
                    .cloned()
            })
        }
        fn find_by_id(&self, id: &str) -> Result<Option<UserRow>, StoreError> {
            self.read(|state| state.users.iter().find(|user| user.id == id).cloned())
        }
        fn display_name_by_id(&self, id: &str) -> Result<Option<String>, StoreError> {
            self.read(|state| {
                let user = state.users.iter().find(|user| user.id == id);
                user.and_then(|user| user.display_name.clone())
            })
        }
        fn set_password_hash(
            &self,
            id: &str,
            hash: &str,
            at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            self.write(|state| {
                for user in state.users.iter_mut().filter(|user| user.id == id) {
                    user.password_hash = hash.to_owned();
                    user.updated_at = at;
                }
            })
        }
        fn set_disabled(
            &self,
            id: &str,
            disabled: bool,
            at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            self.write(|state| {
                for user in state.users.iter_mut().filter(|user| user.id == id) {
                    user.disabled = disabled;
                    user.updated_at = at;
                }
            })
        }
        fn all(&self) -> Result<Vec<UserMeta>, StoreError> {
            self.read(|state| {
                let mut metas: Vec<UserMeta> = (state.users.iter())
                    .map(|user| UserMeta {
                        id: user.id.clone(),
                        username: user.username.clone(),
                        display_name: user.display_name.clone(),
                        disabled: user.disabled,
                        created_at: user.created_at,
                        updated_at: user.updated_at,
                    })
                    .collect();
                metas.sort_by_key(|meta| meta.created_at);
                metas
            })
        }
        fn count_enabled_admins(&self) -> Result<i64, StoreError> {
            self.read(|state| {
                let admin = |user: &&UserRow| {
                    state.roles.iter().any(|role| {
                        role.issuer == "builtin"
                            && role.external_id == user.id
                            && role.role == Role::Admin
                    })
                };
                state
                    .users
                    .iter()
                    .filter(|user| !user.disabled)
                    .filter(admin)
                    .count() as i64
            })
        }
    }

    impl<A: Access> RoleRepository for A {
        fn role_of(&self, issuer: &str, external_id: &str) -> Result<Option<Role>, StoreError> {
            self.read(|state| {
                let row = state
                    .roles
                    .iter()
                    .find(|row| row.issuer == issuer && row.external_id == external_id);
                row.map(|row| row.role)
            })
        }
        fn upsert(
            &self,
            issuer: &str,
            external_id: &str,
            role: Role,
            at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            self.write(|state| {
                let existing = (state.roles.iter_mut())
                    .find(|row| row.issuer == issuer && row.external_id == external_id);
                match existing {
                    // ON CONFLICT DO UPDATE SET role: the first grant's created_at stays.
                    Some(row) => row.role = role,
                    None => state.roles.push(SubjectRoleRow {
                        issuer: issuer.to_owned(),
                        external_id: external_id.to_owned(),
                        role,
                        created_at: at,
                    }),
                }
            })
        }
        fn all(&self) -> Result<Vec<SubjectRoleRow>, StoreError> {
            self.read(|state| {
                let mut rows = state.roles.clone();
                rows.sort_by_key(|row| row.created_at);
                rows
            })
        }
    }

    impl<A: Access> SetupTokenRepository for A {
        fn insert(&self, row: SetupTokenRow) -> Result<(), StoreError> {
            self.write(|state| state.setup_tokens.push(TokenRecord::of(row)))
        }
        fn find_by_token_hash(
            &self,
            token_hash: &[u8],
        ) -> Result<Option<SetupTokenRow>, StoreError> {
            self.read(|state| {
                let token = state
                    .setup_tokens
                    .iter()
                    .find(|token| token.token_hash == token_hash);
                token.map(TokenRecord::row)
            })
        }
        fn mark_used(&self, token_hash: &[u8], now: OffsetDateTime) -> Result<bool, StoreError> {
            self.write(|state| {
                let live = state.setup_tokens.iter_mut().find(|token| {
                    token.token_hash == token_hash
                        && token.used_at.is_none()
                        && token.expires_at > now
                });
                live.map(|token| token.used_at = Some(now)).is_some()
            })
        }
        fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError> {
            self.write(|state| {
                (state.setup_tokens)
                    .retain(|token| token.used_at.is_none() && token.expires_at > now)
            })
        }
    }

    impl<A: Access> SessionRepository for A {
        fn insert(&self, row: SessionRow) -> Result<(), StoreError> {
            self.write(|state| state.sessions.push(SessionRecord::of(row)))
        }
        fn find_by_token_hash(&self, token_hash: &[u8]) -> Result<Option<SessionRow>, StoreError> {
            self.read(|state| {
                let session = state
                    .sessions
                    .iter()
                    .find(|session| session.token_hash == token_hash);
                session.map(SessionRecord::row)
            })
        }
        fn touch_if_active(
            &self,
            token_hash: &[u8],
            now: OffsetDateTime,
            idle_ttl: std::time::Duration,
        ) -> Result<bool, StoreError> {
            self.write(|state| {
                let active = state.sessions.iter_mut().find(|session| {
                    session.token_hash == token_hash
                        && session.revoked_at.is_none()
                        && session.absolute_expires_at > now
                        && session.idle_expires_at > now
                });
                active
                    .map(|session| session.idle_expires_at = now + idle_ttl)
                    .is_some()
            })
        }
        fn revoke_by_token_hash(
            &self,
            token_hash: &[u8],
            at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            self.write(|state| {
                for session in state
                    .sessions
                    .iter_mut()
                    .filter(|session| session.token_hash == token_hash)
                {
                    session.revoked_at = Some(at);
                }
            })
        }
        fn revoke_all_for_user(&self, user_id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
            self.write(|state| {
                let active = |session: &&mut SessionRecord| {
                    session.user_id == user_id && session.revoked_at.is_none()
                };
                for session in state.sessions.iter_mut().filter(active) {
                    session.revoked_at = Some(at);
                }
            })
        }
        fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError> {
            self.write(|state| {
                state.sessions.retain(|session| {
                    session.revoked_at.is_none()
                        && session.idle_expires_at > now
                        && session.absolute_expires_at > now
                })
            })
        }
    }

    /// A replacement for `find_by_id`, given the repository it stands in front of.
    pub(crate) type FindById =
        Arc<dyn Fn(&dyn UserRepository, &str) -> Result<Option<UserRow>, StoreError> + Send + Sync>;

    /// Fault injection under a unit of work, the `FailingRevoke` pattern of the runner tests: wraps the store's runner
    /// and hands each body a scope whose `users().find_by_id` answers through `find_by_id` and whose
    /// `sessions().revoke_all_for_user` fails when `fail_revoke_all` is set. A service's held repositories, which the
    /// joined calls never reach, are untouched.
    pub(crate) struct Injecting {
        pub(crate) store: Arc<FakeStore>,
        pub(crate) find_by_id: Option<FindById>,
        pub(crate) fail_revoke_all: bool,
    }

    impl TransactionRunner for Injecting {
        fn run(&self, body: TransactionBody<'_>) -> Result<(), StoreError> {
            self.store.run(Box::new(|uow| {
                body(&InjectedScope {
                    inner: uow,
                    plan: self,
                })
            }))
        }
    }

    struct InjectedScope<'a> {
        inner: &'a dyn UnitOfWork,
        plan: &'a Injecting,
    }

    impl UnitOfWork for InjectedScope<'_> {
        fn users(&self) -> &dyn UserRepository {
            self
        }
        fn roles(&self) -> &dyn RoleRepository {
            self.inner.roles()
        }
        fn setup_tokens(&self) -> &dyn SetupTokenRepository {
            self.inner.setup_tokens()
        }
        fn sessions(&self) -> &dyn SessionRepository {
            self
        }
    }

    impl UserRepository for InjectedScope<'_> {
        fn insert(&self, row: UserRow) -> Result<(), UserInsertError> {
            self.inner.users().insert(row)
        }
        fn find_by_username(&self, username: &str) -> Result<Option<UserRow>, StoreError> {
            self.inner.users().find_by_username(username)
        }
        fn find_by_id(&self, id: &str) -> Result<Option<UserRow>, StoreError> {
            match &self.plan.find_by_id {
                Some(find_by_id) => find_by_id(self.inner.users(), id),
                None => self.inner.users().find_by_id(id),
            }
        }
        fn display_name_by_id(&self, id: &str) -> Result<Option<String>, StoreError> {
            self.inner.users().display_name_by_id(id)
        }
        fn set_password_hash(
            &self,
            id: &str,
            hash: &str,
            at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            self.inner.users().set_password_hash(id, hash, at)
        }
        fn set_disabled(
            &self,
            id: &str,
            disabled: bool,
            at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            self.inner.users().set_disabled(id, disabled, at)
        }
        fn all(&self) -> Result<Vec<UserMeta>, StoreError> {
            self.inner.users().all()
        }
        fn count_enabled_admins(&self) -> Result<i64, StoreError> {
            self.inner.users().count_enabled_admins()
        }
    }

    impl SessionRepository for InjectedScope<'_> {
        fn insert(&self, row: SessionRow) -> Result<(), StoreError> {
            self.inner.sessions().insert(row)
        }
        fn find_by_token_hash(&self, token_hash: &[u8]) -> Result<Option<SessionRow>, StoreError> {
            self.inner.sessions().find_by_token_hash(token_hash)
        }
        fn touch_if_active(
            &self,
            token_hash: &[u8],
            now: OffsetDateTime,
            idle_ttl: std::time::Duration,
        ) -> Result<bool, StoreError> {
            self.inner
                .sessions()
                .touch_if_active(token_hash, now, idle_ttl)
        }
        fn revoke_by_token_hash(
            &self,
            token_hash: &[u8],
            at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            self.inner.sessions().revoke_by_token_hash(token_hash, at)
        }
        fn revoke_all_for_user(&self, user_id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
            if self.plan.fail_revoke_all {
                return Err(StoreError::new("injected revoke failure"));
            }
            self.inner.sessions().revoke_all_for_user(user_id, at)
        }
        fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError> {
            self.inner.sessions().prune(now)
        }
    }

    /// A held user repository over the store's bare view whose `find_by_id` answers through `find_by_id`.
    pub(crate) struct HeldUsers {
        pub(crate) store: Arc<FakeStore>,
        pub(crate) find_by_id: FindById,
    }

    impl HeldUsers {
        fn bare(&self) -> &dyn UserRepository {
            &*self.store
        }
    }

    impl UserRepository for HeldUsers {
        fn insert(&self, row: UserRow) -> Result<(), UserInsertError> {
            self.bare().insert(row)
        }
        fn find_by_username(&self, username: &str) -> Result<Option<UserRow>, StoreError> {
            self.bare().find_by_username(username)
        }
        fn find_by_id(&self, id: &str) -> Result<Option<UserRow>, StoreError> {
            (self.find_by_id)(self.bare(), id)
        }
        fn display_name_by_id(&self, id: &str) -> Result<Option<String>, StoreError> {
            self.bare().display_name_by_id(id)
        }
        fn set_password_hash(
            &self,
            id: &str,
            hash: &str,
            at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            self.bare().set_password_hash(id, hash, at)
        }
        fn set_disabled(
            &self,
            id: &str,
            disabled: bool,
            at: OffsetDateTime,
        ) -> Result<(), StoreError> {
            self.bare().set_disabled(id, disabled, at)
        }
        fn all(&self) -> Result<Vec<UserMeta>, StoreError> {
            self.bare().all()
        }
        fn count_enabled_admins(&self) -> Result<i64, StoreError> {
            self.bare().count_enabled_admins()
        }
    }

    pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
        let digest = Sha256::digest(bytes);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    }

    /// One counter for every fake minter, so two services sharing a store never mint the same token, as the CSPRNG
    /// minters never do.
    static MINTS: AtomicUsize = AtomicUsize::new(0);

    /// Unique plaintexts; the stored hash is the SHA-256 of the plaintext, as the production minter computes it, so
    /// `hash_cookie` finds the row.
    pub(crate) struct FakeSessionMinter;

    impl SessionTokenMinter for FakeSessionMinter {
        fn mint(&self) -> Result<MintedSession, CredentialError> {
            let n = MINTS.fetch_add(1, Ordering::SeqCst);
            let plaintext = format!("session-{n}");
            Ok(MintedSession {
                token_hash: sha256(plaintext.as_bytes()),
                csrf_token: sha256(format!("csrf-{n}").as_bytes()),
                plaintext,
            })
        }
    }

    /// Unique plaintexts, hashed as [`FakeSessionMinter`] hashes them.
    pub(crate) struct FakeSetupMinter;

    impl SetupTokenMinter for FakeSetupMinter {
        fn mint(&self) -> Result<MintedSetupToken, CredentialError> {
            let plaintext = format!("setup-{}", MINTS.fetch_add(1, Ordering::SeqCst));
            Ok(MintedSetupToken {
                token_hash: sha256(plaintext.as_bytes()),
                plaintext,
            })
        }
    }

    /// Raw SHA-256, as the production `TokenHasher`. Its verify is not constant time; the services here never call it.
    pub(crate) struct Sha256Hasher;

    impl TokenSecretHasher for Sha256Hasher {
        fn hash(&self, secret: &[u8]) -> [u8; 32] {
            sha256(secret)
        }
        fn verify(&self, secret: &[u8], stored_hash: Option<&[u8]>) -> bool {
            stored_hash == Some(&sha256(secret)[..])
        }
    }

    static SALTS: AtomicUsize = AtomicUsize::new(0);

    /// Stands in for the argon2 hasher with a salted encoding, so two hashes of one password differ as PHC strings do.
    /// Counts `hash` calls (Kotlin's `CountingPasswordHasher`), and panics on any call made while the calling thread
    /// holds a transaction on `store`: argon2-class work stays outside every transaction.
    pub(crate) struct FakeArgon2 {
        store: Arc<FakeStore>,
        hashes: AtomicUsize,
    }

    impl FakeArgon2 {
        pub(crate) fn over(store: &Arc<FakeStore>) -> Self {
            Self {
                store: Arc::clone(store),
                hashes: AtomicUsize::new(0),
            }
        }

        pub(crate) fn hashes(&self) -> usize {
            self.hashes.load(Ordering::SeqCst)
        }
    }

    impl PasswordHasher for FakeArgon2 {
        fn hash(&self, plain: &[u16]) -> Result<String, CredentialError> {
            assert!(
                !self.store.holds_transaction(),
                "a password hash inside a transaction"
            );
            self.hashes.fetch_add(1, Ordering::SeqCst);
            Ok(format!(
                "fake${}${plain:?}",
                SALTS.fetch_add(1, Ordering::SeqCst)
            ))
        }
        fn verify(&self, plain: &[u16], encoded: &str) -> Result<bool, CredentialError> {
            assert!(
                !self.store.holds_transaction(),
                "a password verify inside a transaction"
            );
            Ok(encoded.splitn(3, '$').nth(2) == Some(format!("{plain:?}").as_str()))
        }
    }

    /// Kotlin `"pw".toCharArray()`: the UTF-16 units.
    pub(crate) fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// A `SessionService` over the store, as the Kotlin tests build one over a `SqlDelightSessionRepository`.
    pub(crate) fn session_service_over(store: &Arc<FakeStore>) -> SessionService {
        SessionService::new(
            Arc::new(FakeSessionMinter),
            Arc::new(Sha256Hasher),
            Arc::clone(store) as Arc<dyn SessionRepository + Send + Sync>,
            Arc::new(SystemClock),
        )
    }

    /// The production wiring of a `SetupService` over the store and `sessions`, minus HTTP. A test replaces single
    /// fields with struct-update syntax.
    pub(crate) fn ports(
        store: &Arc<FakeStore>,
        sessions: &Arc<SessionService>,
    ) -> SetupServicePorts {
        SetupServicePorts {
            minter: Arc::new(FakeSetupMinter),
            hasher: Arc::new(Sha256Hasher),
            setup_tokens: Arc::clone(store) as Arc<dyn SetupTokenRepository + Send + Sync>,
            users: Arc::clone(store) as Arc<dyn UserRepository + Send + Sync>,
            sessions: Arc::clone(sessions),
            password_hasher: Arc::new(FakeArgon2::over(store)),
            id_provider: Arc::new(UuidV7IdProvider),
            transactions: Arc::clone(store) as Arc<dyn TransactionRunner>,
            clock: Arc::new(SystemClock),
        }
    }

    /// Kotlin `setupServiceFixture`: a real `SetupService` and its `SessionService` over one shared store.
    pub(crate) fn setup_service_fixture(
        store: &Arc<FakeStore>,
    ) -> (SetupService, Arc<SessionService>) {
        let sessions = Arc::new(session_service_over(store));
        (SetupService::new(ports(store, &sessions)), sessions)
    }

    /// Kotlin `setupOver`: a `SetupService` over the store with the `SessionService` the test chooses.
    fn setup_over(store: &Arc<FakeStore>, sessions: &Arc<SessionService>) -> SetupService {
        SetupService::new(ports(store, sessions))
    }

    pub(crate) fn created(outcome: BootstrapOutcome) -> String {
        match outcome {
            BootstrapOutcome::Created { user_id } => user_id,
            other => panic!("expected Created, got {other:?}"),
        }
    }

    // SetupServiceTest.kt

    #[test]
    fn bootstrap_creates_a_user_a_builtin_admin_grant_and_marks_the_token_used()
    -> Result<(), StoreError> {
        let store = FakeStore::new();
        let (setup, _) = setup_service_fixture(&store);
        let roles: &dyn RoleRepository = &*store;
        let users: &dyn UserRepository = &*store;

        let token = setup.mint_bootstrap_token()?;
        let outcome = setup.consume_bootstrap(&token.plaintext, "alice", &units("secret-pw"))?;
        let user_id = created(outcome);

        assert_eq!(
            users.find_by_username("alice")?.expect("alice exists").id,
            user_id
        );
        assert_eq!(roles.role_of("builtin", &user_id)?, Some(Role::Admin));
        assert_eq!(users.count_enabled_admins()?, 1);
        Ok(())
    }

    #[test]
    fn a_second_consume_of_the_same_token_fails_single_use() -> Result<(), StoreError> {
        let store = FakeStore::new();
        let (setup, _) = setup_service_fixture(&store);
        let token = setup.mint_bootstrap_token()?;
        created(setup.consume_bootstrap(&token.plaintext, "alice", &units("pw"))?);
        assert_eq!(
            setup.consume_bootstrap(&token.plaintext, "bob", &units("pw"))?,
            BootstrapOutcome::TokenInvalid
        );
        Ok(())
    }

    #[test]
    fn a_bootstrap_consume_with_an_already_taken_username_username_exists_409_not_a_500_and_the_token_is_not_burned()
    -> Result<(), StoreError> {
        let store = FakeStore::new();
        let (setup, _) = setup_service_fixture(&store);
        let users: &dyn UserRepository = &*store;

        // First admin claims "alice".
        let first = setup.mint_bootstrap_token()?;
        created(setup.consume_bootstrap(&first.plaintext, "alice", &units("pw"))?);

        // A second (valid) bootstrap token consumed with the SAME username surfaces the unique violation as 409, never
        // a raw 500. The username is unchanged and only one admin exists.
        let second = setup.mint_bootstrap_token()?;
        assert_eq!(
            setup.consume_bootstrap(&second.plaintext, "alice", &units("pw"))?,
            BootstrapOutcome::UsernameExists
        );
        assert_eq!(users.count_enabled_admins()?, 1);

        // The clash rolled back mark_used, so the second token is NOT burned: retrying it with a free name succeeds.
        created(setup.consume_bootstrap(&second.plaintext, "bob", &units("pw"))?);
        assert_eq!(users.count_enabled_admins()?, 2);
        assert_eq!(store.decisions(), [true, false, true]);
        Ok(())
    }

    #[test]
    fn consume_bootstrap_rejects_a_reset_token_no_cross_purpose_privilege_escalation_to_a_new_admin()
    -> Result<(), StoreError> {
        let store = FakeStore::new();
        let (setup, _) = setup_service_fixture(&store);
        let users: &dyn UserRepository = &*store;

        // Provision the system: one real admin, then an admin-issued RESET token for that user.
        let bootstrap = setup.mint_bootstrap_token()?;
        let admin =
            created(setup.consume_bootstrap(&bootstrap.plaintext, "alice", &units("pw"))?);
        let reset_token = setup.mint_reset_token(&admin)?.expect("alice exists");

        // The RESET token must NOT be consumable as a bootstrap, else it would mint a brand-new ADMIN.
        assert_eq!(
            setup.consume_bootstrap(&reset_token.plaintext, "attacker", &units("pw"))?,
            BootstrapOutcome::TokenInvalid
        );
        assert_eq!(users.find_by_username("attacker")?, None);
        assert_eq!(users.count_enabled_admins()?, 1);
        Ok(())
    }

    #[test]
    fn consume_reset_rejects_a_bootstrap_token_purpose_bound_symmetry_cant_regress()
    -> Result<(), StoreError> {
        let store = FakeStore::new();
        let (setup, _) = setup_service_fixture(&store);
        let bootstrap = setup.mint_bootstrap_token()?;
        assert_eq!(
            setup.consume_reset(&bootstrap.plaintext, &units("pw"))?,
            ResetOutcome::TokenInvalid
        );
        Ok(())
    }

    #[test]
    fn the_argon2_hash_is_not_run_for_a_bogus_cross_purpose_token_but_is_for_a_valid_one_fix_e()
    -> Result<(), StoreError> {
        let store = FakeStore::new();
        let counter = Arc::new(FakeArgon2::over(&store));
        let sessions = Arc::new(session_service_over(&store));
        let setup = SetupService::new(SetupServicePorts {
            password_hasher: Arc::clone(&counter) as Arc<dyn PasswordHasher>,
            ..ports(&store, &sessions)
        });

        // A bogus token on the PUBLIC consume path must not force an argon2 hash (the cheap pre-check rejects it).
        assert_eq!(
            setup.consume_bootstrap("pb_bogus_token", "alice", &units("pw"))?,
            BootstrapOutcome::TokenInvalid
        );
        assert!(counter.hashes() == 0);

        // A cross-purpose RESET token (admin-issued) also rejects BEFORE hashing: no argon2 amplification.
        let bootstrap = setup.mint_bootstrap_token()?;
        let admin =
            created(setup.consume_bootstrap(&bootstrap.plaintext, "alice", &units("pw"))?);
        let hashes_after_real_bootstrap = counter.hashes();
        assert!(hashes_after_real_bootstrap == 1); // a VALID token DID hash exactly once
        let reset = setup.mint_reset_token(&admin)?.expect("alice exists");
        assert_eq!(
            setup.consume_bootstrap(&reset.plaintext, "attacker", &units("pw"))?,
            BootstrapOutcome::TokenInvalid
        );
        assert!(counter.hashes() == hashes_after_real_bootstrap); // the cross-purpose token did NOT hash
        Ok(())
    }

    #[test]
    fn a_concurrent_double_consume_of_one_token_admits_exactly_one_atomic_mark_used_txn()
    -> Result<(), StoreError> {
        let store = FakeStore::new();
        let (setup, _) = setup_service_fixture(&store);
        let users: &dyn UserRepository = &*store;
        let token = setup.mint_bootstrap_token()?;

        let created = AtomicUsize::new(0);
        let consume = |username: &str| -> Result<(), StoreError> {
            if let BootstrapOutcome::Created { .. } =
                setup.consume_bootstrap(&token.plaintext, username, &units("pw"))?
            {
                created.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        };
        thread::scope(|scope| {
            let t1 = scope.spawn(|| consume("alice"));
            let t2 = scope.spawn(|| consume("bob"));
            t1.join().expect("the first consumer finishes")?;
            t2.join().expect("the second consumer finishes")
        })?;
        assert!(created.load(Ordering::SeqCst) == 1);
        assert!(users.count_enabled_admins()? == 1);
        Ok(())
    }

    // RevokeAllOnPasswordChangeTest.kt

    #[test]
    fn change_password_revokes_all_of_the_users_sessions_a_wrong_current_password_leaves_them_intact()
    -> Result<(), StoreError> {
        let store = FakeStore::new();
        let (setup, sessions) = setup_service_fixture(&store);
        let token = setup.mint_bootstrap_token()?;
        let user_id =
            created(setup.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);

        let s1 = sessions.create(&user_id)?;
        let s2 = sessions.create(&user_id)?;
        assert!(sessions.authenticate(&s1.plaintext)?.is_some());
        assert!(sessions.authenticate(&s2.plaintext)?.is_some());

        // A wrong current password must NOT touch the hash or the sessions.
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
    fn consume_reset_revokes_all_of_the_users_sessions() -> Result<(), StoreError> {
        let store = FakeStore::new();
        let (setup, sessions) = setup_service_fixture(&store);
        let token = setup.mint_bootstrap_token()?;
        let user_id =
            created(setup.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);

        // Admin issues a reset (which already revokes on issue), then a NEW session is created and consume revokes it
        // too.
        let reset_token = setup.mint_reset_token(&user_id)?.expect("alice exists");
        let live = sessions.create(&user_id)?;
        assert!(sessions.authenticate(&live.plaintext)?.is_some());

        let outcome = setup.consume_reset(&reset_token.plaintext, &units("reset-pw"))?;
        assert!(matches!(outcome, ResetOutcome::Reset { .. }));
        assert!(sessions.authenticate(&live.plaintext)?.is_none());
        Ok(())
    }

    #[test]
    fn change_password_rolls_both_writes_back_when_revoke_fails_the_old_hash_the_old_sessions_survive_b2b()
    -> Result<(), StoreError> {
        let store = FakeStore::new();
        let real_sessions = Arc::new(session_service_over(&store));
        // Seed an enabled user with a known password and two live sessions via the real path.
        let bootstrap = setup_over(&store, &real_sessions);
        let token = bootstrap.mint_bootstrap_token()?;
        let user_id =
            created(bootstrap.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);
        let s1 = real_sessions.create(&user_id)?;
        let s2 = real_sessions.create(&user_id)?;

        // The change runs over a SetupService whose unit of work fails the revoke: the SECOND write inside the
        // transaction, after set_password_hash has run. The transaction must roll the hash update back too.
        let failing = SetupService::new(SetupServicePorts {
            transactions: Arc::new(Injecting {
                store: Arc::clone(&store),
                find_by_id: None,
                fail_revoke_all: true,
            }),
            ..ports(&store, &real_sessions)
        });
        let failure = failing.change_password(&user_id, &units("old-pw"), &units("new-pw"));
        assert_eq!(
            failure.err().map(|failure| failure.to_string()),
            Some("injected revoke failure".to_owned())
        );

        // Rolled back: the OLD password still verifies (hash unchanged) AND both sessions still authenticate.
        assert_eq!(
            setup_over(&store, &real_sessions).change_password(
                &user_id,
                &units("new-pw"),
                &units("x")
            )?,
            ChangeOutcome::WrongCurrentPassword
        );
        assert!(real_sessions.authenticate(&s1.plaintext)?.is_some());
        assert!(real_sessions.authenticate(&s2.plaintext)?.is_some());
        assert_eq!(store.decisions(), [true, false]);
        Ok(())
    }

    #[test]
    fn a_user_deleted_between_the_verify_and_the_txn_body_user_not_found_no_rows_mutated_b2b()
    -> Result<(), StoreError> {
        let store = FakeStore::new();
        let real_sessions = Arc::new(session_service_over(&store));
        let bootstrap = setup_over(&store, &real_sessions);
        let token = bootstrap.mint_bootstrap_token()?;
        let user_id =
            created(bootstrap.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);
        let live = real_sessions.create(&user_id)?;

        // A user repository whose first (pre-transaction verify) find_by_id sees the user, but the in-transaction
        // re-read returns None (the concurrent delete). The change must report UserNotFound, not Changed, and revoke
        // nothing. One call counter spans both reads: the held repository answers the first, the scope the second.
        let calls = AtomicUsize::new(0);
        let vanishing: FindById = Arc::new(move |users, id| {
            let row = users.find_by_id(id)?;
            let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(row.filter(|_| call == 1))
        });
        let service = SetupService::new(SetupServicePorts {
            users: Arc::new(HeldUsers {
                store: Arc::clone(&store),
                find_by_id: Arc::clone(&vanishing),
            }),
            transactions: Arc::new(Injecting {
                store: Arc::clone(&store),
                find_by_id: Some(vanishing),
                fail_revoke_all: false,
            }),
            ..ports(&store, &real_sessions)
        });

        assert_eq!(
            service.change_password(&user_id, &units("old-pw"), &units("new-pw"))?,
            ChangeOutcome::UserNotFound
        );
        // No rows mutated: the session is still live (revoke never ran) and the old password still verifies.
        assert!(real_sessions.authenticate(&live.plaintext)?.is_some());
        assert_eq!(
            setup_over(&store, &real_sessions).change_password(
                &user_id,
                &units("new-pw"),
                &units("x")
            )?,
            ChangeOutcome::WrongCurrentPassword
        );
        assert_eq!(store.decisions(), [true, true]);
        Ok(())
    }

    #[test]
    fn a_concurrent_password_change_committed_before_the_txn_body_wrong_current_password_the_newer_hash_survives_b2b_drift()
    -> Result<(), StoreError> {
        let store = FakeStore::new();
        let real_sessions = Arc::new(session_service_over(&store));
        let bootstrap = Arc::new(setup_over(&store, &real_sessions));
        let token = bootstrap.mint_bootstrap_token()?;
        let user_id =
            created(bootstrap.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);
        real_sessions.create(&user_id)?;

        // A user repository whose first (pre-transaction verify) find_by_id sees the ORIGINAL row (hash of "old-pw"),
        // but BEFORE the in-transaction re-read a concurrent admin reset commits a NEW hash. The decorator commits that
        // reset between call 1 and call 2, so the in-transaction re-read sees the drifted hash and the stale proof must
        // lose.
        let racing: FindById = {
            let (store, real_sessions, bootstrap, user_id) = (
                Arc::clone(&store),
                Arc::clone(&real_sessions),
                Arc::clone(&bootstrap),
                user_id.clone(),
            );
            let calls = AtomicUsize::new(0);
            Arc::new(move |users, id| {
                let row = users.find_by_id(id)?;
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    // The concurrent winner: a reset that lands during our argon2 verify window (new hash and revoke).
                    let reset = bootstrap.mint_reset_token(&user_id)?.expect("alice exists");
                    setup_over(&store, &real_sessions)
                        .consume_reset(&reset.plaintext, &units("winner-pw"))?;
                }
                Ok(row)
            })
        };
        let service = SetupService::new(SetupServicePorts {
            users: Arc::new(HeldUsers {
                store: Arc::clone(&store),
                find_by_id: racing,
            }),
            ..ports(&store, &real_sessions)
        });

        // The stale "old-pw" proof was valid at the pre-transaction read but the hash drifted under it.
        assert_eq!(
            service.change_password(&user_id, &units("old-pw"), &units("loser-pw"))?,
            ChangeOutcome::WrongCurrentPassword
        );
        // The bootstrap, the racing reset, then the stale change, whose early outcome commits.
        assert_eq!(store.decisions(), [true, true, true]);
        // The newer hash ("winner-pw") survives: the stale change did NOT clobber it.
        assert_eq!(
            setup_over(&store, &real_sessions).change_password(
                &user_id,
                &units("winner-pw"),
                &units("x")
            )?,
            ChangeOutcome::Changed
        );
        // The stale "loser-pw" never took effect.
        assert_eq!(
            setup_over(&store, &real_sessions).change_password(
                &user_id,
                &units("loser-pw"),
                &units("y")
            )?,
            ChangeOutcome::WrongCurrentPassword
        );
        Ok(())
    }

    // Rust-only: no Kotlin test reaches these branches deterministically.

    #[test]
    fn consume_reset_rolls_the_token_and_the_hash_back_when_revoke_fails() -> Result<(), StoreError>
    {
        let store = FakeStore::new();
        let (setup, sessions) = setup_service_fixture(&store);
        let token = setup.mint_bootstrap_token()?;
        let user_id =
            created(setup.consume_bootstrap(&token.plaintext, "alice", &units("old-pw"))?);
        let reset = setup.mint_reset_token(&user_id)?.expect("alice exists");
        let live = sessions.create(&user_id)?;

        // The revoke-all is the last write of the reset transaction, after mark_used and set_password_hash.
        let failing = SetupService::new(SetupServicePorts {
            transactions: Arc::new(Injecting {
                store: Arc::clone(&store),
                find_by_id: None,
                fail_revoke_all: true,
            }),
            ..ports(&store, &sessions)
        });
        let failure = failing.consume_reset(&reset.plaintext, &units("reset-pw"));
        assert_eq!(
            failure.err().map(|failure| failure.to_string()),
            Some("injected revoke failure".to_owned())
        );

        // Rolled back: the token is unused, the hash is not the reset one, and the session still authenticates.
        let tokens: &dyn SetupTokenRepository = &*store;
        let row = tokens
            .find_by_token_hash(&reset.token_hash)?
            .expect("the row stays");
        assert_eq!(row.used_at, None);
        assert_eq!(
            setup.change_password(&user_id, &units("reset-pw"), &units("x"))?,
            ChangeOutcome::WrongCurrentPassword
        );
        assert!(sessions.authenticate(&live.plaintext)?.is_some());
        // The token was not burned: replayed through the plain runner, it resets.
        let replay = setup.consume_reset(&reset.plaintext, &units("reset-pw"))?;
        assert!(matches!(replay, ResetOutcome::Reset { .. }));
        assert!(sessions.authenticate(&live.plaintext)?.is_none());
        assert_eq!(store.decisions(), [true, false, true]);
        Ok(())
    }

    #[test]
    fn a_reset_row_without_a_user_is_token_invalid_and_the_token_is_not_burned()
    -> Result<(), StoreError> {
        let store = FakeStore::new();
        let (setup, _) = setup_service_fixture(&store);
        let tokens: &dyn SetupTokenRepository = &*store;
        let now = OffsetDateTime::now_utc();
        tokens.insert(SetupTokenRow {
            token_hash: sha256(b"orphan-reset").to_vec(),
            purpose: SetupTokenPurpose::Reset,
            user_id: None,
            created_at: now,
            expires_at: now + Duration::from_secs(3600),
            used_at: None,
        })?;

        assert_eq!(
            setup.consume_reset("orphan-reset", &units("pw"))?,
            ResetOutcome::TokenInvalid
        );
        let row = tokens
            .find_by_token_hash(&sha256(b"orphan-reset"))?
            .expect("the row stays");
        assert_eq!(row.used_at, None);
        // The early outcome commits, as Kotlin's `return@inTransaction` does.
        assert_eq!(store.decisions(), [true]);
        Ok(())
    }

    /// A setup minter whose random source has failed.
    struct FailingSetupMinter;

    impl SetupTokenMinter for FailingSetupMinter {
        fn mint(&self) -> Result<MintedSetupToken, CredentialError> {
            Err(CredentialError::Random("injected".to_owned()))
        }
    }

    #[test]
    fn a_mint_failure_is_an_internal_error_and_stores_no_token() {
        let store = FakeStore::new();
        let sessions = Arc::new(session_service_over(&store));
        let setup = SetupService::new(SetupServicePorts {
            minter: Arc::new(FailingSetupMinter),
            ..ports(&store, &sessions)
        });
        let Err(failure) = setup.mint_bootstrap_token() else {
            panic!("a mint failure is not a token");
        };
        let cause = std::error::Error::source(&failure)
            .and_then(|cause| cause.downcast_ref::<CredentialError>());
        assert_eq!(cause, Some(&CredentialError::Random("injected".to_owned())));
        assert!(matches!(
            ServiceError::from(failure),
            ServiceError::Internal(_)
        ));
        assert!(store.committed.lock().unwrap().setup_tokens.is_empty());
    }

    /// Marks the token used, as a racing consumer would, while this request computes its password hash.
    struct ConsumingHasher {
        delegate: FakeArgon2,
        store: Arc<FakeStore>,
        token_hash: [u8; 32],
    }

    impl PasswordHasher for ConsumingHasher {
        fn hash(&self, plain: &[u16]) -> Result<String, CredentialError> {
            let tokens: &dyn SetupTokenRepository = &*self.store;
            assert!(matches!(
                tokens.mark_used(&self.token_hash, OffsetDateTime::now_utc()),
                Ok(true)
            ));
            self.delegate.hash(plain)
        }
        fn verify(&self, plain: &[u16], encoded: &str) -> Result<bool, CredentialError> {
            self.delegate.verify(plain, encoded)
        }
    }

    #[test]
    fn a_token_consumed_between_the_pre_check_and_the_transaction_is_token_invalid_and_the_body_commits()
    -> Result<(), StoreError> {
        let store = FakeStore::new();
        let (minting, sessions) = setup_service_fixture(&store);
        let token = minting.mint_bootstrap_token()?;
        let setup = SetupService::new(SetupServicePorts {
            password_hasher: Arc::new(ConsumingHasher {
                delegate: FakeArgon2::over(&store),
                store: Arc::clone(&store),
                token_hash: token.token_hash,
            }),
            ..ports(&store, &sessions)
        });

        assert_eq!(
            setup.consume_bootstrap(&token.plaintext, "alice", &units("pw"))?,
            BootstrapOutcome::TokenInvalid
        );
        let users: &dyn UserRepository = &*store;
        assert_eq!(users.find_by_username("alice")?, None);
        assert_eq!(store.decisions(), [true]);
        Ok(())
    }
}
