//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/UserRepository.kt`.

use std::fmt;

use time::OffsetDateTime;

use crate::repository::StoreError;

/// The at-rest store for built-in human login users. Lives in the APP database (`plainbase.db`): security truth is app
/// state, like the `api_tokens` and `subject_role` tables, NEVER disposable `search.db` (ADR-0004). [`UserRow::id`] is
/// the `external_id` that a builtin `Principal::Human` and its `subject_role` grant key on. `all` returns metadata only
/// ([`UserMeta`]): the `password_hash` is deliberately absent from the list type so it can never ride that path.
/// Timestamps are stored and read at epoch-millisecond precision, including ordering comparisons.
///
/// Joinable: no `Send + Sync` supertrait, see [`UnitOfWork`](crate::repository::UnitOfWork).
pub trait UserRepository {
    /// Preserves all supplied columns, including disabled state and metadata. Fails with
    /// [`UserInsertError::DuplicateUsername`] if `username` is already taken. The `users.username UNIQUE` constraint
    /// is the authority; other constraint failures remain store errors. A preflight existence check is only a fast
    /// path: two concurrent creates can both pass it, and the loser surfaces here as the constraint violation, which
    /// callers map to their 409 outcome, never a 500.
    // hazard 11: Kotlin throws DuplicateUsernameException out of the transaction block, which rolls the block back
    // (the setup token's `markUsed` included); SetupService.kt:88 and GuardedAdminFacade.kt:76 catch it only after
    // `inTransaction` returns, as `UsernameExists`. Return it from the body as `Err` and map it after, never inside.
    fn insert(&self, row: UserRow) -> Result<(), UserInsertError>;

    /// The login lookup: the row for `username` (with the password hash for the verify), or `None` if unknown.
    /// Uses exact SQL equality, with no case folding or disabled filter.
    fn find_by_username(&self, username: &str) -> Result<Option<UserRow>, StoreError>;

    /// The by-id lookup (with the password hash): the password change and reset paths resolve the user here.
    /// Returns `None` only if unknown; disabled rows are returned too.
    fn find_by_id(&self, id: &str) -> Result<Option<UserRow>, StoreError>;

    /// The user's `display_name` (a nullable column), or `None` if the user is unknown. Author labeling reads only the
    /// display name, never the `password_hash`: a narrow projection, so the non-auth propose path never loads the
    /// at-rest hash. `None` is ambiguous (an unknown user, or a user with no display name); the labeler falls back to
    /// the external id for both, so the ambiguity is harmless.
    fn display_name_by_id(&self, id: &str) -> Result<Option<String>, StoreError>;

    /// Sets only the argon2 `hash` and `updated_at = at` for `id`; an unknown id is a no-op.
    fn set_password_hash(&self, id: &str, hash: &str, at: OffsetDateTime)
    -> Result<(), StoreError>;

    /// Sets only disabled and `updated_at = at` for `id`; an unknown id is a no-op. A disabled user maps to the same
    /// 401 as a bad login.
    fn set_disabled(&self, id: &str, disabled: bool, at: OffsetDateTime) -> Result<(), StoreError>;

    /// Every user's metadata, with NO `password_hash`, ordered by `created_at` ascending with no promised tie-break.
    fn all(&self) -> Result<Vec<UserMeta>, StoreError>;

    /// How many ENABLED builtin admins exist: the bootstrap and recovery gate mints without `--force` iff zero.
    fn count_enabled_admins(&self) -> Result<i64, StoreError>;
}

/// One `users` row INCLUDING the argon2 [`password_hash`](Self::password_hash), returned only by the authenticate
/// lookups that need it for the constant-time verify. A value type is fine here: no byte-array field, and the PHC hash
/// is a self-describing string rather than raw secret bytes. It is still never logged (secret hygiene). The plaintext
/// password is never stored.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct UserRow {
    pub id: String,
    pub username: String,
    pub password_hash: String,
    pub display_name: Option<String>,
    pub disabled: bool,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// Redacts the hash, unlike Kotlin's data-class `toString`, so a `{:?}` in a log or a failed assertion cannot print it.
impl fmt::Debug for UserRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UserRow")
            .field("id", &self.id)
            .field("username", &self.username)
            .field("password_hash", &"<redacted>")
            .field("display_name", &self.display_name)
            .field("disabled", &self.disabled)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

/// A user's metadata WITHOUT the `password_hash`: the admin list surface. Deliberately a distinct type from
/// [`UserRow`] so the at-rest hash can never ride the list path (the return type itself cannot leak it).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UserMeta {
    pub id: String,
    pub username: String,
    pub display_name: Option<String>,
    pub disabled: bool,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// Why [`UserRepository::insert`] inserted nothing.
#[derive(Debug, thiserror::Error)]
pub enum UserInsertError {
    /// The `users.username UNIQUE` constraint fired: the handle is already taken (Kotlin `DuplicateUsernameException`).
    /// The store translates the driver's constraint error into this signal so callers (admin create, bootstrap) map a
    /// duplicate to their 409 outcome instead of a raw 500. Inside a transaction it must stay an `Err`, so the
    /// transaction rolls back.
    #[error("username already exists: {username}")]
    DuplicateUsername { username: String },
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duplicate_username_carries_the_kotlin_message() {
        let duplicate = UserInsertError::DuplicateUsername {
            username: "alice".into(),
        };
        assert_eq!(duplicate.to_string(), "username already exists: alice");
    }

    #[test]
    fn debug_redacts_the_password_hash_and_keeps_the_other_fields() {
        let at = OffsetDateTime::UNIX_EPOCH;
        let row = UserRow {
            id: "u1".into(),
            username: "alice".into(),
            password_hash: "$argon2id$v=19$m=65536,t=3,p=1$c2FsdA$aGFzaA".into(),
            display_name: Some("Alice".into()),
            disabled: false,
            created_at: at,
            updated_at: at,
        };
        let printed = format!("{row:?}");
        assert!(!printed.contains("argon2id") && !printed.contains("aGFzaA"));
        assert!(printed.contains("password_hash: \"<redacted>\""));
        assert!(printed.contains("username: \"alice\"") && printed.contains("Alice"));
    }
}
