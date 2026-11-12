//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/PageAttachment.kt`.

use super::{DiscussionId, DiscussionRow, DiscussionRows, RowReadError};
use crate::page::{IndexedPage, PageIndex};
use crate::root::{RootName, RootedPageId};

/// Kotlin `PagedDiscussionRows`: one keyset page of rows, and the cursor to pass as `after` for the next page.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PagedDiscussionRows {
    pub rows: Vec<DiscussionRow>,
    pub next: Option<DiscussionId>,
}

/// Kotlin `object PageAttachment`: the discussions attached to one page, read in keyset pages.
pub struct PageAttachment;

impl PageAttachment {
    /// Kotlin `RAW_BATCH_SIZE`: the most rows one store read returns.
    const RAW_BATCH_SIZE: i32 = 200;

    /// Kotlin `PageAttachment.rows`: up to `limit` rows that belong to `page`, after the `after` cursor.
    ///
    /// A row belongs to the page when its page id is the page's, or when its path is the page's and its page id
    /// names no page in `snapshot` (a page that was deleted, or one the snapshot never had). A row whose page id
    /// is a live page of another path is left to that page.
    // hazard 11: Kotlin throws IllegalArgumentException("Failed requirement.") here. No caller reaches it: DiscussionReads.kt:157
    // requires `limit in 1..PAGE_LIMIT` (PAGE_LIMIT is 200, DiscussionReads.kt:637) before its call at :162, and
    // AnchorPrecompute.kt:220 passes PAGE_BATCH_SIZE (200, AnchorPrecompute.kt:338). So a panic marks a bug, not an outcome.
    // Were a caller to pass another value, its Kotlin catch-all (DiscussionReads.kt:169, AnchorPrecompute.kt:158) would
    // contain it, and a Rust caller must check the range itself.
    //
    // hazard 11: a failure of `on_page_raw` comes back as the `Err` Kotlin throws. Its callers contain it, so the service
    // ports must not `expect` it. DiscussionReads.kt:169 enters the unsynced state through `sync.enter` for either
    // variant. AnchorPrecompute.kt:156 does so for `RowReadError::Persistence` only; a `Decode` failure falls to its
    // retry at :158-159.
    pub fn rows(
        rows: &dyn DiscussionRows,
        root: &RootName,
        page: &IndexedPage,
        snapshot: &PageIndex,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<PagedDiscussionRows, RowReadError> {
        assert!(
            (1..=Self::RAW_BATCH_SIZE).contains(&limit),
            "Failed requirement."
        );
        // The range check above makes this conversion infallible.
        let limit = usize::try_from(limit).expect("limit is checked to be positive");
        let mut kept: Vec<DiscussionRow> = Vec::with_capacity(limit);
        let mut cursor = after.cloned();
        while kept.len() < limit {
            let batch = rows.on_page_raw(
                root,
                page.id,
                &page.path,
                cursor.as_ref(),
                Self::RAW_BATCH_SIZE,
            )?;
            if batch.is_empty() {
                return Ok(PagedDiscussionRows {
                    rows: kept,
                    next: None,
                });
            }
            let fetched = batch.len();
            for row in batch {
                cursor = Some(row.id.clone());
                if belongs_to_page(&row, root, page, snapshot) {
                    kept.push(row);
                    if kept.len() == limit {
                        let next = kept.last().map(|last| last.id.clone());
                        return Ok(PagedDiscussionRows { rows: kept, next });
                    }
                }
            }
            if fetched < Self::RAW_BATCH_SIZE as usize {
                return Ok(PagedDiscussionRows {
                    rows: kept,
                    next: None,
                });
            }
        }
        let next = kept.last().map(|last| last.id.clone());
        Ok(PagedDiscussionRows { rows: kept, next })
    }
}

/// Kotlin `belongsToPage`. A null page id counts as "names no live page", which is Kotlin's `!= false` on a null test.
fn belongs_to_page(
    row: &DiscussionRow,
    root: &RootName,
    page: &IndexedPage,
    snapshot: &PageIndex,
) -> bool {
    row.page_id == Some(page.id)
        || (row.page_path.as_ref() == Some(&page.path)
            && row.page_id.is_none_or(|id| {
                snapshot
                    .page_at(&RootedPageId {
                        root: root.clone(),
                        id,
                    })
                    .is_none()
            }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use indexmap::IndexSet;

    use super::*;
    use crate::content::TreePath;
    use crate::discussion::DiscussionPersistenceFailure;
    use crate::page::{Frontmatter, PageId, RootSection};

    /// Stands in for `JdbcDiscussionRows`: `on_page_raw` applies the filter, order and cursor of the SQL in
    /// `JdbcDiscussionRows.onPageRaw` (`root=? AND (page_id=? OR page_path=?) AND state IN (...) AND id>? ORDER BY id LIMIT ?`).
    struct FakeRows {
        rows: Vec<DiscussionRow>,
        fail: bool,
    }

    impl DiscussionRows for FakeRows {
        fn write(
            &self,
            _: crate::discussion::RowWriterBody<'_>,
        ) -> Result<(), DiscussionPersistenceFailure> {
            Ok(())
        }

        fn try_write(
            &self,
            _: crate::discussion::RowWriterBody<'_>,
        ) -> Result<bool, DiscussionPersistenceFailure> {
            Ok(false)
        }

        fn page_count(&self, _: &RootName, _: PageId) -> Result<i32, DiscussionPersistenceFailure> {
            Ok(0)
        }

        fn row(
            &self,
            _: &RootName,
            _: &DiscussionId,
        ) -> Result<Option<DiscussionRow>, RowReadError> {
            Ok(None)
        }

        fn entry(
            &self,
            _: &RootName,
            _: &DiscussionId,
            _: &crate::discussion::EntryName,
        ) -> Result<Option<crate::discussion::EntryRow>, RowReadError> {
            Ok(None)
        }

        fn on_page_raw(
            &self,
            root: &RootName,
            page_id: PageId,
            path: &TreePath,
            after: Option<&DiscussionId>,
            limit: i32,
        ) -> Result<Vec<DiscussionRow>, RowReadError> {
            if self.fail {
                // `Decode` because it displays its cause, which the failure test asserts.
                return Err(RowReadError::Decode("EIO".into()));
            }
            let mut matched: Vec<DiscussionRow> = self
                .rows
                .iter()
                .filter(|row| {
                    row.root == *root
                        && (row.page_id == Some(page_id) || row.page_path.as_ref() == Some(path))
                        && matches!(row.state.as_str(), "ok" | "unreadable" | "failed")
                        && after.is_none_or(|after| row.id.uuid() > after.uuid())
                })
                .cloned()
                .collect();
            matched.sort_by_key(|row| row.id.uuid());
            matched.truncate(usize::try_from(limit).expect("fixture limit is positive"));
            Ok(matched)
        }

        fn ids(
            &self,
            _: &RootName,
            _: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionId>, RowReadError> {
            Ok(Vec::new())
        }

        fn rows_after(
            &self,
            _: &RootName,
            _: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionRow>, RowReadError> {
            Ok(Vec::new())
        }

        fn cached(
            &self,
            _: &RootName,
            _: &DiscussionId,
        ) -> Result<Option<crate::discussion::CachedMatch>, DiscussionPersistenceFailure> {
            Ok(None)
        }
    }

    fn fake(rows: Vec<DiscussionRow>) -> FakeRows {
        FakeRows { rows, fail: false }
    }

    /// Kotlin `id(value)` in DiscussionDbTest.
    fn discussion(value: u32) -> DiscussionId {
        DiscussionId::require(&format!("01900000-0000-7000-8000-{value:012x}"))
            .expect("fixture id is canonical v7")
    }

    /// Kotlin `pageId(value)` in DiscussionDbTest.
    fn page_id_of(value: u32) -> PageId {
        PageId::require(&format!("01900000-0000-4000-8000-{value:012x}"))
            .expect("fixture id is a uuid")
    }

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).expect("fixture path is valid")
    }

    /// Kotlin `page(id, path)` in DiscussionDbTest: every collection empty, the URL path is the file path.
    fn indexed_page(id: PageId, raw: &str) -> IndexedPage {
        let file = path(raw);
        let name = raw.rsplit('/').next().unwrap_or(raw);
        IndexedPage {
            id,
            root: RootName::PRIMARY,
            path: file.clone(),
            slug: name
                .rsplit_once('.')
                .map_or(name, |(stem, _)| stem)
                .to_owned(),
            url_path: Some(file),
            title: name.to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            markdown: String::new(),
            content_hash: format!("content-{id}"),
            commit: None,
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
        }
    }

    /// Kotlin `PageIndex(listOf(RootSection(ROOT, pages, emptyList(), emptySet())))`.
    fn snapshot(pages: Vec<IndexedPage>) -> PageIndex {
        let section = RootSection {
            root: RootName::PRIMARY,
            pages: pages.into_iter().map(Arc::new).collect(),
            folders: Vec::new(),
            assets: IndexSet::new(),
        };
        PageIndex::new(vec![section]).expect("fixture pages are unique")
    }

    /// Kotlin `saveRow` in DiscussionDbTest, as the row a store read returns, without the stamp `PageAttachment` never reads.
    fn discussion_row(
        id: DiscussionId,
        page_id: Option<PageId>,
        page_path: Option<TreePath>,
    ) -> DiscussionRow {
        let anchor_hash = format!("anchor-{id}");
        let starter_key = format!("starter-{id}");
        DiscussionRow {
            root: RootName::PRIMARY,
            id,
            state: "ok".to_owned(),
            reason: None,
            stamp: None,
            page_id,
            page_path,
            status: Some("open".to_owned()),
            anchor_kind: Some("quote".to_owned()),
            anchor_hash: Some(anchor_hash),
            starter_key: Some(starter_key),
            created: Some(1),
            updated: Some(2),
            comment_count: 1,
            starter_kind: None,
            starter_label: None,
            quote_preview: None,
        }
    }

    #[test]
    fn a_moved_page_never_hides_the_new_pages_discussions() {
        let mut rows: Vec<DiscussionRow> = (1..=200)
            .map(|n| {
                discussion_row(
                    discussion(n),
                    Some(page_id_of(10)),
                    Some(path("guide/old.md")),
                )
            })
            .collect();
        rows.push(discussion_row(
            discussion(201),
            Some(page_id_of(20)),
            Some(path("guide/old.md")),
        ));
        let store = fake(rows);
        let moved = indexed_page(page_id_of(10), "guide/new.md");
        let new_at_old_path = indexed_page(page_id_of(20), "guide/old.md");
        let index = snapshot(vec![moved.clone(), new_at_old_path.clone()]);

        let for_new = PageAttachment::rows(
            &store,
            &RootName::PRIMARY,
            &new_at_old_path,
            &index,
            None,
            200,
        )
        .expect("fake store reads");
        assert_eq!(
            for_new
                .rows
                .iter()
                .map(|row| row.id.clone())
                .collect::<Vec<_>>(),
            vec![discussion(201)]
        );
        assert_eq!(for_new.next, None);
        let for_moved = PageAttachment::rows(&store, &RootName::PRIMARY, &moved, &index, None, 200)
            .expect("fake store reads");
        assert_eq!(for_moved.rows.len(), 200);
    }

    #[test]
    fn a_page_lists_in_keyset_pages_of_200() {
        let page = indexed_page(page_id_of(1), "guide.md");
        let store = fake(
            (1..=250)
                .map(|n| discussion_row(discussion(n), Some(page.id), Some(page.path.clone())))
                .collect(),
        );
        let index = snapshot(vec![page.clone()]);

        let first = PageAttachment::rows(&store, &RootName::PRIMARY, &page, &index, None, 200)
            .expect("fake store reads");
        assert_eq!(first.rows.len(), 200);
        assert_eq!(first.next, first.rows.last().map(|row| row.id.clone()));
        let second = PageAttachment::rows(
            &store,
            &RootName::PRIMARY,
            &page,
            &index,
            first.next.as_ref(),
            200,
        )
        .expect("fake store reads");
        assert_eq!(second.rows.len(), 50);
        assert_eq!(second.next, None);
        let third = PageAttachment::rows(
            &store,
            &RootName::PRIMARY,
            &page,
            &index,
            second.rows.last().map(|row| &row.id),
            200,
        )
        .expect("fake store reads");
        assert_eq!(third.rows.len(), 0);
    }

    #[test]
    fn a_row_attaches_by_path_only_when_its_page_id_is_missing_or_dead() {
        let page = indexed_page(page_id_of(1), "guide.md");
        let index = snapshot(vec![page.clone(), indexed_page(page_id_of(2), "other.md")]);
        let store = fake(vec![
            discussion_row(discussion(1), None, Some(path("guide.md"))),
            discussion_row(discussion(2), Some(page_id_of(9)), Some(path("guide.md"))),
            discussion_row(discussion(3), Some(page_id_of(2)), Some(path("guide.md"))),
            discussion_row(
                discussion(4),
                Some(page_id_of(1)),
                Some(path("elsewhere.md")),
            ),
            discussion_row(discussion(5), None, Some(path("elsewhere.md"))),
        ]);

        let attached = PageAttachment::rows(&store, &RootName::PRIMARY, &page, &index, None, 200)
            .expect("fake store reads");
        assert_eq!(
            attached
                .rows
                .iter()
                .map(|row| row.id.clone())
                .collect::<Vec<_>>(),
            vec![discussion(1), discussion(2), discussion(4)]
        );
    }

    #[test]
    fn a_limit_that_fills_mid_batch_returns_the_last_kept_id() {
        let page = indexed_page(page_id_of(1), "guide.md");
        let index = snapshot(vec![page.clone(), indexed_page(page_id_of(2), "other.md")]);
        let store = fake(vec![
            discussion_row(discussion(1), Some(page_id_of(1)), Some(path("guide.md"))),
            discussion_row(discussion(2), Some(page_id_of(2)), Some(path("guide.md"))),
            discussion_row(discussion(3), Some(page_id_of(1)), Some(path("guide.md"))),
            discussion_row(discussion(4), Some(page_id_of(1)), Some(path("guide.md"))),
        ]);

        let paged = PageAttachment::rows(&store, &RootName::PRIMARY, &page, &index, None, 2)
            .expect("fake store reads");
        assert_eq!(
            paged
                .rows
                .iter()
                .map(|row| row.id.clone())
                .collect::<Vec<_>>(),
            vec![discussion(1), discussion(3)]
        );
        assert_eq!(paged.next, Some(discussion(3)));
    }

    #[test]
    fn a_store_failure_reaches_the_caller_as_err() {
        let page = indexed_page(page_id_of(1), "guide.md");
        let index = snapshot(vec![page.clone()]);
        let store = FakeRows {
            rows: Vec::new(),
            fail: true,
        };

        let error = PageAttachment::rows(&store, &RootName::PRIMARY, &page, &index, None, 1)
            .expect_err("the store fails");
        assert_eq!(error.to_string(), "EIO");
    }

    #[test]
    #[should_panic(expected = "Failed requirement.")]
    fn a_limit_of_zero_panics_with_the_kotlin_require_message() {
        let page = indexed_page(page_id_of(1), "guide.md");
        let index = snapshot(vec![page.clone()]);
        let _ = PageAttachment::rows(
            &fake(Vec::new()),
            &RootName::PRIMARY,
            &page,
            &index,
            None,
            0,
        );
    }

    #[test]
    #[should_panic(expected = "Failed requirement.")]
    fn a_limit_above_the_raw_batch_panics_with_the_kotlin_require_message() {
        let page = indexed_page(page_id_of(1), "guide.md");
        let index = snapshot(vec![page.clone()]);
        let _ = PageAttachment::rows(
            &fake(Vec::new()),
            &RootName::PRIMARY,
            &page,
            &index,
            None,
            201,
        );
    }
}
