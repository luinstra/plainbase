//! Port of `server/src/test/kotlin/com/plainbase/domain/service/AdoptionPassTest.kt`, and of
//! `server/src/test/kotlin/com/plainbase/domain/service/RequireDistinctIdsTest.kt`'s cases over real adapters and
//! `server/src/test/kotlin/com/plainbase/domain/service/RootDeleteAuthorityTest.kt`.
//!
//! AdoptionPass acceptance at component level: the zero-write proof, dry-run exactness, materialization and
//! idempotence with the single-insertion byte diff, the pre-write intent log and its mid-batch-abort reconstruction,
//! the copied-file duplicate policy end to end, and binary-at-rest over the adoption-seeded id_map.
//!
//! Every adoption scenario runs against a fresh copy of the committed demo-docs tree in a temp dir (the committed
//! fixtures are never written to) over an in-memory SQLite id_map; the one-id-one-page cases use two virgin pages
//! instead. Accept and refuse expectations come from the patcher itself: its own goldens own its behavior, and these
//! tests pin how AdoptionPass routes each patcher outcome, so the fixture frontmatter can evolve freely. The delete
//! authority cases run index builders over the absence world.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentPathPolicy, ContentStat, ContentStore, CreateResult, Nfc,
    ScanResult, StoreRead, TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::kt::{self, SystemClock};
use plainbase_domain::model::{DuplicateId, IdentityIssue, PatchRefused};
use plainbase_domain::page::{Detection, FrontmatterBlock, PageId, PageIndex, PageIndexView};
use plainbase_domain::principal::EditGrant;
use plainbase_domain::render::MarkdownRenderer;
use plainbase_domain::repository::{
    BindOutcome, ClaimantState, IdBinding, IdMapRepository, NoRetirements, NoTopology, StoreError,
    Supersession,
};
use plainbase_domain::root::{
    BindingLatch, ObservationEpoch, RetiredBinding, RootAvailability, RootConvergence, RootLimbo,
    RootName, RootRegistry, RootedPageId, RootedPath, UnavailableCause,
};
use plainbase_domain::search::{SearchProvider, SearchQuery};
use plainbase_domain::service::{
    AdoptionPass, AdoptionPassError, AdoptionPassPorts, AdoptionPassSource, CitationFactory,
    Disposition, FrontmatterPatcher, IdProvider, IndexBuilder, IndexBuilderPorts,
    IndexBuilderSource, IntentResult, Mode, PageIdentityService, PageReport, PatchResult,
    RootLossClassifier, RootStoreError, SearchIndexer, ServiceError, Source, UrlAliasRegistry,
    UuidV7IdProvider,
};
use plainbase_fs::{IgnoreRules, LocalContentStore};
use plainbase_git::NoOpHistoryProvider;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
use plainbase_store::sqldelight::{
    AppDb, DatabaseFactory, SqlDelightIdMapRepository, SqlDelightPageCheckpointRepository,
    SqlDelightUrlAliasRepository,
};
use plainbase_testkit::{
    AbsenceBuilderOptions, AbsenceWorld, allow_all_policies, local_root, write_page,
};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

const CONTESTED: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
/// A second contested id, the one a loser's own `id_map` row names while another claimant wins it.
const MAPPED: &str = "0197b555-1111-7222-8333-444455556666";
/// The crafted would-refuse page (a quoted key) added to the temp tree.
const REFUSAL_PAGE: &str = "notes/refuse-me.md";

#[test]
fn zero_write_proof_default_adoption_assigns_ids_to_all_pages_and_the_directory_checksum_is_identical()
-> TestResult {
    with_harness(|h| {
        let before = checksum(h.root())?;
        let report = h
            .pass(PassOptions::default())?
            .run(Mode::Record, &mut no_intent)?;
        assert_eq!(checksum(h.root())?, before);

        let pages = sorted(
            md_pages(h.root())?
                .iter()
                .map(|page| Nfc::normalize(page))
                .collect(),
        );
        assert_eq!(report.pages.len(), pages.len());
        let bindings = h.id_map.bindings()?;
        assert_eq!(bindings.len(), pages.len());
        assert_eq!(
            sorted(
                bindings
                    .iter()
                    .map(|binding| binding.path.path.value())
                    .collect()
            ),
            pages
        );
        // Read-only first index: nothing is materialized, every id is map-only.
        assert!(bindings.iter().all(|binding| !binding.materialized));
        // Binary at rest over the adoption-seeded table, read with SQL below the adapter.
        assert_eq!(
            h.count("SELECT count(*) FROM id_map WHERE length(id) != 16")?,
            0
        );
        Ok(())
    })
}

#[test]
fn dry_run_lists_exactly_the_unmaterialized_pages_and_the_would_refuse_pages_and_writes_nothing()
-> TestResult {
    with_harness(|h| {
        add_refusal_page(h.root())?;
        let before = checksum(h.root())?;
        let expected = patcher_outcomes(h.root())?;

        let report = h
            .pass(PassOptions::default())?
            .run(Mode::Preview, &mut no_intent)?
            .report(&RootName::PRIMARY);

        // Writes NOTHING: neither tree bytes nor db rows.
        assert_eq!(checksum(h.root())?, before);
        assert!(h.id_map.bindings()?.is_empty());
        assert!(h.id_map.issues()?.is_empty());

        // EXACTLY the pages a MATERIALIZE run would patch or refuse.
        assert_eq!(
            paths(&report.pages(Disposition::WouldMaterialize)),
            expected.accepted
        );
        assert_eq!(paths(&report.pages(Disposition::Refused)), expected.refused);

        // The would-refuse listing carries the rule-naming reason, the input for measuring refusals.
        let refusal_page = TreePath::require(REFUSAL_PAGE)?;
        let refused = single(
            report
                .pages(Disposition::Refused)
                .into_iter()
                .filter(|page| page.path == refusal_page),
        );
        let reason = single(refused.issues.iter().cloned().filter_map(patch_refused));
        assert!(reason.message.contains("plain unquoted scalars"));
        Ok(())
    })
}

#[test]
fn materialize_100_of_accepted_pages_patched_single_insertion_byte_diff_second_run_zero_writes()
-> TestResult {
    with_harness(|h| {
        add_refusal_page(h.root())?;
        let originals = md_pages(h.root())?
            .into_iter()
            .map(|page| Ok((Nfc::normalize(&page), fs::read(h.root().join(&page))?)))
            .collect::<io::Result<HashMap<String, Vec<u8>>>>()?;
        let expected = patcher_outcomes(h.root())?;

        // Run 1, with the intent log and the writes recorded into ONE event stream so the intent-before-write
        // pairing is asserted positionally.
        let events: Arc<Mutex<Vec<(&str, TreePath)>>> = Arc::default();
        let recorded = Arc::clone(&events);
        // Adopt materializes through the CAS precisely so it can never create a page (or a root) it did not scan, so
        // the recording hooks the CAS: a probe on the method adopt does not call would see nothing.
        let recording = HookedStore::over(LocalContentStore::new(h.root().to_owned())?)
            .on_cas(move |path| {
                recorded.lock().unwrap().push(("write", path.clone()));
                Ok(())
            })
            .shared();
        let report = h
            .pass(PassOptions {
                store: Some(recording),
                ..PassOptions::default()
            })?
            .run(Mode::Materialize, &mut |page, _| {
                events.lock().unwrap().push(("intent", page.path.clone()));
                Ok(())
            })?
            .report(&RootName::PRIMARY);

        // Every write is immediately preceded by its own intent entry.
        let events = events.lock().unwrap().clone();
        assert_eq!(events.len(), 2 * expected.accepted.len());
        for pair in events.as_chunks::<2>().0 {
            let ((intent, intent_path), (write, write_path)) = (&pair[0], &pair[1]);
            assert_eq!(*intent, "intent");
            assert_eq!(*write, "write");
            assert_eq!(write_path, intent_path);
        }

        // 100% of accepted pages materialized; each differs from its original by exactly the patcher's single-point
        // insertion carrying the assigned id.
        let materialized = report.pages(Disposition::Materialized);
        assert_eq!(paths(&materialized), expected.accepted);
        for page in &materialized {
            let path = page.path.value();
            let patched = fs::read(resolve_by_nfc(h.root(), &path)?)?;
            assert_single_id_insertion(&originals[&path], &patched, page.id);
            assert_eq!(
                h.id_map
                    .find(&primary(page.path.clone()))?
                    .map(|binding| binding.materialized),
                Some(true)
            );
        }

        // Refused pages are untouched, keep their map identity unmaterialized, and the crafted page's issue is
        // persisted with the rule-naming message.
        assert_eq!(paths(&report.pages(Disposition::Refused)), expected.refused);
        for path in &expected.refused {
            assert_eq!(fs::read(resolve_by_nfc(h.root(), path)?)?, originals[path]);
            assert_eq!(
                h.id_map
                    .find(&primary(TreePath::require(path)?))?
                    .map(|binding| binding.materialized),
                Some(false)
            );
        }
        let refusal_page = TreePath::require(REFUSAL_PAGE)?;
        let refusal = single(
            h.id_map
                .issues()?
                .into_iter()
                .filter_map(patch_refused)
                .filter(|issue| issue.path == refusal_page),
        );
        assert!(refusal.message.contains("plain unquoted scalars"));

        // Idempotence: a second MATERIALIZE run performs ZERO ContentStore writes and leaves the tree
        // byte-identical; every previously patched page now reads back as FRONTMATTER.
        let after_first = checksum(h.root())?;
        let writes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&writes);
        let counting = HookedStore::over(LocalContentStore::new(h.root().to_owned())?)
            .on_cas(move |_| {
                counted.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .shared();
        let second = h
            .pass(PassOptions {
                store: Some(counting),
                ..PassOptions::default()
            })?
            .run(Mode::Materialize, &mut no_intent)?
            .report(&RootName::PRIMARY);
        assert_eq!(writes.load(Ordering::SeqCst), 0);
        assert_eq!(checksum(h.root())?, after_first);
        assert!(second.pages(Disposition::Materialized).is_empty());
        let already = second.pages(Disposition::AlreadyMaterialized);
        assert_eq!(already.len(), materialized.len());
        assert!(
            already
                .iter()
                .all(|page| page.source == Source::Frontmatter)
        );
        Ok(())
    })
}

#[test]
fn duplicate_id_fixture_the_previously_bound_path_keeps_the_id_the_copy_is_reassigned_and_the_issue_persisted()
-> TestResult {
    with_harness(|h| {
        h.pass(PassOptions::default())?
            .run(Mode::Materialize, &mut no_intent)?;
        let kept_path = TreePath::require("notes/no-frontmatter.md")?;
        let kept_id = h
            .id_map
            .find(&primary(kept_path.clone()))?
            .expect("the first run binds every page")
            .id;

        // Copy the materialized page inside the temp tree: the copied-file scenario.
        let copy_path = TreePath::require("notes/no-frontmatter-copy.md")?;
        fs::copy(
            h.root().join(kept_path.value()),
            h.root().join(copy_path.value()),
        )?;

        let report = h
            .pass(PassOptions::default())?
            .run(Mode::Materialize, &mut no_intent)?;
        let copy = page_at(&report.pages, &copy_path);
        assert_eq!(copy.source, Source::Minted);
        assert_ne!(copy.id, kept_id);
        // The copy's file still carries the OTHER page's id line, so the patcher answers AlreadyPresent: never
        // overwritten, never marked materialized (the fresh id is not materialized).
        assert_eq!(copy.disposition, Disposition::Mapped);
        assert_eq!(
            h.id_map
                .find(&primary(copy_path.clone()))?
                .map(|binding| binding.materialized),
            Some(false)
        );
        assert_eq!(
            live_path_of(&*h.id_map, kept_id)?,
            Some(primary(kept_path.clone()))
        );

        let issue = single(h.id_map.issues()?.into_iter().filter_map(duplicate_id));
        assert_eq!(
            issue,
            DuplicateId {
                id: kept_id,
                root: RootName::PRIMARY,
                kept_path,
                reassigned_path: copy_path.clone(),
            }
        );

        // Rescan stability: the copy keeps its minted id on the next run (now from id_map), so its /p/{root}/{id}
        // permalink is stable while the conflict persists.
        let third = h
            .pass(PassOptions::default())?
            .run(Mode::Materialize, &mut no_intent)?;
        let copy_again = page_at(&third.pages, &copy_path);
        assert_eq!(copy_again.id, copy.id);
        assert_eq!(copy_again.source, Source::IdMap);
        // The deduped issue list still holds exactly one duplicate row.
        assert_eq!(
            h.id_map
                .issues()?
                .into_iter()
                .filter_map(duplicate_id)
                .count(),
            1
        );
        Ok(())
    })
}

// Adopt once had no path-reuse gate and no move coverage, so it answered this the opposite way to the index pass: it
// handed X to the id-less newcomer at the vacated path and minted fresh for the moved page whose FILE still carries X,
// and the next server boot flipped it back. Both passes now ask the shared binding-ownership rule.
#[test]
fn a_materialized_page_moved_out_keeps_its_id_the_id_less_newcomer_at_the_vacated_path_does_not_inherit_it()
-> TestResult {
    with_harness(|h| {
        let moved = PageId::require("0197c002-1111-7222-8333-444455556601")?;
        // The VACATED path sorts BEFORE the page's new home on purpose: under plain path order the id-less newcomer
        // resolves first and claims X off the stale binding at its own path, and the carrier is then reassigned, a
        // self-perpetuating inversion. Only the frontmatter-first ordering prevents it, so this fixture falsifies the
        // sort as well as the gate. Do not "tidy" the names.
        let from = TreePath::require("archive/start.md")?;
        let to = TreePath::require("docs/start.md")?;
        // Materialized: the id IS in the file, which is the promise the path-reuse gate checks against.
        write_page(
            h.root(),
            &to.value(),
            &format!("---\nid: {moved}\ntitle: Start\n---\nbody\n"),
        )?;
        assert_eq!(
            h.id_map
                .bind(&primary(from.clone()), moved, true, &Supersession::none())?,
            BindOutcome::Bound
        );
        // A different, id-less page now occupies the path the moved page vacated.
        write_page(
            h.root(),
            &from.value(),
            "---\ntitle: New Start\n---\nbody\n",
        )?;

        let plan = h
            .pass(PassOptions::default())?
            .run(Mode::Record, &mut no_intent)?;

        assert_eq!(page_at(&plan.pages, &to).id, moved);
        assert_eq!(page_at(&plan.pages, &to).source, Source::Frontmatter);
        assert_ne!(page_at(&plan.pages, &from).id, moved);
        assert_eq!(
            h.id_map
                .binding_in_root(&RootName::PRIMARY, moved)?
                .map(|binding| binding.path),
            Some(primary(to))
        );
        Ok(())
    })
}

// The adopt half of the swap row. Adopt reaches the same gate now, so it must reach the same answer, and must NOT
// fail. It did, briefly: when the gate treated "the file carries a DIFFERENT id" as freeing that id, the resolver
// awarded X to the claimant and adopt's own bind then refused it, because re-identifying a.md tombstones X at a.md and
// a tombstone is reclaimable only by the page returning to its own path.
#[test]
fn two_files_swapping_ids_adopt_reassigns_the_claimant_and_does_not_resolve_an_id_its_own_bind_will_refuse()
-> TestResult {
    with_harness(|h| {
        let x = PageId::require("0197c003-1111-7222-8333-4444555566a1")?;
        let y = PageId::require("0197c003-1111-7222-8333-4444555566a2")?;
        let a = TreePath::require("swap-a.md")?;
        let b = TreePath::require("swap-b.md")?;
        assert_eq!(
            h.id_map
                .bind(&primary(a.clone()), x, true, &Supersession::none())?,
            BindOutcome::Bound
        );
        write_page(
            h.root(),
            &a.value(),
            &format!("---\nid: {y}\ntitle: A\n---\nbody\n"),
        )?;
        write_page(
            h.root(),
            &b.value(),
            &format!("---\nid: {x}\ntitle: B\n---\nbody\n"),
        )?;

        let plan = h
            .pass(PassOptions::default())?
            .run(Mode::Record, &mut no_intent)?; // must not fail

        assert_eq!(page_at(&plan.pages, &a).id, y);
        assert_ne!(page_at(&plan.pages, &b).id, x); // the claimant reassigns rather than taking X
        assert_eq!(
            h.id_map
                .retired_at(&RootName::PRIMARY, x)?
                .map(|retired| retired.path),
            Some(primary(a))
        );
        Ok(())
    })
}

#[test]
fn intent_log_a_simulated_mid_batch_abort_leaves_a_log_from_which_completed_pending_is_reconstructable()
-> TestResult {
    with_harness(|h| {
        let attempts = AtomicUsize::new(0);
        let aborting = HookedStore::over(LocalContentStore::new(h.root().to_owned())?)
            .on_cas(move |_| {
                if attempts.fetch_add(1, Ordering::SeqCst) + 1 == 4 {
                    return Err(RootStoreError::Io(io::Error::other(
                        "simulated mid-batch abort",
                    )));
                }
                Ok(())
            })
            .shared();
        let mut intents: Vec<(RootedPath, PageId)> = Vec::new();

        // A live root that fails a write is a genuine fault, NOT a disappearance: the classifier re-probes, finds the
        // tree right where it left it, and returns the IO failure unchanged rather than laundering a bug into "the
        // disk is gone" (which would leave the operator restoring a path that never moved).
        let outcome = h
            .pass(PassOptions {
                store: Some(aborting),
                ..PassOptions::default()
            })?
            .run(Mode::Materialize, &mut |page, id| {
                intents.push((page.clone(), id));
                Ok(())
            });
        match outcome {
            Err(AdoptionPassError::Io(cause)) => {
                assert_eq!(cause.to_string(), "simulated mid-batch abort");
            }
            other => panic!("expected the CAS IO failure unchanged, got {other:?}"),
        }

        // 3 writes landed; the 4th was intent-logged and then aborted before the write, so the completed/pending
        // split falls out of the log plus the files' current bytes alone.
        assert_eq!(intents.len(), 4);
        let mut completed = Vec::new();
        let mut pending = Vec::new();
        for intent in &intents {
            let (page, id) = intent;
            let bytes = fs::read(resolve_by_nfc(h.root(), &page.path.value())?)?;
            if kt::decode_to_string(&bytes).contains(&format!("id: {id}")) {
                completed.push(intent);
            } else {
                pending.push(intent);
            }
        }
        assert_eq!(completed.len(), 3);
        let pending = single(pending);
        assert_eq!(Some(pending), intents.last());

        // Idempotence makes re-running the reconciliation: the pending page materializes now.
        h.pass(PassOptions::default())?
            .run(Mode::Materialize, &mut no_intent)?;
        assert_eq!(
            h.id_map
                .find(&pending.0)?
                .map(|binding| binding.materialized),
            Some(true)
        );
        Ok(())
    })
}

#[test]
fn a_page_already_carrying_a_valid_frontmatter_id_is_honored_and_bound_as_materialized()
-> TestResult {
    with_harness(|h| {
        let v4 = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
        let path = TreePath::require("notes/already-identified.md")?;
        write_page(
            h.root(),
            &path.value(),
            &format!("---\nid: {v4}\ntitle: x\n---\nbody\n"),
        )?;

        let report = h
            .pass(PassOptions::default())?
            .run(Mode::Record, &mut no_intent)?;
        let page = page_at(&report.pages, &path);
        assert_eq!(page.id, PageId::require(v4)?);
        assert_eq!(page.source, Source::Frontmatter);
        assert_eq!(page.disposition, Disposition::AlreadyMaterialized);
        assert_eq!(
            h.id_map
                .find(&primary(page.path.clone()))?
                .map(|binding| binding.materialized),
            Some(true)
        );
        Ok(())
    })
}

// ---- ONE global plan over EVERY root, resolved for per-root identity ----
//
// A cross-root duplicate id is NO LONGER a contest. The pass still scans every root before it binds any of it (that
// ordering is what makes the WITHIN-root duplicate deterministic), but the same id in two DIFFERENT roots is legal now,
// so rank decides SOURCE precedence only and never takes an id from another root. No test assumes main sits at rank 0:
// each case is driven from both seatings, to prove order never decides identity.

#[test]
fn cross_root_duplicate_the_higher_ranked_root_keeps_its_own_id_and_the_lower_ranked_owner_keeps_theirs_no_contest()
-> TestResult {
    with_two_roots(|h, extra| {
        let contested = PageId::require(CONTESTED)?;
        let extra_page = rooted(&extra_root()?, "shared.md")?;
        // The lower-ranked root owns the id today, and its page is right there on disk.
        write_page(
            extra,
            "shared.md",
            &format!("---\nid: {contested}\n---\nbody\n"),
        )?;
        assert_eq!(
            h.id_map
                .bind(&extra_page, contested, true, &Supersession::none())?,
            BindOutcome::Bound
        );
        write_page(
            h.root(),
            "notes/claimant.md",
            &format!("---\nid: {contested}\ntitle: x\n---\nbody\n"),
        )?;
        let registry = registry(&[("docs", h.root()), ("extra", extra)])?; // main outranks

        let plan = h
            .pass(two_roots(registry, extra)?)?
            .run(Mode::Record, &mut no_intent)?;

        // main keeps the id it carries in its frontmatter; extra keeps its own binding. Nothing minted and nothing
        // rewritten: the same id under two roots is legal per-root.
        let winner = page_at(&plan.pages, &TreePath::require("notes/claimant.md")?);
        assert_eq!(winner.id, contested);
        assert_eq!(winner.source, Source::Frontmatter);
        assert_eq!(
            h.id_map
                .binding_in_root(&RootName::PRIMARY, contested)?
                .map(|binding| binding.path),
            Some(primary(winner.path.clone()))
        );

        let extra_report = plan.report(&extra_root()?);
        let other = single(&extra_report.pages);
        assert_eq!(other.id, contested); // extra keeps it, never reassigned
        assert_eq!(
            h.id_map
                .binding_in_root(&extra_root()?, contested)?
                .map(|binding| binding.path),
            Some(extra_page)
        );
        assert!(h.id_map.issues()?.is_empty()); // "no contest" in the name, pinned over EVERY kind
        Ok(())
    })
}

#[test]
fn cross_root_duplicate_with_an_extra_seated_ahead_of_main_both_roots_still_keep_their_own_id_order_never_decides()
-> TestResult {
    with_two_roots(|h, extra| {
        let contested = PageId::require(CONTESTED)?;
        write_page(
            extra,
            "shared.md",
            &format!("---\nid: {contested}\n---\nbody\n"),
        )?;
        write_page(
            h.root(),
            "notes/claimant.md",
            &format!("---\nid: {contested}\ntitle: x\n---\nbody\n"),
        )?;
        let registry = registry(&[("extra", extra), ("docs", h.root())])?; // extra outranks

        let plan = h
            .pass(two_roots(registry, extra)?)?
            .run(Mode::Record, &mut no_intent)?;

        let extra_report = plan.report(&extra_root()?);
        assert_eq!(single(&extra_report.pages).id, contested);
        assert_eq!(
            h.id_map
                .binding_in_root(&extra_root()?, contested)?
                .map(|binding| binding.path),
            Some(rooted(&extra_root()?, "shared.md")?)
        );
        let claimant = page_at(&plan.pages, &TreePath::require("notes/claimant.md")?);
        assert_eq!(claimant.id, contested);
        assert_eq!(
            h.id_map
                .binding_in_root(&RootName::PRIMARY, contested)?
                .map(|binding| binding.path),
            Some(primary(claimant.path.clone()))
        );
        Ok(())
    })
}

#[test]
fn a_pages_id_map_only_claim_in_another_root_is_honored_a_cross_root_duplicate_is_not_a_contest()
-> TestResult {
    with_two_roots(|h, extra| {
        let contested = PageId::require(CONTESTED)?;
        let extra_page = rooted(&extra_root()?, "shared.md")?;
        // extra's page carries NO frontmatter id: its only claim on the id is the id_map row. main's file carries the
        // id in frontmatter. Per-root identity: main's claim is in another root and cannot reach across, so extra
        // keeps the id via its own binding, and both roots hold it, legally.
        write_page(extra, "shared.md", "---\ntitle: Shared\n---\nbody\n")?;
        assert_eq!(
            h.id_map
                .bind(&extra_page, contested, false, &Supersession::none())?,
            BindOutcome::Bound
        );
        write_page(
            h.root(),
            "notes/claimant.md",
            &format!("---\nid: {contested}\ntitle: x\n---\nbody\n"),
        )?;
        let registry = registry(&[("docs", h.root()), ("extra", extra)])?;

        let plan = h
            .pass(two_roots(registry, extra)?)?
            .run(Mode::Record, &mut no_intent)?;

        let winner = page_at(&plan.pages, &TreePath::require("notes/claimant.md")?);
        assert_eq!(winner.id, contested);
        let extra_report = plan.report(&extra_root()?);
        let other = single(&extra_report.pages);
        assert_eq!(other.id, contested); // extra keeps its id_map-only claim
        assert_eq!(other.source, Source::IdMap);
        // BOTH roots hold the id under their own binding: the per-root key keeps them distinct.
        assert_eq!(
            h.id_map
                .binding_in_root(&RootName::PRIMARY, contested)?
                .map(|binding| binding.path),
            Some(primary(winner.path.clone()))
        );
        assert_eq!(
            h.id_map
                .binding_in_root(&extra_root()?, contested)?
                .map(|binding| binding.path),
            Some(extra_page)
        );
        assert_rooted_ids_distinct(&*h.id_map)?;
        assert!(h.id_map.issues()?.is_empty()); // "no contest" in the name, pinned over EVERY kind
        Ok(())
    })
}

// ---- a loser's id_map binding names an id ANOTHER ROOT holds, and that is legal now ----
//
// When rank still decided identity across roots, a loser reaching for its own `id_map` row could collide with an id a
// HIGHER-ranked root won this pass: one id on two live pages, an index crash, a swept permalink. Now `bind` is
// root-scoped and the snapshot's rooted-id key is per-root, so a mapped id another ROOT holds is no collision at all:
// the loser reuses its own binding in its own root, and both roots keep the id.

#[test]
fn within_root_loser_reuses_its_own_id_map_binding_even_when_the_named_id_lives_in_another_root_no_crash()
-> TestResult {
    with_two_roots(|h, extra| {
        let contested = PageId::require(CONTESTED)?;
        let mapped = PageId::require(MAPPED)?;
        // dup-a and dup-b are the copied-file pair in main, so dup-b is the within-root loser; its own binding names
        // MAPPED, which extra (seated ahead) also holds. Per-root, both keep MAPPED.
        write_page(
            extra,
            "shared.md",
            &format!("---\nid: {mapped}\n---\nbody\n"),
        )?;
        write_page(
            h.root(),
            "notes/dup-a.md",
            &format!("---\nid: {contested}\ntitle: x\n---\nbody\n"),
        )?;
        write_page(
            h.root(),
            "notes/dup-b.md",
            &format!("---\nid: {contested}\ntitle: x\n---\nbody\n"),
        )?;
        let loser = primary(TreePath::require("notes/dup-b.md")?);
        assert_eq!(
            h.id_map
                .bind(&loser, mapped, false, &Supersession::none())?,
            BindOutcome::Bound
        );
        let registry = registry(&[("extra", extra), ("docs", h.root())])?;

        let plan = h
            .pass(two_roots(registry, extra)?)?
            .run(Mode::Record, &mut no_intent)?;

        // dup-b lost the WITHIN-root contest for CONTESTED (unchanged policy) and reassigns, but its reassignment
        // reuses its own MAPPED binding, legal in main because extra's MAPPED is a different root.
        let reassigned = page_at(&plan.pages, &loser.path);
        assert_eq!(reassigned.id, mapped);
        assert_eq!(reassigned.source, Source::IdMap);
        assert_eq!(
            single(reassigned.issues.iter().cloned().filter_map(duplicate_id)).kept_path,
            TreePath::require("notes/dup-a.md")?
        );
        // MAPPED lives in BOTH roots, each at its own path: the per-root reuse the old contest forbade.
        assert_eq!(
            h.id_map
                .binding_in_root(&RootName::PRIMARY, mapped)?
                .map(|binding| binding.path),
            Some(loser)
        );
        assert_eq!(
            h.id_map
                .binding_in_root(&extra_root()?, mapped)?
                .map(|binding| binding.path),
            Some(rooted(&extra_root()?, "shared.md")?)
        );
        assert_rooted_ids_distinct(&*h.id_map)?;
        Ok(())
    })
}

#[test]
fn a_page_keeps_its_frontmatter_id_even_when_its_stale_id_map_row_names_an_id_another_root_just_claimed()
-> TestResult {
    with_two_roots(|h, extra| {
        let contested = PageId::require(CONTESTED)?;
        let mapped = PageId::require(MAPPED)?;
        // main's claimant carries CONTESTED in frontmatter and a stale id_map row naming MAPPED; extra holds both ids
        // at their own pages. Frontmatter wins outright, and per-root identity keeps extra's claims out of main.
        write_page(
            extra,
            "shared.md",
            &format!("---\nid: {mapped}\n---\nbody\n"),
        )?;
        write_page(
            extra,
            "winner.md",
            &format!("---\nid: {contested}\n---\nbody\n"),
        )?;
        write_page(
            h.root(),
            "notes/claimant.md",
            &format!("---\nid: {contested}\ntitle: x\n---\nbody\n"),
        )?;
        let claimant_path = primary(TreePath::require("notes/claimant.md")?);
        assert_eq!(
            h.id_map
                .bind(&claimant_path, mapped, false, &Supersession::none())?,
            BindOutcome::Bound
        );
        let registry = registry(&[("extra", extra), ("docs", h.root())])?; // extra outranks

        let plan = h
            .pass(two_roots(registry, extra)?)?
            .run(Mode::Record, &mut no_intent)?;

        let claimant = page_at(&plan.pages, &claimant_path.path);
        assert_eq!(claimant.id, contested); // frontmatter wins; the stale MAPPED row is displaced
        assert_eq!(claimant.source, Source::Frontmatter);
        assert_eq!(
            h.id_map
                .binding_in_root(&RootName::PRIMARY, contested)?
                .map(|binding| binding.path),
            Some(claimant_path)
        );
        assert_eq!(
            h.id_map
                .binding_in_root(&extra_root()?, contested)?
                .map(|binding| binding.path),
            Some(rooted(&extra_root()?, "winner.md")?)
        );
        assert_eq!(
            h.id_map
                .binding_in_root(&extra_root()?, mapped)?
                .map(|binding| binding.path),
            Some(rooted(&extra_root()?, "shared.md")?)
        );
        assert_rooted_ids_distinct(&*h.id_map)?;
        Ok(())
    })
}

#[test]
fn a_visible_duplicate_cannot_displace_a_hidden_materialized_incumbent_and_reinclude_restores_it()
-> TestResult {
    with_harness(|h| {
        let fixed_id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b72")?;
        let original = primary(TreePath::require("hidden/original.md")?);
        write_page(
            h.root(),
            "hidden/original.md",
            &format!("---\nid: {fixed_id}\n---\noriginal\n"),
        )?;
        // One membership policy shared by the store and the pass, changed between runs.
        let admitted = Arc::new(Mutex::new(HashSet::from(["hidden"])));
        let membership = first_segment_policy(Arc::clone(&admitted));
        let store: Arc<dyn ContentStore> = Arc::new(LocalContentStore::with_options(
            h.root().to_owned(),
            IgnoreRules::default(),
            &[],
            Arc::clone(&membership),
        )?);
        let pass = || {
            h.pass(PassOptions {
                store: Some(Arc::clone(&store)),
                policies: Some(IndexMap::from([(
                    RootName::PRIMARY,
                    Arc::clone(&membership),
                )])),
                ..PassOptions::default()
            })
        };

        pass()?.run(Mode::Record, &mut no_intent)?;
        assert_eq!(
            h.id_map
                .binding_in_root(&RootName::PRIMARY, fixed_id)?
                .map(|binding| binding.path),
            Some(original.clone())
        );
        write_page(
            h.root(),
            "visible/copy.md",
            &format!("---\nid: {fixed_id}\n---\ncopy\n"),
        )?;

        *admitted.lock().unwrap() = HashSet::from(["visible"]);
        let visible_only = pass()?.run(Mode::Record, &mut no_intent)?;
        let claimant = single(&visible_only.pages);
        assert_eq!(claimant.path, TreePath::require("visible/copy.md")?);
        assert_ne!(claimant.id, fixed_id);
        assert_eq!(
            h.id_map
                .binding_in_root(&RootName::PRIMARY, fixed_id)?
                .map(|binding| binding.path),
            Some(original.clone())
        );

        admitted.lock().unwrap().insert("hidden");
        let re_included = pass()?.run(Mode::Record, &mut no_intent)?;
        assert_eq!(page_at(&re_included.pages, &original.path).id, fixed_id);
        assert_eq!(page_at(&re_included.pages, &claimant.path).id, claimant.id);
        Ok(())
    })
}

#[test]
fn the_dry_run_is_the_write_previews_planned_bytes_are_exactly_the_bytes_materialize_puts_on_disk()
-> TestResult {
    with_two_roots(|h, extra| {
        add_refusal_page(h.root())?;
        write_page(
            extra,
            "onboarding.md",
            "---\ntitle: Onboarding\n---\nbody\n",
        )?;
        let pass = || {
            h.pass(two_roots(
                registry(&[("docs", h.root()), ("extra", extra)])?,
                extra,
            )?)
        };
        // RECORD first, so both runs below resolve the SAME ids from the id_map: a freshly minted id differs per run
        // by design, and it is the PATCH, not the mint, that this pins.
        pass()?.run(Mode::Record, &mut no_intent)?;

        let preview = pass()?.plan(Mode::Preview)?;
        let mut previewed: HashMap<RootedPath, Vec<u8>> = HashMap::new();
        for page in &preview.pages {
            if page.disposition != Disposition::WouldMaterialize {
                continue;
            }
            let target = RootedPath {
                root: page.root.clone(),
                path: page.path.clone(),
            };
            let bytes = preview
                .bytes_for(&target)
                .ok_or("a page the preview would materialize has planned bytes")?
                .to_vec();
            previewed.insert(target, bytes);
        }
        // The preview covers the extra root too.
        assert!(previewed.contains_key(&rooted(&extra_root()?, "onboarding.md")?));

        let before = (checksum(h.root())?, checksum(extra)?);
        pass()?.run(Mode::Materialize, &mut no_intent)?;

        // EXACTLY the pages the preview named were touched, no others, in either root...
        let mut touched = changed(&RootName::PRIMARY, &before.0, &checksum(h.root())?)?;
        touched.extend(changed(&extra_root()?, &before.1, &checksum(extra)?)?);
        assert_eq!(touched.len(), previewed.len());
        assert_eq!(
            touched.into_iter().collect::<HashSet<_>>(),
            previewed.keys().cloned().collect::<HashSet<_>>()
        );
        // ...and each one holds, byte for byte, the bytes the preview showed. Same plan, same bytes: a preview that
        // can disagree with its own write is worse than no preview at all.
        for (page, bytes) in &previewed {
            let tree = if page.root == RootName::PRIMARY {
                h.root()
            } else {
                extra
            };
            assert_eq!(&fs::read(resolve_by_nfc(tree, &page.path.value())?)?, bytes);
        }
        Ok(())
    })
}

#[test]
fn a_root_that_vanishes_between_the_plan_and_the_write_aborts_the_run_no_file_mutated_no_partial_binding()
-> TestResult {
    with_two_roots(|h, extra| {
        write_page(
            extra,
            "onboarding.md",
            "---\ntitle: Onboarding\n---\nbody\n",
        )?;
        let registry = registry(&[("docs", h.root()), ("extra", extra)])?;
        let pass = h.pass(two_roots(registry, extra)?)?;
        let before = checksum(h.root())?;

        let plan = pass.plan(Mode::Materialize)?; // read-only: every root was there for this
        fs::remove_dir_all(extra)?; // ...and now one is not: the unmounted-disk shape, mid-run

        let outcome = pass.apply(&plan, &mut no_intent);
        assert!(
            matches!(outcome, Err(AdoptionPassError::RootUnavailable(_))),
            "expected the lost root, got {outcome:?}"
        );

        // apply() re-probes EVERY root before its FIRST write, so the abort costs nothing: main, which a sequential
        // per-root loop would already have half-adopted by now, is byte-identical, and not one binding was recorded.
        // Adopt deletes nothing and is idempotent, so restoring the path and re-running is free.
        assert_eq!(checksum(h.root())?, before);
        assert!(h.id_map.bindings()?.is_empty());
        assert!(h.id_map.issues()?.is_empty());
        Ok(())
    })
}

#[test]
fn a_root_that_vanishes_during_the_write_loop_aborts_it_is_never_resurrected_as_a_partial_skeleton_tree()
-> TestResult {
    with_two_roots(|h, extra| {
        write_page(
            extra,
            "onboarding.md",
            "---\ntitle: Onboarding\n---\nbody\n",
        )?;
        let registry = registry(&[("docs", h.root()), ("extra", extra)])?;
        // The window apply()'s pre-loop re-probe CANNOT close: every root was there when it looked, and one of them
        // goes away while the writes are already running. The store takes the disk out from under the extra root at
        // the instant its first page is written. It hooks BOTH write surfaces on purpose, so this is a real
        // differential rather than a description of the current implementation: a pass that went back to the
        // create-or-replace write would lose the root at exactly the same instant, and would then be caught
        // rebuilding it. A failed delete shows up below as the tree still existing.
        let tree = extra.to_owned();
        let vanish = move |_: &TreePath| -> Result<(), RootStoreError> {
            let _ = fs::remove_dir_all(&tree);
            Ok(())
        };
        let vanishing = HookedStore::over(
            LocalContentStore::new(extra.to_owned())?.with_root_name(extra_root()?),
        )
        .on_cas(vanish.clone())
        .on_write(vanish)
        .shared();
        let pass = h.pass(PassOptions {
            registry: Some(registry),
            extras: vec![AdoptionPassSource {
                root: extra_root()?,
                store: vanishing,
            }],
            ..PassOptions::default()
        })?;

        let outcome = pass.run(Mode::Materialize, &mut no_intent);
        assert!(
            matches!(outcome, Err(AdoptionPassError::RootUnavailable(_))),
            "expected the lost root, got {outcome:?}"
        );

        // THE assertion, and it is about the DISK, not the wire. A create-or-replace write makes missing parents, so
        // it would have re-made the deleted directory in order to land the page it was holding, leaving a partial
        // skeleton of the operator's tree (one file where a whole root used to be) at whatever that path now resolves
        // to, quite possibly a different mount entirely, and then reported SUCCESS. The CAS cannot: it replaces a file
        // it already resolved and creates nothing, so the root stays gone and the run stops.
        assert!(!extra.exists());
        Ok(())
    })
}

#[test]
fn a_page_deleted_after_enumeration_is_skipped_without_minting_or_binding_an_identity() -> TestResult
{
    with_harness(|h| {
        let vanished = TreePath::require("notes/no-frontmatter.md")?;
        let gone = vanished.clone();
        let disappearing = HookedStore::over(LocalContentStore::new(h.root().to_owned())?)
            .reading(move |path| (*path == gone).then_some(StoreRead::NoBytes))
            .shared();

        let plan = h
            .pass(PassOptions {
                store: Some(disappearing),
                ..PassOptions::default()
            })?
            .run(Mode::Record, &mut no_intent)?;

        assert!(plan.pages.iter().all(|page| page.path != vanished));
        assert_eq!(h.id_map.find(&primary(vanished))?, None);
        Ok(())
    })
}

#[test]
fn a_bind_refusal_after_identity_resolution_aborts_instead_of_improvising_a_different_owner()
-> TestResult {
    with_harness(|h| {
        let refusing = Arc::new(RefusingIdMap {
            inner: Arc::clone(&h.id_map),
            held_by: rooted(&RootName::require("other")?, "held.md")?,
        });

        let outcome = h
            .pass(PassOptions {
                id_map: Some(refusing),
                ..PassOptions::default()
            })?
            .run(Mode::Record, &mut no_intent);

        let message = match outcome {
            Err(AdoptionPassError::BindRefused(message)) => message,
            other => panic!("expected the bind refusal, got {other:?}"),
        };
        assert!(message.contains("the bind REFUSED it"), "{message}");
        assert!(message.contains("root=other"), "{message}");
        assert!(message.contains("path=held.md"), "{message}");
        assert!(h.id_map.bindings()?.is_empty());
        Ok(())
    })
}

#[test]
fn a_page_edited_under_the_plan_is_not_clobbered_with_the_bytes_the_plan_derived_from_the_stale_read()
-> TestResult {
    with_harness(|h| {
        let page = TreePath::require("notes/no-frontmatter.md")?;
        // ONE pass for both phases, as `run` (and so the adopt command) does: the plan's authority to replace a file
        // is the scan that produced it, and apply() CASes against exactly that read.
        let pass = h.pass(PassOptions::default())?;
        let plan = pass.plan(Mode::Materialize)?; // planned against the bytes as they are NOW...
        let edited = "---\ntitle: Edited underneath\n---\nsomeone else's work\n";
        write_page(h.root(), &page.value(), edited)?; // ...and someone edits the page before the write

        // The planned bytes are a patch of a file that no longer exists in that form. Writing them would silently
        // revert the edit, so the CAS precondition fails and the run stops instead of improvising.
        let stale = match pass.apply(&plan, &mut no_intent) {
            Err(AdoptionPassError::PlanStale(stale)) => stale,
            other => panic!("expected a stale plan, got {other:?}"),
        };
        assert_eq!(stale.page.path, page);

        assert_eq!(fs::read_to_string(h.root().join(page.value()))?, edited);
        Ok(())
    })
}

// ---- per-root identity dissolves the cross-root steal a sourceless or detached root once risked ----
//
// A REGISTERED root with no source, or an UNREGISTERED detached one, once meant a rank winner might delete a durable
// binding it could not see. Now the claimant simply keeps its own id in its own root: the foreign binding is a
// different root, so there is nothing to take and nothing to guess about.

#[test]
fn a_configured_root_this_pass_has_no_source_for_is_untouched_the_claimant_keeps_its_own_id_no_contest()
-> TestResult {
    with_harness(|h| {
        let contested = PageId::require(CONTESTED)?;
        let foreign = rooted(&extra_root()?, "mirror/page.md")?;
        assert_eq!(
            h.id_map
                .bind(&foreign, contested, true, &Supersession::none())?,
            BindOutcome::Bound
        );
        write_page(
            h.root(),
            "notes/claimant.md",
            &format!("---\nid: {contested}\ntitle: x\n---\nbody\n"),
        )?;
        let registry = registry(&[("docs", h.root()), ("extra", h.root())])?;

        // ...and no source for 'extra'.
        let plan = h
            .pass(PassOptions {
                registry: Some(registry),
                ..PassOptions::default()
            })?
            .run(Mode::Record, &mut no_intent)?;

        // main's claimant keeps CONTESTED (its frontmatter id, root-scoped) and the foreign binding is untouched: the
        // same id under two roots is legal.
        let claimant = page_at(&plan.pages, &TreePath::require("notes/claimant.md")?);
        assert_eq!(claimant.id, contested);
        assert_eq!(
            h.id_map
                .binding_in_root(&RootName::PRIMARY, contested)?
                .map(|binding| binding.path),
            Some(primary(claimant.path.clone()))
        );
        assert_eq!(
            h.id_map
                .binding_in_root(&extra_root()?, contested)?
                .map(|binding| binding.path),
            Some(foreign) // the foreign row survives
        );
        assert!(h.id_map.issues()?.is_empty()); // "no contest" in the name, pinned over EVERY kind
        Ok(())
    })
}

#[test]
fn preview_over_a_same_id_page_in_a_sourceless_root_persists_nothing_no_bind_no_row_no_issue()
-> TestResult {
    with_harness(|h| {
        let contested = PageId::require(CONTESTED)?;
        let foreign = rooted(&extra_root()?, "mirror/page.md")?;
        assert_eq!(
            h.id_map
                .bind(&foreign, contested, true, &Supersession::none())?,
            BindOutcome::Bound
        );
        write_page(
            h.root(),
            "notes/claimant.md",
            &format!("---\nid: {contested}\ntitle: x\n---\nbody\n"),
        )?;
        let registry = registry(&[("docs", h.root()), ("extra", h.root())])?;

        let plan = h
            .pass(PassOptions {
                registry: Some(registry),
                ..PassOptions::default()
            })?
            .run(Mode::Preview, &mut no_intent)?;

        // The report shows main keeping its own id...
        let claimant = page_at(&plan.pages, &TreePath::require("notes/claimant.md")?);
        assert_eq!(claimant.id, contested);
        // ...and preview binds nothing: main's claimant is NOT recorded, and the foreign row stands alone.
        assert_eq!(
            h.id_map.binding_in_root(&RootName::PRIMARY, contested)?,
            None
        );
        assert_eq!(
            h.id_map
                .binding_in_root(&extra_root()?, contested)?
                .map(|binding| binding.path),
            Some(foreign)
        );
        // "no issue" in the name, pinned on the PLAN over every kind. Deliberately NOT the id map's issues: only
        // apply() records, and PREVIEW never calls it, so a repository check here could not fail for any identity
        // outcome. A page report's issues are built in plan() regardless of mode, so this one can.
        assert!(claimant.issues.is_empty());
        Ok(())
    })
}

#[test]
fn a_binding_under_an_unregistered_root_coexists_with_the_live_main_claim_no_supersede_no_issue_detached_d2()
-> TestResult {
    with_harness(|h| {
        let contested = PageId::require(CONTESTED)?;
        let gone = RootName::require("gone")?;
        let detached = rooted(&gone, "mirror/page.md")?;
        assert_eq!(
            h.id_map
                .bind(&detached, contested, true, &Supersession::none())?,
            BindOutcome::Bound
        );
        write_page(
            h.root(),
            "notes/claimant.md",
            &format!("---\nid: {contested}\ntitle: x\n---\nbody\n"),
        )?;

        // A main-only registry: 'gone' is detached.
        let plan = h
            .pass(PassOptions::default())?
            .run(Mode::Record, &mut no_intent)?;

        let claimant = page_at(&plan.pages, &TreePath::require("notes/claimant.md")?);
        assert_eq!(claimant.id, contested);
        assert_eq!(
            h.id_map
                .binding_in_root(&RootName::PRIMARY, contested)?
                .map(|binding| binding.path),
            Some(primary(claimant.path.clone()))
        );
        assert_eq!(
            h.id_map
                .binding_in_root(&gone, contested)?
                .map(|binding| binding.path),
            Some(detached) // the detached row survives
        );
        assert!(h.id_map.issues()?.is_empty()); // "no issue" in the name, pinned over EVERY kind rather than one
        Ok(())
    })
}

// ---- One id, one page: the precondition both resolve-then-bind passes check immediately before they make a plan
// durable ----
//
// It is a check at all because every rule upstream is MEANT to guarantee it, and a rule can be wrong: the duplicate
// resolution once reused a mapped id blind for a whole release. A durable duplicate cannot be walked back. The id_map
// bind is key-complete, so the second bind of an id DELETES the first page's row: the winner takes the permalink, the
// loser's binding is gone, and the only other uniqueness check (the page index's rooted-id lookup) fails only AFTER all
// of it has landed, on every boot thereafter, over rows nothing will now rewrite. Failing BEFORE the first bind aborts a
// pass that has changed nothing at all.
//
// The injected fault is a BROKEN id provider, one that violates its own "successive calls return distinct ids"
// contract, because that is the honest shape of the bug this guards: not a caller doing something exotic, but a
// collaborator quietly failing to keep a promise the passes rely on.

#[test]
fn index_builder_a_plan_with_one_id_for_two_pages_throws_before_anything_is_bound_the_id_map_is_untouched()
-> TestResult {
    with_virgin_pages(|h| {
        let builder = h.builder(Arc::new(Colliding))?;

        let Err(failure) = builder.rebuild() else {
            panic!("a plan with one id for two pages must fail the rebuild");
        };

        assert!(matches!(failure, ServiceError::Internal(_)), "{failure:?}");
        assert!(
            failure.to_string().contains("ONE id for SEVERAL pages"),
            "{failure}"
        );
        // A failed pass must change NOTHING: a bound duplicate is the state no later pass can repair.
        assert!(h.id_map.bindings()?.is_empty());
        // ...and the last-good snapshot stands, which is strictly the better failure.
        assert!(builder.current().pages().is_empty());
        Ok(())
    })
}

#[test]
fn adoption_pass_the_same_plan_throws_on_the_arm_that_makes_it_durable_no_bind_no_file_rewritten()
-> TestResult {
    with_virgin_pages(|h| {
        let adopt = h.pass(PassOptions {
            ids: Some(Arc::new(Colliding)),
            ..PassOptions::default()
        })?;
        let alpha = h.root().join("alpha.md");
        let before = fs::read_to_string(&alpha)?;
        // PREVIEW renders the same plan and writes nothing, so the check belongs on `apply`, not on `plan`.
        let plan = adopt.plan(Mode::Materialize)?;

        let failure = match adopt.apply(&plan, &mut no_intent) {
            Err(AdoptionPassError::DuplicateIds(failure)) => failure,
            other => panic!("expected the duplicate-id refusal, got {other:?}"),
        };

        assert!(
            failure.to_string().contains("ONE id for SEVERAL pages"),
            "{failure}"
        );
        assert!(h.id_map.bindings()?.is_empty());
        // Adopt materializes ids INTO the files: a half-applied duplicate would be on disk, not just in a row.
        assert_eq!(fs::read_to_string(&alpha)?, before);
        Ok(())
    })
}

#[test]
fn the_control_the_same_corpus_with_a_honest_id_provider_binds_both_pages_distinctly() -> TestResult
{
    with_virgin_pages(|h| {
        let snapshot = h.builder(Arc::new(UuidV7IdProvider))?.rebuild()?;

        let ids: HashSet<PageId> = snapshot.pages().iter().map(|page| page.id).collect();
        assert_eq!(ids.len(), 2);
        assert_eq!(h.id_map.bindings()?.len(), 2);
        Ok(())
    })
}

// ---- Delete authority, pinned at the places an outage or an incomplete scan might hand it out by accident ----
//
// Checkpoints and id_map supersessions consume pass-local applied proofs; search reconciliation reads current durable
// retired-unbound authority and carries engine rows that are not retired. A root being absent from a scan,
// unavailable, or omitted from a snapshot therefore cannot itself authorize deletion. These tests pin that boundary:
//
//  - a scan that VANISHES MID-WALK and returns SHORT rather than failing (a directory iteration simply runs out of
//    entries): the pass must classify the SCAN IT WAS HANDED, not the probe it ran before starting;
//  - a LIVE root whose scan fails (one `chmod 000` subdirectory): that root's pass fails, never the whole rebuild,
//    which at boot would take the server down over one unreadable folder in one extra root;
//  - the search REINDEX, which carries unretired rows and removes only current durable retired-unbound identities, so
//    an unavailable root cannot be purged merely because the current snapshot has no section for it;
//  - and the CORPUS-LOSS TRIPWIRE, a serving and outage check anchored in state that survives a restart: a root that
//    scans to ZERO pages while its durable rows say otherwise, on a corpus this process has never seen, is a broken
//    view rather than a delete. The related cases distinguish an unproven watched drain, a cross-root move, and a
//    fresh empty root that must be allowed to be empty from a genuinely authorized retirement.

#[test]
fn a_scan_that_vanishes_mid_walk_and_returns_short_gets_no_delete_authority_the_section_carries_the_checkpoints_stay()
-> TestResult {
    with_authority_world(|world, main, extra| {
        write_page(main, "guides/deploy.md", "# Deploy\n\nmain body\n")?;
        write_page(extra, "notes/rollback.md", "# Rollback\n\nextra body\n")?;
        let rollback_path = rooted(&extra_root()?, "notes/rollback.md")?;
        // Once armed, the store hands back an EMPTY scan and only THEN reads as gone: a tree pulled out from under a
        // walk that had already opened it. Nothing fails; the walk just finds nothing left to iterate. Until then its
        // probe answers live without asking the tree, as the walk's own store would.
        let armed = Arc::new(AtomicBool::new(false));
        let gone = Arc::new(AtomicBool::new(false));
        let (scan_armed, scan_gone, probe_gone) =
            (Arc::clone(&armed), Arc::clone(&gone), Arc::clone(&gone));
        let vanishing = HookedStore::over(LocalContentStore::new(extra.to_owned())?)
            .scanning(move || {
                scan_armed.load(Ordering::SeqCst).then(|| {
                    scan_gone.store(true, Ordering::SeqCst);
                    Ok(ScanResult {
                        files: Vec::new(),
                        folders: Vec::new(),
                        issues: Vec::new(),
                        complete: true,
                    })
                })
            })
            .probing(move || Some(!probe_gone.load(Ordering::SeqCst)))
            .shared();
        let builder = authority_builder(world, vanishing, None)?;
        let rollback = builder.rebuild()?.by_path()[&rollback_path].id;
        assert!(checkpointed(world, rollback));

        armed.store(true, Ordering::SeqCst);
        let second = builder.rebuild()?;

        // An empty scan from a root that is GONE is not an empty corpus: it is no scan at all.
        assert_eq!(section_ids(&second, &extra_root()?), vec![rollback]);
        assert!(!world.availability.current().is_available(&extra_root()?));
        // The checkpoint replace deletes exactly what the pass had authority over, and it had none here.
        assert!(checkpointed(world, rollback));
        // The id_map binding is durable state under the same rule.
        assert_eq!(live_path_of(&*world.id_map, rollback)?, Some(rollback_path));
        Ok(())
    })
}

#[test]
fn a_live_root_whose_scan_fails_fails_that_roots_pass_not_the_rebuild_the_other_roots_still_index()
-> TestResult {
    with_authority_world(|world, main, extra| {
        write_page(main, "guides/deploy.md", "# Deploy\n\nmain body\n")?;
        write_page(extra, "notes/rollback.md", "# Rollback\n\nextra body\n")?;
        // The shape that used to kill serving: one unreadable subdirectory in ONE extra root raised an access failure
        // that escaped the per-root loop, so EVERY root's pass failed, and at boot, where the first rebuild is
        // unguarded, the server died instead of serving the roots that were perfectly fine.
        let armed = Arc::new(AtomicBool::new(false));
        let scan_armed = Arc::clone(&armed);
        let failing = HookedStore::over(LocalContentStore::new(extra.to_owned())?)
            .scanning(move || {
                scan_armed.load(Ordering::SeqCst).then(|| {
                    Err(RootStoreError::Io(io::Error::other(
                        "notes/private: Permission denied",
                    )))
                })
            })
            .shared();
        let builder = authority_builder(world, failing, None)?;
        builder.rebuild()?;

        armed.store(true, Ordering::SeqCst);
        let second = builder.rebuild()?; // must NOT fail

        assert_eq!(
            section_paths(&second, &RootName::PRIMARY),
            vec!["guides/deploy.md"]
        );
        // The failed root keeps its last-good section: nothing is deleted for it.
        assert_eq!(
            section_paths(&second, &extra_root()?),
            vec!["notes/rollback.md"]
        );
        // It is THERE: a permission is fixed in place, so sticky-until-restart would prescribe a restart nobody needs.
        assert!(world.availability.current().is_available(&extra_root()?));

        // ...and the next pass retries it, so a fixed directory heals with no restart.
        armed.store(false, Ordering::SeqCst);
        assert_eq!(
            section_paths(&*builder.rebuild()?, &extra_root()?),
            vec!["notes/rollback.md"]
        );
        Ok(())
    })
}

// ---- outage and proof-authority controls: a zero-page scan is not, on its own, a delete instruction ----
//
// Every probe upstream of the pass can observe a root that scans to ZERO pages, which is also exactly what a genuine
// full-corpus delete looks like. Durable rows preserve the last-known state across restart, but they do not turn an
// outage into proof; only a valid accepted proof may retire a binding. The tests cover both the serving decision and
// the search and checkpoint carry behavior.

#[test]
fn a_root_that_scans_to_zero_pages_with_durable_rows_whose_corpus_we_never_saw_is_a_broken_view_nothing_is_deleted()
-> TestResult {
    with_authority_world(|world, main, extra| {
        write_page(main, "guides/deploy.md", "# Deploy\n\nmain-control-term\n")?;
        write_page(
            extra,
            "notes/rollback.md",
            "# Rollback\n\nextra-unique-term\n",
        )?;
        let rollback_path = rooted(&extra_root()?, "notes/rollback.md")?;
        // Run 1: the corpus is there, and its rows go durable.
        let warm = authority_builder(world, local(extra)?, Some(Arc::clone(&world.indexer)))?;
        let rollback = warm.rebuild()?.by_path()[&rollback_path].id;
        let rooted_id = RootedPageId {
            root: extra_root()?,
            id: rollback,
        };
        assert!(checkpointed(world, rollback));
        assert!(world.engine.indexed_state()?.contains_key(&rooted_id));
        assert_rooted_search_hit(&*world.engine, "extra-unique-term", &rooted_id)?;
        assert_eq!(
            world
                .id_map
                .binding_in_root(&extra_root()?, rollback)?
                .map(|binding| binding.path),
            Some(rollback_path.clone())
        );
        assert!(!world.id_map.retired_unbound_ids()?.contains(&rooted_id));
        assert!(!world.id_map.is_retired_unbound(&rooted_id)?);

        // The outage, and the shape that matters: the volume is unmounted while the server is DOWN, so what the next
        // boot finds at the path is an EMPTY DIRECTORY (a mount point, a bind mount the container runtime created for
        // it, a restore that has not run). Every path predicate passes; the tree identity has nothing to be compared
        // against, because this process captured it after the loss. The ONLY thing left that knows the corpus existed
        // is the durable rows.
        fs::remove_dir_all(extra.join("notes"))?;
        let cold = authority_builder(world, local(extra)?, Some(Arc::clone(&world.indexer)))?;
        cold.rebuild()?;

        // The checkpoint replace would have purged the whole root: it must have had NO authority here.
        assert!(checkpointed(world, rollback));
        // The id_map binding is the permalink: losing it re-mints /p/{root}/{id} for a page that still exists.
        assert_eq!(
            live_path_of(&*world.id_map, rollback)?,
            Some(rollback_path.clone())
        );
        // And the search rows, which carry unless current durable retired-unbound authority excludes them.
        assert!(indexed(world, rollback)?);
        assert_rooted_search_hit(&*world.engine, "extra-unique-term", &rooted_id)?;
        assert_eq!(
            world
                .id_map
                .binding_in_root(&extra_root()?, rollback)?
                .map(|binding| binding.path),
            Some(rollback_path)
        );
        assert!(world.id_map.retired_unbound_ids()?.is_empty());
        assert!(!world.id_map.is_retired_unbound(&rooted_id)?);
        // An empty VIEW must not be SERVED as a live corpus: 503 (the pages exist), never 404.
        assert_eq!(
            world
                .availability
                .current()
                .unavailable()
                .get(&extra_root()?)
                .map(|down| down.cause),
            Some(UnavailableCause::CorpusMissing)
        );
        // The other roots are untouched: one broken mount is not a corpus-wide outage.
        assert_eq!(
            section_paths(&cold.current(), &RootName::PRIMARY),
            vec!["guides/deploy.md"]
        );
        Ok(())
    })
}

// A watched-then-drained root still needs a valid observation proof before retirement. The serving hint records what
// the process has seen for 503-versus-404, but it is not search or deletion authority; a drain without an accepted
// proof remains in limbo, while a real observation-epoch proof can retire the binding.
#[test]
fn a_watched_drain_without_an_accepted_proof_does_not_reap_it_remains_in_limbo() -> TestResult {
    with_authority_world(|world, main, extra| {
        write_page(main, "guides/deploy.md", "# Deploy\n\nrollback beacon\n")?;
        write_page(
            extra,
            "notes/rollback.md",
            "# Rollback\n\nrollback beacon\n",
        )?;
        let rollback_path = rooted(&extra_root()?, "notes/rollback.md")?;
        let builder = authority_builder(world, local(extra)?, Some(Arc::clone(&world.indexer)))?;
        let rollback = builder.rebuild()?.by_path()[&rollback_path].id;
        assert!(indexed(world, rollback)?);

        fs::remove_dir_all(extra.join("notes"))?;
        builder.rebuild()?;

        // The page leaves the SNAPSHOT at once: what waits for a proof is the DURABLE reap.
        assert!(builder.current().section(&extra_root()?).pages.is_empty());
        // The durable rows are carried, not destroyed: an unmount and an rm -rf look identical from here.
        assert!(checkpointed(world, rollback));
        assert!(indexed(world, rollback)?);
        assert_eq!(live_path_of(&*world.id_map, rollback)?, Some(rollback_path));
        Ok(())
    })
}

// An operator override for empty roots was deleted along with the tripwire it overrode. It was a deletion authority
// with no proof, no coverage set, no freshness and no revalidation: a sticky environment variable authorizing every
// future zero-scan of that root, forever. Its replacement is the root reconcile command with an accepted digest, still
// one non-interactive command an entrypoint can run, which FAILS when the digest no longer matches.

#[test]
fn a_cross_root_move_is_undecidable_the_drained_root_fails_closed_and_its_binding_survives_in_limbo_unstolen()
-> TestResult {
    with_authority_world(|world, main, extra| {
        let moved = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        let carrying = format!("---\nid: {moved}\ntitle: Rollback\n---\n\n# Rollback\n\nbody\n");
        write_page(main, "guides/deploy.md", "# Deploy\n\nmain body\n")?;
        write_page(extra, "notes/rollback.md", &carrying)?;
        authority_builder(world, local(extra)?, None)?.rebuild()?;

        // extra's one page is emptied and a file carrying the SAME id turns up in main. A cross-root move is
        // INDISTINGUISHABLE from a copy-plus-delete under per-root identity, so extra's drain is NOT exonerated: the
        // tripwire fires fail-closed, and NOTHING is stolen. extra's binding survives (unobserved, so unreaped) and main
        // gets its OWN per-root copy of the id.
        fs::remove_dir_all(extra.join("notes"))?;
        write_page(main, "notes/arrived.md", &carrying)?;
        let snapshot = authority_builder(world, local(extra)?, None)?.rebuild()?;

        // A drained corpus with no proof of a move is fail-closed to CORPUS_MISSING, not silently exonerated.
        assert_eq!(
            world.availability.current().unavailable()[&extra_root()?].cause,
            UnavailableCause::CorpusMissing
        );
        // main's arrival KEEPS the id it carries: a legal per-root duplicate, not a move of extra's page.
        let arrived = primary(TreePath::require("notes/arrived.md")?);
        assert_eq!(snapshot.by_path()[&arrived].id, moved);
        // extra's binding is neither exonerated nor reaped: BOTH roots hold the id, extra's in limbo.
        assert_eq!(
            world
                .id_map
                .roots_holding_id(moved)?
                .into_iter()
                .collect::<HashSet<_>>(),
            HashSet::from([RootName::PRIMARY, extra_root()?])
        );
        assert_eq!(
            world
                .id_map
                .binding_in_root(&extra_root()?, moved)?
                .map(|binding| binding.path),
            Some(rooted(&extra_root()?, "notes/rollback.md")?)
        );
        assert_eq!(
            world
                .id_map
                .binding_in_root(&RootName::PRIMARY, moved)?
                .map(|binding| binding.path),
            Some(arrived)
        );
        Ok(())
    })
}

#[test]
fn a_fresh_empty_root_trips_nothing_with_no_durable_rows_there_is_no_corpus_to_lose_and_empty_must_be_allowed()
-> TestResult {
    with_authority_world(|world, main, extra| {
        write_page(main, "guides/deploy.md", "# Deploy\n\nmain body\n")?;
        // A newly added root, or a fresh install. The tripwire keys on DURABLE ROWS, not on emptiness: an empty root
        // that has never held a page is simply empty, and must index (and delete) normally.
        let builder = authority_builder(world, local(extra)?, None)?;
        builder.rebuild()?;

        assert!(world.availability.current().is_available(&extra_root()?));
        assert!(builder.current().section(&extra_root()?).pages.is_empty());

        // ...and it is a full member of the pass, not a quarantined one: a page dropped into it indexes.
        write_page(extra, "notes/rollback.md", "# Rollback\n\nextra body\n")?;
        assert_eq!(
            section_paths(&*builder.rebuild()?, &extra_root()?),
            vec!["notes/rollback.md"]
        );
        Ok(())
    })
}

#[test]
fn a_search_reindex_during_an_outage_keeps_the_unscanned_roots_engine_rows_a_reindex_is_not_a_mass_delete()
-> TestResult {
    with_authority_world(|world, main, extra| {
        write_page(main, "guides/deploy.md", "# Deploy\n\nmain-control-term\n")?;
        write_page(
            extra,
            "notes/rollback.md",
            "# Rollback\n\nextra-reindex-unique-term\n",
        )?;
        let rollback_path = rooted(&extra_root()?, "notes/rollback.md")?;
        // Run 1: both roots there, both indexed into the real engine.
        let warm = authority_builder(world, local(extra)?, Some(Arc::clone(&world.indexer)))?;
        let rollback = warm.rebuild()?.by_path()[&rollback_path].id;
        let rooted_id = RootedPageId {
            root: extra_root()?,
            id: rollback,
        };
        assert!(indexed(world, rollback)?);
        assert_rooted_search_hit(&*world.engine, "extra-reindex-unique-term", &rooted_id)?;
        assert!(!world.id_map.is_retired_unbound(&rooted_id)?);

        // Run 2: a RESTART with extra's disk unplugged. A fresh builder has no previous snapshot to carry, so the root
        // is not merely skipped: it is absent from the corpus entirely, which is precisely what makes a
        // snapshot-derived generation swap read it as a full-corpus delete.
        world
            .availability
            .mark_unavailable(&extra_root()?, UnavailableCause::MissingAtBoot);
        let cold = authority_builder(world, local(extra)?, Some(Arc::clone(&world.indexer)))?;
        assert!(cold.rebuild()?.section(&extra_root()?).pages.is_empty());
        // The search listener carried the unretired row from current durable authority.
        assert!(indexed(world, rollback)?);
        assert!(world.id_map.retired_unbound_ids()?.is_empty());
        assert!(!world.id_map.is_retired_unbound(&rooted_id)?);
        assert_eq!(
            world
                .id_map
                .binding_in_root(&extra_root()?, rollback)?
                .map(|binding| binding.path),
            Some(rollback_path.clone())
        );
        assert_rooted_search_hit(&*world.engine, "extra-reindex-unique-term", &rooted_id)?;

        cold.rebuild_search_index()?; // the admin reindex route and the reindex command

        // search.db is derived state, but an operator's reindex must not purge a root's index behind an outage.
        assert!(indexed(world, rollback)?);
        assert_rooted_search_hit(&*world.engine, "extra-reindex-unique-term", &rooted_id)?;
        assert_eq!(
            world
                .id_map
                .binding_in_root(&extra_root()?, rollback)?
                .map(|binding| binding.path),
            Some(rollback_path)
        );
        assert!(world.id_map.retired_unbound_ids()?.is_empty());
        assert!(!world.id_map.is_retired_unbound(&rooted_id)?);
        // And the swap still re-derived everything it DID scan.
        assert_eq!(
            world
                .engine
                .indexed_state()?
                .keys()
                .map(|key| key.root.clone())
                .collect::<HashSet<_>>(),
            HashSet::from([RootName::PRIMARY, extra_root()?])
        );
        Ok(())
    })
}

/// Two fresh trees (main, then extra) and one absence world over them, closed after the test. The world seats
/// several builders over the same durable state and the same REAL search engine, which the reindex test needs: the
/// thing under test is the engine's own generation swap, and a fake provider would agree with whatever it was told.
fn with_authority_world(
    block: impl FnOnce(&AbsenceWorld, &Path, &Path) -> TestResult,
) -> TestResult {
    let main = tempfile::Builder::new()
        .prefix("plainbase-authority-main")
        .tempdir()?;
    let extra = tempfile::Builder::new()
        .prefix("plainbase-authority-extra")
        .tempdir()?;
    let world = AbsenceWorld::new(main.path(), extra.path())?;
    let outcome = block(&world, main.path(), extra.path());
    // The test's own failure wins over a close failure.
    let closed = world.close();
    outcome?;
    closed
}

/// A builder over main's own store and `extra_store`, publishing the checkpoint and, with `search_indexer`, the search
/// rows.
fn authority_builder(
    world: &AbsenceWorld,
    extra_store: Arc<dyn ContentStore>,
    search_indexer: Option<Arc<SearchIndexer>>,
) -> TestResult<IndexBuilder> {
    Ok(world.builder(
        world.local_sources(extra_store)?,
        AbsenceBuilderOptions {
            search_indexer,
            ..AbsenceBuilderOptions::default()
        },
    )?)
}

fn local(tree: &Path) -> io::Result<Arc<dyn ContentStore>> {
    Ok(Arc::new(LocalContentStore::new(tree.to_owned())?))
}

fn checkpointed(world: &AbsenceWorld, id: PageId) -> bool {
    world.checkpoints.load().keys().any(|key| key.id == id)
}

fn indexed(world: &AbsenceWorld, id: PageId) -> TestResult<bool> {
    Ok(world.engine.indexed_state()?.keys().any(|key| key.id == id))
}

fn section_paths(snapshot: &PageIndex, root: &RootName) -> Vec<String> {
    snapshot
        .section(root)
        .pages
        .iter()
        .map(|page| page.path.value())
        .collect()
}

fn section_ids(snapshot: &PageIndex, root: &RootName) -> Vec<PageId> {
    snapshot
        .section(root)
        .pages
        .iter()
        .map(|page| page.id)
        .collect()
}

/// `term` finds exactly one page, and it is `expected` in its own root.
fn assert_rooted_search_hit(
    engine: &dyn SearchProvider,
    term: &str,
    expected: &RootedPageId,
) -> TestResult {
    let result = engine.search(&SearchQuery::new(term.to_owned(), 20, 0))?;
    assert_eq!(result.total, 1);
    let hits: Vec<RootedPageId> = result
        .hits
        .iter()
        .map(|hit| RootedPageId {
            root: hit.root.clone(),
            id: hit.page_id,
        })
        .collect();
    assert_eq!(hits, vec![expected.clone()]);
    Ok(())
}

/// A fresh content tree and an in-memory id_map, torn down after each test.
struct Harness {
    tree: TempDir,
    db: Arc<AppDb>,
    id_map: Arc<SqlDelightIdMapRepository>,
}

/// The harness's defaults for one pass: main's own fresh store, a main-only registry, no other source, the harness's
/// id map, every registered root fully eligible, and real UUIDv7 ids.
#[derive(Default)]
struct PassOptions {
    store: Option<Arc<dyn ContentStore>>,
    /// Seats the configured roots in registry order. Main's tree is always a source; `extras` adds the others. A
    /// registered root with NO source is the partial-visibility case the supersession gate protects, which the adopt
    /// command never constructs (it refuses to run unless it can see every root), so it is reachable only from here.
    registry: Option<RootRegistry>,
    extras: Vec<AdoptionPassSource>,
    id_map: Option<Arc<dyn IdMapRepository>>,
    policies: Option<IndexMap<RootName, Arc<ContentPathPolicy>>>,
    ids: Option<Arc<dyn IdProvider>>,
}

impl Harness {
    fn root(&self) -> &Path {
        self.tree.path()
    }

    fn pass(&self, options: PassOptions) -> TestResult<AdoptionPass> {
        let registry = match options.registry {
            Some(registry) => registry,
            None => RootRegistry::of(vec![local_root("docs", self.root(), true)?])?,
        };
        let store: Arc<dyn ContentStore> = match options.store {
            Some(store) => store,
            None => Arc::new(LocalContentStore::new(self.root().to_owned())?),
        };
        let names: Vec<RootName> = registry
            .roots()
            .iter()
            .map(|root| root.name.clone())
            .collect();
        let mut sources = vec![AdoptionPassSource {
            root: RootName::PRIMARY,
            store,
        }];
        sources.extend(options.extras);
        Ok(AdoptionPass::new(
            sources,
            // An unregistered root ranks -1, as the JVM registry answers, and the pass refuses it.
            &|name| registry.rank(name).map_or(-1, |rank| rank as i32),
            AdoptionPassPorts {
                id_map: options.id_map.unwrap_or_else(|| self.id_map.clone()),
                identity: Arc::new(PageIdentityService::new(
                    options.ids.unwrap_or_else(|| Arc::new(UuidV7IdProvider)),
                )),
                patcher: Arc::new(FrontmatterPatcher::default()),
                root_loss: Arc::new(RootLossClassifier::new(Arc::new(RootAvailability::new(
                    Arc::new(SystemClock),
                )))),
                citations: CitationFactory,
                registered_roots: names.iter().cloned().collect(),
                policies: options
                    .policies
                    .unwrap_or_else(|| allow_all_policies(names)),
            },
        )?)
    }

    /// An index builder over main alone, on the harness's database, with every other collaborator at its default: no
    /// listeners, no search, no retirement store, an empty limbo and a latch with no persisted topology.
    fn builder(&self, ids: Arc<dyn IdProvider>) -> TestResult<IndexBuilder> {
        let registry = RootRegistry::of(vec![local_root("docs", self.root(), true)?])?;
        let source = IndexBuilderSource::new(
            registry.primary().clone(),
            Arc::new(LocalContentStore::new(self.root().to_owned())?),
            Arc::new(NoOpHistoryProvider),
        );
        Ok(IndexBuilder::new(
            vec![source],
            &|name| registry.rank(name).map_or(-1, |rank| rank as i32),
            IndexBuilderPorts {
                frontmatter_parser: Arc::new(FrontmatterReader),
                renderer_factory: Arc::new(render),
                identity: Arc::new(PageIdentityService::new(ids)),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: self.id_map.clone(),
                alias_registry: Arc::new(UrlAliasRegistry::new(Arc::new(
                    SqlDelightUrlAliasRepository::new(self.db.clone()),
                ))?),
                checkpoint: Arc::new(SqlDelightPageCheckpointRepository::new(self.db.clone())),
                citations: CitationFactory,
                registered_roots: [RootName::PRIMARY].into(),
                listeners: Vec::new(),
                page_listeners: Vec::new(),
                search_indexer: None,
                availability: Arc::new(RootAvailability::new(Arc::new(SystemClock))),
                retirements: Arc::new(NoRetirements),
                limbo: Arc::new(RootLimbo::default()),
                epochs: Arc::new(ObservationEpoch::new(
                    Arc::new(NoRetirements),
                    Arc::new(RootConvergence::new()),
                )),
                bindings: Arc::new(BindingLatch::new(Arc::new(NoTopology))),
                policies: allow_all_policies([RootName::PRIMARY]),
            },
        )?)
    }

    fn count(&self, sql: &str) -> TestResult<i64> {
        self.db
            .autocommit(|connection| Ok(connection.query_row(sql, [], |row| row.get(0))?))
    }
}

fn render(view: &dyn PageIndexView) -> Box<dyn MarkdownRenderer + '_> {
    Box::new(PulldownRenderer::new(view))
}

/// [`with_tree`] over a fresh copy of the demo-docs tree.
fn with_harness(block: impl FnOnce(&Harness) -> TestResult) -> TestResult {
    with_tree(|tree| copy_tree(&demo_docs(), tree), block)
}

/// [`with_tree`] over two pages with NO frontmatter id: both are virgin, so both take their id from the id provider,
/// which is the seam.
fn with_virgin_pages(block: impl FnOnce(&Harness) -> TestResult) -> TestResult {
    with_tree(
        |tree| {
            write_page(tree, "alpha.md", "# Alpha\n\nbody\n")?;
            write_page(tree, "beta.md", "# Beta\n\nbody\n")
        },
        block,
    )
}

fn with_tree(
    seed: impl FnOnce(&Path) -> io::Result<()>,
    block: impl FnOnce(&Harness) -> TestResult,
) -> TestResult {
    let tree = tempfile::Builder::new().prefix("pb-adopt").tempdir()?;
    seed(tree.path())?;
    let db = Arc::new(DatabaseFactory::create_in_memory_driver()?);
    let harness = Harness {
        tree,
        id_map: Arc::new(SqlDelightIdMapRepository::new(db.clone())),
        db,
    };
    let outcome = block(&harness);
    // The test's own failure wins over a close failure.
    let closed = harness.db.close();
    outcome?;
    Ok(closed?)
}

/// [`with_harness`] plus a REAL second root: a second tree the pass genuinely scans, not just a registry name.
fn with_two_roots(block: impl FnOnce(&Harness, &Path) -> TestResult) -> TestResult {
    with_harness(|h| {
        let extra = tempfile::Builder::new()
            .prefix("pb-adopt-extra")
            .tempdir()?;
        block(h, extra.path())
    })
}

/// Delegates to a local store, with a hook ahead of each compare-and-swap write, a hook ahead of each create-or-replace
/// write, and a classified read, a scan and a liveness probe that can each answer in place of the tree. A failing hook
/// fails its write unperformed.
struct HookedStore {
    inner: LocalContentStore,
    before_cas: WriteHook,
    before_write: WriteHook,
    classified: ReadOverride,
    scanned: ScanOverride,
    probed: ProbeOverride,
}

type WriteHook = Box<dyn Fn(&TreePath) -> Result<(), RootStoreError> + Send + Sync>;
type ReadOverride = Box<dyn Fn(&TreePath) -> Option<StoreRead> + Send + Sync>;
type ScanOverride = Box<dyn Fn() -> Option<Result<ScanResult, RootStoreError>> + Send + Sync>;
type ProbeOverride = Box<dyn Fn() -> Option<bool> + Send + Sync>;

impl HookedStore {
    fn over(inner: LocalContentStore) -> Self {
        HookedStore {
            inner,
            before_cas: Box::new(|_| Ok(())),
            before_write: Box::new(|_| Ok(())),
            classified: Box::new(|_| None),
            scanned: Box::new(|| None),
            probed: Box::new(|| None),
        }
    }

    /// Answers a scan with `scan`'s result when it has one.
    fn scanning(
        mut self,
        scan: impl Fn() -> Option<Result<ScanResult, RootStoreError>> + Send + Sync + 'static,
    ) -> Self {
        self.scanned = Box::new(scan);
        self
    }

    /// Answers the liveness probe with `probe`'s result when it has one.
    fn probing(mut self, probe: impl Fn() -> Option<bool> + Send + Sync + 'static) -> Self {
        self.probed = Box::new(probe);
        self
    }

    fn on_cas(
        mut self,
        hook: impl Fn(&TreePath) -> Result<(), RootStoreError> + Send + Sync + 'static,
    ) -> Self {
        self.before_cas = Box::new(hook);
        self
    }

    fn on_write(
        mut self,
        hook: impl Fn(&TreePath) -> Result<(), RootStoreError> + Send + Sync + 'static,
    ) -> Self {
        self.before_write = Box::new(hook);
        self
    }

    /// Answers a classified read with `read`'s result when it has one.
    fn reading(
        mut self,
        read: impl Fn(&TreePath) -> Option<StoreRead> + Send + Sync + 'static,
    ) -> Self {
        self.classified = Box::new(read);
        self
    }

    fn shared(self) -> Arc<dyn ContentStore> {
        Arc::new(self)
    }
}

impl ContentStore for HookedStore {
    fn available(&self) -> Result<bool, RootStoreError> {
        match (self.probed)() {
            Some(live) => Ok(live),
            None => self.inner.available(),
        }
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        match (self.scanned)() {
            Some(scan) => scan,
            None => self.inner.scan(),
        }
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.inner.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        match (self.classified)(path) {
            Some(read) => Ok(read),
            None => self.inner.read_classified(path),
        }
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.inner.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.inner.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        (self.before_write)(path)?;
        self.inner.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        (self.before_cas)(path)?;
        self.inner
            .compare_and_swap_write(path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.inner.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.inner.write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.inner.watch(callbacks)
    }
}

fn demo_docs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/demo-docs")
}

fn copy_tree(source: &Path, target: &Path) -> io::Result<()> {
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let destination = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &destination)?;
        } else {
            fs::copy(entry.path(), destination)?;
        }
    }
    Ok(())
}

fn no_intent(_: &RootedPath, _: PageId) -> IntentResult {
    Ok(())
}

fn extra_root() -> TestResult<RootName> {
    Ok(RootName::require("extra")?)
}

fn primary(path: TreePath) -> RootedPath {
    RootedPath {
        root: RootName::PRIMARY,
        path,
    }
}

fn rooted(root: &RootName, path: &str) -> TestResult<RootedPath> {
    Ok(RootedPath {
        root: root.clone(),
        path: TreePath::require(path)?,
    })
}

/// The extra root's source over `tree`.
fn source(tree: &Path) -> TestResult<AdoptionPassSource> {
    Ok(AdoptionPassSource {
        root: extra_root()?,
        store: Arc::new(LocalContentStore::new(tree.to_owned())?.with_root_name(extra_root()?)),
    })
}

/// A pass over `registry` with main and the extra root over `tree` as its sources.
fn two_roots(registry: RootRegistry, tree: &Path) -> TestResult<PassOptions> {
    Ok(PassOptions {
        registry: Some(registry),
        extras: vec![source(tree)?],
        ..PassOptions::default()
    })
}

/// Local roots in the given registry order.
fn registry(roots: &[(&str, &Path)]) -> TestResult<RootRegistry> {
    let roots = roots
        .iter()
        .map(|(name, path)| local_root(name, path, true))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(RootRegistry::of(roots)?)
}

fn add_refusal_page(root: &Path) -> io::Result<()> {
    write_page(root, REFUSAL_PAGE, "---\n'quoted': key\n---\nbody\n")
}

/// The one element; fails the test on none or several.
fn single<T>(items: impl IntoIterator<Item = T>) -> T {
    let mut items = items.into_iter();
    let first = items
        .next()
        .expect("expected exactly one element, found none");
    assert!(
        items.next().is_none(),
        "expected exactly one element, found several"
    );
    first
}

/// The one report for `path`, whichever root it is in.
fn page_at<'p>(pages: &'p [PageReport], path: &TreePath) -> &'p PageReport {
    single(pages.iter().filter(|page| page.path == *path))
}

fn patch_refused(issue: IdentityIssue) -> Option<PatchRefused> {
    match issue {
        IdentityIssue::PatchRefused(refused) => Some(refused),
        _ => None,
    }
}

fn duplicate_id(issue: IdentityIssue) -> Option<DuplicateId> {
    match issue {
        IdentityIssue::DuplicateId(duplicate) => Some(duplicate),
        _ => None,
    }
}

/// Sorted, so two lists compare as multisets: neither the walk nor `bindings()` promises an order.
fn sorted(mut values: Vec<String>) -> Vec<String> {
    values.sort();
    values
}

fn paths(pages: &[&PageReport]) -> Vec<String> {
    sorted(pages.iter().map(|page| page.path.value()).collect())
}

/// The rooted path holding `id` when EXACTLY ONE root holds it live. Never for a dual-root assertion: those pin both
/// roots' `binding_in_root` explicitly.
fn live_path_of(id_map: &dyn IdMapRepository, id: PageId) -> TestResult<Option<RootedPath>> {
    let roots = id_map.roots_holding_id(id)?;
    let [root] = roots.as_slice() else {
        return Ok(None);
    };
    Ok(id_map
        .binding_in_root(root, id)?
        .map(|binding| binding.path))
}

/// No two bindings share a (root, id) key.
fn assert_rooted_ids_distinct(id_map: &dyn IdMapRepository) -> TestResult {
    let bindings = id_map.bindings()?;
    let keys: HashSet<RootedPageId> = bindings
        .iter()
        .map(|binding| RootedPageId {
            root: binding.path.root.clone(),
            id: binding.id,
        })
        .collect();
    assert_eq!(keys.len(), bindings.len());
    Ok(())
}

/// The pages whose bytes actually moved between two [`checksum`]s of `root`'s tree.
fn changed(
    root: &RootName,
    before: &HashMap<String, Vec<u8>>,
    after: &HashMap<String, Vec<u8>>,
) -> TestResult<Vec<RootedPath>> {
    after
        .iter()
        .filter(|(path, digest)| before.get(*path) != Some(*digest))
        .map(|(path, _)| rooted(root, path))
        .collect()
}

/// Admits a path whose first segment is currently in `admitted`, so a test can change membership between passes.
fn first_segment_policy(admitted: Arc<Mutex<HashSet<&'static str>>>) -> Arc<ContentPathPolicy> {
    let eligible = move |path: &TreePath| {
        path.segments()
            .first()
            .is_some_and(|segment| admitted.lock().unwrap().contains(segment.as_str()))
    };
    let traversal = eligible.clone();
    Arc::new(ContentPathPolicy::create(
        eligible.clone(),
        move |path| path.is_none_or(&traversal),
        eligible,
    ))
}

/// The broken collaborator: an id provider that hands the SAME id to every virgin page it is asked about.
struct Colliding;

impl IdProvider for Colliding {
    fn next(&self) -> PageId {
        PageId::require("01890a5d-ac96-774b-bcce-b302099a8057")
            .expect("the colliding id is a valid UUID")
    }
}

/// The real id map, except that every bind is refused as held by `held_by`.
struct RefusingIdMap {
    inner: Arc<SqlDelightIdMapRepository>,
    held_by: RootedPath,
}

impl IdMapRepository for RefusingIdMap {
    fn find(&self, path: &RootedPath) -> Result<Option<IdBinding>, StoreError> {
        self.inner.find(path)
    }

    fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        self.inner.roots_holding_id(id)
    }

    fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        self.inner.retired_roots_holding_id(id)
    }

    fn retired_at(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<RetiredBinding>, StoreError> {
        self.inner.retired_at(root, id)
    }

    fn binding_in_root(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<IdBinding>, StoreError> {
        self.inner.binding_in_root(root, id)
    }

    fn retired_unbound_ids(&self) -> Result<IndexSet<RootedPageId>, StoreError> {
        self.inner.retired_unbound_ids()
    }

    fn is_retired_unbound(&self, rooted: &RootedPageId) -> Result<bool, StoreError> {
        self.inner.is_retired_unbound(rooted)
    }

    fn retired_bindings(&self) -> Result<Vec<RetiredBinding>, StoreError> {
        self.inner.retired_bindings()
    }

    fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError> {
        self.inner.claimant_state(id)
    }

    fn bind(
        &self,
        _: &RootedPath,
        id: PageId,
        _: bool,
        _: &Supersession,
    ) -> Result<BindOutcome, StoreError> {
        Ok(BindOutcome::Refused {
            id,
            held_by: self.held_by.clone(),
            retired: false,
        })
    }

    fn confirm_unchanged_bindings(&self, expected: &[IdBinding]) -> Result<bool, StoreError> {
        self.inner.confirm_unchanged_bindings(expected)
    }

    fn mark_materialized(&self, path: &RootedPath) -> Result<(), StoreError> {
        self.inner.mark_materialized(path)
    }

    fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
        self.inner.bindings()
    }

    fn roots(&self) -> Result<IndexSet<RootName>, StoreError> {
        self.inner.roots()
    }

    fn record(&self, issue: &IdentityIssue) -> Result<(), StoreError> {
        self.inner.record(issue)
    }

    fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
        self.inner.issues()
    }
}

/// Every regular file under `root` as a content-relative `/`-joined path in its raw on-disk form.
fn files(root: &Path) -> io::Result<Vec<String>> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                walk(root, &path, out)?;
            } else if kind.is_file() {
                let segments = path
                    .strip_prefix(root)
                    .map_err(io::Error::other)?
                    .iter()
                    .map(|segment| {
                        segment.to_str().ok_or_else(|| {
                            io::Error::new(io::ErrorKind::InvalidData, "a non-UTF-8 fixture name")
                        })
                    })
                    .collect::<io::Result<Vec<_>>>()?;
                out.push(segments.join("/"));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(root, root, &mut out)?;
    Ok(out)
}

/// The tree's `.md` files in their raw on-disk form.
fn md_pages(root: &Path) -> io::Result<Vec<String>> {
    let mut pages = files(root)?;
    pages.retain(|page| page.ends_with(".md"));
    Ok(pages)
}

/// The patcher's own accept/refuse split over the tree's current bytes, as sorted NFC paths.
struct PatcherOutcomes {
    accepted: Vec<String>,
    refused: Vec<String>,
}

fn patcher_outcomes(root: &Path) -> io::Result<PatcherOutcomes> {
    let probe = FrontmatterPatcher::default();
    let probe_id = PageId::require(CONTESTED).map_err(io::Error::other)?;
    let mut accepted = Vec::new();
    let mut refused = Vec::new();
    for page in md_pages(root)? {
        match probe.patch(&fs::read(root.join(&page))?, probe_id) {
            PatchResult::Patched { .. } => accepted.push(Nfc::normalize(&page)),
            PatchResult::Refused { .. } => refused.push(Nfc::normalize(&page)),
            PatchResult::AlreadyPresent => {}
        }
    }
    Ok(PatcherOutcomes {
        accepted: sorted(accepted),
        refused: sorted(refused),
    })
}

/// Resolves an NFC content-relative path against the raw (possibly NFD) on-disk tree.
fn resolve_by_nfc(root: &Path, nfc: &str) -> io::Result<PathBuf> {
    let pages = md_pages(root)?;
    let mut matches = pages.iter().filter(|page| Nfc::normalize(page) == nfc);
    let found = match (matches.next(), matches.next()) {
        (Some(page), None) => page.as_str(),
        _ => nfc,
    };
    Ok(root.join(found))
}

/// NFC relative path to the SHA-256 of every regular file: the directory-checksum primitive.
fn checksum(dir: &Path) -> io::Result<HashMap<String, Vec<u8>>> {
    files(dir)?
        .into_iter()
        .map(|file| {
            let digest = Sha256::digest(fs::read(dir.join(&file))?).to_vec();
            Ok((Nfc::normalize(&file), digest))
        })
        .collect()
}

/// The byte-diff acceptance assertion: `patched` is `original` plus exactly ONE single-point insertion, the `id:` line
/// inside an existing block, or the complete minimal block when the original had none. Proven structurally (the longest
/// common prefix and suffix cover every original byte) and textually (the inserted bytes are exactly the id line or
/// block).
fn assert_single_id_insertion(original: &[u8], patched: &[u8], id: PageId) {
    assert!(patched.len() > original.len(), "the patch inserted nothing");
    let inserted = patched.len() - original.len();

    let prefix = original
        .iter()
        .zip(patched)
        .take_while(|(left, right)| left == right)
        .count();
    let suffix = original[prefix..]
        .iter()
        .rev()
        .zip(patched.iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    // Single-point insertion: every original byte survives, in order, as prefix + suffix.
    assert!(
        prefix + suffix >= original.len(),
        "the patch moved original bytes"
    );

    let at = original.len() - suffix;
    let insertion = &patched[at..at + inserted];
    let present = matches!(FrontmatterBlock::detect(original), Detection::Present(_));
    // The inserted delimiters and id line share one line ending, so each candidate uses one ending throughout.
    let matched = ["\r\n", "\r", "\n"].iter().any(|eol| {
        let expected = if present {
            format!("id: {id}{eol}")
        } else {
            format!("---{eol}id: {id}{eol}---{eol}")
        };
        insertion == expected.as_bytes()
    });
    assert!(
        matched,
        "the inserted bytes {:?} are not the id insertion for {id}",
        kt::decode_to_string(insertion)
    );
}
