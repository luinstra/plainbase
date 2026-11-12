//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/PageCheckpointRepository.kt`.

use indexmap::{IndexMap, IndexSet};

use crate::content::TreePath;
use crate::page::PageIndex;
use crate::repository::StoreError;
use crate::root::RootedPageId;

/// Persistence port for the page checkpoint: the previously PUBLISHED snapshot's `id -> canonical URL path`
/// (root-qualified since multi-root), the one fact down-time move-aliasing needs. The first rebuild after startup
/// compares the new snapshot against it to register move aliases, so a materialized page moved while the server was
/// down keeps its old URL. It lives in the app DB because it feeds the alias registry (app state), never in disposable
/// search.db.
///
/// **Advisory, never load-bearing:** a missing, stale or corrupt checkpoint degrades to exactly the behavior before
/// checkpoints existed: a missed alias, a recorded conflict at worst. Index correctness, URLs and permalinks never
/// depend on it, which is why [`load`](Self::load) is total: unreadable state IS the empty checkpoint. A url path is
/// `None` for a slug-collision loser (no canonical path to alias from).
///
/// The checkpoint is replaced after every full-rebuild publication, through `replace_from` (on
/// `dyn PageCheckpointRepository`) as a publication listener; a targeted reindex never writes it. [`load`](Self::load) and [`replace`](Self::replace) are
/// separate store calls with no shared transaction, serialized only by the rebuild lock.
pub trait PageCheckpointRepository: Send + Sync {
    /// The checkpointed previous snapshot, or the empty map when none is readable.
    ///
    /// Total, unlike every other port method: the store answers the empty map for ANY failure to read or decode, a
    /// single undecodable row included (the whole load is empty; rows are not skipped one at a time), and logs a
    /// warning. A `Result` here would let a caller turn an advisory read into a failed rebuild, which Kotlin never
    /// does.
    // hazard 11: Kotlin's adapter catches every Exception (rethrowing only JVM Errors), logs at warn
    // "page_checkpoint unreadable; continuing without down-time move aliases (advisory, §B3)" and returns emptyMap
    // (SqlDelightPageCheckpointRepository.kt:23-30). Both callers rely on it: IndexBuilder.kt:169 seeds the first alias
    // comparison, and `replace_from` merges over it, so an unreadable checkpoint is replaced by the snapshot.
    // hazard 3: Kotlin `associate` builds a LinkedHashMap in row order, and `replace_from` carries that order into the
    // next `replace`, so this is an IndexMap.
    // hazard 2: that row order is PageCheckpoint.sq `selectAll`, which has no ORDER BY. The plan is a full scan of this
    // rowid table, so the order is the last `replace`'s insert order (checked with the macOS sqlite3 CLI, not the
    // bundled SQLite); it is not a contract.
    fn load(&self) -> IndexMap<RootedPageId, Option<TreePath>>;

    /// Replaces the whole checkpoint with `url_paths`, atomically (one transaction per publish), inserting rows in the
    /// map's order. A crash mid-replace leaves the previous complete checkpoint, never a half-written one.
    // The store deletes and inserts in its own transaction (SqlDelightPageCheckpointRepository.kt:33). It joins no unit
    // of work: from inside a transaction body it is the store's same-thread `Err`.
    fn replace(
        &self,
        url_paths: &IndexMap<RootedPageId, Option<TreePath>>,
    ) -> Result<(), StoreError>;
}

impl dyn PageCheckpointRepository + '_ {
    /// The checkpoint publication listener body: persists the just-published `snapshot` as the next startup's
    /// previous-snapshot fact. One definition, shared by the composition root and the test harness.
    ///
    /// **A checkpoint row is deleted ONLY when an absence proof retired the binding it belongs to.** `retired` is that
    /// applied set, and it is the whole delete authority, never a root-granular "we scanned this root, so anything
    /// missing from it must be gone". That inference is what let ONE decoy file in a broken mount purge a thousand rows,
    /// and it is deleted rather than tightened, because there is no honest version of it: a row whose page a pass did
    /// not witness is in LIMBO, and limbo is not a deletion.
    ///
    /// So every row this pass did not just retire SURVIVES: the skipped root's, the never-scanned root's, the detached
    /// root's, the failed submount's, and the decoy tree's alike. Before proofs could retire bindings, `retired` was
    /// always EMPTY, so nothing was ever removed here at all; the pass only ever ADDS what it saw.
    ///
    /// The merge is KEYED, snapshot-wins, never a concat: a mid-run vanished root double-covers (its carried-forward
    /// section supplies the same ids the retained rows do), so it must be idempotent by key.
    // An inherent impl on the plain object type: hold `Arc<dyn PageCheckpointRepository>` (Send + Sync through the
    // supertraits); a `dyn PageCheckpointRepository + Send + Sync` must be coerced to `&dyn PageCheckpointRepository`.
    // hazard 11: Kotlin throws a store failure out of `replace`; IndexBuilder.kt:663-672 contains it by logging
    // "publication listener failed; the published snapshot stands" and running the remaining listeners.
    // hazard 3: `retired` is only probed for membership; it is the IndexSet `RetirementRepository::apply_proofs`
    // returns, so the builder hands it over unchanged.
    pub fn replace_from(
        &self,
        snapshot: &PageIndex,
        retired: &IndexSet<RootedPageId>,
    ) -> Result<(), StoreError> {
        // Per-root identity: retain every prior (root, id) row this pass did NOT just retire. An older bare-id
        // `it.id !in liveIds` clause is gone: keyed by (root, id) it names the SAME key set as the snapshot's, so the
        // guard reduced to a tautology and, worse, its bare-id form wrongly dropped a DOWN root A's row when a live root
        // B held its own copy of that id. The merge is keyed and snapshot-wins, so keeping a prior row whose (root, id)
        // the snapshot also holds changes nothing.
        let mut merged = self.load();
        merged.retain(|rooted, _| !retired.contains(rooted));
        // hazard 3: Kotlin's `retained + current` is `LinkedHashMap(retained).putAll(current)`. IndexMap `extend` matches
        // it: a key already retained keeps its position and takes the snapshot's value, new keys append in page order.
        merged.extend(
            snapshot
                .pages()
                .iter()
                .map(|page| (page.rooted(), page.url_path.clone())),
        );
        self.replace(&merged)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::page::{Frontmatter, IndexedPage, PageId, RootSection};
    use crate::render::RenderedSection;
    use crate::root::RootName;

    const ID_A: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const ID_B: &str = "f47ac10b-58cc-4372-a567-0e02b2c3d479";

    /// An in-memory port: `replace` swaps the whole map, as the store's one transaction does, and counts calls.
    #[derive(Default)]
    struct MemoryCheckpoints {
        rows: Mutex<IndexMap<RootedPageId, Option<TreePath>>>,
        replaces: Mutex<usize>,
    }

    impl PageCheckpointRepository for MemoryCheckpoints {
        fn load(&self) -> IndexMap<RootedPageId, Option<TreePath>> {
            self.rows.lock().unwrap().clone()
        }

        fn replace(
            &self,
            url_paths: &IndexMap<RootedPageId, Option<TreePath>>,
        ) -> Result<(), StoreError> {
            *self.rows.lock().unwrap() = url_paths.clone();
            *self.replaces.lock().unwrap() += 1;
            Ok(())
        }
    }

    struct FailingReplace;

    impl PageCheckpointRepository for FailingReplace {
        fn load(&self) -> IndexMap<RootedPageId, Option<TreePath>> {
            IndexMap::new()
        }

        fn replace(&self, _: &IndexMap<RootedPageId, Option<TreePath>>) -> Result<(), StoreError> {
            Err(StoreError::new("database is locked"))
        }
    }

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    fn rooted(root: &RootName, id: &str) -> RootedPageId {
        RootedPageId {
            root: root.clone(),
            id: PageId::require(id).unwrap(),
        }
    }

    /// SqlDelightPageCheckpointRepositoryTest's `page`: the URL path is the file path without `.md`.
    fn page(id: &str, root: &RootName, raw: &str) -> Arc<IndexedPage> {
        page_with_url(id, root, raw, Some(raw.strip_suffix(".md").unwrap_or(raw)))
    }

    fn page_with_url(
        id: &str,
        root: &RootName,
        raw: &str,
        url_path: Option<&str>,
    ) -> Arc<IndexedPage> {
        let name = raw.rsplit('/').next().unwrap_or(raw);
        Arc::new(IndexedPage {
            id: PageId::require(id).unwrap(),
            root: root.clone(),
            path: path(raw),
            slug: name.strip_suffix(".md").unwrap_or(name).to_owned(),
            url_path: url_path.map(path),
            title: "T".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: false,
            markdown: String::new(),
            content_hash: "h".to_owned(),
            commit: None,
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: vec![RenderedSection {
                heading_id: None,
                text: "body".to_owned(),
            }],
        })
    }

    fn snapshot(sections: Vec<(&RootName, Vec<Arc<IndexedPage>>)>) -> PageIndex {
        PageIndex::new(
            sections
                .into_iter()
                .map(|(root, pages)| RootSection {
                    root: root.clone(),
                    pages,
                    folders: Vec::new(),
                    assets: IndexSet::new(),
                })
                .collect(),
        )
        .unwrap()
    }

    // ---- SqlDelightPageCheckpointRepositoryTest, over the in-memory port ----

    #[test]
    fn r18_replace_from_retains_a_down_roots_root_id_checkpoint_when_a_live_root_holds_the_same_id()
    {
        let main = RootName::PRIMARY;
        let extra = RootName::require("extra").unwrap();
        let memory = MemoryCheckpoints::default();
        let repo: &dyn PageCheckpointRepository = &memory;
        // Root `main` is down this pass; a prior publish left its checkpoint row for the shared id X.
        repo.replace(&IndexMap::from([(
            rooted(&main, ID_A),
            Some(path("guides/a")),
        )]))
        .unwrap();
        // The snapshot covers only LIVE root `extra`, which holds ITS OWN copy of X. Nothing is retired, so the down
        // root's (main, X) row must SURVIVE, not the old bare-id drop.
        repo.replace_from(
            &snapshot(vec![(&extra, vec![page(ID_A, &extra, "notes/b.md")])]),
            &IndexSet::new(),
        )
        .unwrap();

        assert_eq!(
            repo.load(),
            IndexMap::from([
                (rooted(&main, ID_A), Some(path("guides/a"))),
                (rooted(&extra, ID_A), Some(path("notes/b"))),
            ])
        );
    }

    // ---- Behavior read from PageCheckpointRepository.kt ----

    /// The `replace_from` half of IndexBuilderCheckpointTest "the checkpoint listener upserts on every publish, with
    /// collision losers checkpointed as null": the snapshots that test's two publishes hand the listener.
    #[test]
    fn a_publish_upserts_what_it_saw_with_a_collision_loser_as_none_and_a_second_publish_keeps_the_unseen_row()
     {
        let docs = RootName::PRIMARY;
        let memory = MemoryCheckpoints::default();
        let repo: &dyn PageCheckpointRepository = &memory;
        let winner = page_with_url(ID_A, &docs, "a b.md", Some("a-b"));
        let loser = page_with_url(ID_B, &docs, "a-b.md", None);
        let expected =
            IndexMap::from([(winner.rooted(), Some(path("a-b"))), (loser.rooted(), None)]);

        repo.replace_from(
            &snapshot(vec![(&docs, vec![Arc::clone(&winner), loser])]),
            &IndexSet::new(),
        )
        .unwrap();
        assert_eq!(repo.load(), expected);

        // The loser's file is gone from the second scan, and its row STAYS: not found is not evidence of deletion.
        repo.replace_from(&snapshot(vec![(&docs, vec![winner])]), &IndexSet::new())
            .unwrap();
        assert_eq!(repo.load(), expected);
    }

    /// The `replace_from` half of IndexBuilderReindexTargetedTest "a full rebuild DOES write the checkpoint once":
    /// one publication is one `replace`.
    #[test]
    fn replace_from_writes_the_checkpoint_with_exactly_one_replace() {
        let docs = RootName::PRIMARY;
        let memory = MemoryCheckpoints::default();
        let repo: &dyn PageCheckpointRepository = &memory;
        repo.replace_from(
            &snapshot(vec![(&docs, vec![page(ID_A, &docs, "a.md")])]),
            &IndexSet::new(),
        )
        .unwrap();
        assert_eq!(*memory.replaces.lock().unwrap(), 1);
    }

    #[test]
    fn only_a_retired_row_is_dropped_and_the_snapshot_wins_in_place_while_new_rows_append_in_page_order()
     {
        let docs = RootName::PRIMARY;
        let extra = RootName::require("extra").unwrap();
        let ids = [
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b51",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b52",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b53",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b54",
            "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b55",
        ];
        let memory = MemoryCheckpoints::default();
        let repo: &dyn PageCheckpointRepository = &memory;
        repo.replace(&IndexMap::from([
            (rooted(&docs, ids[0]), Some(path("old/zero"))),
            (rooted(&extra, ids[1]), Some(path("down/one"))),
            (rooted(&docs, ids[2]), Some(path("retired/two"))),
            (rooted(&docs, ids[3]), None),
        ]))
        .unwrap();

        let next = snapshot(vec![(
            &docs,
            vec![
                page(ids[4], &docs, "fresh/four.md"),
                page_with_url(ids[3], &docs, "promoted/three.md", Some("promoted/three")),
                page_with_url(ids[0], &docs, "moved/zero.md", None),
            ],
        )]);
        repo.replace_from(
            &next,
            &IndexSet::from([rooted(&docs, ids[2]), rooted(&docs, ids[1])]),
        )
        .unwrap();

        // `(docs, ids[1])` is retired but holds no row; `(extra, ids[1])` is another root's row and survives.
        let loaded: Vec<(RootedPageId, Option<TreePath>)> = repo.load().into_iter().collect();
        assert_eq!(
            loaded,
            [
                (rooted(&docs, ids[0]), None),
                (rooted(&extra, ids[1]), Some(path("down/one"))),
                (rooted(&docs, ids[3]), Some(path("promoted/three"))),
                (rooted(&docs, ids[4]), Some(path("fresh/four"))),
            ]
        );
    }

    #[test]
    fn a_failed_replace_reaches_the_caller_as_the_store_error() {
        let docs = RootName::PRIMARY;
        let repo: &dyn PageCheckpointRepository = &FailingReplace;
        let failure = repo
            .replace_from(
                &snapshot(vec![(&docs, vec![page(ID_A, &docs, "a.md")])]),
                &IndexSet::new(),
            )
            .unwrap_err();
        assert_eq!(failure.to_string(), "database is locked");
    }
}
