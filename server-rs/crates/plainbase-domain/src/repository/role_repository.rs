//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/RoleRepository.kt`.

use time::OffsetDateTime;

use crate::repository::StoreError;

/// The at-rest subject-to-role store (the authZ choke point). Lives in the APP database (`plainbase.db`): security
/// truth is app state, like the `api_tokens` table, NEVER disposable `search.db` (ADR-0004). The lookup key is the SAME
/// `(issuer, external_id)` pair a human principal carries and an agent token defaults to.
///
/// The table stores only WHICH role a subject has. The role-by-action MATRIX is hardcoded in `PolicyService` and never
/// read from here (the non-escalation guarantee).
/// Timestamps are stored and read at epoch-millisecond precision, including ordering comparisons.
///
/// Joinable: no `Send + Sync` supertrait, see [`UnitOfWork`](crate::repository::UnitOfWork).
pub trait RoleRepository {
    /// The role for an identity, or `None` when the subject has no row (the matrix's default-deny baseline).
    fn role_of(&self, issuer: &str, external_id: &str) -> Result<Option<Role>, StoreError>;

    /// Inserts a subject's role with `created_at = at`. On identity conflict updates only role, retaining the original
    /// `created_at` and ignoring the new `at`: the admin UI's grant path and the test-seeding path.
    fn upsert(
        &self,
        issuer: &str,
        external_id: &str,
        role: Role,
        at: OffsetDateTime,
    ) -> Result<(), StoreError>;

    /// Every subject's role row, ordered by `created_at` ascending with no promised tie-break.
    fn all(&self) -> Result<Vec<SubjectRoleRow>, StoreError>;
}

/// The role axis the hardcoded `PolicyService` matrix maps over: VIEWER reads; EDITOR reads, edits and creates; ADMIN
/// does everything, manage included. An agent token's [`AgentMode`](crate::repository::AgentMode) maps onto this SAME
/// axis in the policy check; there is no agent-specific role table. Stored as the enum name in TEXT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    Viewer,
    Editor,
    Admin,
}

impl Role {
    /// Every role in declaration order (Kotlin `entries`).
    pub const ENTRIES: [Role; 3] = [Role::Viewer, Role::Editor, Role::Admin];

    /// The Kotlin enum name, which is also the stored TEXT.
    pub const fn name(self) -> &'static str {
        match self {
            Role::Viewer => "VIEWER",
            Role::Editor => "EDITOR",
            Role::Admin => "ADMIN",
        }
    }

    /// The role whose name is exactly `name` (Kotlin `valueOf`), or `None` for any other text.
    // hazard 11: Kotlin `valueOf` throws IllegalArgumentException on unknown stored text and the adapter lets it
    // escape (SqlDelightRoleRepository.kt:23, :35). frameworks/ktor/KtorServer.kt:605-614 contains it as a 500
    // `internal_error` (REST), frameworks/mcp/PlainbaseMcpServer.kt:346-356 as an `internal` tool error (MCP), and
    // frameworks/cli/AdminCommand.kt:86-97 as `admin: unexpected failure` (CLI). Here it is `None`; the store must
    // turn that into a `StoreError`, since an unknown stored name is an error, not an absent row.
    pub fn value_of(name: &str) -> Option<Self> {
        Self::ENTRIES.into_iter().find(|role| role.name() == name)
    }
}

/// One `subject_role` row.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SubjectRoleRow {
    pub issuer: String,
    pub external_id: String,
    pub role: Role,
    pub created_at: OffsetDateTime,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_names_round_trip_and_match_exactly() {
        assert_eq!(Role::ENTRIES.map(Role::name), ["VIEWER", "EDITOR", "ADMIN"]);
        for role in Role::ENTRIES {
            assert_eq!(Role::value_of(role.name()), Some(role));
        }
        assert_eq!(Role::value_of("admin"), None);
    }
}
