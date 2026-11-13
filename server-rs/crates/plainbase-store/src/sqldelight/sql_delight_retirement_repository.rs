//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/SqlDelightRetirementRepository.kt`.

use std::collections::HashSet;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::kt::{self, Clock, SystemClock};
use plainbase_domain::repository::{RetirementRepository, StoreError};
use plainbase_domain::root::{
    AbsenceProof, BindingEpoch, BindingRef, GitCheckpointAdvance, ObservationId, ProofSource,
    RootName, RootedPageId,
};
use rusqlite::{Connection, OptionalExtension, Row, named_params, types::ValueRef};
use tracing::Level;

use super::{AppDb, PageIdColumnAdapter, RootNameColumnAdapter, TreePathColumnAdapter, query};

/// All six tables share the app database: freshness, retirement and checkpoint advance must commit together.
/// The clock runs under the write lock, so it must neither log nor block.
pub struct SqlDelightRetirementRepository {
    db: Arc<AppDb>,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for SqlDelightRetirementRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlDelightRetirementRepository")
            .finish_non_exhaustive()
    }
}

impl SqlDelightRetirementRepository {
    pub fn new(db: Arc<AppDb>) -> Self {
        Self::with_clock(db, Arc::new(SystemClock))
    }

    pub fn with_clock(db: Arc<AppDb>, clock: Arc<dyn Clock>) -> Self {
        Self { db, clock }
    }

    fn apply_proof(
        &self,
        c: &Connection,
        minted: &AbsenceProof,
        witnessed: &HashSet<RootedPageId>,
        unavailable: &HashSet<RootName>,
        retired_at: i64,
        log: &mut DeferredProofLog,
    ) -> Result<IndexSet<RootedPageId>, StoreError> {
        // Evidence inferred before an availability hole says nothing about the tree now.
        if minted.source().inferred() && unavailable.contains(minted.root()) {
            log.note(ProofNoteKey::new(
                ProofNoteReason::Unavailable,
                minted.root(),
                Some(minted.source()),
            ));
            return Ok(IndexSet::new());
        }
        // Seeing an id anywhere in this root contradicts its inferred absence.
        let Some(proof) = minted.survives(witnessed) else {
            log.note(ProofNoteKey::new(
                ProofNoteReason::Refuted,
                minted.root(),
                Some(minted.source()),
            ));
            return Ok(IndexSet::new());
        };
        // Both stamps are re-read under the same write lock as the deletes.
        let current = observation_and_epoch(c, proof.root())?;
        if current
            != Some((
                proof.observation_id().value(),
                proof.binding_epoch().value(),
            ))
        {
            log.stale(&proof, current);
            return Ok(IndexSet::new());
        }
        if proof.covers().len() != minted.covers().len() {
            log.refused_bindings(
                minted.root(),
                minted.source(),
                minted.covers().len() - proof.covers().len(),
            );
        }
        // hazard 3: Kotlin mapNotNullTo(mutableSetOf()) preserves cover order and deduplicates rooted ids.
        let mut applied = IndexSet::new();
        for binding in proof.covers() {
            if let Some(id) = self.retire_binding(c, &proof, binding, retired_at)? {
                applied.insert(id);
            }
        }
        Ok(applied)
    }

    fn retire_binding(
        &self,
        c: &Connection,
        proof: &AbsenceProof,
        binding: &BindingRef,
        retired_at: i64,
    ) -> Result<Option<RootedPageId>, StoreError> {
        // BindingRef has no root; the rooted lookup prevents cross-root replay.
        let found = c
            .prepare_cached(query("IdMap", "selectBinding")?)
            .map_err(store_error)?
            .query_row(
                named_params! {
                    ":root": proof.root().value(), ":path": binding.path.value(),
                },
                |row| {
                    // SQLDelight decodes the whole row, even fields used only as lookup predicates.
                    RootNameColumnAdapter::decode(&column_text(c, row, "root")?)
                        .map_err(decode_error)?;
                    // hazard 4: the shared TreePath decoder retains Kotlin's NFC normalization and validation.
                    TreePathColumnAdapter::decode(&column_text(c, row, "path")?)
                        .map_err(decode_error)?;
                    // hazard 9: the domain adapter accepts exactly Kotlin's big-endian 16-byte UUID encoding.
                    let id = PageIdColumnAdapter::decode(&column_bytes(c, row, "id")?)
                        .map_err(decode_error)?;
                    // hazard 14: JDBC getBoolean reads a 32-bit SQLite int and tests nonzero, including truncation.
                    Ok((id, column_long(c, row, "materialized")? as i32 != 0))
                },
            )
            .optional()
            .map_err(store_error)?;
        let Some((id, materialized)) = found.filter(|(id, _)| *id == binding.id) else {
            return Ok(None);
        };
        let bytes = PageIdColumnAdapter::encode(id);
        c.prepare_cached(query("IdMap", "retire")?)
            .map_err(store_error)?
            .execute(named_params! {
                ":id": bytes.as_slice(), ":root": proof.root().value(), ":path": binding.path.value(),
                ":materialized": materialized, ":retiredAt": retired_at,
            })
            .map_err(store_error)?;
        c.prepare_cached(query("IdMap", "deleteBinding")?)
            .map_err(store_error)?
            .execute(named_params! {
                ":root": proof.root().value(), ":path": binding.path.value(),
            })
            .map_err(store_error)?;
        c.prepare_cached(query("PageCheckpoint", "deleteRow")?)
            .map_err(store_error)?
            .execute(named_params! {
                ":root": proof.root().value(), ":id": bytes.as_slice(),
            })
            .map_err(store_error)?;
        // Dirty rows are interrupted-save recovery state, cleared only under the retirement proof.
        c.prepare_cached(query("DirtyPage", "deleteByRootId")?)
            .map_err(store_error)?
            .execute(named_params! {
                ":root": proof.root().value(), ":id": bytes.as_slice(),
            })
            .map_err(store_error)?;
        Ok(Some(RootedPageId {
            root: proof.root().clone(),
            id: binding.id,
        }))
    }

    fn apply_advance(
        &self,
        c: &Connection,
        advance: &GitCheckpointAdvance,
        unavailable: &HashSet<RootName>,
        log: &mut DeferredProofLog,
    ) -> Result<bool, StoreError> {
        let current = observation_and_epoch(c, &advance.root)?;
        // A consumed range is never examined again, so unavailable roots cannot advance it.
        if unavailable.contains(&advance.root) {
            log.note(ProofNoteKey::new(
                ProofNoteReason::AdvanceWithheld,
                &advance.root,
                None,
            ));
            return Ok(false);
        }
        if current
            != Some((
                advance.observation_id.value(),
                advance.binding_epoch.value(),
            ))
        {
            // Unlike a proof, a missing-row advance must be reported: this is the only record of its dropped range.
            log.note(ProofNoteKey::stamped(
                ProofNoteReason::AdvanceStale,
                &advance.root,
                None,
                (
                    advance.observation_id.value(),
                    advance.binding_epoch.value(),
                ),
                current,
            ));
            return Ok(false);
        }
        c.prepare_cached(query("GitCheckpoint", "upsertHead")?)
            .map_err(store_error)?
            .execute(named_params! {
                ":root": advance.root.value(), ":head": advance.head,
            })
            .map_err(store_error)?;
        Ok(true)
    }
}

// hazard 11: Kotlin throws; RebuildScheduler.kt:84-90 contains failures as "scheduled rebuild failed", and
// AdminCommand.kt:86-97 as "admin: unexpected failure". Keep the port's StoreError until those catches.
impl RetirementRepository for SqlDelightRetirementRepository {
    /// Unbounded batch: write-lock hold is linear in covers and exceeds the measured budget at 150k bindings
    /// (`docs/reports/issue-23-write-lock-hold-measurement-report.md`).
    fn apply_proofs(
        &self,
        proofs: &[AbsenceProof],
        witnessed: &HashSet<RootedPageId>,
        unavailable_now: &dyn Fn() -> HashSet<RootName>,
        advances: &[GitCheckpointAdvance],
    ) -> Result<IndexSet<RootedPageId>, StoreError> {
        // Baseline and empty-reap advances carry no proof, but still need to land their checkpoint.
        if proofs.is_empty() && advances.is_empty() {
            return Ok(IndexSet::new());
        }
        // Capture levels off the lock too. Formatting and log consumers must never hold the app-DB write lock.
        let mut log = DeferredProofLog::new(
            tracing::enabled!(Level::INFO),
            tracing::enabled!(Level::WARN),
        );
        let applied = self.db.write(|c| {
            // Read LIVE availability once, inside the transaction, so every proof and advance judges the same instant.
            // A caller closing over an earlier snapshot would merely relocate the freshness bug.
            let unavailable = unavailable_now();
            let retired_at = epoch_milliseconds(self.clock.now());
            // hazard 3: flatMapTo(mutableSetOf()) keeps proof order, then cover order.
            let mut applied = IndexSet::new();
            for proof in proofs {
                applied.extend(self.apply_proof(
                    c,
                    proof,
                    witnessed,
                    &unavailable,
                    retired_at,
                    &mut log,
                )?);
            }
            // Both stamps gate the checkpoint in the SAME transaction as the reap, with no intervening window: a revoked
            // view advances nothing, so a GIT proof discarded for freshness drops its root's advance too.
            for advance in advances {
                if self.apply_advance(c, advance, &unavailable, &mut log)? {
                    log.advance_sample(advance);
                }
            }
            Ok(applied)
        })?;
        log.emit(proofs.len(), applied.len());
        Ok(applied)
    }

    fn git_head(&self, root: &RootName) -> Result<Option<String>, StoreError> {
        self.db.read(|c| {
            c.prepare_cached(query("GitCheckpoint", "selectHead")?)
                .map_err(store_error)?
                .query_row([root.value()], |row| column_text(c, row, "head"))
                .optional()
                .map_err(store_error)
        })
    }

    fn observation(&self, root: &RootName) -> Result<ObservationId, StoreError> {
        self.db.write(|c| {
            if let Some(existing) = select_observation(c, root)? {
                return Ok(ObservationId::new(existing));
            }
            // The first value is arbitrary; durability lets the next restart be distinguished from this one.
            upsert_observation(c, root, 1)?;
            Ok(ObservationId::new(1))
        })
    }

    fn binding_epoch(&self, root: &RootName) -> Result<BindingEpoch, StoreError> {
        self.db.read(|c| {
            Ok(BindingEpoch::new(
                observation_and_epoch(c, root)?.map_or(0, |(_, epoch)| epoch),
            ))
        })
    }

    fn observations(&self) -> Result<IndexMap<RootName, ObservationId>, StoreError> {
        self.db.read(|c| {
            let mut statement = c
                .prepare_cached(query("RootObservation", "selectAllObservations")?)
                .map_err(store_error)?;
            let mut rows = statement.query([]).map_err(store_error)?;
            // hazard 2: no ORDER BY in the Kotlin query; retain scan order without promising a sorted result.
            // hazard 3: associate retains first insertion order, replacing duplicate values in place.
            let mut observations = IndexMap::new();
            while let Some(row) = rows.next().map_err(store_error)? {
                let root = RootNameColumnAdapter::decode(
                    &column_text(c, row, "root").map_err(store_error)?,
                )
                .map_err(|e| StoreError::caused_by(e.to_string(), e))?;
                let observation = column_long(c, row, "observation_id").map_err(store_error)?;
                // SELECT * decodes even the binding epoch the associate expression does not use.
                column_long(c, row, "binding_epoch").map_err(store_error)?;
                observations.insert(root, ObservationId::new(observation));
            }
            Ok(observations)
        })
    }

    fn revoke(&self, root: &RootName) -> Result<ObservationId, StoreError> {
        let next = self.db.write(|c| {
            let next = ObservationId::new(select_observation(c, root)?.unwrap_or(0)).next();
            upsert_observation(c, root, next.value())?;
            Ok(next)
        })?;
        // Emission follows commit, since a blocked logger would otherwise hold the write lock.
        tracing::info!(
            "revoked root '{}''s observation; every proof minted before {} is now worthless",
            root,
            next.value()
        );
        Ok(next)
    }
}

fn epoch_milliseconds(now: time::OffsetDateTime) -> i64 {
    // hazard 14: Instant.toEpochMilliseconds floors negative fractional milliseconds, rather than truncating to zero.
    i64::try_from(now.unix_timestamp_nanos().div_euclid(1_000_000))
        .expect("clock outside Kotlin Instant range")
}

fn select_observation(c: &Connection, root: &RootName) -> Result<Option<i64>, StoreError> {
    c.prepare_cached(query("RootObservation", "selectObservation")?)
        .map_err(store_error)?
        .query_row([root.value()], |row| column_long(c, row, "observation_id"))
        .optional()
        .map_err(store_error)
}

fn observation_and_epoch(
    c: &Connection,
    root: &RootName,
) -> Result<Option<(i64, i64)>, StoreError> {
    c.prepare_cached(query("RootObservation", "selectObservationAndEpoch")?)
        .map_err(store_error)?
        .query_row([root.value()], |row| {
            Ok((
                column_long(c, row, "observation_id")?,
                column_long(c, row, "binding_epoch")?,
            ))
        })
        .optional()
        .map_err(store_error)
}

fn upsert_observation(c: &Connection, root: &RootName, observation: i64) -> Result<(), StoreError> {
    c.prepare_cached(query("RootObservation", "upsertObservation")?)
        .map_err(store_error)?
        .execute(named_params! {
            ":root": root.value(), ":observationId": observation,
        })
        .map_err(store_error)?;
    Ok(())
}

// SQLDelight's JDBC cursor uses getBytes/getString/getLong, which coerce storage classes before domain decoding.
// Read ValueRef first: a typed rusqlite read would reject rows Kotlin accepts. SQLite owns numeric formatting and
// numeric-prefix parsing; CAST uses the same conversions as xerial's sqlite3_column_blob/text/int64 calls.
fn column_bytes(c: &Connection, row: &Row<'_>, name: &str) -> rusqlite::Result<Vec<u8>> {
    match row.get_ref(name)? {
        ValueRef::Blob(bytes) | ValueRef::Text(bytes) => Ok(bytes.to_vec()),
        ValueRef::Null => Err(rusqlite::Error::InvalidColumnType(
            row.as_ref().column_index(name)?,
            name.into(),
            rusqlite::types::Type::Null,
        )),
        value => c
            .prepare_cached("SELECT CAST(?1 AS BLOB)")?
            .query_row([rusqlite::types::ToSqlOutput::Borrowed(value)], |r| {
                r.get(0)
            }),
    }
}

fn column_text(c: &Connection, row: &Row<'_>, name: &str) -> rusqlite::Result<String> {
    let bytes = column_bytes(c, row, name)?;
    // hazard 9: xerial constructs Java UTF-8 text with replacement decoding; kt keeps that acceptance on corrupt rows.
    Ok(kt::decode_to_string(&bytes))
}

fn column_long(c: &Connection, row: &Row<'_>, name: &str) -> rusqlite::Result<i64> {
    match row.get_ref(name)? {
        ValueRef::Integer(value) => Ok(value),
        ValueRef::Null => Err(rusqlite::Error::InvalidColumnType(
            row.as_ref().column_index(name)?,
            name.into(),
            rusqlite::types::Type::Null,
        )),
        value => c
            .prepare_cached("SELECT CAST(?1 AS INTEGER)")?
            .query_row([rusqlite::types::ToSqlOutput::Borrowed(value)], |r| {
                r.get(0)
            }),
    }
}

fn decode_error(error: impl std::error::Error + Send + Sync + 'static) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Blob, Box::new(error))
}

fn store_error(error: rusqlite::Error) -> StoreError {
    StoreError::caused_by(error.to_string(), error)
}

// One JOINT record budget bounds storage under the write lock, rather than giving each map a separate allowance.
const MAX_DEFERRED_NOTES: usize = 64;
// The retained sample and the summary renderer share a limit so truncation cannot drift.
const ADVANCE_JOIN_LIMIT: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ProofNoteReason {
    Unavailable,
    Refuted,
    Stale,
    AdvanceWithheld,
    AdvanceStale,
}

// Unused fields stay None: advances have no proof source; the no-token reasons have neither stamp pair.
#[derive(Clone, PartialEq, Eq, Hash)]
struct ProofNoteKey {
    reason: ProofNoteReason,
    root: RootName,
    source: Option<ProofSource>,
    minted: Option<(i64, i64)>,
    current: Option<(i64, i64)>,
}

impl ProofNoteKey {
    fn new(reason: ProofNoteReason, root: &RootName, source: Option<ProofSource>) -> Self {
        Self {
            reason,
            root: root.clone(),
            source,
            minted: None,
            current: None,
        }
    }

    fn stamped(
        reason: ProofNoteReason,
        root: &RootName,
        source: Option<ProofSource>,
        minted: (i64, i64),
        current: Option<(i64, i64)>,
    ) -> Self {
        Self {
            minted: Some(minted),
            current,
            ..Self::new(reason, root, source)
        }
    }
}

#[derive(PartialEq, Eq, Hash)]
struct RefusalKey {
    root: RootName,
    source: ProofSource,
}

// Delta is rendered, while occurrences decides the deduplication suffix.
struct RefusalTotal {
    delta: i64,
    occurrences: i32,
}

/// Accumulates fields, never a logger or formatted messages, while the app DB holds its write lock.
/// Level flags are captured before the transaction so disabled levels accumulate nothing.
struct DeferredProofLog {
    info_enabled: bool,
    warn_enabled: bool,
    // hazard 3: LinkedHashMaps emit notes and refusal totals in their own first-occurrence order.
    notes: IndexMap<ProofNoteKey, i32>,
    refusals: IndexMap<RefusalKey, RefusalTotal>,
    advances: Vec<GitCheckpointAdvance>,
    suppressed: i32,
}

impl DeferredProofLog {
    fn new(info_enabled: bool, warn_enabled: bool) -> Self {
        Self {
            info_enabled,
            warn_enabled,
            notes: IndexMap::new(),
            refusals: IndexMap::new(),
            advances: Vec::new(),
            suppressed: 0,
        }
    }

    fn note(&mut self, key: ProofNoteKey) {
        if if key.reason == ProofNoteReason::Refuted {
            !self.info_enabled
        } else {
            !self.warn_enabled
        } {
            return;
        }
        // hazard 14: Kotlin Int counters wrap, including repeated keys and cap-overflow records.
        if let Some(count) = self.notes.get_mut(&key) {
            *count = count.wrapping_add(1);
        } else if self.admits() {
            self.notes.insert(key, 1);
        } else {
            self.suppressed = self.suppressed.wrapping_add(1);
        }
    }

    fn stale(&mut self, proof: &AbsenceProof, current: Option<(i64, i64)>) {
        // null/null tells an operator nothing actionable; dropping at accumulation saves a budget slot.
        if current.is_some() {
            self.note(ProofNoteKey::stamped(
                ProofNoteReason::Stale,
                proof.root(),
                Some(proof.source()),
                (
                    proof.observation_id().value(),
                    proof.binding_epoch().value(),
                ),
                current,
            ));
        }
    }

    fn refused_bindings(&mut self, root: &RootName, source: ProofSource, delta: usize) {
        // Refusals render at INFO, so WARN alone must not retain them.
        if !self.info_enabled {
            return;
        }
        let key = RefusalKey {
            root: root.clone(),
            source,
        };
        // hazard 14: Kotlin promotes the proof's Int delta to Long, then wraps both counters on overflow.
        let delta = i64::from(delta as i32);
        if let Some(total) = self.refusals.get_mut(&key) {
            total.delta = total.delta.wrapping_add(delta);
            total.occurrences = total.occurrences.wrapping_add(1);
        } else if self.admits() {
            self.refusals.insert(
                key,
                RefusalTotal {
                    delta,
                    occurrences: 1,
                },
            );
        } else {
            self.suppressed = self.suppressed.wrapping_add(1);
        }
    }

    fn admits(&self) -> bool {
        self.notes.len() + self.refusals.len() < MAX_DEFERRED_NOTES
    }

    fn advance_sample(&mut self, advance: &GitCheckpointAdvance) {
        // One extra element makes joinToString's truncation marker byte-identical for every batch size.
        if self.info_enabled && self.advances.len() < ADVANCE_JOIN_LIMIT + 1 {
            self.advances.push(advance.clone());
        }
    }

    /// Notes, refusal totals, cap overflow, summary: one total order, only after a successful commit.
    /// Refusal deltas deliberately sum a batch's (root, source) pair rather than reporting a single proof.
    fn emit(&self, proof_count: usize, applied_count: usize) {
        for (key, occurrences) in &self.notes {
            let root = &key.root;
            let source = key.source.map_or("null", ProofSource::name);
            let suffix = suffix_for(Some(key.reason), *occurrences);
            let (minted_observation, minted_epoch) = key.minted.unwrap_or((0, 0));
            let current_observation = key
                .current
                .map_or_else(|| "null".into(), |(v, _)| v.to_string());
            let current_epoch = key
                .current
                .map_or_else(|| "null".into(), |(_, v)| v.to_string());
            match key.reason {
                ProofNoteReason::Unavailable => tracing::warn!(
                    "discarding a {source} proof for root '{root}': the root has been marked unavailable since this pass gathered its evidence, so that evidence proves nothing about the tree that is there now{suffix}"
                ),
                ProofNoteReason::Refuted => tracing::info!(
                    "root '{root}''s {source} proof is REFUTED in full: this observation READ every id it covers, and a page we are looking at is not a page that is absent{suffix}"
                ),
                ProofNoteReason::Stale => tracing::warn!(
                    "discarding a {source} proof for root '{root}': it was minted under observation {minted_observation}/binding-epoch {minted_epoch}, and the root is now at {current_observation}/{current_epoch} - the view it was minted from has been revoked or a binding it covers was re-created, so it authorizes nothing{suffix}"
                ),
                ProofNoteReason::AdvanceWithheld => tracing::warn!(
                    "withholding a GIT checkpoint advance for root '{root}': it was marked unavailable since the range was read, and a consumed range is never re-examined{suffix}"
                ),
                ProofNoteReason::AdvanceStale => tracing::warn!(
                    "discarding a GIT checkpoint advance for root '{root}': it was minted under observation {minted_observation}/binding-epoch {minted_epoch}, and the root is now at {current_observation}/{current_epoch} - the view it was minted from has been revoked or a binding was re-created, so it advances nothing{suffix}"
                ),
            }
        }
        for (key, total) in &self.refusals {
            let suffix = suffix_for(None, total.occurrences);
            tracing::info!(
                "refusing {} binding(s) of root '{}''s {} proof: this observation READ those ids somewhere, so they are not gone{}",
                total.delta,
                key.root,
                key.source.name(),
                suffix
            );
        }
        if self.suppressed > 0 {
            tracing::warn!(
                "suppressed {} deferred log record(s) with new keys: this pass reached the {}-key cap",
                self.suppressed,
                MAX_DEFERRED_NOTES
            );
        }
        // An advance-only pass needs its own clause to distinguish a moving checkpoint from one stuck at zero proofs.
        // Gate on the CAPTURED level, or a mid-pass enable would omit advances the sink never sampled.
        if self.info_enabled {
            let mut summary = format!(
                "applied {proof_count} absence proof(s): {applied_count} binding(s) retired"
            );
            if !self.advances.is_empty() {
                summary.push_str("; git checkpoint advanced: ");
                for (index, advance) in self.advances.iter().enumerate() {
                    if index > 0 {
                        summary.push_str(", ");
                    }
                    if index == ADVANCE_JOIN_LIMIT {
                        summary.push_str("...");
                        break;
                    }
                    summary.push_str(&format!("'{}' -> {}", advance.root, advance.head));
                }
            }
            tracing::info!("{summary}");
        }
    }
}

// A single occurrence keeps the original bytes; an advance is not a proof, even in a proof-free batch.
fn suffix_for(reason: Option<ProofNoteReason>, occurrences: i32) -> String {
    if occurrences <= 1 {
        return String::new();
    }
    if matches!(
        reason,
        Some(ProofNoteReason::AdvanceWithheld | ProofNoteReason::AdvanceStale)
    ) {
        format!(" (x {occurrences} advance(s))")
    } else {
        format!(" (x {occurrences} proof(s))")
    }
}

// Every case that asserts an ABSENCE or a ZERO carries its positive control in the same test, varying exactly one
// thing: a control proving only that the emitter RAN would not prove it had anything to emit.
#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use plainbase_domain::content::TreePath;
    use plainbase_domain::page::PageId;
    use plainbase_domain::root::{AcceptedSource, ObservationEpoch, RootConvergence};
    use plainbase_domain::service::PassStamps;
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    use super::*;
    use crate::sqldelight::begin_immediate_sqlite_driver::tests::DatabaseFile;

    struct Capture {
        enabled: AtomicBool,
        messages: Mutex<Vec<String>>,
        contender: Arc<AppDb>,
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
            metadata.target() == module_path!().strip_suffix("::tests").unwrap()
                && self.enabled.load(Ordering::SeqCst)
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
        fn event(&self, event: &Event<'_>) {
            // Every emission proves a distinct connection can acquire BEGIN IMMEDIATE before this consumer returns.
            self.contender.write::<_, StoreError>(|_| Ok(())).unwrap();
            let mut message = Message(String::new());
            event.record(&mut message);
            self.messages.lock().unwrap().push(message.0);
        }
    }

    impl Capture {
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut *self.messages.lock().unwrap())
        }
    }

    fn db_for(file: &DatabaseFile) -> Arc<AppDb> {
        let path = file.path.clone();
        Arc::new(AppDb::new(move || Connection::open(&path), Duration::ZERO))
    }

    fn with_repository(body: impl FnOnce(&SqlDelightRetirementRepository, &Arc<Capture>)) {
        let file = DatabaseFile::copy_of_schema();
        let repo = SqlDelightRetirementRepository::new(db_for(&file));
        let capture = Arc::new(Capture {
            enabled: AtomicBool::new(true),
            messages: Mutex::new(Vec::new()),
            contender: db_for(&file),
        });
        // A scoped subscriber gives every case explicit levels, independent of ambient settings or other tests.
        tracing::subscriber::with_default(capture.clone(), || body(&repo, &capture));
    }

    fn root(name: &str) -> RootName {
        RootName::require(name).unwrap()
    }

    fn fresh_root(repo: &SqlDelightRetirementRepository, name: &str) -> RootName {
        let root = root(name);
        assert_eq!(repo.observation(&root).unwrap().value(), 1);
        root
    }

    fn stale_root(repo: &SqlDelightRetirementRepository, name: &str) -> RootName {
        let root = fresh_root(repo, name);
        repo.revoke(&root).unwrap();
        root
    }

    fn binding_ref(index: i64) -> BindingRef {
        BindingRef {
            path: TreePath::require(&format!("p{index}.md")).unwrap(),
            id: PageId::require(&format!("01900000-0000-7000-8000-{index:012}")).unwrap(),
        }
    }

    fn proof_at(
        root: &RootName,
        observation: i64,
        epoch: i64,
        covers: IndexSet<BindingRef>,
    ) -> AbsenceProof {
        // Kotlin tests use the general inferred mint. Earn an EPOCH confirmation through the public API with the
        // identical root, stamps and covers, on an independent token store so the tested repository stays untouched.
        let db = Arc::new(AppDb::new(Connection::open_in_memory, Duration::ZERO));
        db.write::<_, StoreError>(|c| {
            c.execute_batch("CREATE TABLE root_observation(root TEXT PRIMARY KEY, observation_id INTEGER NOT NULL, binding_epoch INTEGER NOT NULL DEFAULT 0)").map_err(store_error)?;
            upsert_observation(c, root, observation.wrapping_sub(2))
        }).unwrap();
        let tokens = Arc::new(SqlDelightRetirementRepository::new(db));
        let epochs = ObservationEpoch::new(tokens, Arc::new(RootConvergence::new()));
        epochs.observing(root).unwrap();
        assert_eq!(
            epochs.establish(root).unwrap().unwrap().value(),
            observation
        );
        let stamps = PassStamps::for_tests(
            HashMap::new(),
            HashMap::from([(root.clone(), BindingEpoch::new(epoch))]),
        );
        let paths = covers.iter().map(|b| b.path.clone()).collect();
        assert!(
            epochs
                .scanned(&stamps, root, &paths, &HashSet::new(), &covers)
                .unwrap()
                .is_none()
        );
        let confirmation = epochs
            .scanned(&stamps, root, &HashSet::new(), &HashSet::new(), &covers)
            .unwrap()
            .unwrap();
        AbsenceProof::epoch(&stamps, root.clone(), confirmation)
    }

    fn single(root: &RootName, observation: i64, index: i64) -> AbsenceProof {
        proof_at(root, observation, 0, IndexSet::from([binding_ref(index)]))
    }

    fn advance(root: &RootName, head: &str) -> GitCheckpointAdvance {
        GitCheckpointAdvance {
            root: root.clone(),
            observation_id: ObservationId::new(1),
            binding_epoch: BindingEpoch::new(0),
            head: head.into(),
        }
    }

    fn expected(kind: &str, substitutions: &[(&str, String)]) -> String {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/retirement/log-templates.tsv"
        ));
        assert_eq!(corpus.split_terminator('\n').count(), 8);
        let mut template = corpus
            .split_terminator('\n')
            .filter_map(|line| line.split_once('\t'))
            .find(|(key, _)| *key == kind)
            .unwrap()
            .1
            .to_owned();
        for (key, value) in substitutions {
            template = template.replace(&format!("{{{key}}}"), value);
        }
        template.replace("{suffix}", "").replace("{advances}", "")
    }

    fn line(kind: &str, root: &str) -> String {
        expected(
            kind,
            &[
                ("root", root.into()),
                ("minted", "1".into()),
                ("current", "2/0".into()),
                ("delta", "1".into()),
            ],
        )
    }

    fn summary(proofs: usize, advances: &str) -> String {
        expected(
            "summary",
            &[
                ("proofs", proofs.to_string()),
                ("applied", "0".into()),
                ("advances", advances.into()),
            ],
        )
    }

    fn assert_unordered(mut actual: Vec<String>, mut expected: Vec<String>) {
        actual.sort();
        expected.sort();
        assert_eq!(actual, expected);
    }

    #[test]
    fn byte_identity_at_one_occurrence_every_record_renders_exactly_the_text_the_in_transaction_call_wrote()
     {
        with_repository(|repo, capture| {
            let stale = stale_root(repo, "stale-one");
            let unavailable = fresh_root(repo, "unavail-one");
            let refuted = fresh_root(repo, "refuted-one");
            let ok = fresh_root(repo, "adv-ok");
            let withheld = fresh_root(repo, "adv-withheld");
            let stale_advance = stale_root(repo, "adv-stale");
            let proofs = vec![
                single(&stale, 1, 1),
                single(&unavailable, 1, 2),
                single(&refuted, 1, 3),
            ];
            capture.take();
            repo.apply_proofs(
                &proofs,
                &HashSet::from([RootedPageId {
                    root: refuted,
                    id: binding_ref(3).id,
                }]),
                &|| HashSet::from([unavailable.clone(), withheld.clone()]),
                &[
                    advance(&ok, "abc1234"),
                    advance(&withheld, "def5678"),
                    advance(&stale_advance, "9abcdef"),
                ],
            )
            .unwrap();
            assert_unordered(
                capture.take(),
                vec![
                    line("stale", "stale-one"),
                    line("unavailable", "unavail-one"),
                    line("refuted", "refuted-one"),
                    line("withheld", "adv-withheld"),
                    line("advance-stale", "adv-stale"),
                    summary(3, "; git checkpoint advanced: 'adv-ok' -> abc1234"),
                ],
            );
        });
    }

    #[test]
    fn dedupe_suffix_proofs_sharing_one_key_render_one_line_carrying_the_occurrence_count() {
        with_repository(|repo, capture| {
            let stale = stale_root(repo, "stale-dupe");
            // Same reason, root, source and token pair, so one key: only the covers differ, and covers are not keyed.
            let proofs: Vec<_> = (1..=3).map(|i| single(&stale, 1, i)).collect();
            capture.take();
            repo.apply_proofs(&proofs, &HashSet::new(), &HashSet::new, &[])
                .unwrap();
            // The exact count, never a containment check: "one line" is a no-duplicates claim, and a containment
            // check is satisfied by a list that also holds the duplicates.
            assert_unordered(
                capture.take(),
                vec![
                    format!("{} (x 3 proof(s))", line("stale", "stale-dupe")),
                    summary(3, ""),
                ],
            );
        });
    }

    #[test]
    fn refusal_summing_several_partial_refutations_of_one_root_and_source_render_one_summed_line() {
        with_repository(|repo, capture| {
            let root = fresh_root(repo, "refusal-sum");
            let mut witnessed = HashSet::new();
            let proofs: Vec<_> = (1..=3)
                .map(|i| {
                    let read = binding_ref(i * 10);
                    witnessed.insert(RootedPageId {
                        root: root.clone(),
                        id: read.id,
                    });
                    proof_at(&root, 1, 0, IndexSet::from([read, binding_ref(i * 10 + 1)]))
                })
                .collect();
            capture.take();
            repo.apply_proofs(&proofs, &witnessed, &HashSet::new, &[])
                .unwrap();
            assert_unordered(
                capture.take(),
                vec![
                    expected(
                        "refusal",
                        &[
                            ("root", "refusal-sum".into()),
                            ("delta", "3".into()),
                            ("suffix", " (x 3 proof(s))".into()),
                        ],
                    ),
                    summary(3, ""),
                ],
            );
        });
    }

    struct CrossedBudget {
        proofs: Vec<AbsenceProof>,
        witnessed: HashSet<RootedPageId>,
    }

    fn crossed_budget_fixture(repo: &SqlDelightRetirementRepository) -> CrossedBudget {
        let note_root = stale_root(repo, "note-root");
        // These cannot accidentally match the current observation 2 and turn into fresh proofs.
        let mut proofs: Vec<_> = (100..=162).map(|i| single(&note_root, i, i)).collect();
        let mut witnessed = HashSet::new();
        // Separate roots keep these proofs fresh, so they really test the JOINT note/refusal budget.
        for (i, name) in ["refusal-a", "refusal-b"].into_iter().enumerate() {
            let root = fresh_root(repo, name);
            let index = 900 + i as i64 * 2;
            let read = binding_ref(index);
            witnessed.insert(RootedPageId {
                root: root.clone(),
                id: read.id,
            });
            proofs.push(proof_at(
                &root,
                1,
                0,
                IndexSet::from([read, binding_ref(index + 1)]),
            ));
        }
        CrossedBudget { proofs, witnessed }
    }

    fn overflow() -> String {
        expected("overflow", &[("suppressed", "1".into())])
    }

    #[test]
    fn cap_overflow_the_budget_is_joint_across_notes_and_refusals_and_the_overflow_is_announced() {
        with_repository(|repo, capture| {
            let fixture = crossed_budget_fixture(repo);
            capture.take();
            repo.apply_proofs(&fixture.proofs, &fixture.witnessed, &HashSet::new, &[])
                .unwrap();
            let captured = capture.take();
            assert_eq!(
                captured
                    .iter()
                    .filter(|m| !m.starts_with("suppressed ") && !m.starts_with("applied "))
                    .count(),
                64
            );
            assert_eq!(captured.len(), 66);
            assert_eq!(
                captured
                    .iter()
                    .filter(|m| m.starts_with("refusing "))
                    .cloned()
                    .collect::<Vec<_>>(),
                vec![line("refusal", "refusal-a")]
            );
            // Two separate 64-entry budgets would have admitted the second refusal key instead of suppressing it.
            assert!(!captured.iter().any(|m| m.contains("'refusal-b'")));
            assert!(captured.contains(&overflow()));
        });
    }

    #[test]
    fn null_token_staleness_is_dropped_at_accumulation_so_it_never_spends_a_budget_slot() {
        with_repository(|repo, capture| {
            // 64 row-less fillers FIRST: filtered at emission they would still consume the joint budget, and the one
            // valid record after them would become key 65 and be suppressed.
            let mut proofs: Vec<_> = (1..=64).map(|i| single(&root("rowless"), i, i)).collect();
            // The positive control: the same shape over a root whose observation row EXISTS with mismatched tokens.
            let stale = stale_root(repo, "rowful");
            proofs.push(single(&stale, 1, 500));
            capture.take();
            repo.apply_proofs(&proofs, &HashSet::new(), &HashSet::new, &[])
                .unwrap();
            assert_unordered(
                capture.take(),
                vec![line("stale", "rowful"), summary(65, "")],
            );
        });
    }

    #[test]
    fn a_rolled_back_transaction_emits_nothing_and_the_same_batch_that_commits_emits_its_records() {
        with_repository(|repo, capture| {
            let first = stale_root(repo, "roll-one");
            let second = stale_root(repo, "roll-two");
            let proofs = vec![single(&first, 1, 1), single(&second, 1, 2)];
            capture.take();
            // HashSet has no caller-supplied contains implementation. Fail the second observation decode instead,
            // after the first proof has accumulated its note, to exercise the same rollback/emission boundary.
            repo.db
                .write::<_, StoreError>(|c| {
                    c.execute(
                        "UPDATE root_observation SET observation_id = NULL WHERE root = 'roll-two'",
                        [],
                    )
                    .map_err(store_error)?;
                    Ok(())
                })
                .expect_err("schema disallows NULL");
            repo.db.write::<_, StoreError>(|c| {
                c.execute_batch("ALTER TABLE root_observation RENAME TO original_observation; CREATE TABLE root_observation(root TEXT PRIMARY KEY, observation_id, binding_epoch); INSERT INTO root_observation SELECT * FROM original_observation; UPDATE root_observation SET observation_id = NULL WHERE root = 'roll-two'").map_err(store_error)
            }).unwrap();
            assert!(
                repo.apply_proofs(&proofs, &HashSet::new(), &HashSet::new, &[])
                    .is_err()
            );
            assert!(capture.take().is_empty());
            repo.db
                .write::<_, StoreError>(|c| {
                    c.execute(
                        "UPDATE root_observation SET observation_id = 2 WHERE root = 'roll-two'",
                        [],
                    )
                    .map(|_| ())
                    .map_err(store_error)
                })
                .unwrap();
            repo.apply_proofs(&proofs, &HashSet::new(), &HashSet::new, &[])
                .unwrap();
            assert_unordered(
                capture.take(),
                vec![
                    line("stale", "roll-one"),
                    line("stale", "roll-two"),
                    summary(2, ""),
                ],
            );
        });
    }

    struct FourRecords {
        proofs: Vec<AbsenceProof>,
        witnessed: HashSet<RootedPageId>,
        unavailable_root: RootName,
    }

    fn four_record_batch(repo: &SqlDelightRetirementRepository, suffix: &str) -> FourRecords {
        let stale = stale_root(repo, &format!("stale-{suffix}"));
        let unavailable_root = fresh_root(repo, &format!("unavail-{suffix}"));
        let refuted = fresh_root(repo, &format!("refuted-{suffix}"));
        let refusal = fresh_root(repo, &format!("refusal-{suffix}"));
        let refuted_ref = binding_ref(700);
        let read = binding_ref(701);
        FourRecords {
            proofs: vec![
                single(&stale, 1, 703),
                single(&unavailable_root, 1, 704),
                proof_at(&refuted, 1, 0, IndexSet::from([refuted_ref.clone()])),
                proof_at(
                    &refusal,
                    1,
                    0,
                    IndexSet::from([read.clone(), binding_ref(702)]),
                ),
            ],
            witnessed: HashSet::from([
                RootedPageId {
                    root: refuted,
                    id: refuted_ref.id,
                },
                RootedPageId {
                    root: refusal,
                    id: read.id,
                },
            ]),
            unavailable_root,
        }
    }

    #[test]
    fn levels_off_at_construction_accumulate_nothing_even_when_the_level_is_turned_on_inside_the_transaction()
     {
        with_repository(|repo, capture| {
            let control = four_record_batch(repo, "ctl");
            let measured = four_record_batch(repo, "msr");
            capture.take();
            // The control: the identical batch shape DOES produce all four records when the levels are on.
            repo.apply_proofs(
                &control.proofs,
                &control.witnessed,
                &|| HashSet::from([control.unavailable_root.clone()]),
                &[],
            )
            .unwrap();
            assert_unordered(
                capture.take(),
                vec![
                    line("stale", "stale-ctl"),
                    line("unavailable", "unavail-ctl"),
                    line("refuted", "refuted-ctl"),
                    line("refusal", "refusal-ctl"),
                    summary(4, ""),
                ],
            );
            capture.enabled.store(false, Ordering::SeqCst);
            let flip_observed = AtomicBool::new(false);
            repo.apply_proofs(&measured.proofs, &measured.witnessed, &|| {
                // apply_proofs calls this as the transaction's first statement, before any record could exist.
                capture.enabled.store(true, Ordering::SeqCst);
                flip_observed.store(tracing::enabled!(target: "plainbase_store::sqldelight::sql_delight_retirement_repository", Level::INFO)
                    && tracing::enabled!(target: "plainbase_store::sqldelight::sql_delight_retirement_repository", Level::WARN), Ordering::SeqCst);
                HashSet::from([measured.unavailable_root.clone()])
            }, &[]).unwrap();
            assert!(flip_observed.load(Ordering::SeqCst));
            // An eagerly capturing sink would hold four records here, and emit would push all of them past the
            // level the callback just enabled.
            assert!(capture.take().is_empty());
        });
    }

    #[test]
    fn emission_order_notes_then_refusal_totals_then_the_overflow_notice_then_the_pass_summary() {
        with_repository(|repo, capture| {
            let fixture = crossed_budget_fixture(repo);
            let ok = fresh_root(repo, "adv-ordered");
            capture.take();
            repo.apply_proofs(
                &fixture.proofs,
                &fixture.witnessed,
                &HashSet::new,
                &[advance(&ok, "0ff1ce0")],
            )
            .unwrap();
            let mut wanted: Vec<_> = (100..=162)
                .map(|i| {
                    expected(
                        "stale",
                        &[
                            ("root", "note-root".into()),
                            ("minted", i.to_string()),
                            ("current", "2/0".into()),
                        ],
                    )
                })
                .collect();
            wanted.push(line("refusal", "refusal-a"));
            wanted.push(overflow());
            wanted.push(summary(
                65,
                "; git checkpoint advanced: 'adv-ordered' -> 0ff1ce0",
            ));
            // Element for element, never a subsequence: a subsequence check is satisfied by a SHORTER list, so a
            // dropped line would pass it.
            assert_eq!(capture.take(), wanted);
        });
    }

    fn seed_binding(repo: &SqlDelightRetirementRepository, root: &RootName, binding: &BindingRef) {
        repo.db.write::<_, StoreError>(|c| {
            c.execute(query("IdMap", "upsertBinding")?, named_params! { ":root": root.value(), ":path": binding.path.value(), ":id": binding.id.to_byte_array().as_slice(), ":materialized": true }).map_err(store_error)?;
            c.execute(query("DirtyPage", "upsert")?, named_params! { ":root": root.value(), ":path": binding.path.value(), ":id": binding.id.to_byte_array().as_slice(), ":expectedHash": "hash", ":stage": "WRITTEN" }).map_err(store_error)?;
            c.execute(query("PageCheckpoint", "insertRow")?, named_params! { ":root": root.value(), ":id": binding.id.to_byte_array().as_slice(), ":urlPath": binding.path.value() }).map_err(store_error)?;
            Ok(())
        }).unwrap();
    }

    #[test]
    fn retirement_loop_reuses_read_and_write_statements() {
        let file = DatabaseFile::copy_of_schema();
        let repo = SqlDelightRetirementRepository::new(db_for(&file));
        let root = fresh_root(&repo, "cached");
        let covers = IndexSet::from([binding_ref(1), binding_ref(2)]);
        for binding in &covers {
            seed_binding(&repo, &root, binding);
        }
        let proof = proof_at(&root, 1, 0, covers);
        assert_eq!(
            repo.apply_proofs(
                &[proof],
                &HashSet::new(),
                &HashSet::new,
                &[advance(&root, "head")]
            )
            .unwrap()
            .len(),
            2
        );
        repo.db
            .read::<_, StoreError>(|c| {
                for (source, label, runs) in [
                    ("RootObservation", "selectObservationAndEpoch", 2),
                    ("IdMap", "selectBinding", 2),
                    ("IdMap", "retire", 2),
                    ("IdMap", "deleteBinding", 2),
                    ("PageCheckpoint", "deleteRow", 2),
                    ("DirtyPage", "deleteByRootId", 2),
                    ("GitCheckpoint", "upsertHead", 1),
                ] {
                    let statement = c.prepare_cached(query(source, label)?).unwrap();
                    assert_eq!(
                        statement.get_status(rusqlite::StatementStatus::Run),
                        runs,
                        "cached {source}.{label}"
                    );
                }
                Ok(())
            })
            .unwrap();
    }

    fn count(repo: &SqlDelightRetirementRepository, table: &str) -> i64 {
        repo.db
            .read::<_, StoreError>(|c| {
                c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                    .map_err(store_error)
            })
            .unwrap()
    }

    #[test]
    fn availability_and_freshness_are_read_once_inside_the_apply_transaction() {
        with_repository(|repo, capture| {
            let root = fresh_root(repo, "inside");
            let proof = single(&root, 1, 1);
            seed_binding(repo, &root, &binding_ref(1));
            capture.take();
            let calls = AtomicUsize::new(0);
            let retired = repo
                .apply_proofs(
                    &[proof.clone(), proof],
                    &HashSet::new(),
                    &|| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        assert!(
                            repo.db.read::<_, StoreError>(|_| Ok(())).is_err(),
                            "availability must run inside AppDb::write"
                        );
                        // A second connection cannot change the stamps until the retirement commits.
                        assert!(
                            capture
                                .contender
                                .write::<_, StoreError>(|c| upsert_observation(c, &root, 2))
                                .is_err()
                        );
                        HashSet::new()
                    },
                    &[advance(&root, "head")],
                )
                .unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert_eq!(
                retired.into_iter().collect::<Vec<_>>(),
                vec![RootedPageId {
                    root: root.clone(),
                    id: binding_ref(1).id
                }]
            );
            assert_eq!(repo.git_head(&root).unwrap().as_deref(), Some("head"));
            assert_eq!(count(repo, "id_map"), 0);
            assert_eq!(count(repo, "dirty_page"), 0);
            assert_eq!(count(repo, "page_checkpoint"), 0);
        });
    }

    #[test]
    fn a_contended_apply_begins_before_reading_even_a_corrupt_observation() {
        use std::error::Error;

        with_repository(|repo, capture| {
            let root = fresh_root(repo, "locked");
            let proof = single(&root, 1, 1);
            // A permissive replacement admits a corrupt row; a correct apply never decodes it before BEGIN.
            repo.db.write::<_, StoreError>(|c| c.execute_batch("ALTER TABLE root_observation RENAME TO original_observation; CREATE TABLE root_observation(root TEXT PRIMARY KEY, observation_id, binding_epoch); INSERT INTO root_observation VALUES ('locked', NULL, 0)").map_err(store_error)).unwrap();
            capture
                .contender
                .write::<_, StoreError>(|_| {
                    let error = repo
                        .apply_proofs(
                            &[proof],
                            &HashSet::new(),
                            &|| panic!("BEGIN must fail first"),
                            &[],
                        )
                        .unwrap_err();
                    assert_eq!(
                        error
                            .source()
                            .unwrap()
                            .downcast_ref::<rusqlite::Error>()
                            .unwrap()
                            .sqlite_error_code(),
                        Some(rusqlite::ErrorCode::DatabaseBusy)
                    );
                    Ok(())
                })
                .unwrap();
        });
    }

    #[test]
    fn ordered_retirements_keep_the_original_tombstone_time_and_share_one_clock_read() {
        struct FixedClock(AtomicUsize);
        impl Clock for FixedClock {
            fn now(&self) -> time::OffsetDateTime {
                self.0.fetch_add(1, Ordering::SeqCst);
                time::OffsetDateTime::from_unix_timestamp_nanos(-1).unwrap()
            }
        }
        with_repository(|repo, _| {
            let clock = Arc::new(FixedClock(AtomicUsize::new(0)));
            let repo = SqlDelightRetirementRepository::with_clock(repo.db.clone(), clock.clone());
            let a = fresh_root(&repo, "ordered-a");
            let b = fresh_root(&repo, "ordered-b");
            let first = binding_ref(2);
            let second = binding_ref(1);
            seed_binding(&repo, &a, &first);
            seed_binding(&repo, &a, &second);
            seed_binding(&repo, &b, &first);
            repo.db.write::<_, StoreError>(|c| c.execute(query("IdMap", "retire")?, named_params! {
                ":root": a.value(), ":path": "old.md", ":id": first.id.to_byte_array().as_slice(), ":materialized": false, ":retiredAt": 42,
            }).map(|_| ()).map_err(store_error)).unwrap();
            let proof = AbsenceProof::accepted(
                a.clone(),
                AcceptedSource::Operator,
                ObservationId::new(1),
                BindingEpoch::new(0),
                IndexSet::from([first.clone(), second.clone()]),
            )
            .unwrap();
            let applied = repo
                .apply_proofs(
                    &[proof.clone(), proof],
                    &HashSet::new(),
                    &|| HashSet::from([a.clone()]),
                    &[],
                )
                .unwrap();
            assert_eq!(
                applied.into_iter().map(|p| p.id).collect::<Vec<_>>(),
                vec![first.id, second.id]
            );
            assert_eq!(clock.0.load(Ordering::SeqCst), 1);
            repo.db.read::<_, StoreError>(|c| {
                let mut statement = c.prepare("SELECT path, materialized, retired_at FROM retired_binding ORDER BY retired_at").map_err(store_error)?;
                let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?, r.get::<_, i64>(2)?))).map_err(store_error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(store_error)?;
                assert_eq!(rows, vec![("p1.md".into(), true, -1), ("p2.md".into(), true, 42)]);
                Ok(())
            }).unwrap();
            assert_eq!(count(&repo, "id_map"), 1);
            assert_eq!(count(&repo, "dirty_page"), 1);
            assert_eq!(count(&repo, "page_checkpoint"), 1);
        });
    }

    #[test]
    fn failed_advance_rolls_back_retirement_recovery_deletes_and_all_logs() {
        with_repository(|repo, capture| {
            let root = fresh_root(repo, "rollback");
            seed_binding(repo, &root, &binding_ref(1));
            let proof = single(&root, 1, 1);
            repo.db.write::<_, StoreError>(|c| c.execute_batch("CREATE TRIGGER fail_advance BEFORE INSERT ON git_checkpoint BEGIN SELECT RAISE(ABORT, 'advance failed'); END").map_err(store_error)).unwrap();
            capture.take();
            assert!(
                repo.apply_proofs(
                    &[proof],
                    &HashSet::new(),
                    &HashSet::new,
                    &[advance(&root, "head")]
                )
                .is_err()
            );
            assert!(capture.take().is_empty());
            assert_eq!(count(repo, "id_map"), 1);
            assert_eq!(count(repo, "dirty_page"), 1);
            assert_eq!(count(repo, "page_checkpoint"), 1);
            assert_eq!(count(repo, "retired_binding"), 0);
        });
    }

    #[test]
    fn advances_only_sample_nine_for_the_eight_item_summary_and_keep_missing_row_notes() {
        with_repository(|repo, capture| {
            let mut advances: Vec<_> = (0..10)
                .map(|i| {
                    advance(
                        &fresh_root(repo, &format!("advance-{i}")),
                        &format!("head-{i}"),
                    )
                })
                .collect();
            let missing = advance(&root("missing"), "never");
            advances.extend([missing.clone(), missing]);
            capture.take();
            assert!(
                repo.apply_proofs(&[], &HashSet::new(), &HashSet::new, &advances)
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(count(repo, "git_checkpoint"), 10);
            let messages = capture.take();
            assert_eq!(messages.len(), 2);
            assert_eq!(
                messages[0],
                expected(
                    "advance-stale",
                    &[
                        ("root", "missing".into()),
                        ("minted", "1".into()),
                        ("current", "null/null".into()),
                        ("suffix", " (x 2 advance(s))".into())
                    ]
                )
            );
            let clause = (0..8)
                .map(|i| format!("'advance-{i}' -> head-{i}"))
                .collect::<Vec<_>>()
                .join(", ");
            assert_eq!(
                messages[1],
                summary(0, &format!("; git checkpoint advanced: {clause}, ..."))
            );
        });
    }

    #[test]
    fn observation_defaults_revoke_wrap_and_binding_epoch_preservation() {
        with_repository(|repo, _| {
            let root = root("tokens");
            assert_eq!(repo.binding_epoch(&root).unwrap().value(), 0);
            assert!(repo.observations().unwrap().is_empty());
            assert_eq!(repo.observation(&root).unwrap().value(), 1);
            repo.db
                .write::<_, StoreError>(|c| {
                    c.execute(
                        "UPDATE root_observation SET observation_id = ?1, binding_epoch = 7",
                        [i64::MAX],
                    )
                    .map(|_| ())
                    .map_err(store_error)
                })
                .unwrap();
            assert_eq!(repo.revoke(&root).unwrap().value(), i64::MIN);
            assert_eq!(repo.binding_epoch(&root).unwrap().value(), 7);
            assert_eq!(repo.observations().unwrap()[&root].value(), i64::MIN);
            assert_eq!(
                repo.revoke(&RootName::require("missing-token").unwrap())
                    .unwrap()
                    .value(),
                1
            );
        });
    }

    #[test]
    fn jdbc_column_coercions_match_the_twelve_case_jvm_corpus() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/retirement/columns.tsv"
        ));
        assert_eq!(corpus.split_terminator('\n').count(), 12);
        let db = AppDb::new(Connection::open_in_memory, Duration::ZERO);
        db.read::<_, StoreError>(|c| {
            for case in corpus.split_terminator('\n') {
                let fields: Vec<_> = case.split('\t').collect();
                assert_eq!(fields.len(), 5);
                c.query_row(&format!("SELECT {} AS value", fields[0]), [], |row| {
                    if fields[1] == "NULL" {
                        assert!(column_bytes(c, row, "value").is_err());
                        assert!(column_text(c, row, "value").is_err());
                        assert!(column_long(c, row, "value").is_err());
                    } else {
                        let hex = |bytes: &[u8]| {
                            bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
                        };
                        assert_eq!(
                            hex(&column_bytes(c, row, "value")?),
                            fields[1],
                            "{}",
                            fields[0]
                        );
                        assert_eq!(
                            hex(column_text(c, row, "value")?.as_bytes()),
                            fields[2],
                            "{}",
                            fields[0]
                        );
                        let number = column_long(c, row, "value")?;
                        assert_eq!(number.to_string(), fields[3], "{}", fields[0]);
                        assert_eq!((number as i32 != 0).to_string(), fields[4], "{}", fields[0]);
                    }
                    Ok(())
                })
                .map_err(store_error)?;
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn wrong_storage_classes_are_coerced_at_every_repository_read_site() {
        with_repository(|repo, _| {
            let root = fresh_root(repo, "coerced");
            let bytes = b"abcdefghijklmnop";
            let binding = BindingRef {
                path: TreePath::require("coerced.md").unwrap(),
                id: PageIdColumnAdapter::decode(bytes).unwrap(),
            };
            repo.db.write::<_, StoreError>(|c| {
                c.execute("INSERT INTO id_map(root, path, id, materialized) VALUES ('coerced', 'coerced.md', 'abcdefghijklmnop', '2tail')", []).map_err(store_error)?;
                c.execute("UPDATE root_observation SET observation_id = 1.5, binding_epoch = X'30' WHERE root = 'coerced'", []).map_err(store_error)?;
                c.execute("INSERT INTO git_checkpoint(root, head) VALUES ('coerced', X'68656164')", []).map_err(store_error)?;
                c.execute("INSERT INTO root_observation(root, observation_id, binding_epoch) VALUES (X'626c6f62', X'32', X'37')", []).map_err(store_error)?;
                Ok(())
            }).unwrap();
            assert_eq!(repo.observation(&root).unwrap().value(), 1);
            assert_eq!(repo.binding_epoch(&root).unwrap().value(), 0);
            assert_eq!(
                repo.observations().unwrap()[&RootName::require("blob").unwrap()].value(),
                2
            );
            assert_eq!(repo.git_head(&root).unwrap().as_deref(), Some("head"));
            let proof = AbsenceProof::accepted(
                root.clone(),
                AcceptedSource::Operator,
                ObservationId::new(1),
                BindingEpoch::new(0),
                IndexSet::from([binding.clone()]),
            )
            .unwrap();
            assert_eq!(
                repo.apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])
                    .unwrap(),
                IndexSet::from([RootedPageId {
                    root: root.clone(),
                    id: binding.id
                }])
            );
            repo.db
                .read::<_, StoreError>(|c| {
                    let (kind, materialized): (String, bool) = c
                        .query_row(
                            "SELECT typeof(id), materialized FROM retired_binding",
                            [],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .map_err(store_error)?;
                    assert_eq!(kind, "blob");
                    assert!(materialized);
                    Ok(())
                })
                .unwrap();
            assert_eq!(repo.revoke(&root).unwrap().value(), 2);
        });
    }

    #[test]
    fn empty_apply_skips_callbacks_and_stale_or_unavailable_evidence_preserves_recovery() {
        with_repository(|repo, _| {
            assert!(
                repo.apply_proofs(
                    &[],
                    &HashSet::new(),
                    &|| panic!("empty apply must not call availability"),
                    &[]
                )
                .unwrap()
                .is_empty()
            );
            let root = fresh_root(repo, "preserved");
            seed_binding(repo, &root, &binding_ref(1));
            let proof = single(&root, 1, 1);
            let advance = advance(&root, "never");
            assert!(
                repo.apply_proofs(
                    std::slice::from_ref(&proof),
                    &HashSet::new(),
                    &|| HashSet::from([root.clone()]),
                    std::slice::from_ref(&advance)
                )
                .unwrap()
                .is_empty()
            );
            assert!(repo.git_head(&root).unwrap().is_none());
            // Moving only the binding stamp must invalidate both a proof and a checkpoint advance.
            repo.db
                .write::<_, StoreError>(|c| {
                    c.execute("UPDATE root_observation SET binding_epoch = 1", [])
                        .map(|_| ())
                        .map_err(store_error)
                })
                .unwrap();
            assert!(
                repo.apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[advance])
                    .unwrap()
                    .is_empty()
            );
            assert!(repo.git_head(&root).unwrap().is_none());
            assert_eq!(count(repo, "id_map"), 1);
            assert_eq!(count(repo, "dirty_page"), 1);
            assert_eq!(count(repo, "page_checkpoint"), 1);
            assert_eq!(count(repo, "retired_binding"), 0);
        });
    }
}
