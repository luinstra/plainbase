//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightRootTopologyRepository.kt`.

use std::sync::Arc;

use indexmap::IndexSet;
use plainbase_domain::content::{RawByteOrder, TreePath};
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{RootTopologyRepository, StoreError};
use plainbase_domain::root::{
    AtRisk, BindingRef, BindingStatus, RootBinding, RootName, RootTopology,
};
use rusqlite::{Connection, named_params};
use serde::{Deserialize, Serialize};

use super::rows::{column_long, store_error, stored_bytes, stored_text};
use super::{AppDb, PageIdColumnAdapter, RootNameColumnAdapter, TreePathColumnAdapter, query};

/// The durable binding latch shares the database with id_map and root_observation. Snapshotting what a
/// rebind puts at risk and revoking proofs against the old tree must commit with the binding itself;
/// recording a latch without its snapshot would leave nothing behind the safety boundary.
pub struct SqlDelightRootTopologyRepository {
    db: Arc<AppDb>,
}

impl std::fmt::Debug for SqlDelightRootTopologyRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlDelightRootTopologyRepository")
            .finish_non_exhaustive()
    }
}

impl SqlDelightRootTopologyRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self { db }
    }
}

// SQL and column decode failures from observeBinding abort application construction. BindingLatch's
// rebuild failures are logged by the scheduler as "scheduled rebuild failed"; the write pipeline
// reports written but unindexed, and the HTTP layer answers request-path failures with internal_error.
// Keep StoreError for those callers to handle.
impl RootTopologyRepository for SqlDelightRootTopologyRepository {
    fn topology(&self, root: &RootName) -> Result<Option<RootTopology>, StoreError> {
        self.db.autocommit(|connection| {
            let Some(row) = select_topology(connection, root)? else {
                return Ok(None);
            };
            // A bad snapshot is an existing, unsatisfiable latch, never an absent or empty one.
            let (at_risk, failure) = decode(&row.at_risk);
            if let Some(failure) = failure {
                log_decode_failure(root, failure);
            }
            Ok(Some(RootTopology {
                root: row.root,
                binding: RootBinding::new(row.binding),
                status: status(&row.status),
                at_risk,
            }))
        })
    }

    fn observe_binding(
        &self,
        root: &RootName,
        binding: &RootBinding,
    ) -> Result<RootTopology, StoreError> {
        // Capture levels and fields before/inside the transaction, but render only after commit: a
        // blocked log consumer must never extend the app DB's whole-body write lock.
        let warn_enabled = tracing::enabled!(tracing::Level::WARN);
        let error_enabled = tracing::enabled!(tracing::Level::ERROR);
        let mut rebind = None;
        let mut decode_failure = None;
        // The JVM server joins an existing same-thread transaction through its thread-local connection.
        // The sole caller, BindingLatch.observe during application startup, opens none;
        // AppDb refuses same-thread reentry with Err instead of joining.
        let topology = self.db.write(|connection| {
            let existing = select_topology(connection, root)?;
            if let Some(existing) = &existing
                && existing.binding == binding.value()
            {
                // An unchanged binding keeps earned trust AND its original snapshot. An unresolved
                // row must still satisfy the same set it was latched against, not today's live rows.
                let (at_risk, failure) = decode(&existing.at_risk);
                if error_enabled {
                    decode_failure = failure;
                }
                return Ok(RootTopology {
                    root: root.clone(),
                    binding: binding.clone(),
                    status: status(&existing.status),
                    at_risk,
                });
            }
            // First sight and change both claim a tree never verified: durable rows describe somewhere
            // else until witnessed here. Decode ALL rows before filtering, like SQLDelight's adapter.
            let refs = {
                let mut statement = connection
                    .prepare_cached(query("IdMap", "selectAllBindings")?)
                    .map_err(store_error)?;
                let mut rows = statement.query([]).map_err(store_error)?;
                // Retain SELECT order, including the first occurrence of duplicate bindings.
                let mut refs = IndexSet::new();
                while let Some(row) = rows.next().map_err(store_error)? {
                    let stored_root =
                        RootNameColumnAdapter::decode(&stored_text(connection, row, "root")?)
                            .map_err(store_error)?;
                    let path =
                        TreePathColumnAdapter::decode(&stored_text(connection, row, "path")?)
                            .map_err(store_error)?;
                    let id = PageIdColumnAdapter::decode(&stored_bytes(connection, row, "id")?)
                        .map_err(store_error)?;
                    if &stored_root == root {
                        refs.insert(BindingRef { path, id });
                    }
                }
                refs
            };
            connection
                .prepare_cached(query("RootTopology", "upsertTopology")?)
                .map_err(store_error)?
                .execute(
                    named_params! { ":root": root.value(), ":binding": binding.value(),
                    ":status": BindingStatus::Unresolved.name(), ":atRisk": encode(&refs)? },
                )
                .map_err(store_error)?;
            // A rebind revokes every proof of the old tree in this SAME transaction. The upsert leaves
            // binding_epoch alone, as the retirement repository's revocation does.
            let next_observation_id = {
                let mut observation = connection
                    .prepare_cached(query("RootObservation", "selectObservation")?)
                    .map_err(store_error)?;
                let mut observations = observation.query([root.value()]).map_err(store_error)?;
                match observations.next().map_err(store_error)? {
                    // Observation stamps wrap at the signed integer boundary.
                    Some(row) => column_long(connection, row, "observation_id")
                        .map_err(store_error)?
                        .wrapping_add(1),
                    None => 1,
                }
            };
            connection
                .prepare_cached(query("RootObservation", "upsertObservation")?)
                .map_err(store_error)?
                .execute(
                    named_params! { ":root": root.value(), ":observationId": next_observation_id },
                )
                .map_err(store_error)?;
            if warn_enabled {
                rebind = Some(Rebind {
                    binding: binding.value().to_owned(),
                    previous: existing.map(|row| row.binding),
                    at_risk_count: refs.len(),
                });
            }
            Ok(RootTopology {
                root: root.clone(),
                binding: binding.clone(),
                status: BindingStatus::Unresolved,
                at_risk: AtRisk::Bindings { refs },
            })
        })?;
        if let Some(change) = rebind {
            let previous = change.previous.map_or_else(
                || " (first sight)".to_owned(),
                |previous| format!(" (it was bound to {previous})"),
            );
            tracing::warn!(
                "root '{root}' is now bound to {}{previous}: UNRESOLVED, with {} binding(s) at risk. It proves NOTHING until they are witnessed BY IDENTITY there - a LIST of the wrong bucket is a perfectly successful LIST",
                change.binding,
                change.at_risk_count,
            );
        }
        if let Some(failure) = decode_failure {
            log_decode_failure(root, failure);
        }
        Ok(topology)
    }

    fn trust(&self, root: &RootName) -> Result<(), StoreError> {
        self.db.autocommit(|connection| {
            connection
                .prepare_cached(query("RootTopology", "updateStatus")?)
                .map_err(store_error)?
                .execute(named_params! { ":status": BindingStatus::Trusted.name(), ":root": root.value() })
                .map_err(store_error)?;
            Ok(())
        })
    }
}

struct StoredTopology {
    root: RootName,
    binding: String,
    status: String,
    at_risk: String,
}

fn select_topology(
    connection: &Connection,
    root: &RootName,
) -> Result<Option<StoredTopology>, StoreError> {
    let mut statement = connection
        .prepare_cached(query("RootTopology", "selectTopology")?)
        .map_err(store_error)?;
    let mut rows = statement.query([root.value()]).map_err(store_error)?;
    let Some(row) = rows.next().map_err(store_error)? else {
        return Ok(None);
    };
    Ok(Some(StoredTopology {
        root: RootNameColumnAdapter::decode(&stored_text(connection, row, "root")?)
            .map_err(store_error)?,
        binding: stored_text(connection, row, "binding")?,
        status: stored_text(connection, row, "status")?,
        at_risk: stored_text(connection, row, "at_risk")?,
    }))
}

fn status(raw: &str) -> BindingStatus {
    if raw == BindingStatus::Trusted.name() {
        BindingStatus::Trusted
    } else {
        BindingStatus::Unresolved
    }
}

// The warn's fields are captured under the transaction and rendered after it returns.
struct Rebind {
    binding: String,
    previous: Option<String>,
    at_risk_count: usize,
}

const AT_RISK_VERSION: i32 = 1;

// These are two plain JSON classes, with no discriminator. The JVM server rejects unknown fields
// at both levels and requires every field; serde must not silently discard a future safety rule.
// serde is stricter than kotlinx's default Json, which also accepts duplicate keys (last wins),
// quoted, leading-zero and exponent integers, and raw control characters (NUL aside, which
// TreePath refuses) or lone surrogate escapes in a path: such a hand-written row is Unreadable
// here but readable in Kotlin. Every row either encoder writes decodes the same on both sides.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AtRiskDocument {
    version: i32,
    bindings: Vec<AtRiskBinding>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AtRiskBinding {
    path: String,
    id: String,
}

/// Sort NFC paths by raw unsigned UTF-8 bytes so the durable document is deterministic rather than
/// map-iteration-shaped, using the same total order as the store's NFC collision rule.
fn encode(refs: &IndexSet<BindingRef>) -> Result<String, StoreError> {
    let mut bindings: Vec<_> = refs
        .iter()
        .map(|binding| AtRiskBinding {
            path: binding.path.value(),
            id: binding.id.value(),
        })
        .collect();
    // Match the JVM server's explicit raw byte ordering rather than its default UTF-16 string ordering.
    bindings.sort_by(|left, right| RawByteOrder::compare(&left.path, &right.path));
    serde_json::to_string(&AtRiskDocument {
        version: AT_RISK_VERSION,
        bindings,
    })
    .map_err(store_error)
}

/// Corruption must never become an empty set: an empty latch is trivially satisfied and could trust
/// itself. Return the failure as data so callers inside a transaction can defer its log until commit.
fn decode(raw: &str) -> (AtRisk, Option<DecodeFailure>) {
    let document: AtRiskDocument = match serde_json::from_str(raw) {
        Ok(document) => document,
        Err(failure) => {
            return (
                AtRisk::Unreadable,
                Some(DecodeFailure::Undecodable(failure.to_string())),
            );
        }
    };
    if document.version != AT_RISK_VERSION {
        return (
            AtRisk::Unreadable,
            Some(DecodeFailure::WrongVersion(document.version)),
        );
    }
    // Preserve first-occurrence order while removing duplicates, as the JVM server does.
    let mut refs = IndexSet::new();
    for binding in document.bindings {
        // Use the domain's NFC TreePath and JVM-compatible PageId acceptance rules.
        let path = TreePath::of(&binding.path);
        let id = PageId::of(&binding.id);
        let (Some(path), Some(id)) = (path, id) else {
            return (
                AtRisk::Unreadable,
                Some(DecodeFailure::InvalidBinding(binding.path)),
            );
        };
        refs.insert(BindingRef { path, id });
    }
    (AtRisk::Bindings { refs }, None)
}

enum DecodeFailure {
    Undecodable(String),
    WrongVersion(i32),
    InvalidBinding(String),
}

// One renderer keeps immediate topology reads and deferred observe_binding failures identical.
fn log_decode_failure(root: &RootName, failure: DecodeFailure) {
    match failure {
        DecodeFailure::Undecodable(detail) => tracing::error!(
            "root '{root}''s at-risk snapshot is undecodable ({detail}): it can satisfy NOTHING, so the root stays UNRESOLVED"
        ),
        DecodeFailure::WrongVersion(version) => tracing::error!(
            "root '{root}''s at-risk snapshot is version {version} (expected {AT_RISK_VERSION}): it can satisfy NOTHING, so the root stays UNRESOLVED"
        ),
        DecodeFailure::InvalidBinding(path) => tracing::error!(
            "root '{root}''s at-risk snapshot names an invalid binding ('{path}'): the root stays UNRESOLVED"
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Mutex;
    use std::time::Duration;

    use indexmap::IndexMap;
    use plainbase_domain::root::{BindingEpoch, BindingLatch, ObjectManifest};
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::subscriber::Interest;
    use tracing::{Event, Level, Metadata, Subscriber};

    use super::super::begin_immediate_sqlite_driver::tests::DatabaseFile;
    use super::*;

    const CORRUPT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/topology/corrupt.tsv"
    ));
    const EXTRA_CORRUPT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/topology/extra-corrupt.tsv"
    ));
    const ORDERED_SQL: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/topology/ordered.sql"
    ));
    const ORDERED_JSON: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/topology/ordered.json"
    ));
    const NORMALIZED: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/topology/normalized.json"
    ));
    const STATUSES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/topology/status.tsv"
    ));

    fn fixture() -> (
        DatabaseFile,
        Arc<AppDb>,
        Arc<SqlDelightRootTopologyRepository>,
    ) {
        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        let db = Arc::new(AppDb::new(
            move || Connection::open(&path),
            Duration::from_millis(1000),
        ));
        let repository = Arc::new(SqlDelightRootTopologyRepository::new(Arc::clone(&db)));
        (file, db, repository)
    }

    fn binding() -> RootBinding {
        RootBinding::new("https://objects.example|handbook|")
    }

    #[test]
    fn null_topology_columns_name_the_stored_column() {
        for (sql, expected) in [
            ("ALTER TABLE root_topology RENAME TO original_topology;
                CREATE TABLE root_topology AS SELECT * FROM original_topology;
                UPDATE root_topology SET binding = NULL",
                "Invalid column type Null at index: 1, name: binding"),
            ("ALTER TABLE id_map RENAME TO original_id_map;
                CREATE TABLE id_map AS SELECT * FROM original_id_map;
                INSERT INTO id_map(root, path, id, materialized) VALUES ('main', 'page.md', NULL, 0)",
                "Invalid column type Null at index: 2, name: id"),
            ("ALTER TABLE root_observation RENAME TO original_observation;
                CREATE TABLE root_observation AS SELECT * FROM original_observation;
                UPDATE root_observation SET observation_id = NULL",
                "Invalid column type Null at index: 0, name: observation_id"),
        ] {
            let (_file, db, repo) = fixture();
            repo.observe_binding(&RootName::PRIMARY, &binding()).unwrap();
            execute(&db, sql);
            let error = repo.observe_binding(&RootName::PRIMARY, &RootBinding::new("changed"))
                .unwrap_err();
            assert_eq!(error.to_string(), expected);
        }
    }

    fn reference() -> BindingRef {
        BindingRef {
            path: TreePath::require("guides/deploy.md").unwrap(),
            id: PageId::require("01900000-0000-7000-9000-0000000000d1").unwrap(),
        }
    }

    fn upsert(db: &AppDb, raw: &str, status: &str) {
        db.autocommit::<_, StoreError>(|connection| {
            connection.execute(
                query("RootTopology", "upsertTopology")?,
                named_params! { ":root": RootName::PRIMARY.value(), ":binding": binding().value(),
                    ":status": status, ":atRisk": raw },
            ).map_err(store_error)?;
            Ok(())
        })
        .unwrap();
    }

    fn execute(db: &AppDb, sql: &str) {
        db.autocommit::<_, StoreError>(|connection| {
            connection.execute_batch(sql).map_err(store_error)
        })
        .unwrap();
    }

    fn observation(db: &AppDb) -> (i64, i64) {
        db.autocommit::<_, StoreError>(|connection| {
            connection
                .query_row(
                    query("RootObservation", "selectObservationAndEpoch")?,
                    [RootName::PRIMARY.value()],
                    |row| Ok((row.get("observation_id")?, row.get("binding_epoch")?)),
                )
                .map_err(store_error)
        })
        .unwrap()
    }

    fn stored_snapshot(db: &AppDb) -> String {
        db.autocommit::<_, StoreError>(|connection| {
            connection
                .query_row(
                    query("RootTopology", "selectTopology")?,
                    [RootName::PRIMARY.value()],
                    |row| row.get("at_risk"),
                )
                .map_err(store_error)
        })
        .unwrap()
    }

    fn cases(corpus: &str, count: usize) -> Vec<(&str, &str)> {
        let rows: Vec<_> = corpus
            .split_terminator('\n')
            .map(|line| line.split_once('\t').unwrap())
            .collect();
        assert_eq!(rows.len(), count);
        rows
    }

    #[test]
    fn malformed_future_version_and_invalid_binding_snapshots_all_fail_closed_and_can_never_earn_trust()
     {
        for (case, raw) in cases(CORRUPT, 3) {
            let (_file, db, repository) = fixture();
            upsert(&db, raw, "UNRESOLVED");
            let topology = repository.topology(&RootName::PRIMARY).unwrap().unwrap();
            assert_eq!(topology.at_risk, AtRisk::Unreadable, "{case}");
            let manifest = ObjectManifest {
                binding: binding(),
                listed: HashSet::new(),
                rows_at_start: IndexSet::from_iter([reference()]),
                binding_epoch: BindingEpoch::new(0),
            };
            assert!(
                BindingLatch::new(repository.clone())
                    .proven(&RootName::PRIMARY, &manifest, &IndexMap::new(),)
                    .unwrap()
                    .is_empty(),
                "{case}"
            );
            assert_eq!(
                repository
                    .topology(&RootName::PRIMARY)
                    .unwrap()
                    .unwrap()
                    .status,
                BindingStatus::Unresolved,
                "{case}"
            );
        }
    }

    #[derive(Clone)]
    struct Capture {
        level: Option<Level>,
        events: Arc<Mutex<Vec<(Level, String)>>>,
    }

    struct Message(String);

    impl Visit for Message {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                self.0 = format!("{value:?}");
            }
        }
    }

    impl Subscriber for Capture {
        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            self.level.is_some_and(|level| metadata.level() <= &level)
        }
        fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
            Interest::sometimes()
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut message = Message(String::new());
            event.record(&mut message);
            self.events
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((*event.metadata().level(), message.0));
        }
    }

    // Scope the level per case and restore it automatically; otherwise this test would silently
    // follow the ambient log level instead of varying the behavior it claims to check.
    fn with_capture(level: Option<Level>, body: impl FnOnce(&Capture)) {
        let capture = Capture {
            level,
            events: Arc::default(),
        };
        // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
        let _interest_guard = tracing::Dispatch::new(capture.clone());
        tracing::subscriber::with_default(capture.clone(), || body(&capture));
    }

    #[test]
    fn the_error_level_does_not_change_what_observe_binding_returns_unreadable_whether_the_level_is_off_or_on()
     {
        for (case, raw) in cases(CORRUPT, 3) {
            let (_file, db, repository) = fixture();
            upsert(&db, raw, "UNRESOLVED");
            // Both calls see ONE unchanged fixture. Unreadable proves the unchanged path ran: a
            // change re-snapshots id_map and never decodes. ERROR keeps WARN off, making it a control
            // for the zero-event OFF case. Prefix only: parser-specific detail is not a text golden.
            with_capture(None, |capture| {
                assert_eq!(
                    repository
                        .observe_binding(&RootName::PRIMARY, &binding())
                        .unwrap()
                        .at_risk,
                    AtRisk::Unreadable,
                    "{case}"
                );
                assert!(capture.events.lock().unwrap().is_empty());
            });
            with_capture(Some(Level::ERROR), |capture| {
                assert_eq!(
                    repository
                        .observe_binding(&RootName::PRIMARY, &binding())
                        .unwrap()
                        .at_risk,
                    AtRisk::Unreadable,
                    "{case}"
                );
                let events = capture.events.lock().unwrap();
                assert_eq!(events.len(), 1, "{case}");
                assert_eq!(events[0].0, Level::ERROR);
                assert!(events[0].1.starts_with("root 'docs''s at-risk snapshot"));
            });
            assert_eq!(stored_snapshot(&db), raw);
        }
    }

    #[test]
    fn missing_and_unknown_fields_and_invalid_values_remain_unsatisfiable_rows() {
        for (case, raw) in cases(EXTRA_CORRUPT, 8) {
            let (_file, db, repository) = fixture();
            upsert(&db, raw, "UNRESOLVED");
            assert_eq!(
                repository
                    .topology(&RootName::PRIMARY)
                    .unwrap()
                    .unwrap()
                    .at_risk,
                AtRisk::Unreadable,
                "{case}"
            );
            assert_eq!(
                repository
                    .observe_binding(&RootName::PRIMARY, &binding())
                    .unwrap()
                    .at_risk,
                AtRisk::Unreadable,
                "{case}"
            );
        }
    }

    #[test]
    fn first_sight_and_rebind_snapshot_all_live_bindings_and_revoke_without_changing_binding_epoch()
    {
        let (_file, db, repository) = fixture();
        assert_eq!(repository.topology(&RootName::PRIMARY).unwrap(), None);
        repository.trust(&RootName::PRIMARY).unwrap();
        assert_eq!(repository.topology(&RootName::PRIMARY).unwrap(), None);
        execute(&db, ORDERED_SQL);
        let first = repository
            .observe_binding(&RootName::PRIMARY, &binding())
            .unwrap();
        assert_eq!(first.status, BindingStatus::Unresolved);
        let AtRisk::Bindings { refs } = &first.at_risk else {
            panic!("readable snapshot")
        };
        assert_eq!(refs.len(), 4);
        assert!(refs.iter().any(|binding| binding.path.value() == "𐀀.md"));
        assert_eq!(
            stored_snapshot(&db),
            ORDERED_JSON.strip_suffix('\n').unwrap()
        );
        assert_eq!(observation(&db), (8, 19));
        repository.trust(&RootName::PRIMARY).unwrap();
        let trusted = repository
            .observe_binding(&RootName::PRIMARY, &binding())
            .unwrap();
        assert_eq!(trusted.status, BindingStatus::Trusted);
        assert_eq!(trusted.at_risk, first.at_risk);
        assert_eq!(observation(&db), (8, 19));
        let previous_snapshot = stored_snapshot(&db);
        execute(&db, "DELETE FROM id_map WHERE root = 'docs'");
        let unchanged = repository
            .observe_binding(&RootName::PRIMARY, &binding())
            .unwrap();
        assert_eq!(unchanged.at_risk, first.at_risk);
        assert_eq!(stored_snapshot(&db), previous_snapshot);
        let changed = repository
            .observe_binding(&RootName::PRIMARY, &RootBinding::new("/new"))
            .unwrap();
        assert_eq!(changed.status, BindingStatus::Unresolved);
        assert_eq!(
            changed.at_risk,
            AtRisk::Bindings {
                refs: IndexSet::new()
            }
        );
        assert_eq!(observation(&db), (9, 19));
        assert_eq!(
            repository.topology(&RootName::PRIMARY).unwrap().unwrap(),
            changed
        );
    }

    #[test]
    fn fresh_observation_starts_at_one_and_only_exact_trusted_status_is_trusted() {
        let (_file, db, repository) = fixture();
        repository
            .observe_binding(&RootName::PRIMARY, &binding())
            .unwrap();
        assert_eq!(observation(&db), (1, 0));
        for (raw, expected) in cases(STATUSES, 4) {
            upsert(&db, "{\"version\":1,\"bindings\":[]}", raw);
            let expected = if expected == "trusted" {
                BindingStatus::Trusted
            } else {
                BindingStatus::Unresolved
            };
            assert_eq!(
                repository
                    .topology(&RootName::PRIMARY)
                    .unwrap()
                    .unwrap()
                    .status,
                expected
            );
            assert_eq!(
                repository
                    .observe_binding(&RootName::PRIMARY, &binding())
                    .unwrap()
                    .status,
                expected
            );
            assert_eq!(observation(&db), (1, 0));
        }
    }

    #[test]
    fn decoding_normalizes_paths_and_keeps_first_duplicate_order() {
        let (_file, db, repository) = fixture();
        upsert(&db, NORMALIZED, "UNRESOLVED");
        let AtRisk::Bindings { refs } = repository
            .topology(&RootName::PRIMARY)
            .unwrap()
            .unwrap()
            .at_risk
        else {
            panic!("readable")
        };
        assert_eq!(refs.len(), 2);
        let mut refs = refs.iter();
        assert_eq!(refs.next().unwrap().path.value(), "café.md");
        assert_eq!(refs.next().unwrap().path.value(), "a.md");
    }

    #[test]
    fn xerial_storage_class_coercions_apply_before_every_column_adapter() {
        let (_file, db, repository) = fixture();
        // A TEXT id is 16 UTF-8 bytes, valid for xerial getBytes. BLOB root/path/binding/status/snapshot
        // decode through getString, including replacement of invalid UTF-8 in an opaque binding.
        execute(
            &db,
            "INSERT INTO id_map(root,path,id,materialized) VALUES (CAST('docs' AS BLOB),CAST('a.md' AS BLOB),'abcdefghijklmnop',0)",
        );
        let row = repository
            .observe_binding(&RootName::PRIMARY, &binding())
            .unwrap();
        let AtRisk::Bindings { refs } = row.at_risk else {
            panic!("readable")
        };
        assert_eq!(refs.len(), 1);
        assert_eq!(refs.first().unwrap().path.value(), "a.md");
        assert_eq!(
            refs.first().unwrap().id,
            PageId::from_byte_array(b"abcdefghijklmnop").unwrap()
        );
        execute(
            &db,
            "UPDATE root_topology SET binding=X'FF',status=CAST('TRUSTED' AS BLOB),at_risk=CAST(at_risk AS BLOB)",
        );
        let row = repository.topology(&RootName::PRIMARY).unwrap().unwrap();
        assert_eq!(row.binding.value(), "\u{fffd}");
        assert_eq!(row.status, BindingStatus::Trusted);
        assert_eq!(row.at_risk, AtRisk::Bindings { refs });
        execute(&db, "UPDATE root_observation SET observation_id='12tail'");
        repository
            .observe_binding(&RootName::PRIMARY, &RootBinding::new("/changed"))
            .unwrap();
        assert_eq!(observation(&db), (13, 0));
    }

    #[test]
    fn observation_increment_wraps_like_kotlin_long() {
        let (_file, db, repository) = fixture();
        execute(
            &db,
            "INSERT INTO root_observation(root,observation_id,binding_epoch) VALUES ('docs',9223372036854775807,42)",
        );
        repository
            .observe_binding(&RootName::PRIMARY, &binding())
            .unwrap();
        assert_eq!(observation(&db), (i64::MIN, 42));
    }

    #[test]
    fn failed_revocation_rolls_back_the_binding_and_emits_no_rebind_warning() {
        let (_file, db, repository) = fixture();
        repository
            .observe_binding(&RootName::PRIMARY, &binding())
            .unwrap();
        let previous = repository.topology(&RootName::PRIMARY).unwrap();
        execute(
            &db,
            "CREATE TRIGGER reject_revoke BEFORE UPDATE ON root_observation BEGIN SELECT RAISE(ABORT,'revocation refused'); END",
        );
        with_capture(Some(Level::WARN), |capture| {
            let error = repository
                .observe_binding(&RootName::PRIMARY, &RootBinding::new("/new"))
                .unwrap_err();
            assert!(error.to_string().contains("revocation refused"));
            assert!(std::error::Error::source(&error).is_some());
            assert!(capture.events.lock().unwrap().is_empty());
        });
        assert_eq!(repository.topology(&RootName::PRIMARY).unwrap(), previous);
        assert_eq!(observation(&db), (1, 0));
    }

    #[test]
    fn invalid_rows_in_other_roots_fail_before_snapshot_filtering() {
        let (_file, db, repository) = fixture();
        execute(
            &db,
            "INSERT INTO id_map(root,path,id,materialized) VALUES ('other','../escape.md',X'019000000000700090000000000000d1',1)",
        );
        assert!(
            repository
                .observe_binding(&RootName::PRIMARY, &binding())
                .is_err()
        );
        assert_eq!(repository.topology(&RootName::PRIMARY).unwrap(), None);
    }

    #[test]
    fn topology_uses_byte_fast_paths_and_closes_selects_before_writing() {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};

        let file = DatabaseFile::copy_of_schema();
        let path = file.path.clone();
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&events);
        let db = Arc::new(AppDb::new(
            move || {
                let mut c = Connection::open(&path)?;
                let recorded = Arc::clone(&recorded);
                c.trace_v2(
                    TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE,
                    Some(move |event: TraceEvent<'_>| {
                        let event = match event {
                            TraceEvent::Stmt(statement, _) => {
                                Some((true, statement.sql().into_owned()))
                            }
                            TraceEvent::Profile(statement, _) => {
                                Some((false, statement.sql().into_owned()))
                            }
                            _ => None,
                        };
                        if let Some(event) = event {
                            recorded.lock().unwrap().push(event);
                        }
                    }),
                )?;
                Ok(c)
            },
            Duration::from_millis(1000),
        ));
        execute(
            &db,
            "INSERT INTO id_map(root,path,id,materialized) VALUES ('docs','guides/deploy.md',X'019000000000700090000000000000d1',1)",
        );
        let repository = SqlDelightRootTopologyRepository::new(db);
        repository
            .observe_binding(&RootName::PRIMARY, &binding())
            .unwrap();
        repository
            .observe_binding(&RootName::PRIMARY, &RootBinding::new("/new"))
            .unwrap();
        repository.topology(&RootName::PRIMARY).unwrap();

        let events = events.lock().unwrap();
        assert!(
            !events.iter().any(|(_, sql)| sql.contains("CAST(")),
            "TEXT/BLOB rows must not execute CAST queries"
        );
        let mut active_selects = HashSet::new();
        let mut observation_writes = 0;
        for (started, sql) in events.iter() {
            if sql.trim_start().starts_with("SELECT") {
                if *started {
                    active_selects.insert(sql);
                } else {
                    active_selects.remove(sql);
                }
            } else if *started && sql.contains("INSERT INTO root_observation") {
                observation_writes += 1;
                assert!(
                    active_selects.is_empty(),
                    "observation write has an open SELECT cursor: {active_selects:?}"
                );
            }
        }
        assert_eq!(observation_writes, 2);
    }
}
