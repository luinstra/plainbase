//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/SetupTokenRepository.kt`.

use time::OffsetDateTime;

use crate::repository::StoreError;

/// The at-rest store for one-time setup and password-reset tokens. ONE table serves BOTH the first-admin bootstrap AND
/// admin-issued password resets (reset reuses the setup-token mechanism; a [`SetupTokenPurpose`] column
/// discriminates). Lives in the APP database (`plainbase.db`): security truth is app state, NEVER disposable
/// `search.db` (ADR-0004). A row is keyed by the raw SHA-256 of the one-time token ([`SetupTokenRow::token_hash`]); the
/// primary-key lookup IS the match (no plaintext stored).
/// Timestamps are stored, read and compared at epoch-millisecond precision.
///
/// Joinable: no `Send + Sync` supertrait, see [`UnitOfWork`](crate::repository::UnitOfWork).
pub trait SetupTokenRepository {
    /// Preserves all supplied columns, including purpose, user id and usage metadata; duplicate hashes fail without
    /// replacing the row.
    fn insert(&self, row: SetupTokenRow) -> Result<(), StoreError>;

    /// The by-hash lookup: the row for `token_hash`, or `None` if unknown.
    fn find_by_token_hash(&self, token_hash: &[u8]) -> Result<Option<SetupTokenRow>, StoreError>;

    /// The atomic single-use consume (the `touch_if_active` shape): sets `used_at` to `now` in ONE conditional UPDATE
    /// that fires ONLY while the token is unused AND unexpired at `now`, returning whether a row was updated. The caller
    /// proceeds iff exactly one row changed; unknown, used or expired hashes return false. Only `used_at` changes,
    /// and expiry equality is expired, so a concurrent double-consume admits exactly one.
    fn mark_used(&self, token_hash: &[u8], now: OffsetDateTime) -> Result<bool, StoreError>;

    /// Startup-time prune: deletes DEAD token rows (already used, or expired at `now`); a live (unused, unexpired) token
    /// is never touched. The table is insert and update only, so without this dead rows accumulate forever. Called ONCE
    /// at boot inside the `DataDirLock`, never per write.
    fn prune(&self, now: OffsetDateTime) -> Result<(), StoreError>;
}

/// What a setup token authorizes: the first-admin bootstrap, or a password reset for an existing user. Stored as the
/// enum name in TEXT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SetupTokenPurpose {
    Bootstrap,
    Reset,
}

impl SetupTokenPurpose {
    /// Every purpose in declaration order (Kotlin `entries`).
    pub const ENTRIES: [SetupTokenPurpose; 2] =
        [SetupTokenPurpose::Bootstrap, SetupTokenPurpose::Reset];

    /// The Kotlin enum name, which is also the stored TEXT.
    pub const fn name(self) -> &'static str {
        match self {
            SetupTokenPurpose::Bootstrap => "BOOTSTRAP",
            SetupTokenPurpose::Reset => "RESET",
        }
    }

    /// The purpose whose name is exactly `name` (Kotlin `valueOf`), or `None` for any other text.
    // hazard 11: Kotlin `valueOf` throws IllegalArgumentException on unknown stored text and the adapter lets it
    // escape (SqlDelightSetupTokenRepository.kt:43). Only the setup routes read token rows, so
    // frameworks/ktor/KtorServer.kt:605-614 contains it as a 500 `internal_error`. Here it is `None`; the store must
    // turn that into a `StoreError`, since an unknown stored name is an error, not an absent row.
    pub fn value_of(name: &str) -> Option<Self> {
        Self::ENTRIES
            .into_iter()
            .find(|purpose| purpose.name() == name)
    }
}

/// One `setup_tokens` row. No derives on purpose, like Kotlin's plain class: the `token_hash` bytes would make generated
/// equality wrong and a derived `Debug` leaky. `user_id` is `None` for a BOOTSTRAP token (no user yet) and set for a
/// RESET (the target). `token_hash` is the SHA-256 of the one-time token; the plaintext is never stored.
pub struct SetupTokenRow {
    pub token_hash: Vec<u8>,
    pub purpose: SetupTokenPurpose,
    pub user_id: Option<String>,
    pub created_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    pub used_at: Option<OffsetDateTime>,
}

impl std::fmt::Debug for SetupTokenRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SetupTokenRow")
            .field("purpose", &self.purpose)
            .field("user_id", &self.user_id)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_names_round_trip_and_match_exactly() {
        assert_eq!(
            SetupTokenPurpose::ENTRIES.map(SetupTokenPurpose::name),
            ["BOOTSTRAP", "RESET"]
        );
        for purpose in SetupTokenPurpose::ENTRIES {
            assert_eq!(SetupTokenPurpose::value_of(purpose.name()), Some(purpose));
        }
        assert_eq!(SetupTokenPurpose::value_of("Reset"), None);
    }
}
