//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/ApiTokenRepository.kt`.

use time::OffsetDateTime;

use crate::repository::StoreError;

/// The at-rest store for agent `pb_` API tokens. Lives in the APP database (`plainbase.db`): security truth is app
/// state, like the checkpoint and the write-ahead dirty-page journal, NEVER disposable `search.db` (ADR-0004). The
/// lookup key is the PUBLIC `id` prefix; the secret never lives here, only its raw SHA-256
/// ([`ApiTokenRow::secret_hash`]). `all` returns metadata only: there is no plaintext column to leak.
///
/// A token is immutable once minted: there is no `secret_hash` update, and rotation is mint-new plus revoke-old.
/// Timestamps are stored, read and compared at epoch-millisecond precision.
pub trait ApiTokenRepository: Send + Sync {
    /// Preserves all supplied columns, including optional usage, expiry and revocation metadata; duplicate ids fail.
    fn insert(&self, row: ApiTokenRow) -> Result<(), StoreError>;

    /// The prefix lookup: the row for `id`, or `None` if unknown. The ONLY path that returns the secret hash.
    fn find_by_id(&self, id: &str) -> Result<Option<ApiTokenRow>, StoreError>;

    /// The agent token's [`AgentMode`], or `None` if unknown, REVOKED or EXPIRED at `now`. Role resolution reads ONLY
    /// the mode for an already-authenticated agent principal, never the secret hash: a narrow projection, so the authZ
    /// path never loads the at-rest secret. The active predicate (the `touch_if_active` one) is load-bearing for a LIVE
    /// MCP SSE session: it authenticates ONCE at connect and reuses the captured agent for every tool call, so role
    /// resolution itself must deny a token revoked or expired mid-session (REST re-authenticates per request, MCP
    /// does not).
    fn mode_of(&self, id: &str, now: OffsetDateTime) -> Result<Option<AgentMode>, StoreError>;

    /// The agent token's `agent_label`, or `None` if unknown. Author labeling reads ONLY the label for an
    /// already-authenticated agent principal, never the secret hash (the `mode_of` discipline), so the non-auth propose
    /// path never loads the at-rest secret. Revoked and expired rows still supply their label.
    fn agent_label_by_id(&self, id: &str) -> Result<Option<String>, StoreError>;

    /// The atomic authenticate stamp (TOCTOU-safe): sets `id`'s `last_used_at` to `at` in ONE conditional write that
    /// fires ONLY while the token is still active (not revoked, not expired at `at`), and returns whether a row was
    /// updated. A concurrent revoke or expiry committing first makes this a no-op (false), so a stale read can never
    /// grant access. True means exactly one affected row; only `last_used_at` changes. The caller grants the agent
    /// principal only when the secret verified AND this is true.
    fn touch_if_active(&self, id: &str, at: OffsetDateTime) -> Result<bool, StoreError>;

    /// Sets `revoked_at = at`, overwriting any prior revocation; an unknown id is a no-op. Other columns are preserved.
    fn revoke(&self, id: &str, at: OffsetDateTime) -> Result<(), StoreError>;

    /// Every token's metadata, with NO secret hash, ordered by `created_at` ascending with no promised tie-break.
    fn all(&self) -> Result<Vec<ApiTokenMeta>, StoreError>;
}

/// One `api_tokens` row INCLUDING the secret hash, returned only by [`ApiTokenRepository::find_by_id`], the
/// authenticate lookup that needs it for the constant-time verify. No derives on purpose, like Kotlin's plain class:
/// no value equality over the secret and no `Debug` that could print it. `secret_hash` is the raw 32-byte SHA-256 of
/// the secret; the plaintext is never stored.
pub struct ApiTokenRow {
    pub id: String,
    pub secret_hash: Vec<u8>,
    pub agent_label: String,
    pub issuer: String,
    pub external_id: String,
    pub mode: AgentMode,
    pub created_at: OffsetDateTime,
    pub last_used_at: Option<OffsetDateTime>,
    pub expires_at: Option<OffsetDateTime>,
    pub revoked_at: Option<OffsetDateTime>,
}

/// A token's metadata WITHOUT the `secret_hash`: the [`ApiTokenRepository::all`] list and CLI surface. Deliberately a
/// distinct type from [`ApiTokenRow`] so the at-rest secret can never ride the list path (the return type itself cannot
/// leak it). A value type is fine here: no byte-array field.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ApiTokenMeta {
    pub id: String,
    pub agent_label: String,
    pub issuer: String,
    pub external_id: String,
    pub mode: AgentMode,
    pub created_at: OffsetDateTime,
    pub last_used_at: Option<OffsetDateTime>,
    pub expires_at: Option<OffsetDateTime>,
    pub revoked_at: Option<OffsetDateTime>,
}

/// What an agent token is permitted to do. A COMMIT token's write direct-commits only inside `agentDirectCommit.globs`
/// and otherwise degrades to a proposal, a PROPOSE token always proposes, READ_ONLY can only read (`PolicyService` and
/// the guarded mutating facade). Stored as the enum name in TEXT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AgentMode {
    ReadOnly,
    Propose,
    Commit,
}

impl AgentMode {
    /// Every mode in declaration order (Kotlin `entries`).
    pub const ENTRIES: [AgentMode; 3] =
        [AgentMode::ReadOnly, AgentMode::Propose, AgentMode::Commit];

    /// The Kotlin enum name, which is also the stored TEXT.
    pub const fn name(self) -> &'static str {
        match self {
            AgentMode::ReadOnly => "READ_ONLY",
            AgentMode::Propose => "PROPOSE",
            AgentMode::Commit => "COMMIT",
        }
    }

    /// The mode whose name is exactly `name` (Kotlin `valueOf`), or `None` for any other text.
    // hazard 11: Kotlin `valueOf` throws IllegalArgumentException on unknown stored text and the adapter lets it
    // escape (SqlDelightApiTokenRepository.kt:63, :86). frameworks/ktor/KtorServer.kt:605-614 contains it as a 500
    // `internal_error` (REST), frameworks/mcp/PlainbaseMcpServer.kt:346-356 as an `internal` tool error (MCP), and
    // frameworks/cli/AdminCommand.kt:86-97 as `admin: unexpected failure` (CLI). Here it is `None`; the store must
    // turn that into a `StoreError`, since an unknown stored name is an error, not an absent row.
    pub fn value_of(name: &str) -> Option<Self> {
        Self::ENTRIES.into_iter().find(|mode| mode.name() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_metadata_type_exposes_no_secret_hash_property_a_future_leak_the_return_type_forbids()
     {
        // The derived Debug names every field, standing in for Kotlin's property reflection.
        let at = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let meta = ApiTokenMeta {
            id: "a".into(),
            agent_label: "ci-bot".into(),
            issuer: "agent".into(),
            external_id: "a".into(),
            mode: AgentMode::ReadOnly,
            created_at: at,
            last_used_at: None,
            expires_at: None,
            revoked_at: None,
        };
        let fields = format!("{meta:?}").to_ascii_lowercase();
        assert!(fields.contains("agent_label"));
        assert!(!fields.contains("secret") && !fields.contains("hash"));
    }

    #[test]
    fn stored_names_round_trip_and_match_exactly() {
        let names = AgentMode::ENTRIES.map(AgentMode::name);
        assert_eq!(names, ["READ_ONLY", "PROPOSE", "COMMIT"]);
        for mode in AgentMode::ENTRIES {
            assert_eq!(AgentMode::value_of(mode.name()), Some(mode));
        }
        assert_eq!(AgentMode::value_of("read_only"), None);
    }
}
