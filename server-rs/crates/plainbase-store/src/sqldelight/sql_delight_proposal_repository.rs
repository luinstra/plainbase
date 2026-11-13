//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightProposalRepository.kt`.

use std::sync::Arc;

use plainbase_domain::content::TreePath;
use plainbase_domain::kt;
use plainbase_domain::page::ProposalId;
use plainbase_domain::repository::{
    ProposalOperation, ProposalRepository, ProposalRow, ProposalStatus, ProposalSummaryRow,
    StoreError,
};
use rusqlite::types::{ToSqlOutput, ValueRef};
use rusqlite::{Connection, Row, ToSql, named_params};
use time::OffsetDateTime;

use super::{
    AppDb, PageIdColumnAdapter, ProposalIdColumnAdapter, RootNameColumnAdapter,
    TreePathColumnAdapter, query,
};

/// App-database proposal storage. Ids and paths use the registered column adapters; enum names and
/// epoch milliseconds are mapped here. An affected-row count of exactly one confirms a CAS win.
pub struct SqlDelightProposalRepository {
    db: Arc<AppDb>,
}

impl std::fmt::Debug for SqlDelightProposalRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlDelightProposalRepository")
            .finish_non_exhaustive()
    }
}

impl SqlDelightProposalRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self { db }
    }

    // hazard 11: Kotlin throws SQL/decode failures; KtorServer.kt:605-614 contains them as
    // internal_error, PlainbaseMcpServer.kt:346-356 as internal, and Application.kt:527 as boot failure.
    // Keep StoreError until those callers choose containment.
    fn execute(&self, label: &str, parameters: &[(&str, &dyn ToSql)]) -> Result<usize, StoreError> {
        self.db.read(|connection| {
            connection
                .prepare_cached(query("Proposals", label)?)
                .map_err(store_error)?
                .execute(parameters)
                .map_err(store_error)
        })
    }

    fn select<T>(
        &self,
        label: &str,
        parameters: &[(&str, &dyn ToSql)],
        map: impl Fn(&ProposalRead<'_>) -> Result<T, StoreError>,
    ) -> Result<Vec<T>, StoreError> {
        self.db.read(|connection| {
            let mut statement = connection
                .prepare_cached(query("Proposals", label)?)
                .map_err(store_error)?;
            let mut rows = statement.query(parameters).map_err(store_error)?;
            let mut result = Vec::new();
            while let Some(row) = rows.next().map_err(store_error)? {
                result.push(map(&ProposalRead { connection, row })?);
            }
            Ok(result)
        })
    }
}

impl ProposalRepository for SqlDelightProposalRepository {
    fn insert(&self, row: ProposalRow) -> Result<(), StoreError> {
        self.execute(
            "insert",
            named_params! {
                ":id": ProposalIdColumnAdapter::encode(row.id),
                ":operation": row.operation.name(),
                ":pageId": row.page_id.map(PageIdColumnAdapter::encode),
                ":baseHash": row.base_hash,
                ":targetPath": TreePathColumnAdapter::encode(&row.target_path),
                ":proposedContent": row.proposed_content,
                ":rationale": row.rationale,
                ":diffArtifact": row.diff_artifact,
                ":status": row.status.name(),
                ":authorIssuer": row.author_issuer,
                ":authorExternalId": row.author_external_id,
                ":authorLabel": row.author_label,
                ":approverIssuer": row.approver_issuer,
                ":approverExternalId": row.approver_external_id,
                ":decisionComment": row.decision_comment,
                ":createdAt": epoch_millis(row.created_at),
                ":decidedAt": row.decided_at.map(epoch_millis),
                ":appliedCommit": row.applied_commit,
                ":statusReason": row.status_reason,
                ":root": RootNameColumnAdapter::encode(&row.root),
            },
        )?;
        Ok(())
    }

    fn find_by_id(&self, id: ProposalId) -> Result<Option<ProposalRow>, StoreError> {
        Ok(self
            .select(
                "selectById",
                named_params! { ":id": ProposalIdColumnAdapter::encode(id) },
                |row| row.to_row(),
            )?
            .pop())
    }

    fn all(&self) -> Result<Vec<ProposalSummaryRow>, StoreError> {
        // The SQL projection excludes content and diff so listing never loads their heavyweight bytes.
        // hazard 2: preserve SQLite's created_at DESC, id DESC tie-break without Rust text sorting.
        self.select("selectAllSummary", &[], |row| row.to_summary())
    }

    fn reject(
        &self,
        id: ProposalId,
        approver_issuer: &str,
        approver_external_id: &str,
        comment: Option<&str>,
        at: OffsetDateTime,
    ) -> Result<bool, StoreError> {
        Ok(self.execute(
            "reject",
            named_params! {
                ":id": ProposalIdColumnAdapter::encode(id), ":issuer": approver_issuer,
                ":externalId": approver_external_id, ":comment": comment, ":at": epoch_millis(at),
            },
        )? == 1)
    }

    fn claim_applying(&self, id: ProposalId) -> Result<bool, StoreError> {
        Ok(self.execute(
            "claimApplying",
            named_params! { ":id": ProposalIdColumnAdapter::encode(id) },
        )? == 1)
    }

    fn reconcile_applying_to_pending(&self) -> Result<i32, StoreError> {
        // hazard 14: Kotlin Long.toInt truncates to the low 32 bits, rather than refusing overflow.
        Ok(self.execute("reconcileApplyingToPending", &[])? as i32)
    }

    fn mark_applied(
        &self,
        id: ProposalId,
        applied_commit: Option<&str>,
        status_reason: Option<&str>,
        approver_issuer: Option<&str>,
        approver_external_id: Option<&str>,
        at: OffsetDateTime,
    ) -> Result<bool, StoreError> {
        // The crash-recovery path binds the approver pair NULL: the original approver is not recorded at claim time.
        Ok(self.execute(
            "markApplied",
            named_params! {
                ":id": ProposalIdColumnAdapter::encode(id), ":appliedCommit": applied_commit,
                ":statusReason": status_reason, ":approverIssuer": approver_issuer,
                ":approverExternalId": approver_external_id, ":at": epoch_millis(at),
            },
        )? == 1)
    }

    fn mark_conflicted(
        &self,
        id: ProposalId,
        status_reason: Option<&str>,
        approver_issuer: Option<&str>,
        approver_external_id: Option<&str>,
        at: OffsetDateTime,
    ) -> Result<bool, StoreError> {
        Ok(self.execute("markConflicted", named_params! {
            ":id": ProposalIdColumnAdapter::encode(id), ":statusReason": status_reason,
            ":approverIssuer": approver_issuer, ":approverExternalId": approver_external_id, ":at": epoch_millis(at),
        })? == 1)
    }

    fn mark_failed(
        &self,
        id: ProposalId,
        status_reason: &str,
        approver_issuer: Option<&str>,
        approver_external_id: Option<&str>,
        at: OffsetDateTime,
    ) -> Result<bool, StoreError> {
        Ok(self.execute("markFailed", named_params! {
            ":id": ProposalIdColumnAdapter::encode(id), ":statusReason": status_reason,
            ":approverIssuer": approver_issuer, ":approverExternalId": approver_external_id, ":at": epoch_millis(at),
        })? == 1)
    }

    fn fail_conflicted(
        &self,
        id: ProposalId,
        status_reason: &str,
        at: OffsetDateTime,
    ) -> Result<bool, StoreError> {
        Ok(self.execute("failConflicted", named_params! {
            ":id": ProposalIdColumnAdapter::encode(id), ":statusReason": status_reason, ":at": epoch_millis(at),
        })? == 1)
    }

    fn rebase_to_pending(
        &self,
        id: ProposalId,
        base_hash: &str,
        diff_artifact: &str,
        target_path: &TreePath,
    ) -> Result<bool, StoreError> {
        // Re-pin the current path because the page may have moved; clear stale decision metadata so
        // the pending row has the same approver/decision shape as a freshly proposed row.
        Ok(self.execute("rebaseToPending", named_params! {
            ":id": ProposalIdColumnAdapter::encode(id), ":baseHash": base_hash,
            ":diffArtifact": diff_artifact, ":targetPath": TreePathColumnAdapter::encode(target_path),
        })? == 1)
    }

    fn mark_pending_from_applying(&self, id: ProposalId) -> Result<bool, StoreError> {
        Ok(self.execute(
            "markPendingFromApplying",
            named_params! { ":id": ProposalIdColumnAdapter::encode(id) },
        )? == 1)
    }

    fn all_applying(&self) -> Result<Vec<ProposalRow>, StoreError> {
        // hazard 2: selectApplying has no ORDER BY, so Kotlin returns SQLite's scan order and nothing promises one.
        self.select("selectApplying", &[], |row| row.to_row())
    }
}

fn store_error(failure: impl std::error::Error + Send + Sync + 'static) -> StoreError {
    StoreError::caused_by(failure.to_string(), failure)
}

fn epoch_millis(at: OffsetDateTime) -> i64 {
    // hazard 14: Kotlin floors negative fractional milliseconds, rather than truncating toward zero.
    at.unix_timestamp_nanos().div_euclid(1_000_000) as i64
}

struct ProposalRead<'a> {
    connection: &'a Connection,
    row: &'a Row<'a>,
}

impl ProposalRead<'_> {
    fn value(&self, column: &str) -> Result<ValueRef<'_>, StoreError> {
        self.row.get_ref(column).map_err(store_error)
    }

    fn optional_text(&self, column: &str) -> Result<Option<String>, StoreError> {
        let value = self.value(column)?;
        match value {
            ValueRef::Null => Ok(None),
            ValueRef::Text(bytes) | ValueRef::Blob(bytes) => Ok(Some(kt::decode_to_string(bytes))),
            // xerial getString uses SQLite's conversion, including REAL formatting, not Rust's Display.
            _ => self
                .connection
                .prepare_cached("SELECT CAST(?1 AS TEXT)")
                .map_err(store_error)?
                .query_row([ToSqlOutput::Borrowed(value)], |row| row.get(0))
                .map_err(store_error),
        }
    }

    fn text(&self, column: &str) -> Result<String, StoreError> {
        self.optional_text(column)?
            .ok_or_else(|| StoreError::new(format!("NULL {column}")))
    }

    fn bytes(&self, column: &str) -> Result<Vec<u8>, StoreError> {
        match self.value(column)? {
            ValueRef::Blob(bytes) | ValueRef::Text(bytes) => Ok(bytes.to_vec()),
            value => self
                .connection
                .prepare_cached("SELECT CAST(?1 AS BLOB)")
                .map_err(store_error)?
                .query_row([ToSqlOutput::Borrowed(value)], |row| row.get(0))
                .map_err(store_error),
        }
    }

    fn long(&self, column: &str) -> Result<Option<i64>, StoreError> {
        let millis = match self.value(column)? {
            ValueRef::Null => return Ok(None),
            ValueRef::Integer(millis) => millis,
            value => self
                .connection
                .prepare_cached("SELECT CAST(?1 AS INTEGER)")
                .map_err(store_error)?
                .query_row([ToSqlOutput::Borrowed(value)], |row| row.get(0))
                .map_err(store_error)?,
        };
        Ok(Some(millis))
    }

    fn instant(&self, column: &str) -> Result<Option<OffsetDateTime>, StoreError> {
        self.long(column)?
            .map(|millis| {
                OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
                    .map_err(store_error)
            })
            .transpose()
    }

    // Read ValueRef before adapting: JDBC coerces wrong storage classes instead of rejecting them.
    // hazard 9: the domain column adapters retain Kotlin's UUID, path and root acceptance rules.
    // hazard 4: TreePath's adapter performs the same NFC normalization as Kotlin.
    fn to_summary(&self) -> Result<ProposalSummaryRow, StoreError> {
        let operation = self.text("operation")?;
        let status = self.text("status")?;
        Ok(ProposalSummaryRow {
            id: ProposalIdColumnAdapter::decode(&self.bytes("id")?).map_err(store_error)?,
            // hazard 13: Kotlin valueOf's message names the enum's JVM class; both enum messages repeat it.
            operation: ProposalOperation::value_of(&operation).ok_or_else(|| {
                StoreError::new(format!(
                    "No enum constant com.plainbase.domain.repository.ProposalOperation.{operation}"
                ))
            })?,
            page_id: if self.value("page_id")? == ValueRef::Null {
                None
            } else {
                Some(PageIdColumnAdapter::decode(&self.bytes("page_id")?).map_err(store_error)?)
            },
            target_path: TreePathColumnAdapter::decode(&self.text("target_path")?)
                .map_err(store_error)?,
            // The stored root is authoritative for where the reviewed proposal applies.
            root: RootNameColumnAdapter::decode(&self.text("root")?).map_err(store_error)?,
            base_hash: self.optional_text("base_hash")?,
            status: ProposalStatus::value_of(&status).ok_or_else(|| {
                StoreError::new(format!(
                    "No enum constant com.plainbase.domain.repository.ProposalStatus.{status}"
                ))
            })?,
            rationale: self.text("rationale")?,
            author_issuer: self.text("author_issuer")?,
            author_external_id: self.text("author_external_id")?,
            author_label: self.text("author_label")?,
            approver_issuer: self.optional_text("approver_issuer")?,
            approver_external_id: self.optional_text("approver_external_id")?,
            decision_comment: self.optional_text("decision_comment")?,
            created_at: self
                .instant("created_at")?
                .ok_or_else(|| StoreError::new("NULL created_at"))?,
            decided_at: self.instant("decided_at")?,
        })
    }

    fn to_row(&self) -> Result<ProposalRow, StoreError> {
        let summary = self.to_summary()?;
        Ok(ProposalRow {
            id: summary.id,
            operation: summary.operation,
            page_id: summary.page_id,
            root: summary.root,
            base_hash: summary.base_hash,
            target_path: summary.target_path,
            proposed_content: self.bytes("proposed_content")?,
            rationale: summary.rationale,
            diff_artifact: self.text("diff_artifact")?,
            status: summary.status,
            author_issuer: summary.author_issuer,
            author_external_id: summary.author_external_id,
            author_label: summary.author_label,
            approver_issuer: summary.approver_issuer,
            approver_external_id: summary.approver_external_id,
            decision_comment: summary.decision_comment,
            created_at: summary.created_at,
            decided_at: summary.decided_at,
            applied_commit: self.optional_text("applied_commit")?,
            status_reason: self.optional_text("status_reason")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::thread;
    use std::time::Duration;

    use plainbase_domain::page::PageId;
    use plainbase_domain::root::RootName;

    use super::super::begin_immediate_sqlite_driver::tests::DatabaseFile;
    use super::*;

    const CONTENT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposals/content.txt"
    ));

    fn instant(millis: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000).unwrap()
    }

    fn at() -> OffsetDateTime {
        instant(1_700_000_100_000)
    }

    fn pending(counter: u32, created_at: OffsetDateTime) -> ProposalRow {
        ProposalRow {
            id: ProposalId::require(&format!("01900000-0000-7000-9000-{counter:012}")).unwrap(),
            operation: ProposalOperation::Edit,
            page_id: Some(PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap()),
            base_hash: Some(format!("sha256:{}", "0".repeat(64))),
            target_path: TreePath::require("guides/deploy.md").unwrap(),
            proposed_content: CONTENT.as_bytes().to_vec(),
            rationale: "fix a typo".into(),
            diff_artifact: "@@ -1,1 +1,1 @@\n-a\n+b\n".into(),
            status: ProposalStatus::Pending,
            author_issuer: "agent".into(),
            author_external_id: "pb_abc".into(),
            author_label: "ci-bot".into(),
            approver_issuer: None,
            approver_external_id: None,
            decision_comment: None,
            created_at,
            decided_at: None,
            applied_commit: None,
            status_reason: None,
            root: RootName::PRIMARY,
        }
    }

    fn row() -> ProposalRow {
        pending(1, instant(1_700_000_000_000))
    }

    fn repo() -> (DatabaseFile, SqlDelightProposalRepository) {
        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        let db = Arc::new(AppDb::new(
            move || Connection::open(&path),
            Duration::from_millis(3000),
        ));
        (file, SqlDelightProposalRepository::new(db))
    }

    fn read(repo: &SqlDelightProposalRepository, id: ProposalId) -> ProposalRow {
        repo.find_by_id(id).unwrap().unwrap()
    }

    fn update(repo: &SqlDelightProposalRepository, sql: &str) {
        repo.db
            .read::<_, StoreError>(|c| c.execute_batch(sql).map_err(store_error))
            .unwrap();
    }

    fn assert_same(actual: &ProposalRow, expected: &ProposalRow) {
        assert_eq!(actual.id, expected.id);
        assert_eq!(actual.operation, expected.operation);
        assert_eq!(actual.page_id, expected.page_id);
        assert_eq!(actual.root, expected.root);
        assert_eq!(actual.base_hash, expected.base_hash);
        assert_eq!(actual.target_path, expected.target_path);
        assert_eq!(actual.proposed_content, expected.proposed_content);
        assert_eq!(actual.rationale, expected.rationale);
        assert_eq!(actual.diff_artifact, expected.diff_artifact);
        assert_eq!(actual.status, expected.status);
        assert_eq!(actual.author_issuer, expected.author_issuer);
        assert_eq!(actual.author_external_id, expected.author_external_id);
        assert_eq!(actual.author_label, expected.author_label);
        assert_eq!(actual.approver_issuer, expected.approver_issuer);
        assert_eq!(actual.approver_external_id, expected.approver_external_id);
        assert_eq!(actual.decision_comment, expected.decision_comment);
        assert_eq!(actual.created_at, expected.created_at);
        assert_eq!(actual.decided_at, expected.decided_at);
        assert_eq!(actual.applied_commit, expected.applied_commit);
        assert_eq!(actual.status_reason, expected.status_reason);
    }

    #[test]
    fn a_fresh_insert_lands_the_current_primary_root_docs_the_domain_row_stays_root_blind_until_c4()
    {
        let (_file, repo) = repo();
        repo.insert(row()).unwrap();
        let count: i64 = repo
            .db
            .read::<_, StoreError>(|c| {
                c.query_row(
                    "SELECT count(*) FROM proposals WHERE root = 'docs'",
                    [],
                    |r| r.get(0),
                )
                .map_err(store_error)
            })
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn a_stored_proposal_round_trips_every_column_proposed_content_byte_identical() {
        let (_file, repo) = repo();
        let expected = row();
        repo.insert(row()).unwrap();
        assert_same(&read(&repo, expected.id), &expected);
    }

    #[test]
    fn all_returns_proposals_newest_first_stable_for_same_millis_inserts_via_the_id_desc_tie_break()
    {
        let (_file, repo) = repo();
        let t = instant(1_700_000_000_000);
        repo.insert(pending(1, t)).unwrap();
        repo.insert(pending(2, t)).unwrap();
        repo.insert(pending(3, t + time::Duration::seconds(1)))
            .unwrap();
        let ids = repo
            .all()
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            vec![pending(3, t).id, pending(2, t).id, pending(1, t).id]
        );
    }

    #[test]
    fn reject_flips_pending_rejected_once_a_second_reject_of_the_now_terminal_row_returns_false() {
        let (_file, repo) = repo();
        let id = row().id;
        repo.insert(row()).unwrap();
        assert!(
            repo.reject(id, "builtin", "alice", Some("no thanks"), at())
                .unwrap()
        );
        let rejected = read(&repo, id);
        assert_eq!(rejected.status, ProposalStatus::Rejected);
        assert_eq!(rejected.approver_issuer.as_deref(), Some("builtin"));
        assert_eq!(rejected.approver_external_id.as_deref(), Some("alice"));
        assert_eq!(rejected.decision_comment.as_deref(), Some("no thanks"));
        assert_eq!(rejected.decided_at, Some(at()));
        assert!(!repo.reject(id, "builtin", "alice", None, at()).unwrap());
    }

    #[test]
    fn reconcile_applying_to_pending_returns_an_applying_row_to_pending_and_leaves_terminal_rows_untouched()
     {
        let (_file, repo) = repo();
        let applying = row().id;
        let rejected = pending(2, row().created_at).id;
        repo.insert(row()).unwrap();
        repo.insert(pending(2, row().created_at)).unwrap();
        assert!(repo.claim_applying(applying).unwrap());
        assert!(
            repo.reject(rejected, "builtin", "alice", None, at())
                .unwrap()
        );
        assert_eq!(repo.reconcile_applying_to_pending().unwrap(), 1);
        assert_eq!(read(&repo, applying).status, ProposalStatus::Pending);
        assert_eq!(read(&repo, rejected).status, ProposalStatus::Rejected);
    }

    #[test]
    fn claim_applying_is_a_cas_a_pending_row_claims_once_then_a_re_claim_of_the_now_applying_row_returns_false()
     {
        let (_file, repo) = repo();
        let id = row().id;
        repo.insert(row()).unwrap();
        assert!(repo.claim_applying(id).unwrap());
        assert!(!repo.claim_applying(id).unwrap());
        assert_eq!(read(&repo, id).status, ProposalStatus::Applying);
    }

    #[test]
    fn mark_applied_flips_applying_applied_once_stamping_commit_reason_approver_a_second_mark_applied_is_false()
     {
        let (_file, repo) = repo();
        let id = row().id;
        repo.insert(row()).unwrap();
        assert!(repo.claim_applying(id).unwrap());
        assert!(
            repo.mark_applied(
                id,
                Some("deadbeef"),
                Some("reindex_deferred"),
                Some("builtin"),
                Some("alice"),
                at()
            )
            .unwrap()
        );
        let applied = read(&repo, id);
        assert_eq!(applied.status, ProposalStatus::Applied);
        assert_eq!(applied.applied_commit.as_deref(), Some("deadbeef"));
        assert_eq!(applied.status_reason.as_deref(), Some("reindex_deferred"));
        assert_eq!(applied.approver_issuer.as_deref(), Some("builtin"));
        assert_eq!(applied.approver_external_id.as_deref(), Some("alice"));
        assert_eq!(applied.decided_at, Some(at()));
        assert!(
            !repo
                .mark_applied(
                    id,
                    Some("other"),
                    None,
                    Some("builtin"),
                    Some("alice"),
                    at()
                )
                .unwrap()
        );
    }

    #[test]
    fn mark_applied_with_a_null_approver_pair_stamps_applied_with_approver_columns_null_the_recovery_shape()
     {
        let (_file, repo) = repo();
        let id = row().id;
        repo.insert(row()).unwrap();
        assert!(repo.claim_applying(id).unwrap());
        assert!(
            repo.mark_applied(id, None, Some("recovered"), None, None, at())
                .unwrap()
        );
        let applied = read(&repo, id);
        assert_eq!(applied.status, ProposalStatus::Applied);
        assert_eq!(applied.applied_commit, None);
        assert_eq!(applied.status_reason.as_deref(), Some("recovered"));
        assert_eq!(applied.approver_issuer, None);
        assert_eq!(applied.approver_external_id, None);
    }

    #[test]
    fn mark_conflicted_and_mark_failed_flip_applying_terminal_once_a_second_call_is_false() {
        let (_file, repo) = repo();
        let c = row().id;
        let f = pending(2, row().created_at).id;
        repo.insert(row()).unwrap();
        repo.insert(pending(2, row().created_at)).unwrap();
        assert!(repo.claim_applying(c).unwrap());
        assert!(repo.claim_applying(f).unwrap());
        assert!(
            repo.mark_conflicted(
                c,
                Some("content_changed"),
                Some("builtin"),
                Some("alice"),
                at()
            )
            .unwrap()
        );
        assert!(
            repo.mark_failed(f, "unreadable", Some("builtin"), Some("alice"), at())
                .unwrap()
        );
        assert_eq!(read(&repo, c).status, ProposalStatus::Conflicted);
        assert_eq!(
            read(&repo, c).status_reason.as_deref(),
            Some("content_changed")
        );
        assert_eq!(read(&repo, f).status, ProposalStatus::Failed);
        assert_eq!(read(&repo, f).status_reason.as_deref(), Some("unreadable"));
        assert!(
            !repo
                .mark_conflicted(c, Some("x"), Some("builtin"), Some("alice"), at())
                .unwrap()
        );
        assert!(
            !repo
                .mark_failed(f, "x", Some("builtin"), Some("alice"), at())
                .unwrap()
        );
    }

    #[test]
    fn fail_conflicted_flips_conflicted_failed_once_false_on_a_non_conflicted_row() {
        let (_file, repo) = repo();
        let id = row().id;
        repo.insert(row()).unwrap();
        assert!(
            !repo
                .fail_conflicted(id, "rebase_target_gone", at())
                .unwrap()
        );
        assert!(repo.claim_applying(id).unwrap());
        assert!(
            repo.mark_conflicted(
                id,
                Some("content_changed"),
                Some("builtin"),
                Some("alice"),
                at()
            )
            .unwrap()
        );
        assert!(
            repo.fail_conflicted(id, "rebase_target_gone", at())
                .unwrap()
        );
        assert_eq!(read(&repo, id).status, ProposalStatus::Failed);
        assert_eq!(
            read(&repo, id).status_reason.as_deref(),
            Some("rebase_target_gone")
        );
        assert!(!repo.fail_conflicted(id, "x", at()).unwrap());
    }

    #[test]
    fn rebase_to_pending_flips_conflicted_pending_once_re_pinning_base_diff_leaving_proposed_content_byte_identical()
     {
        let (_file, repo) = repo();
        let original = row();
        let id = original.id;
        repo.insert(row()).unwrap();
        assert!(repo.claim_applying(id).unwrap());
        assert!(
            repo.mark_conflicted(
                id,
                Some("content_changed"),
                Some("builtin"),
                Some("alice"),
                at()
            )
            .unwrap()
        );
        let before = read(&repo, id);
        assert_eq!(before.approver_issuer.as_deref(), Some("builtin"));
        assert_eq!(before.approver_external_id.as_deref(), Some("alice"));
        assert_eq!(before.decided_at, Some(at()));
        let moved = TreePath::require("guides/relocated.md").unwrap();
        let base = format!("sha256:{}", "a".repeat(64));
        assert!(
            repo.rebase_to_pending(id, &base, "@@ -1,1 +1,1 @@\n-x\n+y\n", &moved)
                .unwrap()
        );
        let rebased = read(&repo, id);
        assert_eq!(rebased.status, ProposalStatus::Pending);
        assert_eq!(rebased.base_hash.as_deref(), Some(base.as_str()));
        assert_eq!(rebased.diff_artifact, "@@ -1,1 +1,1 @@\n-x\n+y\n");
        assert_eq!(rebased.target_path, moved);
        assert_eq!(rebased.status_reason, None);
        assert_eq!(rebased.approver_issuer, None);
        assert_eq!(rebased.approver_external_id, None);
        assert_eq!(rebased.decided_at, None);
        assert_eq!(rebased.proposed_content, original.proposed_content);
        assert!(
            !repo
                .rebase_to_pending(id, &format!("sha256:{}", "b".repeat(64)), "z", &moved)
                .unwrap()
        );
    }

    #[test]
    fn mark_pending_from_applying_flips_applying_pending_once_per_row_false_on_a_non_applying_row()
    {
        let (_file, repo) = repo();
        let id = row().id;
        repo.insert(row()).unwrap();
        assert!(!repo.mark_pending_from_applying(id).unwrap());
        assert!(repo.claim_applying(id).unwrap());
        assert!(repo.mark_pending_from_applying(id).unwrap());
        assert_eq!(read(&repo, id).status, ProposalStatus::Pending);
    }

    #[test]
    fn all_applying_returns_only_applying_rows_with_full_proposed_content_page_id() {
        let (_file, repo) = repo();
        let original = row();
        repo.insert(row()).unwrap();
        repo.insert(pending(2, original.created_at)).unwrap();
        assert!(repo.claim_applying(original.id).unwrap());
        let rows = repo.all_applying().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, original.id);
        assert_eq!(rows[0].page_id, original.page_id);
        assert_eq!(rows[0].proposed_content, original.proposed_content);
    }

    #[test]
    fn two_concurrent_claim_applying_calls_exactly_one_wins_the_row_ends_applying() {
        let (_file, repo) = repo();
        let id = row().id;
        let mut initial = row();
        initial.target_path = TreePath::require("a.md").unwrap();
        initial.proposed_content = b"x".to_vec();
        initial.rationale = "r".into();
        initial.diff_artifact.clear();
        initial.author_external_id = "pb_a".into();
        initial.author_label = "ci".into();
        repo.insert(initial).unwrap();
        let repo = Arc::new(repo);
        let start = Arc::new(Barrier::new(3));
        // Both threads use one repository and database. Separate private memory databases would make
        // the race vacuous; the shared file also exercises AppDb's independent concurrent connections.
        let a = {
            let repo = Arc::clone(&repo);
            let start = Arc::clone(&start);
            thread::spawn(move || {
                start.wait();
                repo.claim_applying(id).unwrap()
            })
        };
        let b = {
            let repo = Arc::clone(&repo);
            let start = Arc::clone(&start);
            thread::spawn(move || {
                start.wait();
                repo.claim_applying(id).unwrap()
            })
        };
        start.wait();
        assert_eq!(u8::from(a.join().unwrap()) + u8::from(b.join().unwrap()), 1);
        assert_eq!(read(&repo, id).status, ProposalStatus::Applying);
    }

    #[test]
    fn schema_18_contains_an_empty_proposals_table() {
        let (_file, repo) = repo();
        assert!(repo.all().unwrap().is_empty());
        let name: String = repo
            .db
            .read::<_, StoreError>(|c| {
                c.query_row(
                    "SELECT name FROM sqlite_master WHERE type='table' AND name='proposals'",
                    [],
                    |r| r.get(0),
                )
                .map_err(store_error)
            })
            .unwrap();
        assert_eq!(name, "proposals");
    }

    fn transition(repo: &SqlDelightProposalRepository, label: &str, id: ProposalId) -> bool {
        match label {
            "reject" => repo.reject(id, "builtin", "alice", Some("no thanks"), at()),
            "claimApplying" => repo.claim_applying(id),
            "markApplied" => repo.mark_applied(
                id,
                Some("commit"),
                Some("reason"),
                Some("builtin"),
                Some("alice"),
                at(),
            ),
            "markConflicted" => {
                repo.mark_conflicted(id, Some("reason"), Some("builtin"), Some("alice"), at())
            }
            "markFailed" => repo.mark_failed(id, "reason", Some("builtin"), Some("alice"), at()),
            "failConflicted" => repo.fail_conflicted(id, "reason", at()),
            "rebaseToPending" => repo.rebase_to_pending(
                id,
                "new-base",
                "new-diff",
                &TreePath::require("moved.md").unwrap(),
            ),
            "markPendingFromApplying" => repo.mark_pending_from_applying(id),
            _ => panic!("unknown transition {label}"),
        }
        .unwrap()
    }

    #[test]
    fn every_cas_refuses_missing_and_wrong_source_status_without_changing_any_column() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/proposals/cas.tsv"
        ));
        assert_eq!(cases.split_terminator('\n').count(), 8);
        for case in cases.split_terminator('\n') {
            let (label, source) = case.split_once('\t').unwrap();
            for status in ProposalStatus::ENTRIES {
                let (_file, repo) = repo();
                let id = row().id;
                assert!(!transition(&repo, label, id), "{label} missing id");
                let mut initial = row();
                initial.status = status;
                initial.root = RootName::require("notes").unwrap();
                initial.approver_issuer = Some("old-issuer".into());
                initial.approver_external_id = Some("old-actor".into());
                initial.decision_comment = Some("old-comment".into());
                initial.decided_at = Some(instant(-1));
                initial.applied_commit = Some("old-commit".into());
                initial.status_reason = Some("old-reason".into());
                repo.insert(initial).unwrap();
                let before = read(&repo, id);
                let won = transition(&repo, label, id);
                assert_eq!(won, status.name() == source, "{label} from {status:?}");
                let after = read(&repo, id);
                if !won {
                    assert_same(&after, &before);
                } else {
                    // A successful CAS must preserve all columns that its SQL does not name.
                    let mut expected = before;
                    match label {
                        "reject" => {
                            expected.status = ProposalStatus::Rejected;
                            expected.approver_issuer = Some("builtin".into());
                            expected.approver_external_id = Some("alice".into());
                            expected.decision_comment = Some("no thanks".into());
                            expected.decided_at = Some(at());
                        }
                        "claimApplying" => expected.status = ProposalStatus::Applying,
                        "markPendingFromApplying" => expected.status = ProposalStatus::Pending,
                        "rebaseToPending" => {
                            expected.status = ProposalStatus::Pending;
                            expected.base_hash = Some("new-base".into());
                            expected.diff_artifact = "new-diff".into();
                            expected.target_path = TreePath::require("moved.md").unwrap();
                            expected.status_reason = None;
                            expected.approver_issuer = None;
                            expected.approver_external_id = None;
                            expected.decided_at = None;
                        }
                        _ => {
                            expected.status = match label {
                                "markApplied" => ProposalStatus::Applied,
                                "markConflicted" => ProposalStatus::Conflicted,
                                _ => ProposalStatus::Failed,
                            };
                            expected.status_reason = Some("reason".into());
                            expected.decided_at = Some(at());
                            if label != "failConflicted" {
                                expected.approver_issuer = Some("builtin".into());
                                expected.approver_external_id = Some("alice".into());
                            }
                            if label == "markApplied" {
                                expected.applied_commit = Some("commit".into());
                            }
                        }
                    }
                    assert_same(&after, &expected);
                }
            }
        }
    }

    #[test]
    fn create_rows_nullable_metadata_and_sub_millisecond_negative_instants_round_trip() {
        let (_file, repo) = repo();
        let mut initial = row();
        initial.operation = ProposalOperation::Create;
        initial.page_id = None;
        initial.base_hash = None;
        initial.created_at = OffsetDateTime::from_unix_timestamp_nanos(-1).unwrap();
        initial.decided_at = Some(OffsetDateTime::from_unix_timestamp_nanos(1_999_999).unwrap());
        let id = initial.id;
        repo.insert(initial).unwrap();
        let got = read(&repo, id);
        assert_eq!(got.operation, ProposalOperation::Create);
        assert_eq!(got.page_id, None);
        assert_eq!(got.base_hash, None);
        assert_eq!(got.created_at, instant(-1));
        assert_eq!(got.decided_at, Some(instant(1)));
        assert!(repo.insert(row()).is_err());
        assert!(repo.find_by_id(pending(2, at()).id).unwrap().is_none());
        let summary = repo.all().unwrap().pop().unwrap();
        assert_eq!(summary.operation, got.operation);
        assert_eq!(summary.created_at, got.created_at);
        assert_eq!(summary.decided_at, got.decided_at);
    }

    #[test]
    fn reconcile_preserves_every_other_column_and_returns_zero_when_nothing_matches() {
        let (_file, repo) = repo();
        let mut original = row();
        original.status = ProposalStatus::Applying;
        original.approver_issuer = Some("issuer".into());
        original.approver_external_id = Some("actor".into());
        original.decided_at = Some(at());
        original.decision_comment = Some("comment".into());
        original.status_reason = Some("reason".into());
        original.applied_commit = Some("commit".into());
        let id = original.id;
        repo.insert(original).unwrap();
        let mut expected = read(&repo, id);
        expected.status = ProposalStatus::Pending;
        assert_eq!(repo.reconcile_applying_to_pending().unwrap(), 1);
        assert_same(&read(&repo, id), &expected);
        assert_eq!(repo.reconcile_applying_to_pending().unwrap(), 0);
    }

    #[test]
    fn corrupt_stored_names_and_domain_values_are_errors_rather_than_absent_rows() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/proposals/corrupt.sql"
        ));
        assert_eq!(cases.split_terminator('\n').count(), 6);
        for sql in cases.split_terminator('\n') {
            let (_file, repo) = repo();
            repo.insert(row()).unwrap();
            update(&repo, sql);
            assert!(repo.find_by_id(row().id).is_err(), "{sql}");
            assert!(repo.all().is_err(), "{sql}");
        }
    }

    #[test]
    fn wrong_storage_classes_are_coerced_at_every_read_site_before_column_adapters() {
        let (_file, repo) = repo();
        repo.insert(row()).unwrap();
        update(
            &repo,
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/proposals/wrong-storage.sql"
            )),
        );
        let got = read(&repo, row().id);
        let ascii_id = PageIdColumnAdapter::decode(b"abcdefghijklmnop").unwrap();
        assert_eq!(got.page_id, Some(ascii_id));
        assert_eq!(got.target_path.value(), "a.md");
        assert_eq!(got.root, RootName::PRIMARY);
        assert_eq!(got.proposed_content, b"payload");
        assert_eq!(got.rationale, "reason");
        assert_eq!(got.diff_artifact, "diff");
        assert_eq!(got.created_at, instant(12));
        assert_eq!(got.decided_at, Some(instant(-12)));
        assert_eq!(got.author_label, "\u{fffd}");
        let summary = repo.all().unwrap().pop().unwrap();
        assert_eq!(summary.page_id, got.page_id);
        assert_eq!(summary.target_path, got.target_path);
        assert_eq!(summary.root, got.root);
        assert!(repo.claim_applying(row().id).unwrap());
        let applying = repo.all_applying().unwrap().pop().unwrap();
        assert_eq!(applying.proposed_content, got.proposed_content);
        // A TEXT primary key is decodable by JDBC; blob-bound lookup still does not match it.
        update(&repo, "UPDATE proposals SET id = 'abcdefghijklmnop'");
        assert!(repo.find_by_id(row().id).unwrap().is_none());
        let id = ProposalIdColumnAdapter::decode(b"abcdefghijklmnop").unwrap();
        assert_eq!(repo.all().unwrap()[0].id, id);
        assert_eq!(repo.all_applying().unwrap()[0].id, id);
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn jdbc_wrong_storage_class_conversions_match_the_xerial_oracle() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/proposals/jdbc.tsv"
        ));
        assert_eq!(cases.split_terminator('\n').count(), 11);
        let (_file, repo) = repo();
        repo.db
            .read::<_, StoreError>(|connection| {
                for case in cases.split_terminator('\n') {
                    let columns: Vec<_> = case.split('\t').collect();
                    assert_eq!(columns.len(), 4);
                    let mut statement = connection
                        .prepare(&format!("SELECT {} AS value", columns[0]))
                        .map_err(store_error)?;
                    let mut rows = statement.query([]).map_err(store_error)?;
                    let row = rows.next().map_err(store_error)?.unwrap();
                    let read = ProposalRead { connection, row };
                    let text = read.optional_text("value")?;
                    assert_eq!(
                        text.as_deref()
                            .map(|v| hex(v.as_bytes()))
                            .unwrap_or_else(|| "null".into()),
                        columns[2],
                        "text: {}",
                        columns[0]
                    );
                    if columns[1] != "null" {
                        assert_eq!(
                            hex(&read.bytes("value")?),
                            columns[1],
                            "bytes: {}",
                            columns[0]
                        );
                    }
                    let long = read.long("value")?.unwrap_or(0);
                    assert_eq!(long.to_string(), columns[3], "long: {}", columns[0]);
                }
                Ok(())
            })
            .unwrap();
    }
}
