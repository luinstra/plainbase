//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/AuditRepository.kt`.

use time::OffsetDateTime;

use crate::repository::StoreError;

/// The at-rest authorization-audit store. Lives in the APP database (`plainbase.db`): security truth is app state,
/// NEVER disposable `search.db` (ADR-0004). `PolicyService` records ONE pre-effect decision row per MUTATING check
/// (allowed AND denied); reads are not audited (volume).
/// Timestamps are stored and read at epoch-millisecond precision, including ordering comparisons.
pub trait AuditRepository: Send + Sync {
    /// Inserts every supplied field without filtering or validating action or decision. Duplicate ids fail with a
    /// store error rather than replacing the row.
    fn record(&self, entry: AuditEntry) -> Result<(), StoreError>;

    /// Decisions ordered by `ts DESC, id DESC`, using SQLite LIMIT semantics: zero returns none, negative is unbounded.
    fn recent(&self, limit: i32) -> Result<Vec<AuditEntry>, StoreError>;
}

/// One `audit_log` row: WHO (`principal_kind`, `issuer`, `external_id`; issuer and external id are `None` for an
/// anonymous principal), WHAT (`action`, `resource`: the facade method's intrinsic descriptors), and the `decision`
/// (`"allowed"` or `"denied"`). `resource` is a plain string: a page id, an asset path, or a fixed token.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AuditEntry {
    pub id: String,
    pub ts: OffsetDateTime,
    pub principal_kind: String,
    pub issuer: Option<String>,
    pub external_id: Option<String>,
    pub action: String,
    pub resource: String,
    pub decision: String,
}
