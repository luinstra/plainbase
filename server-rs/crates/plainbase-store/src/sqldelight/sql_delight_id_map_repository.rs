//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightIdMapRepository.kt`.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::sync::Arc;

use indexmap::IndexSet;
use plainbase_domain::content::TreePath;
use plainbase_domain::kt::{self, Clock, SystemClock};
use plainbase_domain::model::{
    DuplicateId, IdentityIssue, Kind, PatchRefused, PathCollision, PathSlugCollision,
    RedirectConflict,
};
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{
    BindOutcome, ClaimantState, IdBinding, IdMapRepository, StoreError, Supersession,
};
use plainbase_domain::root::{RetiredBinding, RootName, RootedPageId, RootedPath};
use rusqlite::types::{ToSqlOutput, ValueRef};
use rusqlite::{Connection, Params, Row, named_params};

use super::{AppDb, PageIdColumnAdapter, RootNameColumnAdapter, TreePathColumnAdapter, query};

/// App-DB identity bindings, tombstones and flattened issues. IDs are 16-byte BLOBs through the
/// single PageId adapter. A UNIQUE natural key and upsert make issue recording idempotent while
/// refreshing changed guidance, so repeated adoption neither grows the list nor serves stale text.
pub struct SqlDelightIdMapRepository {
    db: Arc<AppDb>,
    clock: Arc<dyn Clock>,
}

impl SqlDelightIdMapRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self::with_clock(db, Arc::new(SystemClock))
    }

    pub fn with_clock(db: Arc<AppDb>, clock: Arc<dyn Clock>) -> Self {
        Self { db, clock }
    }
}

// hazard 11: Kotlin throws SQL/decode failures; KtorServer.kt:605-614 contains them as internal_error,
// PlainbaseMcpServer.kt:346-356 as internal, and AdminCommand.kt:86-97 as unexpected failure.
// Keep capability errors here; AppDb rolls back both returned errors and unwinds before releasing its connection.
impl IdMapRepository for SqlDelightIdMapRepository {
    fn find(&self, path: &RootedPath) -> Result<Option<IdBinding>, StoreError> {
        self.db.read(|c| find_binding(c, path))
    }

    fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        self.db.read(|c| {
            select(
                c,
                "IdMap",
                "selectRootsHoldingId",
                named_params! {":id": PageIdColumnAdapter::encode(id)},
                |r| read_root(c, r),
            )
        })
    }

    fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        self.db.read(|c| {
            select(
                c,
                "IdMap",
                "selectRetiredRootsHoldingId",
                named_params! {":id": PageIdColumnAdapter::encode(id)},
                |r| read_root(c, r),
            )
        })
    }

    fn retired_at(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<RetiredBinding>, StoreError> {
        self.db.read(|c| retired_at(c, root, id))
    }

    fn binding_in_root(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<IdBinding>, StoreError> {
        self.db.read(|c| binding_in_root(c, root, id))
    }

    fn retired_unbound_ids(&self) -> Result<IndexSet<RootedPageId>, StoreError> {
        self.db.read(|c| {
            // hazard 3: Kotlin toSet preserves the query's insertion order, including deduplication.
            Ok(select(c, "IdMap", "selectRetiredUnboundIds", [], |r| {
                read_rooted_id(c, r)
            })?
            .into_iter()
            .collect())
        })
    }

    fn is_retired_unbound(&self, rooted: &RootedPageId) -> Result<bool, StoreError> {
        self.db.read(|c| {
            Ok(one(select(
                c,
                "IdMap",
                "selectRetiredUnboundByRootId",
                named_params! {
                    ":root": rooted.root.value(), ":id": PageIdColumnAdapter::encode(rooted.id)
                },
                |r| read_rooted_id(c, r),
            )?)?
            .is_some())
        })
    }

    fn retired_bindings(&self) -> Result<Vec<RetiredBinding>, StoreError> {
        self.db
            .read(|c| select(c, "IdMap", "selectAllRetired", [], |r| read_retired(c, r)))
    }

    fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError> {
        // ONE statement reads both lists at one SQLite snapshot without BEGIN IMMEDIATE's global
        // write lock or busy-budget cost on every bare-ID read. The discriminator partitions tombstones
        // (1) and live bindings (0); every projected binding column is present on both arms.
        self.db.read(|c| {
            let rows = select(
                c,
                "IdMap",
                "selectClaimantsById",
                named_params! {":id": PageIdColumnAdapter::encode(id)},
                |r| {
                    let kind = read_long(c, r, "kind")?;
                    let binding = read_binding(c, r)?;
                    let retired_at = if kind == RETIRED_CLAIMANT {
                        Some(read_long(c, r, "retired_at")?)
                    } else {
                        None
                    };
                    Ok((binding, retired_at))
                },
            )?;
            let mut state = ClaimantState {
                live: Vec::new(),
                retired: Vec::new(),
            };
            for (binding, retired_at) in rows {
                if let Some(retired_at) = retired_at {
                    state.retired.push(RetiredBinding {
                        id: binding.id,
                        path: binding.path,
                        materialized: binding.materialized,
                        retired_at,
                    });
                } else {
                    state.live.push(binding);
                }
            }
            Ok(state)
        })
    }

    fn bind(
        &self,
        path: &RootedPath,
        id: PageId,
        materialized: bool,
        supersession: &Supersession,
    ) -> Result<BindOutcome, StoreError> {
        // ONE transaction; the order is the safety argument. A tombstone reserves an ID only in its
        // own root and only its original path may reclaim it. Foreign-root claims are legal; a
        // resolver must fail closed on ambiguity because a dead link is safer than the wrong document.
        self.db.write(|c| {
            let tombstone = retired_at(c, &path.root, id)?;
            if let Some(tombstone) = &tombstone
                && tombstone.path != *path
            {
                return Ok(BindOutcome::Refused { id, held_by: tombstone.path.clone(), retired: true });
            }
            // Deleting a same-root incumbent asserts absence, a negative claim requiring explicit
            // supersession authority. Both refusal paths precede ALL writes, including the epoch advance.
            if let Some(incumbent) = binding_in_root(c, &path.root, id)?
                && incumbent.path != *path && !supersession.may_displace(&incumbent)
            {
                return Ok(BindOutcome::Refused { id, held_by: incumbent.path, retired: false });
            }
            // A displaced ID leaves the live key space in this transaction: its permalink must be
            // 410 rather than 404. Both passes bind winners before losers (rank, frontmatter, path);
            // if that shared order breaks, the tombstone gate loudly refuses a late claimant.
            if let Some(displaced) = find_binding(c, path)?
                && displaced.id != id
            {
                // hazard 14: Kotlin epoch milliseconds floor fractional milliseconds, including before 1970.
                let millis = self.clock.now().unix_timestamp_nanos().div_euclid(1_000_000);
                execute(c, "IdMap", "retire", named_params! {
                    ":id": PageIdColumnAdapter::encode(displaced.id), ":root": path.root.value(),
                    ":path": path.path.value(), ":materialized": displaced.materialized,
                    ":retiredAt": i64::try_from(millis).expect("instant epoch milliseconds fit in Long")
                })?;
            }
            if tombstone.is_some() {
                // This page is reclaiming its own rooted path; no other root's reservation is removed.
                execute(c, "IdMap", "unretireInRoot", named_params! {":root": path.root.value(), ":id": PageIdColumnAdapter::encode(id)})?;
            }
            execute(c, "IdMap", "unbindStaleInRoot", named_params! {":id": PageIdColumnAdapter::encode(id), ":root": path.root.value(), ":path": path.path.value()})?;
            execute(c, "IdMap", "upsertBinding", named_params! {":root": path.root.value(), ":path": path.path.value(), ":id": PageIdColumnAdapter::encode(id), ":materialized": materialized})?;
            // Revoke before stamping: a proof minted before this bind carries the old epoch, so it cannot reap
            // the binding a restore just re-created, whose dirty_page recovery row is user content. Even an
            // idempotent re-bind advances, because a restore's re-create is that re-bind. Advance binding
            // freshness, never the observation, which would collapse the epoch every live proof rides; the
            // counter is never reset, so there is no ABA.
            execute(c, "RootObservation", "incrementBindingEpoch", named_params! {":root": path.root.value()})?;
            Ok(BindOutcome::Bound)
        })
    }

    fn confirm_unchanged_bindings(&self, expected: &[IdBinding]) -> Result<bool, StoreError> {
        let copied = expected.to_vec();
        if !valid_confirmation_input(&copied) {
            return Ok(false);
        }
        let root = &copied[0].path.root;
        let count = i64::try_from(copied.len()).expect("binding count fits in Long");
        // hazard 3: associateBy is used only for map equality, so iteration order is unobservable.
        let expected_by_path: HashMap<_, _> = copied
            .iter()
            .map(|b| (b.path.path.clone(), b.clone()))
            .collect();
        self.db.write(|c| {
            let epoch_row = one(select(c, "RootObservation", "selectConfirmationEpoch", named_params! {":root": root.value()}, |r| {
                Ok((read_long(c, r, "binding_epoch")?, read_text(c, r, "binding_epoch_type")?))
            })?)?;
            let Some((epoch, kind)) = epoch_row else { return Ok(false) };
            // Validate before reading/comparing the set: corruption must fail even if bindings mismatch.
            let epoch = check_confirmation_epoch(epoch, &kind, root, count)?;
            let rows = select(c, "IdMap", "selectRootBindingsForConfirmation", named_params! {":root": root.value(), ":limit": count + 1}, |r| {
                let path = read_path(c, r)?;
                let id = read_id(c, r, "id")?;
                let materialized = read_bool(c, r, "materialized")?;
                let tombstone = match r.get_ref("tombstone_id").map_err(store_error)? {
                    ValueRef::Null => None,
                    _ => Some(read_id(c, r, "tombstone_id")?),
                };
                Ok((IdBinding { path: RootedPath { root: root.clone(), path }, id, materialized }, tombstone))
            })?;
            if rows.len() != copied.len() || rows.iter().any(|(_, tombstone)| tombstone.is_some()) {
                return Ok(false);
            }
            let actual_by_path: HashMap<_, _> = rows.into_iter().map(|(b, _)| (b.path.path.clone(), b)).collect();
            if actual_by_path != expected_by_path {
                return Ok(false);
            }
            if execute(c, "RootObservation", "advanceBindingEpochIfCurrent", named_params! {":expectedEpoch": epoch, ":increment": count, ":root": root.value()})? != 1 {
                return Err(StoreError::new(format!("unchanged binding confirmation lost root '{root}' epoch {epoch} before its guarded update")));
            }
            Ok(true)
        })
    }

    fn mark_materialized(&self, path: &RootedPath) -> Result<(), StoreError> {
        self.db.read(|c| {
            execute(c, "IdMap", "markMaterialized", named_params! {":materialized": true, ":root": path.root.value(), ":path": path.path.value()})?;
            Ok(())
        })
    }

    fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
        self.db
            .read(|c| select(c, "IdMap", "selectAllBindings", [], |r| read_binding(c, r)))
    }

    fn roots(&self) -> Result<IndexSet<RootName>, StoreError> {
        // hazard 3: Kotlin toSet retains distinct-root query order.
        self.db.read(|c| {
            Ok(
                select(c, "IdMap", "selectDistinctRoots", [], |r| read_root(c, r))?
                    .into_iter()
                    .collect(),
            )
        })
    }

    fn record(&self, issue: &IdentityIssue) -> Result<(), StoreError> {
        let row = IssueRow::from_issue(issue);
        self.db.read(|c| {
            // One upsert uses the schema's UNIQUE natural key, eliminating a read-then-insert race.
            // A changed message refreshes the row; an identical one causes no rewrite.
            execute(c, "IdMap", "insertIssue", named_params! {
                ":kind": row.kind.name(), ":root": row.root.value(), ":path": row.path.value(),
                ":otherRoot": NO_OTHER_ROOT, ":otherPath": row.other_path.as_deref().unwrap_or(NO_OTHER_PATH),
                ":pageId": row.page_id.map(PageIdColumnAdapter::encode).as_ref().map_or(NO_PAGE_ID, |b| b.as_slice()),
                ":message": row.message
            })?;
            Ok(())
        })
    }

    fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
        self.db
            .read(|c| select(c, "IdMap", "selectAllIssues", [], |r| read_issue(c, r)))
    }
}

fn valid_confirmation_input(expected: &[IdBinding]) -> bool {
    let Some(first) = expected.first() else {
        return false;
    };
    let mut paths = HashSet::new();
    let mut ids = HashSet::new();
    expected.iter().all(|b| {
        b.materialized
            && b.path.root == first.path.root
            && paths.insert(&b.path.path)
            && ids.insert(b.id)
    })
}

fn check_confirmation_epoch(
    epoch: i64,
    kind: &str,
    root: &RootName,
    count: i64,
) -> Result<i64, StoreError> {
    let reason = if kind != "integer" {
        Some(format!("binding_epoch has SQLite type '{kind}'"))
    } else if epoch < 0 {
        Some(format!("binding_epoch {epoch} is negative"))
    // hazard 14: Kotlin checks Long.MAX_VALUE - count before adding, avoiding numeric overflow.
    } else if epoch > i64::MAX - count {
        Some(format!("binding_epoch {epoch} overflows by {count}"))
    } else {
        None
    };
    match reason {
        Some(reason) => Err(StoreError::new(format!(
            "cannot confirm unchanged bindings for root '{root}': {reason}"
        ))),
        None => Ok(epoch),
    }
}

fn find_binding(c: &Connection, path: &RootedPath) -> Result<Option<IdBinding>, StoreError> {
    one(select(
        c,
        "IdMap",
        "selectBinding",
        named_params! {":root": path.root.value(), ":path": path.path.value()},
        |r| read_binding(c, r),
    )?)
}

fn binding_in_root(
    c: &Connection,
    root: &RootName,
    id: PageId,
) -> Result<Option<IdBinding>, StoreError> {
    one(select(
        c,
        "IdMap",
        "selectBindingByRootId",
        named_params! {":id": PageIdColumnAdapter::encode(id), ":root": root.value()},
        |r| read_binding(c, r),
    )?)
}

fn retired_at(
    c: &Connection,
    root: &RootName,
    id: PageId,
) -> Result<Option<RetiredBinding>, StoreError> {
    one(select(
        c,
        "IdMap",
        "selectRetiredAt",
        named_params! {":root": root.value(), ":id": PageIdColumnAdapter::encode(id)},
        |r| read_retired(c, r),
    )?)
}

// hazard 2: use the authoritative labeled SQL verbatim and preserve returned row order; unordered
// SELECTs deliberately retain SQLite's planner order, with no Rust sorting or UTF-8/UTF-16 comparison.
fn select<T>(
    c: &Connection,
    source: &str,
    label: &str,
    params: impl Params,
    mut map: impl FnMut(&Row<'_>) -> Result<T, StoreError>,
) -> Result<Vec<T>, StoreError> {
    let mut statement = c.prepare(query(source, label)?).map_err(store_error)?;
    let mut rows = statement.query(params).map_err(store_error)?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().map_err(store_error)? {
        result.push(map(row)?);
    }
    Ok(result)
}

fn one<T>(mut rows: Vec<T>) -> Result<Option<T>, StoreError> {
    if rows.len() > 1 {
        return Err(StoreError::new("ResultSet returned more than 1 row"));
    }
    Ok(rows.pop())
}

fn execute(
    c: &Connection,
    source: &str,
    label: &str,
    params: impl Params,
) -> Result<usize, StoreError> {
    c.execute(query(source, label)?, params)
        .map_err(store_error)
}

fn store_error(error: impl Error + Send + Sync + 'static) -> StoreError {
    StoreError::caused_by(error.to_string(), error)
}

// xerial getBytes/getString coerce wrong storage classes, unlike rusqlite's typed get. Keep raw
// TEXT/BLOB bytes, and let SQLite format numbers for both getters rather than using Rust float text.
fn read_bytes(c: &Connection, row: &Row<'_>, name: &str) -> Result<Vec<u8>, StoreError> {
    match row.get_ref(name).map_err(store_error)? {
        ValueRef::Blob(bytes) | ValueRef::Text(bytes) => Ok(bytes.to_vec()),
        ValueRef::Null => Err(StoreError::new("Required value was null.")),
        value => c
            .query_row(
                "SELECT CAST(?1 AS BLOB)",
                [ToSqlOutput::Borrowed(value)],
                |r| r.get(0),
            )
            .map_err(store_error),
    }
}

fn read_text(c: &Connection, row: &Row<'_>, name: &str) -> Result<String, StoreError> {
    Ok(kt::decode_to_string(&read_bytes(c, row, name)?))
}

fn read_long(c: &Connection, row: &Row<'_>, name: &str) -> Result<i64, StoreError> {
    match row.get_ref(name).map_err(store_error)? {
        ValueRef::Integer(value) => Ok(value),
        ValueRef::Null => Err(StoreError::new("Required value was null.")),
        value => c
            .query_row(
                "SELECT CAST(?1 AS INTEGER)",
                [ToSqlOutput::Borrowed(value)],
                |r| r.get(0),
            )
            .map_err(store_error),
    }
}

fn read_root(c: &Connection, row: &Row<'_>) -> Result<RootName, StoreError> {
    RootNameColumnAdapter::decode(&read_text(c, row, "root")?).map_err(store_error)
}

fn read_bool(c: &Connection, row: &Row<'_>, name: &str) -> Result<bool, StoreError> {
    // hazard 14: JdbcCursor.getBoolean calls xerial getInt, so nonzero means the low 32 bits, not Long.
    Ok(read_long(c, row, name)? as i32 != 0)
}

fn read_path(c: &Connection, row: &Row<'_>) -> Result<TreePath, StoreError> {
    // hazard 4: canonical paths normalize through the adapter, never the raw collision filename.
    TreePathColumnAdapter::decode(&read_text(c, row, "path")?).map_err(store_error)
}

fn read_id(c: &Connection, row: &Row<'_>, name: &str) -> Result<PageId, StoreError> {
    // hazard 9: decode accepts exactly Kotlin's 16-byte representation, including coerced TEXT.
    PageIdColumnAdapter::decode(&read_bytes(c, row, name)?).map_err(store_error)
}

fn read_rooted_id(c: &Connection, row: &Row<'_>) -> Result<RootedPageId, StoreError> {
    Ok(RootedPageId {
        root: read_root(c, row)?,
        id: read_id(c, row, "id")?,
    })
}

fn read_binding(c: &Connection, row: &Row<'_>) -> Result<IdBinding, StoreError> {
    Ok(IdBinding {
        path: RootedPath {
            root: read_root(c, row)?,
            path: read_path(c, row)?,
        },
        id: read_id(c, row, "id")?,
        materialized: read_bool(c, row, "materialized")?,
    })
}

fn read_retired(c: &Connection, row: &Row<'_>) -> Result<RetiredBinding, StoreError> {
    let binding = read_binding(c, row)?;
    Ok(RetiredBinding {
        id: binding.id,
        path: binding.path,
        materialized: binding.materialized,
        retired_at: read_long(c, row, "retired_at")?,
    })
}

/// Per-kind flattened mapping. The natural key is (kind, root, path, other_root, other_path, page_id).
/// DuplicateId stores reassigned path and ID; PatchRefused/RedirectConflict store message;
/// PathCollision stores raw loser name; PathSlugCollision stores canonical loser path.
/// other_path MUST remain raw TEXT: normalizing an NFD sibling would collapse the collision it reports.
/// No surviving kind names a second root; other_root stays the impossible RootName sentinel because
/// the column remains part of the UNIQUE key. Absent fields must use impossible sentinels, never NULL:
/// SQLite treats NULLs as distinct in UNIQUE indexes. A real raw filename is never empty.
struct IssueRow<'a> {
    kind: Kind,
    root: &'a RootName,
    path: &'a TreePath,
    other_path: Option<String>,
    page_id: Option<PageId>,
    message: Option<&'a str>,
}

impl<'a> IssueRow<'a> {
    fn from_issue(issue: &'a IdentityIssue) -> Self {
        let (root, path, other_path, page_id, message) = match issue {
            IdentityIssue::DuplicateId(i) => (
                &i.root,
                &i.kept_path,
                Some(i.reassigned_path.value()),
                Some(i.id),
                None,
            ),
            IdentityIssue::PatchRefused(i) => {
                (&i.root, &i.path, None, None, Some(i.message.as_str()))
            }
            IdentityIssue::RedirectConflict(i) => {
                (&i.root, &i.path, None, None, Some(i.message.as_str()))
            }
            IdentityIssue::PathCollision(i) => (
                &i.root,
                &i.kept_path,
                Some(i.loser_raw_name.clone()),
                None,
                None,
            ),
            IdentityIssue::PathSlugCollision(i) => (
                &i.root,
                &i.kept_path,
                Some(i.loser_path.value()),
                None,
                None,
            ),
        };
        Self {
            kind: issue.kind(),
            root,
            path,
            other_path,
            page_id,
            message,
        }
    }
}

fn read_issue(c: &Connection, row: &Row<'_>) -> Result<IdentityIssue, StoreError> {
    let kind = read_text(c, row, "kind")?;
    let root = read_root(c, row)?;
    let path = read_path(c, row)?;
    let _other_root = read_text(c, row, "other_root")?;
    let other_path = read_text(c, row, "other_path")?;
    let other_path = (!other_path.is_empty()).then_some(other_path);
    // Decode even for kinds that do not use page_id: Kotlin eagerly validates every nonempty value.
    let bytes = read_bytes(c, row, "page_id")?;
    let page_id = if bytes.is_empty() {
        None
    } else {
        Some(PageIdColumnAdapter::decode(&bytes).map_err(store_error)?)
    };
    let message = match row.get_ref("message").map_err(store_error)? {
        ValueRef::Null => None,
        _ => Some(read_text(c, row, "message")?),
    };
    let required = || StoreError::new("Required value was null.");
    // hazard 13: Kotlin's Kind.valueOf refusal names the enum's qualified JVM class, reproduced here verbatim;
    // the match is strict, with no case folding or unknown-kind fallback.
    Ok(match kind.as_str() {
        "DUPLICATE_ID" => IdentityIssue::DuplicateId(DuplicateId {
            id: page_id.ok_or_else(required)?,
            root,
            kept_path: path,
            reassigned_path: TreePath::require(&other_path.ok_or_else(required)?)
                .map_err(store_error)?,
        }),
        "PATCH_REFUSED" => IdentityIssue::PatchRefused(PatchRefused {
            root,
            path,
            message: message.ok_or_else(required)?,
        }),
        "REDIRECT_CONFLICT" => IdentityIssue::RedirectConflict(RedirectConflict {
            root,
            path,
            message: message.ok_or_else(required)?,
        }),
        "PATH_COLLISION" => IdentityIssue::PathCollision(PathCollision {
            root,
            kept_path: path,
            loser_raw_name: other_path.ok_or_else(required)?,
        }),
        "PATH_SLUG_COLLISION" => IdentityIssue::PathSlugCollision(PathSlugCollision {
            root,
            kept_path: path,
            loser_path: TreePath::require(&other_path.ok_or_else(required)?)
                .map_err(store_error)?,
        }),
        _ => {
            return Err(StoreError::new(format!(
                "No enum constant com.plainbase.domain.model.IdentityIssue.Kind.{kind}"
            )));
        }
    })
}

/// selectClaimantsById tags tombstones with 1, live bindings with 0.
const RETIRED_CLAIMANT: i64 = 1;
/// Impossible real key values prevent SQLite's NULL-distinct uniqueness behavior.
const NO_OTHER_ROOT: &str = "";
const NO_OTHER_PATH: &str = "";
const NO_PAGE_ID: &[u8] = &[];

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde::Deserialize;
    use serde_json::Value;
    use time::OffsetDateTime;

    use super::super::begin_immediate_sqlite_driver::tests::DatabaseFile;
    use super::*;

    #[derive(Deserialize)]
    struct Cases {
        ids: Vec<String>,
        paths: Vec<String>,
        issues: Vec<Vec<Value>>,
        bad_epochs: Vec<(String, String, i64)>,
        mismatches: Vec<String>,
        bad_issues: Vec<(String, String)>,
    }

    fn cases() -> Cases {
        let cases: Cases = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/idmap/cases.json"
        )))
        .unwrap();
        assert_eq!(cases.ids.len(), 3);
        assert_eq!(cases.paths.len(), 3);
        assert_eq!(cases.issues.len(), 5);
        assert_eq!(cases.bad_epochs.len(), 3);
        assert_eq!(cases.mismatches.len(), 5);
        assert_eq!(cases.bad_issues.len(), 10);
        cases
    }

    struct Fixture {
        repo: SqlDelightIdMapRepository,
        // Drop the pool before removing its database file.
        file: DatabaseFile,
    }

    impl Fixture {
        fn new() -> Self {
            let file = DatabaseFile::copy_of_schema();
            let repo = SqlDelightIdMapRepository::with_clock(open(&file), Arc::new(FixedClock));
            Self { repo, file }
        }

        fn sql(&self, sql: &str) {
            self.repo
                .db
                .read::<_, StoreError>(|c| c.execute_batch(sql).map_err(store_error))
                .unwrap();
        }

        fn number(&self, sql: &str) -> i64 {
            self.repo
                .db
                .read::<_, StoreError>(|c| c.query_row(sql, [], |r| r.get(0)).map_err(store_error))
                .unwrap()
        }

        fn observe(&self, value: i64) {
            self.sql(&format!(
                "INSERT INTO root_observation(root, observation_id) VALUES ('docs', {value})"
            ));
        }

        fn epoch(&self) -> i64 {
            self.number("SELECT binding_epoch FROM root_observation WHERE root = 'docs'")
        }

        fn observation(&self) -> i64 {
            self.number("SELECT observation_id FROM root_observation WHERE root = 'docs'")
        }

        fn pair(&self, observation: i64) -> Vec<IdBinding> {
            self.observe(observation);
            bind(&self.repo, &a(), x(), true);
            bind(&self.repo, &b(), y(), true);
            vec![binding(a(), x(), true), binding(b(), y(), true)]
        }

        fn tombstone(&self, path: &RootedPath, id: PageId, stamp: i64) {
            self.repo
                .db
                .read::<_, StoreError>(|c| {
                    execute(
                        c,
                        "IdMap",
                        "retire",
                        named_params! {
                            ":id": PageIdColumnAdapter::encode(id), ":root": path.root.value(),
                            ":path": path.path.value(), ":materialized": true, ":retiredAt": stamp
                        },
                    )?;
                    Ok(())
                })
                .unwrap();
        }

        fn prepare_mismatch(&self, kind: &str) {
            match kind {
                "swapped" => (),
                "missing" => self.sql("DELETE FROM id_map WHERE root = 'docs' AND path = 'notes/réunion.md'"),
                "unmaterialized" => self.sql("UPDATE id_map SET materialized = 0 WHERE root = 'docs' AND path = 'notes/réunion.md'"),
                "extra" => bind(&self.repo, &path("docs", &cases().paths[2]), z(), true),
                "tombstone" => self.tombstone(&a(), x(), 99),
                _ => panic!("unknown fixture case"),
            }
        }

        fn audit_writes(&self) {
            // Triggers observe real writes below the adapter, without adding a test hook to production.
            self.sql("CREATE TABLE writes(name TEXT);
                CREATE TRIGGER binding_insert AFTER INSERT ON id_map BEGIN INSERT INTO writes VALUES('id_map'); END;
                CREATE TRIGGER binding_update AFTER UPDATE ON id_map BEGIN INSERT INTO writes VALUES('id_map'); END;
                CREATE TRIGGER binding_delete AFTER DELETE ON id_map BEGIN INSERT INTO writes VALUES('id_map'); END;
                CREATE TRIGGER epoch_update AFTER UPDATE ON root_observation BEGIN INSERT INTO writes VALUES('epoch'); END;");
        }

        fn fail_after_epoch_update(&self) {
            // RAISE(FAIL) preserves the statement's prior changes until AppDb rolls back the transaction.
            self.sql(
                "CREATE TRIGGER fail_epoch AFTER UPDATE OF binding_epoch ON root_observation
                BEGIN SELECT RAISE(FAIL, 'injected confirmation epoch failure after update'); END;",
            );
        }
    }

    fn open(file: &DatabaseFile) -> Arc<AppDb> {
        let path = file.path.clone();
        Arc::new(AppDb::new(
            move || Connection::open(&path),
            Duration::from_millis(3000),
        ))
    }

    struct FixedClock;
    impl Clock for FixedClock {
        fn now(&self) -> OffsetDateTime {
            OffsetDateTime::from_unix_timestamp_nanos(99_000_000).unwrap()
        }
    }

    fn path(root: &str, path: &str) -> RootedPath {
        RootedPath {
            root: RootName::require(root).unwrap(),
            path: TreePath::require(path).unwrap(),
        }
    }
    fn a() -> RootedPath {
        path("docs", &cases().paths[0])
    }
    fn b() -> RootedPath {
        path("docs", &cases().paths[1])
    }
    fn x() -> PageId {
        PageId::require(&cases().ids[0]).unwrap()
    }
    fn y() -> PageId {
        PageId::require(&cases().ids[1]).unwrap()
    }
    fn z() -> PageId {
        PageId::require(&cases().ids[2]).unwrap()
    }
    fn binding(path: RootedPath, id: PageId, materialized: bool) -> IdBinding {
        IdBinding {
            path,
            id,
            materialized,
        }
    }
    fn rooted(root: &str, id: PageId) -> RootedPageId {
        RootedPageId {
            root: RootName::require(root).unwrap(),
            id,
        }
    }
    fn bind(repo: &SqlDelightIdMapRepository, path: &RootedPath, id: PageId, materialized: bool) {
        assert_eq!(
            repo.bind(path, id, materialized, &Supersession::none())
                .unwrap(),
            BindOutcome::Bound
        );
    }
    fn witnessed_all() -> Supersession {
        // Every page in play was read this pass, the positive authority that legitimizes supersession.
        Supersession::new(
            [
                a(),
                b(),
                path("extra", &a().path.value()),
                path("extra", "mirror/page.md"),
            ]
            .into_iter()
            .collect(),
            [RootName::PRIMARY, RootName::require("extra").unwrap()]
                .into_iter()
                .collect(),
            [RootName::PRIMARY, RootName::require("extra").unwrap()]
                .into_iter()
                .collect(),
            HashSet::new(),
            Box::new(|_| true),
        )
    }
    fn live_path(repo: &SqlDelightIdMapRepository, id: PageId) -> Option<RootedPath> {
        // Same single-claimant test helper as MultiRootRestHarness.livePathOf.
        let roots = repo.roots_holding_id(id).unwrap();
        (roots.len() == 1)
            .then(|| repo.binding_in_root(&roots[0], id).unwrap().map(|b| b.path))
            .flatten()
    }
    fn same_bindings(left: Vec<IdBinding>, right: Vec<IdBinding>) {
        assert_eq!(left.len(), right.len());
        assert_eq!(
            left.into_iter().collect::<HashSet<_>>(),
            right.into_iter().collect()
        );
    }
    fn all_issues() -> Vec<IdentityIssue> {
        cases()
            .issues
            .into_iter()
            .map(|v| {
                assert_eq!(v.len(), 6);
                let text = |index: usize| v[index].as_str().unwrap();
                let root = RootName::require(text(1)).unwrap();
                let path = TreePath::require(text(2)).unwrap();
                match text(0) {
                    "DUPLICATE_ID" => IdentityIssue::DuplicateId(DuplicateId {
                        id: PageId::require(text(4)).unwrap(),
                        root,
                        kept_path: path,
                        reassigned_path: TreePath::require(text(3)).unwrap(),
                    }),
                    "PATCH_REFUSED" => IdentityIssue::PatchRefused(PatchRefused {
                        root,
                        path,
                        message: text(5).to_owned(),
                    }),
                    "REDIRECT_CONFLICT" => IdentityIssue::RedirectConflict(RedirectConflict {
                        root,
                        path,
                        message: text(5).to_owned(),
                    }),
                    "PATH_COLLISION" => IdentityIssue::PathCollision(PathCollision {
                        root,
                        kept_path: path,
                        loser_raw_name: text(3).to_owned(),
                    }),
                    "PATH_SLUG_COLLISION" => IdentityIssue::PathSlugCollision(PathSlugCollision {
                        root,
                        kept_path: path,
                        loser_path: TreePath::require(text(3)).unwrap(),
                    }),
                    _ => panic!("unknown fixture issue"),
                }
            })
            .collect()
    }

    #[test]
    fn unchanged_confirmation_advances_only_the_root_binding_epoch_once_with_no_per_page_writes() {
        let f = Fixture::new();
        let expected = f.pair(41);
        let before = f.repo.bindings().unwrap();
        let tombstones = f.repo.retired_bindings().unwrap();
        let epoch = f.epoch();
        let observation = f.observation();
        f.audit_writes();
        assert!(f.repo.confirm_unchanged_bindings(&expected).unwrap());
        assert_eq!(
            f.number("SELECT count(*) FROM writes WHERE name = 'id_map'"),
            0
        );
        assert_eq!(
            f.number("SELECT count(*) FROM writes WHERE name = 'epoch'"),
            1
        );
        assert_eq!(f.observation(), observation);
        assert_eq!(f.epoch(), epoch + i64::try_from(expected.len()).unwrap());
        same_bindings(f.repo.bindings().unwrap(), before);
        assert_eq!(f.repo.retired_bindings().unwrap(), tombstones);
    }

    #[test]
    fn invalid_confirmation_input_returns_false_without_opening_a_transaction() {
        let f = Fixture::new();
        let invalid = vec![
            vec![],
            vec![binding(a(), x(), false)],
            vec![binding(a(), x(), true), binding(a(), y(), true)],
            vec![binding(a(), x(), true), binding(b(), x(), true)],
            vec![
                binding(a(), x(), true),
                binding(path("extra", &b().path.value()), y(), true),
            ],
        ];
        // AppDb rejects any checkout on the thread of an active write. False here proves validation
        // returns before attempting a transaction, rather than merely rolling an empty one back.
        f.repo
            .db
            .write::<_, StoreError>(|_| {
                for expected in invalid {
                    assert!(!f.repo.confirm_unchanged_bindings(&expected)?);
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn a_missing_root_observation_returns_false_without_touching_its_live_bindings() {
        let f = Fixture::new();
        bind(&f.repo, &a(), x(), true);
        let before = f.repo.bindings().unwrap();
        assert!(
            !f.repo
                .confirm_unchanged_bindings(&[binding(a(), x(), true)])
                .unwrap()
        );
        assert_eq!(f.repo.bindings().unwrap(), before);
    }

    #[test]
    fn set_mismatches_an_extra_row_and_a_matching_tombstone_fail_closed_without_changing_state() {
        for kind in cases().mismatches {
            let f = Fixture::new();
            let mut expected = f.pair(73);
            f.prepare_mismatch(&kind);
            if kind == "swapped" {
                expected[0].id = y();
                expected[1].id = x();
            }
            let before = f.repo.bindings().unwrap();
            let tombstones = f.repo.retired_bindings().unwrap();
            let observation = f.observation();
            let epoch = f.epoch();
            assert!(
                !f.repo.confirm_unchanged_bindings(&expected).unwrap(),
                "{kind}"
            );
            same_bindings(f.repo.bindings().unwrap(), before);
            assert_eq!(f.repo.retired_bindings().unwrap(), tombstones);
            assert_eq!(f.observation(), observation);
            assert_eq!(f.epoch(), epoch);
        }
    }

    #[test]
    fn real_negative_and_exhausted_epochs_fail_before_every_binding_mismatch_or_matching_tombstone()
    {
        for kind in cases()
            .mismatches
            .into_iter()
            .filter(|kind| kind != "extra")
        {
            let f = Fixture::new();
            let mut expected = f.pair(74);
            f.prepare_mismatch(&kind);
            if kind == "swapped" {
                expected[0].id = y();
                expected[1].id = x();
            }
            let before = f.repo.bindings().unwrap();
            let tombstones = f.repo.retired_bindings().unwrap();
            f.audit_writes();
            for (storage_type, literal, sentinel) in cases().bad_epochs {
                f.sql(&format!("UPDATE root_observation SET binding_epoch = {literal} WHERE root = 'docs'; DELETE FROM writes;"));
                let failure = f.repo.confirm_unchanged_bindings(&expected).unwrap_err();
                assert!(
                    failure
                        .to_string()
                        .contains("cannot confirm unchanged bindings")
                );
                assert_eq!(f.number("SELECT count(*) FROM writes"), 0);
                same_bindings(f.repo.bindings().unwrap(), before.clone());
                assert_eq!(f.repo.retired_bindings().unwrap(), tombstones);
                f.repo
                    .db
                    .read::<_, StoreError>(|c| {
                        let row = select(
                            c,
                            "RootObservation",
                            "selectConfirmationEpoch",
                            named_params! {":root": "docs"},
                            |r| {
                                Ok((
                                    read_text(c, r, "binding_epoch_type")?,
                                    read_long(c, r, "binding_epoch")?,
                                ))
                            },
                        )?;
                        assert_eq!(row, vec![(storage_type, sentinel)]);
                        Ok(())
                    })
                    .unwrap();
            }
        }
    }

    #[test]
    fn confirmation_is_root_scoped_across_live_and_retired_claims_in_another_root() {
        let f = Fixture::new();
        f.observe(11);
        bind(&f.repo, &a(), x(), true);
        let other = path("extra", "foreign.md");
        bind(&f.repo, &other, x(), true);
        assert_eq!(
            f.repo.bind(&other, y(), true, &witnessed_all()).unwrap(),
            BindOutcome::Bound
        );
        assert!(
            f.repo
                .confirm_unchanged_bindings(&[binding(a(), x(), true)])
                .unwrap()
        );
        assert_eq!(f.repo.find(&a()).unwrap(), Some(binding(a(), x(), true)));
        assert!(f.repo.retired_at(&other.root, x()).unwrap().is_some());
    }

    #[test]
    fn malformed_negative_and_overflowing_binding_epochs_throw_before_any_confirmation_write() {
        let f = Fixture::new();
        f.observe(19);
        bind(&f.repo, &a(), x(), true);
        let expected = [binding(a(), x(), true)];
        f.sql("UPDATE root_observation SET binding_epoch = 'not-an-integer' WHERE root = 'docs'");
        assert_eq!(
            f.repo
                .confirm_unchanged_bindings(&expected)
                .unwrap_err()
                .to_string(),
            "cannot confirm unchanged bindings for root 'docs': binding_epoch has SQLite type 'text'"
        );
        f.sql("UPDATE root_observation SET binding_epoch = -1 WHERE root = 'docs'");
        assert_eq!(
            f.repo
                .confirm_unchanged_bindings(&expected)
                .unwrap_err()
                .to_string(),
            "cannot confirm unchanged bindings for root 'docs': binding_epoch -1 is negative"
        );
        f.sql(
            "UPDATE root_observation SET binding_epoch = 9223372036854775806 WHERE root = 'docs'",
        );
        assert!(f.repo.confirm_unchanged_bindings(&expected).unwrap());
        assert_eq!(f.epoch(), i64::MAX);
        assert_eq!(
            f.repo
                .confirm_unchanged_bindings(&expected)
                .unwrap_err()
                .to_string(),
            "cannot confirm unchanged bindings for root 'docs': binding_epoch 9223372036854775807 overflows by 1"
        );
        assert_eq!(f.epoch(), i64::MAX);
    }

    #[test]
    fn a_failure_in_the_guarded_epoch_update_rolls_the_confirmation_transaction_back() {
        let f = Fixture::new();
        f.observe(23);
        bind(&f.repo, &a(), x(), true);
        let before = f.repo.bindings().unwrap();
        let tombstones = f.repo.retired_bindings().unwrap();
        let epoch = f.epoch();
        f.fail_after_epoch_update();
        let failure = f
            .repo
            .confirm_unchanged_bindings(&[binding(a(), x(), true)])
            .unwrap_err();
        assert!(
            failure
                .to_string()
                .contains("injected confirmation epoch failure after update")
        );
        assert_eq!(f.repo.bindings().unwrap(), before);
        assert_eq!(f.repo.retired_bindings().unwrap(), tombstones);
        assert_eq!(f.epoch(), epoch);
    }

    #[test]
    fn a_post_update_confirmation_failure_leaves_file_backed_bindings_and_epoch_unchanged_after_reopen()
     {
        let f = Fixture::new();
        f.observe(24);
        bind(&f.repo, &a(), x(), true);
        let epoch = f.epoch();
        f.fail_after_epoch_update();
        assert!(
            f.repo
                .confirm_unchanged_bindings(&[binding(a(), x(), true)])
                .unwrap_err()
                .to_string()
                .contains("injected confirmation epoch failure after update")
        );
        let Fixture { repo, file } = f;
        drop(repo);
        let repo = SqlDelightIdMapRepository::new(open(&file));
        assert_eq!(repo.bindings().unwrap(), vec![binding(a(), x(), true)]);
        assert_eq!(
            repo.db
                .read::<_, StoreError>(|c| c
                    .query_row(
                        "SELECT binding_epoch FROM root_observation WHERE root = 'docs'",
                        [],
                        |r| r.get::<_, i64>(0)
                    )
                    .map_err(store_error))
                .unwrap(),
            epoch
        );
    }

    #[test]
    fn bind_find_round_trip_including_the_materialized_flag_and_the_live_rooted_path() {
        let f = Fixture::new();
        assert_eq!(f.repo.find(&a()).unwrap(), None);
        bind(&f.repo, &a(), x(), false);
        bind(&f.repo, &b(), y(), true);
        assert_eq!(f.repo.find(&a()).unwrap(), Some(binding(a(), x(), false)));
        assert_eq!(f.repo.find(&b()).unwrap(), Some(binding(b(), y(), true)));
        assert_eq!(live_path(&f.repo, x()), Some(a()));
        assert_eq!(live_path(&f.repo, y()), Some(b()));
        same_bindings(
            f.repo.bindings().unwrap(),
            vec![binding(a(), x(), false), binding(b(), y(), true)],
        );
    }

    #[test]
    fn the_composite_key_is_per_root_the_same_relative_path_binds_independently_under_two_roots() {
        let f = Fixture::new();
        let mirrored = path("extra", &a().path.value());
        bind(&f.repo, &a(), x(), false);
        bind(&f.repo, &mirrored, y(), true);
        assert_eq!(f.repo.find(&a()).unwrap(), Some(binding(a(), x(), false)));
        assert_eq!(
            f.repo.find(&mirrored).unwrap(),
            Some(binding(mirrored, y(), true))
        );
        assert_eq!(
            f.repo.roots().unwrap(),
            [RootName::PRIMARY, RootName::require("extra").unwrap()]
                .into_iter()
                .collect::<IndexSet<_>>()
        );
    }

    #[test]
    fn roots_is_empty_on_a_fresh_db_and_distinct_over_bindings() {
        let f = Fixture::new();
        assert!(f.repo.roots().unwrap().is_empty());
        bind(&f.repo, &a(), x(), false);
        bind(&f.repo, &b(), y(), false);
        assert_eq!(
            f.repo.roots().unwrap(),
            [RootName::PRIMARY].into_iter().collect::<IndexSet<_>>()
        );
    }

    #[test]
    fn mark_materialized_flips_only_the_flag() {
        let f = Fixture::new();
        bind(&f.repo, &a(), x(), false);
        f.repo.mark_materialized(&a()).unwrap();
        assert_eq!(f.repo.find(&a()).unwrap(), Some(binding(a(), x(), true)));
    }

    #[test]
    fn rebinding_a_key_to_a_new_id_replaces_the_binding_duplicate_reassignment() {
        let f = Fixture::new();
        bind(&f.repo, &a(), x(), false);
        bind(&f.repo, &a(), y(), false);
        assert_eq!(f.repo.find(&a()).unwrap(), Some(binding(a(), y(), false)));
        assert_eq!(live_path(&f.repo, x()), None);
    }

    #[test]
    fn an_id_moving_to_a_new_path_supersedes_its_stale_row_a_moved_file_keeps_its_id() {
        let f = Fixture::new();
        bind(&f.repo, &a(), x(), true);
        assert_eq!(
            f.repo.bind(&b(), x(), true, &witnessed_all()).unwrap(),
            BindOutcome::Bound
        );
        assert_eq!(live_path(&f.repo, x()), Some(b()));
        assert_eq!(f.repo.find(&a()).unwrap(), None);
        assert_eq!(f.repo.bindings().unwrap().len(), 1);
    }

    #[test]
    fn but_a_bind_that_states_no_authority_takes_the_id_from_nobody_it_is_refused_and_nothing_is_written()
     {
        let f = Fixture::new();
        bind(&f.repo, &a(), x(), true);
        // Without positive authority, this would be a pasted file stealing a moved file's identity.
        assert_eq!(
            f.repo.bind(&b(), x(), true, &Supersession::none()).unwrap(),
            BindOutcome::Refused {
                id: x(),
                held_by: a(),
                retired: false
            }
        );
        assert_eq!(live_path(&f.repo, x()), Some(a()));
        assert_eq!(f.repo.find(&b()).unwrap(), None);
        assert_eq!(f.repo.bindings().unwrap().len(), 1);
    }

    #[test]
    fn per_root_identity_c5_the_same_relative_path_under_another_root_leaves_both_bindings_live_no_cross_root_supersede()
     {
        let f = Fixture::new();
        let mirrored = path("extra", &a().path.value());
        bind(&f.repo, &a(), x(), true);
        // No supersession authority is needed: equal IDs in different roots are legal.
        bind(&f.repo, &mirrored, x(), true);
        assert_eq!(
            f.repo
                .binding_in_root(&RootName::PRIMARY, x())
                .unwrap()
                .unwrap()
                .path,
            a()
        );
        assert_eq!(
            f.repo
                .binding_in_root(&mirrored.root, x())
                .unwrap()
                .unwrap()
                .path,
            mirrored
        );
        assert_eq!(f.repo.find(&a()).unwrap(), Some(binding(a(), x(), true)));
        assert_eq!(f.repo.bindings().unwrap().len(), 2);
    }

    #[test]
    fn the_within_root_move_supersede_is_atomic_a_failed_upsert_rolls_the_stale_unbind_back_never_orphaning_the_id()
     {
        let f = Fixture::new();
        let moved = path("docs", "mirror/page.md");
        bind(&f.repo, &moved, x(), true);
        // A crash before the replacement lands must restore the stale owner's row, or its permalink dies.
        f.sql("CREATE TRIGGER fail_upsert BEFORE INSERT ON id_map BEGIN SELECT RAISE(FAIL, 'injected crash before the replacement binding lands'); END;");
        assert!(f.repo.bind(&a(), x(), true, &witnessed_all()).is_err());
        assert_eq!(live_path(&f.repo, x()), Some(moved));
        assert_eq!(f.repo.find(&a()).unwrap(), None);
        f.sql("DROP TRIGGER fail_upsert");
        assert_eq!(
            f.repo.bind(&a(), x(), true, &witnessed_all()).unwrap(),
            BindOutcome::Bound
        );
        assert_eq!(live_path(&f.repo, x()), Some(a()));
        assert_eq!(f.repo.bindings().unwrap().len(), 1);
    }

    #[test]
    fn every_identity_issue_variant_survives_the_record_issues_round_trip() {
        let f = Fixture::new();
        let issues = all_issues();
        for issue in &issues {
            f.repo.record(issue).unwrap();
        }
        assert_eq!(f.repo.issues().unwrap(), issues);
    }

    #[test]
    fn a_path_collision_keeps_the_nfd_losers_raw_name_verbatim_never_normalized_back_into_kept_path()
     {
        let f = Fixture::new();
        let issue = all_issues().remove(3);
        f.repo.record(&issue).unwrap();
        assert_eq!(f.repo.issues().unwrap(), vec![issue.clone()]);
        if let IdentityIssue::PathCollision(i) = issue {
            assert_eq!(i.kept_path, b().path);
            assert_ne!(i.loser_raw_name, i.kept_path.name());
        } else {
            panic!("wrong fixture kind")
        }
    }

    #[test]
    fn recording_the_same_issue_twice_keeps_one_row_re_running_adopt_never_grows_the_list() {
        let f = Fixture::new();
        let issue = all_issues().remove(0);
        f.repo.record(&issue).unwrap();
        f.repo.record(&issue).unwrap();
        assert_eq!(f.repo.issues().unwrap(), vec![issue]);
    }

    #[test]
    fn the_natural_key_distinguishes_roots_the_same_paths_under_different_roots_are_two_issue_rows()
    {
        let f = Fixture::new();
        let first = all_issues().remove(0);
        let mut second = first.clone();
        if let IdentityIssue::DuplicateId(i) = &mut second {
            i.root = RootName::require("extra").unwrap();
        }
        f.repo.record(&first).unwrap();
        f.repo.record(&second).unwrap();
        let issues = f.repo.issues().unwrap();
        assert_eq!(issues.len(), 2);
        assert_eq!(
            issues.into_iter().collect::<HashSet<_>>(),
            [first, second].into_iter().collect()
        );
    }

    #[test]
    fn re_recording_an_issue_whose_message_changed_refreshes_it_one_row_current_guidance() {
        let f = Fixture::new();
        let first = all_issues().remove(1);
        let mut second = first.clone();
        if let IdentityIssue::PatchRefused(i) = &mut second {
            i.message = "frontmatter block has no terminating delimiter".to_owned();
        }
        f.repo.record(&first).unwrap();
        f.repo.record(&second).unwrap();
        // The natural key keeps one row, while the operator sees the current reason.
        assert_eq!(f.repo.issues().unwrap(), vec![second]);
        assert_eq!(f.number("SELECT count(*) FROM identity_issue"), 1);
    }

    #[test]
    fn dedup_holds_for_variants_with_absent_key_columns_the_sqlite_null_distinct_in_unique_trap() {
        let f = Fixture::new();
        let collision = all_issues().remove(3);
        let refusal = IdentityIssue::PatchRefused(PatchRefused {
            root: RootName::PRIMARY,
            path: b().path,
            message: "frontmatter keys must be plain unquoted scalars".to_owned(),
        });
        for _ in 0..2 {
            f.repo.record(&collision).unwrap();
            f.repo.record(&refusal).unwrap();
        }
        assert_eq!(f.repo.issues().unwrap().len(), 2);
        assert_eq!(
            f.repo.issues().unwrap().into_iter().collect::<HashSet<_>>(),
            [collision, refusal].into_iter().collect()
        );
        assert_eq!(f.number("SELECT count(*) FROM identity_issue WHERE other_root IS NULL OR other_path IS NULL OR page_id IS NULL"), 0);
        assert_eq!(
            f.number("SELECT count(*) FROM identity_issue WHERE length(page_id) NOT IN (0, 16)"),
            0
        );
    }

    #[test]
    fn other_root_is_the_sentinel_for_every_surviving_kind_none_of_them_names_a_second_root_direct_sql()
     {
        let f = Fixture::new();
        let mut issues = all_issues();
        if let IdentityIssue::PathSlugCollision(i) = &mut issues[4] {
            i.root = RootName::require("extra").unwrap();
        }
        for issue in &issues {
            f.repo.record(issue).unwrap();
        }
        // This count prevents an empty table from vacuously satisfying the sentinel invariant.
        assert_eq!(
            f.number("SELECT count(*) FROM identity_issue"),
            i64::try_from(Kind::ENTRIES.len()).unwrap()
        );
        assert_eq!(
            f.number("SELECT count(*) FROM identity_issue WHERE other_root != ''"),
            0
        );
    }

    #[test]
    fn binary_at_rest_every_stored_id_map_id_is_exactly_16_bytes_direct_sql_below_the_adapter() {
        let f = Fixture::new();
        bind(&f.repo, &a(), x(), false);
        bind(&f.repo, &b(), y(), true);
        assert_eq!(f.number("SELECT count(*) FROM id_map"), 2);
        assert_eq!(
            f.number("SELECT count(*) FROM id_map WHERE length(id) != 16"),
            0
        );
    }

    #[test]
    fn retired_unbound_whole_and_point_reads_agree_across_roots_reclaim_refusal_and_defensive_live_state()
     {
        let f = Fixture::new();
        let other = path("extra", "mirror/x.md");
        let refused = path("docs", "refused.md");
        let imported = path("docs", "imported.md");
        let main_x = rooted("docs", x());
        let main_y = rooted("docs", y());
        let extra_x = rooted("extra", x());
        assert!(f.repo.retired_unbound_ids().unwrap().is_empty());
        assert!(!f.repo.is_retired_unbound(&main_x).unwrap());
        bind(&f.repo, &a(), x(), true);
        assert_eq!(
            f.repo.bind(&a(), y(), true, &witnessed_all()).unwrap(),
            BindOutcome::Bound
        );
        assert_eq!(
            f.repo.retired_unbound_ids().unwrap(),
            [main_x.clone()].into_iter().collect::<IndexSet<_>>()
        );
        assert!(f.repo.is_retired_unbound(&main_x).unwrap());
        assert!(!f.repo.is_retired_unbound(&extra_x).unwrap());
        bind(&f.repo, &other, x(), true);
        assert_eq!(
            f.repo.retired_unbound_ids().unwrap(),
            [main_x.clone()].into_iter().collect::<IndexSet<_>>()
        );
        assert!(!f.repo.is_retired_unbound(&extra_x).unwrap());
        assert_eq!(
            f.repo
                .bind(&refused, x(), true, &Supersession::none())
                .unwrap(),
            BindOutcome::Refused {
                id: x(),
                held_by: a(),
                retired: true
            }
        );
        assert!(f.repo.is_retired_unbound(&main_x).unwrap());
        bind(&f.repo, &a(), x(), true);
        assert_eq!(
            f.repo.retired_unbound_ids().unwrap(),
            [main_y].into_iter().collect::<IndexSet<_>>()
        );
        assert!(!f.repo.is_retired_unbound(&main_x).unwrap());
        assert_eq!(f.repo.retired_at(&RootName::PRIMARY, x()).unwrap(), None);
        assert_eq!(
            f.repo.bind(&a(), y(), true, &witnessed_all()).unwrap(),
            BindOutcome::Bound
        );
        // Import-shaped inconsistency below bind: both queries must exclude a tombstone with a live key.
        f.repo.db.read::<_, StoreError>(|c| {
            execute(c, "IdMap", "upsertBinding", named_params! {":root": "docs", ":path": imported.path.value(), ":id": PageIdColumnAdapter::encode(x()), ":materialized": true})?;
            Ok(())
        }).unwrap();
        assert!(f.repo.retired_unbound_ids().unwrap().is_empty());
        assert!(!f.repo.is_retired_unbound(&main_x).unwrap());
        assert_eq!(
            f.repo
                .binding_in_root(&RootName::PRIMARY, x())
                .unwrap()
                .unwrap()
                .path,
            imported
        );
        assert_eq!(
            f.repo
                .retired_at(&RootName::PRIMARY, x())
                .unwrap()
                .unwrap()
                .path,
            a()
        );
        assert_eq!(
            f.repo
                .retired_bindings()
                .unwrap()
                .into_iter()
                .find(|r| r.path.root == RootName::PRIMARY && r.id == x())
                .unwrap()
                .path,
            a()
        );
    }

    #[test]
    fn absent_issue_keys_have_text_text_and_zero_length_blob_storage_classes() {
        let f = Fixture::new();
        f.repo.record(&all_issues().remove(1)).unwrap();
        assert_eq!(f.number("SELECT count(*) FROM identity_issue WHERE typeof(other_root) = 'text' AND other_root = '' AND typeof(other_path) = 'text' AND other_path = '' AND typeof(page_id) = 'blob' AND length(page_id) = 0"), 1);
    }

    #[test]
    fn malformed_issue_rows_fail_the_entire_read_instead_of_being_skipped() {
        for (update, expected) in cases().bad_issues {
            let f = Fixture::new();
            f.repo.record(&all_issues().remove(1)).unwrap();
            f.sql(&format!("UPDATE identity_issue SET {update}"));
            let error = f.repo.issues().unwrap_err().to_string();
            assert!(error.contains(&expected), "{update}: {error}");
        }
    }

    #[test]
    fn xerial_coercions_match_the_frozen_jdbc_oracle() {
        let f = Fixture::new();
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/idmap/coercions.tsv"
        ));
        let mut count = 0;
        f.repo
            .db
            .read::<_, StoreError>(|c| {
                for line in corpus.split_terminator('\n') {
                    let fields: Vec<_> = line.split('\t').collect();
                    assert_eq!(fields.len(), 6);
                    let mut statement = c
                        .prepare(&format!("SELECT {} AS value", fields[1]))
                        .map_err(store_error)?;
                    let mut rows = statement.query([]).map_err(store_error)?;
                    let row = rows.next().map_err(store_error)?.unwrap();
                    if fields[2] == "NULL" {
                        assert!(read_bytes(c, row, "value").is_err());
                        assert!(read_text(c, row, "value").is_err());
                        assert!(read_long(c, row, "value").is_err());
                        assert!(read_bool(c, row, "value").is_err());
                    } else {
                        assert_eq!(
                            hex(&read_bytes(c, row, "value")?),
                            fields[2],
                            "{} bytes",
                            fields[0]
                        );
                        assert_eq!(
                            hex(read_text(c, row, "value")?.as_bytes()),
                            fields[3],
                            "{} text",
                            fields[0]
                        );
                        assert_eq!(
                            read_long(c, row, "value")?,
                            fields[4].parse::<i64>().unwrap(),
                            "{} long",
                            fields[0]
                        );
                        assert_eq!(
                            read_bool(c, row, "value")?,
                            fields[5].parse::<bool>().unwrap(),
                            "{} bool",
                            fields[0]
                        );
                    }
                    count += 1;
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(count, 13);
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn wrong_storage_classes_are_coerced_at_repository_read_sites() {
        let f = Fixture::new();
        // A 16-byte TEXT id decodes in xerial; a typed rusqlite BLOB getter would reject it.
        f.sql("INSERT INTO id_map VALUES (x'646f6373', 'coerced.md', 'abcdefghijklmnop', '2rest');
            INSERT INTO retired_binding VALUES ('abcdefghijklmnop', x'646f6373', x'6f6c642e6d64', '4294967296rest', '99rest');
            INSERT INTO identity_issue VALUES (x'50415443485f52454655534544', x'646f6373', x'636f65726365642e6d64', '', '', x'', 123);");
        let id = PageId::from_byte_array(b"abcdefghijklmnop").unwrap();
        let live = f.repo.bindings().unwrap();
        assert_eq!(live, vec![binding(path("docs", "coerced.md"), id, true)]);
        assert_eq!(
            f.repo.roots().unwrap(),
            [RootName::PRIMARY].into_iter().collect::<IndexSet<_>>()
        );
        let retired = f.repo.retired_bindings().unwrap();
        assert_eq!(
            retired,
            vec![RetiredBinding {
                id,
                path: path("docs", "old.md"),
                materialized: false,
                retired_at: 99
            }]
        );
        assert!(f.repo.retired_unbound_ids().unwrap().is_empty());
        assert_eq!(
            f.repo.issues().unwrap(),
            vec![IdentityIssue::PatchRefused(PatchRefused {
                root: RootName::PRIMARY,
                path: TreePath::require("coerced.md").unwrap(),
                message: "123".to_owned()
            })]
        );
        // Predicates still use SQLite's original storage-class equality. BLOB query parameters do not
        // find the TEXT id, and the canonical TEXT root does not match a stored BLOB root.
        assert_eq!(f.repo.find(&path("docs", "coerced.md")).unwrap(), None);
        assert!(f.repo.roots_holding_id(id).unwrap().is_empty());
        assert!(f.repo.retired_roots_holding_id(id).unwrap().is_empty());
        assert_eq!(
            f.repo.binding_in_root(&RootName::PRIMARY, id).unwrap(),
            None
        );
        assert_eq!(f.repo.retired_at(&RootName::PRIMARY, id).unwrap(), None);
        assert!(!f.repo.is_retired_unbound(&rooted("docs", id)).unwrap());
        assert!(f.repo.claimant_state(id).unwrap().live.is_empty());
        assert!(f.repo.claimant_state(id).unwrap().retired.is_empty());
    }

    #[test]
    fn bind_refusals_do_not_advance_epochs_and_idempotent_binds_do() {
        let f = Fixture::new();
        f.observe(41);
        bind(&f.repo, &a(), x(), true);
        assert_eq!(f.epoch(), 1);
        assert!(matches!(
            f.repo.bind(&b(), x(), true, &Supersession::none()).unwrap(),
            BindOutcome::Refused { retired: false, .. }
        ));
        assert_eq!(f.epoch(), 1);
        bind(&f.repo, &a(), x(), true);
        assert_eq!(f.epoch(), 2);
        f.repo.mark_materialized(&a()).unwrap();
        assert_eq!(f.epoch(), 2);
        bind(&f.repo, &a(), y(), true);
        assert_eq!(f.epoch(), 3);
        assert!(matches!(
            f.repo.bind(&b(), x(), true, &witnessed_all()).unwrap(),
            BindOutcome::Refused { retired: true, .. }
        ));
        assert_eq!(f.epoch(), 3);
        assert_eq!(f.observation(), 41);
        assert_eq!(
            f.repo
                .retired_at(&RootName::PRIMARY, x())
                .unwrap()
                .unwrap()
                .retired_at,
            99
        );
    }

    #[test]
    fn every_selected_read_site_coerces_values_without_changing_sql_predicates() {
        let f = Fixture::new();
        f.sql(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/idmap/read-sites.sql"
        )));
        let id = PageId::from_byte_array(b"abcdefghijklmnop").unwrap();
        let mirror = binding(path("docs", "mirror.md"), id, true);
        let old = RetiredBinding {
            id,
            path: path("docs", "old.md"),
            materialized: false,
            retired_at: 99,
        };
        assert_eq!(
            f.repo.find(&path("docs", "coerced.md")).unwrap(),
            Some(binding(path("docs", "coerced.md"), id, true))
        );
        assert_eq!(
            f.repo.roots_holding_id(id).unwrap(),
            vec![RootName::PRIMARY, RootName::PRIMARY]
        );
        assert_eq!(
            f.repo.retired_roots_holding_id(id).unwrap(),
            vec![RootName::PRIMARY, RootName::PRIMARY]
        );
        assert_eq!(
            f.repo.binding_in_root(&RootName::PRIMARY, id).unwrap(),
            Some(mirror.clone())
        );
        assert_eq!(
            f.repo.retired_at(&RootName::PRIMARY, id).unwrap(),
            Some(old.clone())
        );
        assert_eq!(
            f.repo.claimant_state(id).unwrap(),
            ClaimantState {
                live: vec![mirror.clone(), mirror.clone()],
                retired: vec![old.clone(), old]
            }
        );
        assert_eq!(
            f.repo.roots().unwrap(),
            [RootName::PRIMARY].into_iter().collect::<IndexSet<_>>()
        );
        assert_eq!(f.repo.bindings().unwrap().len(), 3);
        assert_eq!(f.repo.retired_bindings().unwrap().len(), 2);
        assert!(!f.repo.is_retired_unbound(&rooted("docs", id)).unwrap());
        assert!(f.repo.retired_unbound_ids().unwrap().is_empty());

        f.sql("DELETE FROM id_map WHERE typeof(id) = 'text'");
        f.observe(41);
        assert!(
            !f.repo
                .confirm_unchanged_bindings(std::slice::from_ref(&mirror))
                .unwrap()
        );
        f.sql("DELETE FROM retired_binding WHERE typeof(root) = 'text'");
        assert!(
            f.repo
                .confirm_unchanged_bindings(std::slice::from_ref(&mirror))
                .unwrap()
        );
        assert_eq!(f.epoch(), 1);

        // With only the BLOB-root tombstone left, removing that exact live row exposes it to the
        // whole-set read. Point reads bind TEXT root/BLOB id and must keep their original SQL equality.
        f.sql("DELETE FROM id_map WHERE typeof(root) = 'blob'");
        assert_eq!(
            f.repo.retired_unbound_ids().unwrap(),
            [rooted("docs", id)].into_iter().collect::<IndexSet<_>>()
        );
        assert!(!f.repo.is_retired_unbound(&rooted("docs", id)).unwrap());
        f.tombstone(&a(), id, 100);
        f.sql("DELETE FROM id_map");
        assert!(f.repo.is_retired_unbound(&rooted("docs", id)).unwrap());
    }

    #[test]
    fn a_lost_guarded_epoch_update_fails_and_rolls_back() {
        let f = Fixture::new();
        f.observe(41);
        bind(&f.repo, &a(), x(), true);
        let epoch = f.epoch();
        f.sql("CREATE TRIGGER skip_epoch BEFORE UPDATE OF binding_epoch ON root_observation BEGIN SELECT RAISE(IGNORE); END;");
        let error = f
            .repo
            .confirm_unchanged_bindings(&[binding(a(), x(), true)])
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "unchanged binding confirmation lost root 'docs' epoch {epoch} before its guarded update"
            )
        );
        assert_eq!(f.epoch(), epoch);
    }

    #[test]
    fn both_refusal_gates_precede_displacement_and_tombstones_take_precedence() {
        let f = Fixture::new();
        f.observe(41);
        bind(&f.repo, &a(), x(), false);
        bind(&f.repo, &a(), y(), true);
        bind(&f.repo, &b(), z(), false);
        let bindings = f.repo.bindings().unwrap();
        let retired = f.repo.retired_bindings().unwrap();
        let epoch = f.epoch();
        f.audit_writes();
        assert_eq!(
            f.repo.bind(&b(), y(), true, &Supersession::none()).unwrap(),
            BindOutcome::Refused {
                id: y(),
                held_by: a(),
                retired: false
            }
        );
        assert_eq!(
            f.repo.bind(&b(), x(), true, &witnessed_all()).unwrap(),
            BindOutcome::Refused {
                id: x(),
                held_by: a(),
                retired: true
            }
        );
        assert_eq!(f.repo.bindings().unwrap(), bindings);
        assert_eq!(f.repo.retired_bindings().unwrap(), retired);
        assert_eq!(f.epoch(), epoch);
        assert_eq!(f.number("SELECT count(*) FROM writes"), 0);

        // An imported live/tombstone inconsistency must still report the reservation first.
        f.repo.db.read::<_, StoreError>(|c| {
            execute(c, "IdMap", "upsertBinding", named_params! {":root": "docs", ":path": cases().paths[2], ":id": PageIdColumnAdapter::encode(x()), ":materialized": true})?;
            Ok(())
        }).unwrap();
        let before = f.repo.bindings().unwrap();
        f.sql("DELETE FROM writes");
        assert_eq!(
            f.repo.bind(&b(), x(), true, &Supersession::none()).unwrap(),
            BindOutcome::Refused {
                id: x(),
                held_by: a(),
                retired: true
            }
        );
        assert_eq!(f.repo.bindings().unwrap(), before);
        assert_eq!(f.repo.retired_bindings().unwrap(), retired);
        assert_eq!(f.epoch(), epoch);
        assert_eq!(f.number("SELECT count(*) FROM writes"), 0);
        assert_eq!(f.observation(), 41);
    }
}
