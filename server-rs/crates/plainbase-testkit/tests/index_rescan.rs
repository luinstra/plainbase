//! Ports of `IndexBuilderRescanTest.kt` and `IndexSourceReaderIssueBufferingTest.kt`
//! from `server/src/test/kotlin/com/plainbase/domain/service/`.

use std::cell::RefCell;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock, Weak};

use indexmap::{IndexMap, IndexSet, indexmap, indexset};
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentStat, ContentStore, CreateResult, ScanResult, StoreRead,
    TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryCommandException,
    HistoryError, HistoryProvider,
};
use plainbase_domain::model::{
    DuplicateId, IdentityIssue, PathCollision, PathSlugCollision, RedirectConflict,
};
use plainbase_domain::page::{PageId, PageIndex};
use plainbase_domain::principal::EditGrant;
use plainbase_domain::repository::{
    BindOutcome, ClaimantState, IdBinding, IdMapRepository, PageCheckpointRepository, StoreError,
    Supersession, UrlAliasRepository,
};
use plainbase_domain::root::{
    BindingRef, RetiredBinding, RootName, RootRegistry, RootedPageId, RootedPath,
};
use plainbase_domain::service::{
    IndexBuilder, IndexBuilderSource, PublicationListener, RootStoreError, ServiceError,
};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_store::sqldelight::SqlDelightIdMapRepository;
use plainbase_testkit::{
    IndexHarness, IndexHarnessOptions, local_root, with_temp_tree, write_page,
};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

fn index_harness(root: &Path) -> Result<IndexHarness, Box<dyn Error + Send + Sync>> {
    index_harness_with_options(root, IndexHarnessOptions::default())
}

fn index_harness_with_options(
    root: &Path,
    options: IndexHarnessOptions,
) -> Result<IndexHarness, Box<dyn Error + Send + Sync>> {
    static INSTALL: Once = Once::new();
    // Install before any parallel rebuild can register log callsites. Each test thread opts in to capture.
    INSTALL.call_once(|| tracing::subscriber::set_global_default(Warnings).unwrap());
    IndexHarness::with_options(root, options)
}

fn main_page() -> RootedPageId {
    RootedPageId {
        root: RootName::PRIMARY,
        id: PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap(),
    }
}

fn page_with_id(id: PageId, title: &str) -> String {
    format!("---\nid: {id}\ntitle: {title}\n---\n\n# {title}\n")
}

fn rooted(path: &str) -> RootedPath {
    RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require(path).unwrap(),
    }
}

fn move_start(root: &Path, from: &str, to: &str) -> io::Result<()> {
    // Require a fresh destination directory so rename cannot replace a file in the test tree.
    fs::create_dir(root.join(to))?;
    fs::rename(
        root.join(from).join("start.md"),
        root.join(to).join("start.md"),
    )
}

#[test]
fn slug_collision_raw_byte_order_winner_owns_the_path_loser_is_id_only_with_a_persisted_issue()
-> TestResult {
    with_temp_tree(
        |root| {
            write_page(root, "a b.md", "---\ntitle: Spaced\n---\n\n# Spaced\n")?;
            write_page(
                root,
                "a-b.md",
                "---\ntitle: Hyphenated\n---\n\n# Hyphenated\n",
            )?;
            Ok(())
        },
        |root| {
            let harness = index_harness(root)?;
            let snapshot = harness.builder.rebuild()?;
            let winner = &snapshot.by_path()[&rooted("a b.md")];
            let loser = &snapshot.by_path()[&rooted("a-b.md")];
            // The space byte sorts before the hyphen byte. The loser keeps its slug and permalink.
            assert_eq!(winner.url().as_deref(), Some("/docs/a-b"));
            assert_eq!(loser.url(), None);
            assert_eq!(loser.slug, "a-b");
            assert_eq!(snapshot.page_at(&loser.rooted()), Some(loser));
            assert_eq!(snapshot.by_url_path().get(&rooted("a-b")), Some(winner));
            assert_eq!(
                snapshot.view(&RootName::PRIMARY).page_url(&loser.path),
                Some(format!("/p/docs/{}", loser.id))
            );

            let collisions: Vec<_> = harness
                .id_map
                .issues()?
                .into_iter()
                .filter(|issue| matches!(issue, IdentityIssue::PathSlugCollision(_)))
                .collect();
            assert_eq!(
                collisions,
                [IdentityIssue::PathSlugCollision(PathSlugCollision {
                    root: RootName::PRIMARY,
                    kept_path: winner.path.clone(),
                    loser_path: loser.path.clone(),
                })]
            );
            harness.close()
        },
    )
}

#[test]
fn a_page_and_a_sibling_folder_sharing_a_slug_both_resolve_no_collision_adr_0002() -> TestResult {
    with_temp_tree(
        |root| {
            write_page(root, "docs/setup.md", "---\ntitle: Setup\n---\n\n# Setup\n")?;
            write_page(
                root,
                "docs/setup/intro.md",
                "---\ntitle: Intro\n---\n\n# Intro\n",
            )?;
            Ok(())
        },
        |root| {
            let harness = index_harness(root)?;
            let snapshot = harness.builder.rebuild()?;
            assert_eq!(
                snapshot.by_path()[&rooted("docs/setup.md")]
                    .url()
                    .as_deref(),
                Some("/docs/docs/setup")
            );
            assert_eq!(
                snapshot.by_path()[&rooted("docs/setup/intro.md")]
                    .url()
                    .as_deref(),
                Some("/docs/docs/setup/intro")
            );
            assert!(
                harness
                    .id_map
                    .issues()?
                    .iter()
                    .all(|issue| !matches!(issue, IdentityIssue::PathSlugCollision(_)))
            );
            harness.close()
        },
    )
}

#[test]
fn move_alias_re_index_after_a_move_records_old_path_id_a_second_move_collapses_the_chain()
-> TestResult {
    let page = main_page();
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "docs/start.md",
                &page_with_id(page.id, "Start"),
            )?)
        },
        |root| {
            let harness = index_harness(root)?;
            let original = rooted("docs/start");
            let archive = rooted("archive/start");
            assert_eq!(
                harness
                    .builder
                    .rebuild()?
                    .page_at(&page)
                    .unwrap()
                    .url()
                    .as_deref(),
                Some("/docs/docs/start")
            );

            // The file carries its id through the move in frontmatter.
            move_start(root, "docs", "archive")?;
            let first = harness.builder.rebuild()?;
            assert_eq!(
                first.page_at(&page).unwrap().url().as_deref(),
                Some("/docs/archive/start")
            );
            assert_eq!(
                harness.registry.all().as_ref(),
                &indexmap! { original.clone() => page.clone() }
            );

            // Each old path resolves in one hop, even after a second move.
            move_start(root, "archive", "attic")?;
            let second = harness.builder.rebuild()?;
            assert_eq!(
                second.page_at(&page).unwrap().url().as_deref(),
                Some("/docs/attic/start")
            );
            assert_eq!(
                harness.registry.all().as_ref(),
                &indexmap! { original.clone() => page.clone(), archive.clone() => page.clone() }
            );
            // Read through the repository too so an in-memory-only alias cannot pass.
            assert_eq!(harness.aliases.find(&original)?, Some(page.clone()));
            assert_eq!(harness.aliases.find(&archive)?, Some(page.clone()));
            harness.close()
        },
    )
}

#[test]
fn a_move_alias_never_displaces_a_new_live_canonical_that_claims_the_vacated_path() -> TestResult {
    let page = main_page();
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "docs/start.md",
                &page_with_id(page.id, "Start"),
            )?)
        },
        |root| {
            let harness = index_harness(root)?;
            harness.builder.rebuild()?;

            move_start(root, "docs", "archive")?;
            write_page(
                root,
                "docs/start.md",
                "---\ntitle: New Start\n---\n\n# New Start\n",
            )?;

            let old_url = rooted("docs/start");
            let snapshot = harness.builder.rebuild()?;
            assert_eq!(
                snapshot.page_at(&page).unwrap().url().as_deref(),
                Some("/docs/archive/start")
            );
            assert_ne!(snapshot.by_url_path()[&old_url].id, page.id);
            assert_eq!(harness.registry.find(&old_url), None);
            assert_redirect_conflict(
                &harness,
                &old_url.path,
                &format!(
                    "move alias for page {} dropped: shadowed by a live canonical path",
                    page.id
                ),
            )?;
            harness.close()
        },
    )
}

#[test]
fn a_pasted_copy_does_not_take_an_unmaterialized_pages_id_the_previously_bound_path_keeps_it_master_plan_5_2()
-> TestResult {
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "original.md",
                "---\ntitle: Original\n---\n\n# Original\n",
            )?)
        },
        |root| {
            let harness = index_harness(root)?;
            let original = rooted("original.md");
            let copy = rooted("copy.md");
            harness.builder.rebuild()?;
            let binding = harness.id_map.find(&original)?.expect("original binding");
            // An unmaterialized binding is path-keyed. The missing id in the original file
            // does not signal path reuse, so the pasted id must not take its permalink.
            assert!(!binding.materialized);
            let assigned = RootedPageId {
                root: RootName::PRIMARY,
                id: binding.id,
            };
            write_page(root, "copy.md", &page_with_id(assigned.id, "Pasted Copy"))?;

            // The patcher cannot overwrite the pasted id. The warning is the operator's way
            // to discover the persistent conflict, and it needs to name both files.
            WARNINGS.set(Some(Vec::new()));
            let snapshot = harness.builder.rebuild();
            let warnings = WARNINGS.take().expect("warning capture was started");
            let snapshot = snapshot?;
            let duplicate_warnings: Vec<_> = warnings
                .iter()
                .filter(|message| message.contains("duplicate_id"))
                .collect();
            assert_eq!(duplicate_warnings.len(), 1, "{warnings:?}");
            assert!(
                duplicate_warnings[0].contains("original.md resolved first"),
                "{warnings:?}"
            );
            assert!(
                duplicate_warnings[0].contains("copy.md reassigned"),
                "{warnings:?}"
            );

            assert_eq!(snapshot.page_at(&assigned).unwrap().path, original.path);
            let copy_id = harness.id_map.find(&copy)?.expect("copy binding").id;
            assert_ne!(copy_id, assigned.id);
            let issues = duplicate_issues(&harness)?;
            assert_eq!(issues.len(), 1, "{issues:?}");
            assert_eq!(issues[0].kept_path, original.path);
            assert_eq!(issues[0].reassigned_path, copy.path);

            // The file still carries the contested id. Rebuilding must keep the reassignment stable.
            let again = harness.builder.rebuild()?;
            assert_eq!(again.page_at(&assigned).unwrap().path, original.path);
            assert_eq!(
                harness
                    .id_map
                    .find(&copy)?
                    .expect("copy binding after rescan")
                    .id,
                copy_id
            );
            assert_eq!(duplicate_issues(&harness)?.len(), 1);
            harness.close()
        },
    )
}

#[test]
fn two_files_swapping_ids_the_claimant_reassigns_and_the_abandoned_id_is_retired_not_handed_over()
-> TestResult {
    let page = main_page();
    with_temp_tree(
        |root| Ok(write_page(root, "a.md", &page_with_id(page.id, "A"))?),
        |root| {
            let harness = index_harness(root)?;
            harness.builder.rebuild()?;
            let other = PageId::require("0197b555-1111-7222-8333-4444555566aa")?;
            write_page(root, "a.md", &page_with_id(other, "A"))?;
            write_page(root, "b.md", &page_with_id(page.id, "B"))?;

            // Granting the abandoned id during resolution would fail at bind time when the
            // re-identification tombstones it. Only the original path may reclaim that id.
            let snapshot = harness.builder.rebuild()?;
            let original = rooted("a.md");
            let claimant = rooted("b.md");
            assert_eq!(snapshot.by_path()[&original].id, other);
            assert_ne!(snapshot.by_path()[&claimant].id, page.id);
            // The retired permalink must announce that it is gone instead of serving the claimant.
            assert_eq!(
                harness
                    .id_map
                    .retired_at(&RootName::PRIMARY, page.id)?
                    .expect("retired binding")
                    .path,
                original
            );

            // The issue names the path that kept the id at resolution time, even though that
            // path re-identified by the end of the pass. It still records who lost the contest.
            let issues = duplicate_issues(&harness)?;
            assert_eq!(issues.len(), 1, "{issues:?}");
            assert_eq!(issues[0].id, page.id);
            assert_eq!(issues[0].kept_path, original.path);
            assert_eq!(issues[0].reassigned_path, claimant.path);
            harness.close()
        },
    )
}

#[test]
fn a_slug_only_change_is_a_move_too_editing_frontmatter_slug_records_the_old_canonical_path()
-> TestResult {
    let page = main_page();
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "guide.md",
                &page_with_id(page.id, "Guide"),
            )?)
        },
        |root| {
            let harness = index_harness(root)?;
            assert_eq!(
                harness
                    .builder
                    .rebuild()?
                    .page_at(&page)
                    .unwrap()
                    .url()
                    .as_deref(),
                Some("/docs/guide")
            );
            write_page(
                root,
                "guide.md",
                &format!(
                    "---\nid: {}\ntitle: Guide\nslug: handbook\n---\n\n# Guide\n",
                    page.id
                ),
            )?;
            assert_eq!(
                harness
                    .builder
                    .rebuild()?
                    .page_at(&page)
                    .unwrap()
                    .url()
                    .as_deref(),
                Some("/docs/handbook")
            );
            assert_eq!(harness.registry.find(&rooted("guide")), Some(page.clone()));
            harness.close()
        },
    )
}

#[test]
fn live_canonical_shadows_an_alias_the_alias_is_dropped_and_a_redirect_conflict_issue_persisted()
-> TestResult {
    let page = main_page();
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "docs/start.md",
                &page_with_id(page.id, "Start"),
            )?)
        },
        |root| {
            let harness = index_harness(root)?;
            harness.builder.rebuild()?;
            move_start(root, "docs", "archive")?;
            harness.builder.rebuild()?;
            let old_url = rooted("docs/start");
            assert_eq!(harness.registry.find(&old_url), Some(page.clone()));

            // A new page with its own identity can take the old location back from the alias.
            write_page(
                root,
                "docs/start.md",
                "---\ntitle: New Start\n---\n\n# New Start\n",
            )?;
            let snapshot = harness.builder.rebuild()?;
            assert_ne!(snapshot.by_url_path()[&old_url].id, page.id);
            assert_eq!(harness.registry.find(&old_url), None);
            assert_eq!(harness.aliases.find(&old_url)?, None);
            assert_redirect_conflict(
                &harness,
                &old_url.path,
                &format!(
                    "alias to page {} dropped: shadowed by a live canonical path",
                    page.id
                ),
            )?;
            harness.close()
        },
    )
}

#[test]
fn redirect_from_claiming_a_live_canonical_path_is_refused_with_a_redirect_conflict_issue()
-> TestResult {
    with_temp_tree(
        |root| {
            write_page(root, "real.md", "---\ntitle: Real\n---\n\n# Real\n")?;
            write_page(
                root,
                "wannabe.md",
                "---\ntitle: Wannabe\nredirect_from: [/real.md]\n---\n\n# Wannabe\n",
            )?;
            Ok(())
        },
        |root| {
            let harness = index_harness(root)?;
            harness.builder.rebuild()?;
            let real = rooted("real");
            assert_eq!(harness.registry.find(&real), None);
            let conflicts = redirect_conflicts(&harness)?;
            assert_eq!(conflicts.len(), 1, "{conflicts:?}");
            assert_eq!(conflicts[0].path, real.path);
            harness.close()
        },
    )
}

#[test]
fn redirect_from_registers_and_survives_a_rescan_scalar_form_is_accepted_the_c2_list_collapse()
-> TestResult {
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "guide.md",
                "---\ntitle: Guide\nredirect_from: /old/guide.md\n---\n\n# Guide\n",
            )?)
        },
        |root| {
            let harness = index_harness(root)?;
            let first = harness.builder.rebuild()?;
            let guide = first.by_path()[&rooted("guide.md")].rooted();
            let alias = rooted("old/guide");
            assert_eq!(harness.registry.find(&alias).as_ref(), Some(&guide));
            // Repeating the same declaration must keep the alias without creating a conflict.
            harness.builder.rebuild()?;
            assert_eq!(harness.registry.find(&alias).as_ref(), Some(&guide));
            assert!(redirect_conflicts(&harness)?.is_empty());
            harness.close()
        },
    )
}

#[test]
fn redirect_from_onto_a_path_already_aliased_to_a_different_page_names_the_incumbents_bare_id_not_its_rooted_page_id()
-> TestResult {
    let incumbent = RootedPageId {
        root: RootName::PRIMARY,
        id: PageId::require("01111111-1111-7111-8111-111111111111")?,
    };
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "incumbent.md",
                &format!(
                    "---\nid: {}\ntitle: Incumbent\nredirect_from: [/shared]\n---\n\n# Incumbent\n",
                    incumbent.id
                ),
            )?)
        },
        |root| {
            let harness = index_harness(root)?;
            harness.builder.rebuild()?;
            let shared = rooted("shared");
            assert_eq!(harness.registry.find(&shared).as_ref(), Some(&incumbent));

            write_page(
                root,
                "latecomer.md",
                "---\ntitle: Latecomer\nredirect_from: [/shared]\n---\n\n# Latecomer\n",
            )?;
            harness.builder.rebuild()?;
            assert_eq!(harness.registry.find(&shared).as_ref(), Some(&incumbent));
            // Persist the bare id so the operator sees the same identifier as on the page.
            assert_redirect_conflict(
                &harness,
                &shared.path,
                &format!(
                    "redirect_from of latecomer.md ignored: already an alias of page {}",
                    incumbent.id
                ),
            )?;
            harness.close()
        },
    )
}

#[test]
fn the_first_page_claiming_a_redirect_from_keeps_it_when_another_page_makes_the_same_claim()
-> TestResult {
    with_temp_tree(
        |root| {
            write_page(
                root,
                "alpha.md",
                "---\ntitle: Alpha\nredirect_from: /shared.md\n---\n\n# Alpha\n",
            )?;
            write_page(
                root,
                "beta.md",
                "---\ntitle: Beta\nredirect_from: /shared.md\n---\n\n# Beta\n",
            )?;
            Ok(())
        },
        |root| {
            let harness = index_harness(root)?;
            let snapshot = harness.builder.rebuild()?;
            let alpha = snapshot.by_path()[&rooted("alpha.md")].rooted();
            let shared = rooted("shared");
            assert_eq!(harness.registry.find(&shared).as_ref(), Some(&alpha));
            assert_redirect_conflict(
                &harness,
                &shared.path,
                &format!(
                    "redirect_from of beta.md ignored: already an alias of page {}",
                    alpha.id
                ),
            )?;
            harness.close()
        },
    )
}

#[test]
fn an_nfc_scan_collision_is_persisted_as_a_path_collision_identity_issue() -> TestResult {
    let nfc = "r\u{00e9}union.md";
    with_temp_tree(
        |root| {
            // Create both spellings at runtime because a checkout can normalize filenames.
            write_page(root, "re\u{0301}union.md", "NFD content\n")?;
            write_page(root, nfc, "NFC content\n")?;
            Ok(())
        },
        |root| {
            let harness = index_harness(root)?;
            let snapshot = harness.builder.rebuild()?;
            let on_disk = fs::read_dir(root)?.collect::<io::Result<Vec<_>>>()?;
            #[cfg(target_os = "linux")]
            assert_eq!(on_disk.len(), 2, "expected both on-disk spellings on Linux");
            let collisions: Vec<_> = harness
                .id_map
                .issues()?
                .into_iter()
                .filter(|issue| matches!(issue, IdentityIssue::PathCollision(_)))
                .collect();
            let path = rooted(nfc);
            match on_disk.len() {
                2 => {
                    // The decomposed name has the smaller raw bytes. The loser stays verbatim
                    // in the issue so the operator can identify which disk entry was excluded.
                    assert_eq!(
                        collisions,
                        [IdentityIssue::PathCollision(PathCollision {
                            root: RootName::PRIMARY,
                            kept_path: path.path.clone(),
                            loser_raw_name: nfc.to_owned(),
                        })]
                    );
                }
                1 => assert!(collisions.is_empty(), "{collisions:?}"),
                count => panic!("expected one or two on-disk spellings, got {count}"),
            }
            assert!(snapshot.by_path().contains_key(&path));
            harness.close()
        },
    )
}

#[test]
fn should_discard_buffered_issues_on_a_live_history_failure_and_record_them_once_on_retry()
-> TestResult {
    let anchor = main_page();
    let anchor_path = rooted("anchor.md");
    let anchor_url = TreePath::require("anchor")?;
    let old_markdown = source_page(anchor.id, "Anchor", "old marker");
    let new_markdown = source_page(anchor.id, "Anchor", "new marker");
    with_temp_tree(
        |root| Ok(write_page(root, "anchor.md", &old_markdown)?),
        |root| {
            let armed = Arc::new(AtomicBool::new(false));
            let calls = Arc::new(Mutex::new(Vec::new()));
            let history = HistoryWithLastCommits({
                let armed = Arc::clone(&armed);
                let calls = Arc::clone(&calls);
                move |paths: &[TreePath]| {
                    calls.lock().unwrap().push(paths.to_vec());
                    if armed.load(Ordering::Relaxed) {
                        return Err(HistoryError::Command(HistoryCommandException::new(
                            "source-reader live history failure",
                        )));
                    }
                    NoOpHistoryProvider.last_commits(paths)
                }
            });
            let graph = BufferingGraph::new(
                root,
                IndexHarnessOptions {
                    history: Some(Arc::new(history)),
                    ..Default::default()
                },
            )?;
            let warm = graph.harness.builder.rebuild()?;
            let warm_anchor = warm.page_at(&anchor).expect("warm anchor");
            assert_eq!(warm_anchor.markdown, old_markdown);
            assert_eq!(warm_anchor.url_path.as_ref(), Some(&anchor_url));
            assert_eq!(
                graph.real_id_map.bindings()?,
                [IdBinding {
                    path: anchor_path.clone(),
                    id: anchor.id,
                    materialized: true,
                }]
            );
            let warm_checkpoint = indexmap! { anchor.clone() => Some(anchor_url.clone()) };
            assert_eq!(graph.harness.checkpoints.load(), warm_checkpoint);
            assert!(graph.harness.limbo.current().is_empty());
            assert!(graph.real_id_map.issues()?.is_empty());
            calls.lock().unwrap().clear();
            graph.issues.lock().unwrap().clear();
            graph.publications.observed.lock().unwrap().clear();

            write_page(root, "anchor.md", &new_markdown)?;
            let (winner, loser) = write_colliding_pages(root)?;
            // History batches the paths in order, even when a live root cannot complete the batch.
            let expected_paths = [
                rooted("a b.md").path,
                rooted("a-b.md").path,
                anchor_path.path,
            ];
            armed.store(true, Ordering::Relaxed);

            let failed = graph.harness.builder.rebuild()?;
            assert!(!Arc::ptr_eq(&failed, &warm));
            graph.assert_publication(&failed, &warm_checkpoint);
            let carried = failed.page_at(&anchor).expect("carried anchor");
            assert!(Arc::ptr_eq(carried, warm_anchor));
            assert_eq!(carried.markdown, old_markdown);
            assert!(failed.page_at(&winner).is_none());
            assert!(failed.page_at(&loser).is_none());
            assert_eq!(*calls.lock().unwrap(), [expected_paths.to_vec()]);
            assert!(graph.issues.lock().unwrap().is_empty());
            assert!(graph.real_id_map.issues()?.is_empty());
            assert!(
                graph
                    .harness
                    .availability
                    .current()
                    .is_available(&anchor.root)
            );
            assert_eq!(
                graph.harness.limbo.current().as_ref(),
                &indexmap! {
                    anchor.root.clone() => indexset! {
                        BindingRef { path: expected_paths[2].clone(), id: anchor.id }
                    }
                }
            );

            armed.store(false, Ordering::Relaxed);
            calls.lock().unwrap().clear();
            graph.issues.lock().unwrap().clear();
            graph.publications.observed.lock().unwrap().clear();

            let retried = graph.harness.builder.rebuild()?;
            assert!(!Arc::ptr_eq(&retried, &failed));
            graph.assert_publication(
                &retried,
                &indexmap! {
                    anchor.clone() => Some(anchor_url),
                    winner.clone() => Some(TreePath::require("a-b")?),
                    loser.clone() => None,
                },
            );
            assert_eq!(retried.page_at(&anchor).unwrap().markdown, new_markdown);
            assert_collision_urls(&retried, &winner, &loser);
            graph.assert_recorded_collision()?;
            assert!(graph.harness.limbo.current().is_empty());
            assert_eq!(*calls.lock().unwrap(), [expected_paths.to_vec()]);
            graph.harness.close()
        },
    )
}

#[test]
fn should_record_issues_from_a_materialized_incomplete_scan() -> TestResult {
    let anchor = main_page();
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "anchor.md",
                &source_page(anchor.id, "Anchor", "stable"),
            )?)
        },
        |root| {
            let observed = Arc::new(Mutex::new(None));
            let armed = Arc::new(AtomicBool::new(false));
            let store = StoreWithScan {
                inner: Arc::new(LocalContentStore::new(root.to_owned())?),
                scan: {
                    let armed = Arc::clone(&armed);
                    let observed = Arc::clone(&observed);
                    move |real: &LocalContentStore| {
                        let mut scan = real.scan()?;
                        if armed.load(Ordering::Relaxed) {
                            scan.complete = false;
                        }
                        *observed.lock().unwrap() = Some(scan.clone());
                        Ok(scan)
                    }
                },
            };
            let graph = BufferingGraph::new(
                root,
                IndexHarnessOptions {
                    content_store: Some(Arc::new(store)),
                    ..Default::default()
                },
            )?;
            graph.harness.builder.rebuild()?;
            graph.issues.lock().unwrap().clear();
            assert!(graph.real_id_map.issues()?.is_empty());

            let (winner, loser) = write_colliding_pages(root)?;
            // Withhold absence authority while still supplying every real file to the rebuild.
            armed.store(true, Ordering::Relaxed);
            let warm = graph.harness.builder.current();
            let snapshot = graph.harness.builder.rebuild()?;
            assert!(!Arc::ptr_eq(&snapshot, &warm));
            assert!(Arc::ptr_eq(&graph.harness.builder.current(), &snapshot));
            let scan = observed.lock().unwrap().take().expect("observed scan");
            assert!(!scan.complete);
            let mut paths: Vec<_> = scan.files.iter().map(|file| file.path.value()).collect();
            paths.sort_unstable();
            assert_eq!(paths, ["a b.md", "a-b.md", "anchor.md"]);
            assert_eq!(snapshot.pages().len(), 3);
            assert_collision_urls(&snapshot, &winner, &loser);
            graph.assert_recorded_collision()?;
            graph.harness.close()
        },
    )
}

#[test]
fn should_discard_every_source_buffer_when_a_later_source_aborts_unexpectedly() -> TestResult {
    let primary = tempfile::tempdir()?;
    let extra = tempfile::tempdir()?;
    let primary_root = local_root("docs", primary.path(), true)?;
    let extra_root = local_root("extra", extra.path(), true)?;
    let registry = RootRegistry::of(vec![primary_root.clone(), extra_root.clone()])?;
    let primary_store = Arc::new(LocalContentStore::new(primary.path().to_owned())?);
    let extra_store = Arc::new(
        LocalContentStore::new(extra.path().to_owned())?.with_root_name(extra_root.name.clone()),
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let last_paths = Arc::new(Mutex::new(Vec::new()));
    let primary_history = HistoryWithLastCommits({
        let events = Arc::clone(&events);
        let last_paths = Arc::clone(&last_paths);
        move |paths: &[TreePath]| {
            *last_paths.lock().unwrap() = paths.to_vec();
            let commits = NoOpHistoryProvider.last_commits(paths)?;
            events.lock().unwrap().push("primary history complete");
            Ok(commits)
        }
    });
    let scan_failure = Arc::new(Mutex::new(None));
    let failing_store = StoreWithScan {
        inner: Arc::clone(&extra_store),
        scan: {
            let events = Arc::clone(&events);
            let scan_failure = Arc::clone(&scan_failure);
            move |real: &LocalContentStore| {
                if let Some(failure) = scan_failure.lock().unwrap().take() {
                    events.lock().unwrap().push("secondary scan failure");
                    return Err(RootStoreError::Other(failure));
                }
                real.scan()
            }
        },
    };
    let anchor = main_page();
    let extra_id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5d")?;
    write_page(
        primary.path(),
        "anchor.md",
        &source_page(anchor.id, "Primary", "primary stable"),
    )?;
    write_page(
        extra.path(),
        "anchor.md",
        &source_page(extra_id, "Extra", "extra stable"),
    )?;
    let graph = BufferingGraph::new(
        primary.path(),
        IndexHarnessOptions {
            root_registry: Some(Arc::new(registry)),
            sources: Some(vec![
                IndexBuilderSource::new(
                    primary_root.clone(),
                    primary_store.clone(),
                    Arc::new(primary_history),
                ),
                IndexBuilderSource::new(
                    extra_root.clone(),
                    Arc::new(failing_store),
                    Arc::new(NoOpHistoryProvider),
                ),
            ]),
            ..Default::default()
        },
    )?;
    graph.harness.builder.rebuild()?;
    let previous = graph.harness.builder.current();
    graph.issues.lock().unwrap().clear();
    graph.publications.observed.lock().unwrap().clear();
    events.lock().unwrap().clear();

    write_colliding_pages(primary.path())?;
    let failure = Box::new(LaterScanFailure("source-reader later-source scan failure"));
    let injected = std::ptr::from_ref(failure.as_ref());
    *scan_failure.lock().unwrap() = Some(failure);

    // This is a typed unexpected scan failure, not a root-loss candidate. It must abort the
    // whole pass and keep the original cause, even after the primary source finishes.
    let error = graph
        .harness
        .builder
        .rebuild()
        .expect_err("later source aborts");
    assert_eq!(error.to_string(), "source-reader later-source scan failure");
    let ServiceError::Internal(cause) = error else {
        panic!("expected the scan failure to propagate, got {error:?}");
    };
    let returned = cause
        .downcast_ref::<LaterScanFailure>()
        .expect("original scan cause");
    assert!(std::ptr::eq(injected, returned));
    assert_eq!(
        *events.lock().unwrap(),
        ["primary history complete", "secondary scan failure"]
    );
    assert_eq!(
        *last_paths.lock().unwrap(),
        [
            rooted("a b.md").path,
            rooted("a-b.md").path,
            rooted("anchor.md").path
        ]
    );
    assert!(Arc::ptr_eq(&graph.harness.builder.current(), &previous));
    assert!(graph.publications.observed.lock().unwrap().is_empty());
    assert!(graph.issues.lock().unwrap().is_empty());
    assert!(graph.real_id_map.issues()?.is_empty());
    assert!(primary_store.available()?);
    assert!(extra_store.available()?);
    let availability = graph.harness.availability.current();
    assert!(availability.is_available(&primary_root.name));
    assert!(availability.is_available(&extra_root.name));
    graph.harness.close()
}

fn redirect_conflicts(
    harness: &IndexHarness,
) -> Result<Vec<RedirectConflict>, Box<dyn Error + Send + Sync>> {
    Ok(harness
        .id_map
        .issues()?
        .into_iter()
        .filter_map(|issue| match issue {
            IdentityIssue::RedirectConflict(conflict) => Some(conflict),
            _ => None,
        })
        .collect())
}

fn assert_redirect_conflict(harness: &IndexHarness, path: &TreePath, message: &str) -> TestResult {
    let issues = redirect_conflicts(harness)?;
    let conflicts: Vec<_> = issues
        .iter()
        .filter(|conflict| conflict.path == *path)
        .map(|conflict| conflict.message.as_str())
        .collect();
    assert_eq!(conflicts, [message]);
    Ok(())
}

fn duplicate_issues(
    harness: &IndexHarness,
) -> Result<Vec<DuplicateId>, Box<dyn Error + Send + Sync>> {
    Ok(harness
        .id_map
        .issues()?
        .into_iter()
        .filter_map(|issue| match issue {
            IdentityIssue::DuplicateId(duplicate) => Some(duplicate),
            _ => None,
        })
        .collect())
}

fn source_page(id: PageId, title: &str, marker: &str) -> String {
    format!("---\nid: {id}\ntitle: {title}\n---\n\n# {title}\n\n{marker}\n")
}

fn write_colliding_pages(
    root: &Path,
) -> Result<(RootedPageId, RootedPageId), Box<dyn Error + Send + Sync>> {
    let winner = RootedPageId {
        root: RootName::PRIMARY,
        id: PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b")?,
    };
    let loser = RootedPageId {
        root: RootName::PRIMARY,
        id: PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5c")?,
    };
    write_page(
        root,
        "a b.md",
        &source_page(winner.id, "Spaced", "collision a"),
    )?;
    write_page(
        root,
        "a-b.md",
        &source_page(loser.id, "Hyphenated", "collision b"),
    )?;
    Ok((winner, loser))
}

fn assert_collision_urls(snapshot: &PageIndex, winner: &RootedPageId, loser: &RootedPageId) {
    assert_eq!(
        snapshot
            .page_at(winner)
            .expect("collision winner")
            .url()
            .as_deref(),
        Some("/docs/a-b")
    );
    assert_eq!(
        snapshot.page_at(loser).expect("collision loser").url(),
        None
    );
}

struct BufferingGraph {
    harness: IndexHarness,
    real_id_map: SqlDelightIdMapRepository,
    issues: Arc<Mutex<Vec<IdentityIssue>>>,
    publications: Arc<PublicationProbe>,
}

impl BufferingGraph {
    fn new(
        root: &Path,
        mut options: IndexHarnessOptions,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let issues = Arc::new(Mutex::new(Vec::new()));
        let publications = Arc::new(PublicationProbe::default());
        options.decorate_id_map = Some(Box::new({
            let issues = Arc::clone(&issues);
            move |inner| Arc::new(RecordingIdMap { inner, issues })
        }));
        options.listeners.push(publications.clone());
        let harness = index_harness_with_options(root, options)?;
        assert!(
            publications
                .sources
                .set(PublicationSources {
                    builder: Arc::downgrade(&harness.builder),
                    checkpoints: harness.checkpoints.clone(),
                })
                .is_ok()
        );
        let real_id_map = SqlDelightIdMapRepository::new(harness.app_db.clone());
        Ok(Self {
            harness,
            real_id_map,
            issues,
            publications,
        })
    }

    fn assert_publication(
        &self,
        snapshot: &Arc<PageIndex>,
        checkpoints: &IndexMap<RootedPageId, Option<TreePath>>,
    ) {
        assert!(Arc::ptr_eq(&self.harness.builder.current(), snapshot));
        let observed = self.publications.observed.lock().unwrap();
        assert_eq!(observed.len(), 1);
        assert!(Arc::ptr_eq(&observed[0].snapshot, snapshot));
        assert!(Arc::ptr_eq(&observed[0].current, snapshot));
        assert_eq!(&observed[0].checkpoints, checkpoints);
    }

    fn assert_recorded_collision(&self) -> TestResult {
        let issue = IdentityIssue::PathSlugCollision(PathSlugCollision {
            root: RootName::PRIMARY,
            kept_path: rooted("a b.md").path,
            loser_path: rooted("a-b.md").path,
        });
        // The SQLite upsert deduplicates equal rows, so a row alone cannot prove exactly one call.
        assert_eq!(
            self.issues.lock().unwrap().as_slice(),
            std::slice::from_ref(&issue)
        );
        assert_eq!(self.real_id_map.issues()?, [issue]);
        Ok(())
    }
}

#[derive(Default)]
struct PublicationProbe {
    sources: OnceLock<PublicationSources>,
    observed: Mutex<Vec<ObservedPublication>>,
}

struct PublicationSources {
    // The builder owns this listener. A weak back-reference lets the graph tear down normally.
    builder: Weak<IndexBuilder>,
    checkpoints: Arc<dyn PageCheckpointRepository>,
}

struct ObservedPublication {
    snapshot: Arc<PageIndex>,
    current: Arc<PageIndex>,
    checkpoints: IndexMap<RootedPageId, Option<TreePath>>,
}

impl PublicationListener for PublicationProbe {
    fn published(&self, snapshot: &Arc<PageIndex>, _: &IndexSet<RootedPageId>) -> TestResult {
        let sources = self
            .sources
            .get()
            .ok_or("publication probe is disconnected")?;
        let builder = sources
            .builder
            .upgrade()
            .ok_or("publication builder was dropped")?;
        self.observed.lock().unwrap().push(ObservedPublication {
            snapshot: snapshot.clone(),
            current: builder.current(),
            checkpoints: sources.checkpoints.load(),
        });
        Ok(())
    }
}

struct HistoryWithLastCommits<F>(F);

impl<F> HistoryProvider for HistoryWithLastCommits<F>
where
    F: Fn(&[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> + Send + Sync,
{
    fn enabled(&self) -> bool {
        NoOpHistoryProvider.enabled()
    }

    fn commit(
        &self,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<Commit>, HistoryError> {
        NoOpHistoryProvider.commit(path, bytes, author, committer)
    }

    fn commit_changes(
        &self,
        changes: &[HistoryChange],
        message: &str,
        author: &CommitIdentity,
        committer: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        NoOpHistoryProvider.commit_changes(changes, message, author, committer)
    }

    fn last_commits(&self, paths: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        (self.0)(paths)
    }

    fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        NoOpHistoryProvider.log(path, limit)
    }

    fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
        NoOpHistoryProvider.diff(from, to, path)
    }

    fn prepare(&self) -> Result<(), HistoryError> {
        NoOpHistoryProvider.prepare()
    }

    fn gate_check(&self) -> Result<(), HistoryError> {
        NoOpHistoryProvider.gate_check()
    }

    fn current_head(&self) -> Option<String> {
        NoOpHistoryProvider.current_head()
    }

    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
        NoOpHistoryProvider.is_ancestor(ancestor, descendant)
    }

    fn deleted_in(&self, from: &str, to: &str) -> Option<IndexSet<TreePath>> {
        NoOpHistoryProvider.deleted_in(from, to)
    }
}

struct StoreWithScan<F> {
    inner: Arc<LocalContentStore>,
    scan: F,
}

impl<F> ContentStore for StoreWithScan<F>
where
    F: Fn(&LocalContentStore) -> Result<ScanResult, RootStoreError> + Send + Sync,
{
    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        (self.scan)(&self.inner)
    }

    fn available(&self) -> Result<bool, RootStoreError> {
        self.inner.available()
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.inner.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        self.inner.read_classified(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.inner.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.inner.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        ContentStore::write(self.inner.as_ref(), path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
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
        ContentStore::watch(self.inner.as_ref(), callbacks)
    }
}

#[derive(Debug)]
struct LaterScanFailure(&'static str);

impl fmt::Display for LaterScanFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }
}

impl Error for LaterScanFailure {}

struct RecordingIdMap {
    inner: Arc<dyn IdMapRepository>,
    issues: Arc<Mutex<Vec<IdentityIssue>>>,
}

impl IdMapRepository for RecordingIdMap {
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
        path: &RootedPath,
        id: PageId,
        materialized: bool,
        supersession: &Supersession,
    ) -> Result<BindOutcome, StoreError> {
        self.inner.bind(path, id, materialized, supersession)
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
        self.issues.lock().unwrap().push(issue.clone());
        self.inner.record(issue)
    }

    fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
        self.inner.issues()
    }
}

thread_local! {
    static WARNINGS: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

struct Warnings;

#[derive(Default)]
struct WarningMessage(String);

impl Visit for WarningMessage {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for Warnings {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() == Level::WARN
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        WARNINGS.with_borrow_mut(|warnings| {
            if let Some(warnings) = warnings {
                let mut message = WarningMessage::default();
                event.record(&mut message);
                warnings.push(message.0);
            }
        });
    }
}
