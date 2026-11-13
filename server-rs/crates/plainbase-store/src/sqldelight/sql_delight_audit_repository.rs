//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightAuditRepository.kt`.

use std::sync::Arc;

use plainbase_domain::repository::{AuditEntry, AuditRepository, StoreError};
use rusqlite::named_params;

use crate::sqldelight::{
    AppDb, epoch_milliseconds, query, required_stored_instant, sqlite_store_error,
    xerial_required_text, xerial_text,
};

/// Primitive SQL columns need no custom domain adapter. Milliseconds are mapped at the SQL boundary;
/// issuer and external_id remain nullable for anonymous principals.
pub struct SqlDelightAuditRepository {
    db: Arc<AppDb>,
}

impl std::fmt::Debug for SqlDelightAuditRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlDelightAuditRepository")
            .finish_non_exhaustive()
    }
}

impl SqlDelightAuditRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self { db }
    }
}

// hazard 11: Kotlin throws SQL/decode failures; KtorServer.kt:605-614 contains them as REST internal_error,
// PlainbaseMcpServer.kt:346-356 as MCP internal, and AdminCommand.kt:86-97 as unexpected failure.
impl AuditRepository for SqlDelightAuditRepository {
    fn record(&self, entry: AuditEntry) -> Result<(), StoreError> {
        self.db.read(|c| {
            c.prepare_cached(query("AuditLog", "insert")?)
                .map_err(sqlite_store_error)?
                .execute(named_params! {
                    ":id": entry.id, ":ts": epoch_milliseconds(entry.ts),
                    ":principalKind": entry.principal_kind, ":issuer": entry.issuer,
                    ":externalId": entry.external_id, ":action": entry.action,
                    ":resource": entry.resource, ":decision": entry.decision,
                })
                .map_err(sqlite_store_error)?;
            Ok(())
        })
    }

    fn recent(&self, limit: i32) -> Result<Vec<AuditEntry>, StoreError> {
        self.db.read(|c| {
            // hazard 8: Kotlin Int.toLong is signed widening; negative limits retain SQLite's unbounded meaning.
            // hazard 2: preserve SQLite ORDER BY ts DESC, id DESC, including its deterministic tie-break.
            let mut statement = c
                .prepare_cached(query("AuditLog", "selectRecent")?)
                .map_err(sqlite_store_error)?;
            let mut rows = statement
                .query(named_params! {":limit": i64::from(limit)})
                .map_err(sqlite_store_error)?;
            let mut result = Vec::new();
            while let Some(row) = rows.next().map_err(sqlite_store_error)? {
                result.push(AuditEntry {
                    id: xerial_required_text(c, row, "id")?,
                    ts: required_stored_instant(c, row, "ts")?,
                    principal_kind: xerial_required_text(c, row, "principal_kind")?,
                    issuer: xerial_text(c, row, "issuer")?,
                    external_id: xerial_text(c, row, "external_id")?,
                    action: xerial_required_text(c, row, "action")?,
                    resource: xerial_required_text(c, row, "resource")?,
                    decision: xerial_required_text(c, row, "decision")?,
                });
            }
            Ok(result)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sqldelight::{instant_from_epoch_milliseconds, tokens_audit_test_db as test_db};

    fn instant(millis: i64) -> time::OffsetDateTime {
        instant_from_epoch_milliseconds(millis).unwrap()
    }

    fn entry(
        id: &str,
        ts: i64,
        kind: &str,
        issuer: Option<&str>,
        external_id: Option<&str>,
        decision: &str,
    ) -> AuditEntry {
        AuditEntry {
            id: id.into(),
            ts: instant(ts),
            principal_kind: kind.into(),
            issuer: issuer.map(str::to_owned),
            external_id: external_id.map(str::to_owned),
            action: "EDIT".into(),
            resource: "page-1".into(),
            decision: decision.into(),
        }
    }

    fn human(id: &str, ts: i64) -> AuditEntry {
        entry(id, ts, "human", Some("builtin"), Some("a"), "allowed")
    }

    #[test]
    fn record_then_recent_returns_the_entry_with_no_field_loss_human_anonymous() {
        let repo = SqlDelightAuditRepository::new(test_db());
        let human = entry(
            "1",
            1_000,
            "human",
            Some("builtin"),
            Some("alice"),
            "allowed",
        );
        let anon = entry("2", 2_000, "anonymous", None, None, "denied");
        repo.record(human.clone()).unwrap();
        repo.record(anon.clone()).unwrap();
        let rows = repo.recent(10).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], anon);
        assert_eq!(rows[1], human);
    }

    #[test]
    fn recent_returns_newest_first_capped_at_the_limit() {
        let repo = SqlDelightAuditRepository::new(test_db());
        repo.record(human("old", 1_000)).unwrap();
        repo.record(human("mid", 2_000)).unwrap();
        repo.record(human("new", 3_000)).unwrap();
        let rows = repo.recent(2).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "new");
        assert_eq!(rows[1].id, "mid");
    }

    #[test]
    fn rows_sharing_a_ts_are_ordered_deterministically_by_id_desc_no_nondeterministic_tie_break() {
        let repo = SqlDelightAuditRepository::new(test_db());
        // All timestamps coincide, so the secondary id DESC key must fix the order.
        repo.record(human("aaa", 5_000)).unwrap();
        repo.record(human("ccc", 5_000)).unwrap();
        repo.record(human("bbb", 5_000)).unwrap();
        let rows = repo.recent(10).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].id, "ccc");
        assert_eq!(rows[1].id, "bbb");
        assert_eq!(rows[2].id, "aaa");
    }

    #[test]
    fn signed_limit_duplicate_id_and_negative_fractional_timestamp_keep_sql_semantics() {
        let repo = SqlDelightAuditRepository::new(test_db());
        let mut entry = human("negative", 0);
        entry.ts = time::OffsetDateTime::from_unix_timestamp_nanos(-1).unwrap();
        repo.record(entry.clone()).unwrap();
        assert!(repo.record(entry).is_err());
        assert!(repo.recent(0).unwrap().is_empty());
        assert_eq!(repo.recent(-1).unwrap().len(), 1);
        assert_eq!(repo.recent(i32::MIN).unwrap()[0].ts, instant(-1));
        assert_eq!(repo.recent(i32::MAX).unwrap().len(), 1);
    }

    #[test]
    fn wrong_storage_classes_are_coerced_like_xerial_in_audit_rows() {
        let db = test_db();
        db.read::<_, StoreError>(|c| {
            c.execute_batch(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/tokens-audit/coercions.sql"
            )))
            .map_err(sqlite_store_error)
        })
        .unwrap();
        let rows = SqlDelightAuditRepository::new(db).recent(-1).unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.ts, instant(12));
        assert_eq!(row.principal_kind, "human");
        assert_eq!(row.issuer.as_deref(), Some("builtin"));
        assert_eq!(row.external_id.as_deref(), Some("42.5"));
        assert_eq!(row.action, "EDIT");
        assert_eq!(row.resource, "page-1");
        assert_eq!(row.decision, "allowed");
    }
}
