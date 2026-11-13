//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/SessionRepository.kt`.

use std::time::Duration;

use time::OffsetDateTime;

use crate::repository::StoreError;

/// The at-rest store for server-side human sessions. Lives in the APP database (`plainbase.db`): security truth is app
/// state, NEVER disposable `search.db` (ADR-0004). A row is keyed by the raw SHA-256 of the ONE opaque cookie token
/// ([`SessionRow::token_hash`]); the indexed primary-key lookup IS the credential match (no public handle, no id and
/// secret split). The plaintext token is never stored.
/// Timestamps are stored, read and compared at epoch-millisecond precision.
///
/// Joinable: no `Send + Sync` supertrait, see [`UnitOfWork`](crate::repository::UnitOfWork).
pub trait SessionRepository {
    /// Preserves all supplied columns, including expiry and revocation metadata; duplicate hashes fail.
    fn insert(&self, row: SessionRow) -> Result<(), StoreError>;

    /// The by-hash lookup: the row for `token_hash` (with `user_id` and `csrf_token`), or `None` if unknown.
    fn find_by_token_hash(&self, token_hash: &[u8]) -> Result<Option<SessionRow>, StoreError>;

    /// The atomic authenticate stamp (TOCTOU-safe): slides `idle_expires_at` to `now + idle_ttl` in ONE conditional
    /// UPDATE that fires ONLY while the session is, AT THIS instant, still valid (not revoked, within the absolute cap,
    /// not idle-expired), and returns whether a row was updated. A concurrent revoke or expiry committing first makes
    /// this a no-op (false), so a stale read can never grant access. The caller grants the human principal ONLY when
    /// this returns true (exactly one affected row): the atomic touch IS the validity decision, with no skip-window.
    /// Both expiry comparisons are strict; the absolute cap and all other columns are preserved.
    /// Adds `idle_ttl` to `now` before converting to epoch milliseconds; the new idle expiry is not clamped to the cap.
    fn touch_if_active(
        &self,
        token_hash: &[u8],
        now: OffsetDateTime,
        idle_ttl: Duration,
    ) -> Result<bool, StoreError>;

    /// Sets `revoked_at` to `at` unconditionally for this hash, overwriting a prior revocation. Unknown hashes are a
    /// no-op.
    fn revoke_by_token_hash(&self, token_hash: &[u8], at: OffsetDateTime)
    -> Result<(), StoreError>;

    /// Sets `revoked_at` for EVERY unrevoked session of `user_id`, including expired ones, preserving prior
    /// revocations.
    fn revoke_all_for_user(&self, user_id: &str, at: OffsetDateTime) -> Result<(), StoreError>;

    /// Startup-time prune: deletes DEAD session rows (revoked, idle-expired or absolute-expired at `now`, including
    /// equality); a live session is never touched. The table is insert and update only, so without this dead rows
    /// accumulate forever. Called ONCE at boot inside the `DataDirLock`, never per write (that would amplify every
    /// login write).
    fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError>;
}

/// One `sessions` row. No derives on purpose, like Kotlin's plain class: the byte-array fields make generated equality
/// wrong and a derived `Debug` a hygiene hazard, and the row is read one-shot, so no value equality is warranted.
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

impl std::fmt::Debug for SessionRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionRow")
            .field("user_id", &self.user_id)
            .finish_non_exhaustive()
    }
}
