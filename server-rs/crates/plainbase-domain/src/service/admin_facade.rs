//! Port of `server/src/main/kotlin/com/plainbase/domain/service/AdminFacade.kt`.

use std::fmt;

use crate::principal::Principal;
use crate::repository::{
    AgentMode, ApiTokenMeta, AuditEntry, Role, StoreError, SubjectRoleRow, UserMeta,
};

/// The guarded ADMIN-management surface, the choke point for admin reads and mutators. Every method takes a
/// [`Principal`] and runs the manage check FIRST (it mints a grant, records the pre-effect audit row, and refuses on
/// deny), then delegates to the raw user, role and session repositories. The route never sees a raw user, role or
/// session repository: it reaches a mutator only through this facade. The implementation holds those raw dependencies
/// as private fields and maps the refusal to 401 or 403 at the route.
///
/// hazard 11: Kotlin throws `AccessDenied` from the manage check. That type belongs to `PolicyService`, which is not
/// ported yet, so every method returns `Result<_, StoreError>` for now. The error type widens to carry the refusal
/// once `PolicyService` is ported. In Kotlin, `guarded` (RouteSupport.kt:375-400) contains it as 401 or 403.
pub trait AdminFacade: Send + Sync {
    /// Creates a user with `role` and mints a one-time reset token that the admin conveys out of band (no password in
    /// the create). Returns [`CreateUserOutcome::UsernameExists`] if the handle is taken, else
    /// [`CreateUserOutcome::Created`] with the id and the reset-token plaintext, returned ONCE.
    fn create_user(
        &self,
        principal: &Principal,
        username: &str,
        display_name: Option<&str>,
        role: Role,
    ) -> Result<CreateUserOutcome, StoreError>;

    /// The user list: metadata only ([`UserMeta`]), no secret.
    fn list_users(&self, principal: &Principal) -> Result<Vec<UserMeta>, StoreError>;

    /// Soft-locks a user. Their sessions are revoked so the lock takes effect at once. `false` means an unknown id.
    fn disable_user(&self, principal: &Principal, user_id: &str) -> Result<bool, StoreError>;

    /// Admin-issues a reset token for `user_id`, revoking the user's sessions on issue. `None` means an unknown id.
    fn reset_user(
        &self,
        principal: &Principal,
        user_id: &str,
    ) -> Result<Option<String>, StoreError>;

    /// Revokes ALL of a target user's sessions (the admin-revoke hook).
    fn revoke_sessions(&self, principal: &Principal, user_id: &str) -> Result<(), StoreError>;

    /// Grants or regrants `role` to the `(issuer, external_id)` identity, through the same upsert path the CLI uses.
    fn grant_role(
        &self,
        principal: &Principal,
        issuer: &str,
        external_id: &str,
        role: Role,
    ) -> Result<(), StoreError>;

    /// Every API token's metadata. No secret hash and no plaintext (the list discipline). Independent of the mode.
    fn list_tokens(&self, principal: &Principal) -> Result<Vec<ApiTokenMeta>, StoreError>;

    /// Mints a new agent token. The plaintext rides [`CreatedApiToken`] ONCE and is never re-derivable.
    fn mint_token(
        &self,
        principal: &Principal,
        label: &str,
        mode: AgentMode,
    ) -> Result<CreatedApiToken, StoreError>;

    /// Revokes a token by its public id. Idempotent: a no-op for an unknown or already-revoked id.
    fn revoke_token(&self, principal: &Principal, id: &str) -> Result<(), StoreError>;

    /// The most recent `limit` authorization decisions, newest first (the audit-view read).
    fn recent_audit(
        &self,
        principal: &Principal,
        limit: i32,
    ) -> Result<Vec<AuditEntry>, StoreError>;

    /// Every subject's role row (the role-list surface).
    fn list_roles(&self, principal: &Principal) -> Result<Vec<SubjectRoleRow>, StoreError>;
}

/// The outcome of [`AdminFacade::create_user`]. `Created::reset_token` is the one-time plaintext, returned ONCE.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum CreateUserOutcome {
    Created {
        id: String,
        username: String,
        reset_token: String,
    },
    UsernameExists,
}

// The reset token is a one-time secret, so `Debug` redacts it, as `UserRow` redacts its password hash.
impl fmt::Debug for CreateUserOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Created { id, username, .. } => f
                .debug_struct("Created")
                .field("id", id)
                .field("username", username)
                .field("reset_token", &"<redacted>")
                .finish(),
            Self::UsernameExists => f.write_str("UsernameExists"),
        }
    }
}

/// A freshly minted API token: its public `id` and the one-time `plaintext`, returned ONCE and never re-readable.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct CreatedApiToken {
    pub id: String,
    pub plaintext: String,
}

// The plaintext is a one-time secret, so `Debug` redacts it, as `MintedToken` keeps its secret out of `Debug`.
impl fmt::Debug for CreatedApiToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreatedApiToken")
            .field("id", &self.id)
            .field("plaintext", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_facade_is_object_safe_and_thread_safe() {
        fn takes_port(_: std::sync::Arc<dyn AdminFacade>) {}
        fn assert_send_sync<T: Send + Sync + ?Sized>() {}
        assert_send_sync::<dyn AdminFacade>();
        let _ = takes_port;
    }

    #[test]
    fn debug_output_does_not_print_the_one_time_plaintext() {
        let token = CreatedApiToken {
            id: "00112233445566ff".to_owned(),
            plaintext: "pb_00112233445566ff_SECRETSEGMENT".to_owned(),
        };
        let created = CreateUserOutcome::Created {
            id: "u1".to_owned(),
            username: "newbie".to_owned(),
            reset_token: "reset-plaintext".to_owned(),
        };
        for rendered in [format!("{token:?}"), format!("{created:?}")] {
            assert!(!rendered.contains("SECRETSEGMENT") && !rendered.contains("reset-plaintext"));
            assert!(rendered.contains("<redacted>"));
        }
    }
}
