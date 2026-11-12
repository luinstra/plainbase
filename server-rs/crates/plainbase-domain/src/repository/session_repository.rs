//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/SessionRepository.kt`.

use std::time::Duration;

use time::OffsetDateTime;

use crate::repository::StoreError;

/// The at-rest store for server-side human sessions. Lives in the APP database (`plainbase.db`): security truth is app
/// state, NEVER disposable `search.db` (ADR-0004). A row is keyed by the raw SHA-256 of the ONE opaque cookie token
/// ([`SessionRow::token_hash`]); the indexed primary-key lookup IS the credential match (no public handle, no id and
/// secret split). The plaintext token is never stored.
///
/// Joinable: no `Send + Sync` supertrait, see [`UnitOfWork`](crate::repository::UnitOfWork).
pub trait SessionRepository {
    /// Persists a freshly minted session row (its token hash and CSRF token already computed).
    fn insert(&self, row: SessionRow) -> Result<(), StoreError>;

    /// The by-hash lookup: the row for `token_hash` (with `user_id` and `csrf_token`), or `None` if unknown.
    fn find_by_token_hash(&self, token_hash: &[u8]) -> Result<Option<SessionRow>, StoreError>;

    /// The atomic authenticate stamp (TOCTOU-safe): slides `idle_expires_at` to `now + idle_ttl` in ONE conditional
    /// UPDATE that fires ONLY while the session is, AT THIS instant, still valid (not revoked, within the absolute cap,
    /// not idle-expired), and returns whether a row was updated. A concurrent revoke or expiry committing first makes
    /// this a no-op (false), so a stale read can never grant access. The caller grants the human principal ONLY when
    /// this returns true: the atomic touch IS the validity decision, with no skip-window.
    fn touch_if_active(
        &self,
        token_hash: &[u8],
        now: OffsetDateTime,
        idle_ttl: Duration,
    ) -> Result<bool, StoreError>;

    /// Revokes a single session by its `token_hash`. Idempotent: a no-op if already revoked or unknown.
    fn revoke_by_token_hash(&self, token_hash: &[u8], at: OffsetDateTime)
    -> Result<(), StoreError>;

    /// Revokes EVERY still-active session for `user_id` (the password change, reset and admin revoke hook).
    fn revoke_all_for_user(&self, user_id: &str, at: OffsetDateTime) -> Result<(), StoreError>;

    /// Startup-time prune: deletes DEAD session rows (revoked, or past the absolute cap at `now`); a live session is
    /// never touched. The table is insert and update only, so without this dead rows accumulate forever. Called ONCE at
    /// boot inside the `DataDirLock`, never per write (that would amplify every login write).
    fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError>;
}

/// One `sessions` row. No derives on purpose, like Kotlin's plain class: the byte-array fields make generated equality
/// wrong and a printed form a hygiene hazard, and the row is read one-shot, so no value equality is warranted.
/// `token_hash` is the SHA-256 of the token (the plaintext is never held); `csrf_token` is the per-session synchronizer
/// token. The repository maps timestamps to stored values at its boundary.
pub struct SessionRow {
    pub token_hash: Vec<u8>,
    pub user_id: String,
    pub csrf_token: Vec<u8>,
    pub created_at: OffsetDateTime,
    pub idle_expires_at: OffsetDateTime,
    pub absolute_expires_at: OffsetDateTime,
    pub revoked_at: Option<OffsetDateTime>,
}
