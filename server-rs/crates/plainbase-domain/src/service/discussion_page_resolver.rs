//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionPageResolver.kt`.

use std::sync::Arc;

use crate::content::{ContentRead, TreePath};
use crate::page::{IndexedPage, PageId, PageIndex};
use crate::root::{RootAvailability, RootName, RootedPageId, RootedPath};
use crate::service::{AbsenceClassifier, DiscussionSyncState, ServiceError};

/// Where a discussion's page stands: served from the snapshot, unavailable, or gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscussionPageResolution {
    /// The root or the page's binding is in doubt, so the discussion cannot be answered yet.
    Unavailable,
    /// Neither the id nor the path is in the snapshot, and neither is bound or in limbo: the page is confirmed gone.
    Orphaned,
    Found {
        page: Arc<IndexedPage>,
        matched: Match,
    },
}

/// How a page was found: by its id, or by the path a discussion recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    ById,
    ByPath,
}

/// Answers "where is this discussion's page now?" over the published snapshot, the sync state, the availability holder
/// and the absence classifier.
#[derive(Debug)]
pub struct DiscussionPageResolver {
    sync: Arc<DiscussionSyncState>,
    availability: Arc<RootAvailability>,
    absence: Arc<AbsenceClassifier>,
}

impl DiscussionPageResolver {
    pub fn new(
        sync: Arc<DiscussionSyncState>,
        availability: Arc<RootAvailability>,
        absence: Arc<AbsenceClassifier>,
    ) -> Self {
        Self {
            sync,
            availability,
            absence,
        }
    }

    /// Resolves `page_id` (with `page_path` as the fallback) in `root` against `snapshot`.
    ///
    /// Scope refusals and id map failures reach the request catch-all as `Internal`.
    pub fn resolve(
        &self,
        root: &RootName,
        page_id: PageId,
        page_path: Option<&TreePath>,
        snapshot: &PageIndex,
    ) -> Result<DiscussionPageResolution, ServiceError> {
        self.sync
            .current(root)
            .map_err(|failure| ServiceError::Internal(Box::new(failure)))?;
        if !self.availability.current().is_available(root) {
            return Ok(DiscussionPageResolution::Unavailable);
        }
        let rooted = RootedPageId {
            root: root.clone(),
            id: page_id,
        };
        if let Some(page) = snapshot.page_at(&rooted) {
            return Ok(DiscussionPageResolution::Found {
                page: Arc::clone(page),
                matched: Match::ById,
            });
        }
        let rooted_path = page_path.map(|path| RootedPath {
            root: root.clone(),
            path: path.clone(),
        });
        let by_path = rooted_path
            .as_ref()
            .and_then(|rooted| snapshot.by_path().get(rooted));
        if let Some(page) = by_path {
            return Ok(DiscussionPageResolution::Found {
                page: Arc::clone(page),
                matched: Match::ByPath,
            });
        }
        // Id-map failures from either absence lookup propagate through the read projection, root-list callbacks
        // and guarded discussion facade. HTTP answers its catch-all 500; MCP answers `internal`.
        let id_absence = self.absence.absence_of_id(root, page_id)?;
        let path_absence = match &rooted_path {
            Some(rooted) => self.absence.absence_at(rooted)?,
            None => ContentRead::ConfirmedAbsent,
        };
        if matches!(id_absence, ContentRead::ConfirmedAbsent)
            && matches!(path_absence, ContentRead::ConfirmedAbsent)
        {
            Ok(DiscussionPageResolution::Orphaned)
        } else {
            Ok(DiscussionPageResolution::Unavailable)
        }
    }
}

#[cfg(test)]
mod tests {
    use indexmap::{IndexMap, IndexSet};

    use super::*;
    use crate::content::ContentPathPolicy;
    use crate::kt;
    use crate::page::{Frontmatter, RootSection};
    use crate::repository::{IdMapRepository, Supersession};
    use crate::root::UnavailableCause;
    use crate::service::absence_classifier::tests::MemIdMap;

    // The in-crate resolver tests use `MemIdMap` and the availability holder. The testkit limbo test
    // uses the shared app DB to exercise binding retirement.

    fn docs() -> RootName {
        RootName::require("docs").expect("valid root")
    }

    fn extra() -> RootName {
        RootName::require("extra").expect("valid root")
    }

    fn page_id(value: u32) -> PageId {
        PageId::require(&format!("01900000-0000-4000-8000-{value:012x}")).expect("valid id")
    }

    fn path(text: &str) -> TreePath {
        TreePath::require(text).expect("valid path")
    }

    fn page(root: RootName, id: PageId, text: &str) -> Arc<IndexedPage> {
        let file = text
            .rsplit('/')
            .next()
            .expect("split yields a last segment");
        Arc::new(IndexedPage {
            id,
            root,
            path: path(text),
            slug: file
                .rsplit_once('.')
                .map_or(file, |(stem, _)| stem)
                .to_owned(),
            url_path: Some(path(text)),
            title: text.to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            markdown: String::new(),
            content_hash: format!("hash-{}", id.value()),
            commit: None,
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
        })
    }

    fn section(root: RootName, pages: Vec<Arc<IndexedPage>>) -> RootSection {
        RootSection {
            root,
            pages,
            folders: Vec::new(),
            assets: IndexSet::new(),
        }
    }

    fn snapshot(sections: Vec<RootSection>) -> PageIndex {
        PageIndex::new(sections).expect("valid snapshot")
    }

    fn available() -> Arc<RootAvailability> {
        Arc::new(RootAvailability::new(Arc::new(kt::SystemClock)))
    }

    /// Kotlin's `testPolicies()`: both scope roots allow every path.
    fn test_policies() -> IndexMap<RootName, Arc<ContentPathPolicy>> {
        IndexMap::from([
            (docs(), ContentPathPolicy::all()),
            (extra(), ContentPathPolicy::all()),
        ])
    }

    fn resolver(
        availability: Arc<RootAvailability>,
        id_map: Arc<dyn IdMapRepository>,
        policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    ) -> DiscussionPageResolver {
        DiscussionPageResolver::new(
            Arc::new(DiscussionSyncState::new([docs(), extra()])),
            availability,
            Arc::new(AbsenceClassifier::new(id_map, policies)),
        )
    }

    #[test]
    fn resolution_goldens() {
        let existing = page(docs(), page_id(1), "guide/existing.md");
        let replacement = page(docs(), page_id(2), "guide/renamed.md");
        let snapshot = snapshot(vec![section(
            docs(),
            vec![existing.clone(), replacement.clone()],
        )]);
        // Kotlin's one-argument `AbsenceClassifier(idMap)` uses `allowAllPolicies()`, which covers only the primary root.
        let resolver = resolver(
            available(),
            Arc::new(MemIdMap::default()),
            IndexMap::from([(RootName::PRIMARY, ContentPathPolicy::all())]),
        );

        assert_eq!(
            resolver
                .resolve(&docs(), existing.id, Some(&existing.path), &snapshot)
                .expect("no store failure"),
            DiscussionPageResolution::Found {
                page: existing.clone(),
                matched: Match::ById,
            }
        );
        assert_eq!(
            resolver
                .resolve(&docs(), page_id(3), Some(&replacement.path), &snapshot)
                .expect("no store failure"),
            DiscussionPageResolution::Found {
                page: replacement,
                matched: Match::ByPath,
            }
        );
        assert_eq!(
            resolver
                .resolve(&docs(), page_id(4), None, &snapshot)
                .expect("no store failure"),
            DiscussionPageResolution::Orphaned
        );
    }

    #[test]
    fn root_down_is_unavailable() {
        let availability = available();
        availability.mark_unavailable(&docs(), UnavailableCause::Vanished);
        let resolver = resolver(availability, Arc::new(MemIdMap::default()), test_policies());

        assert_eq!(
            resolver
                .resolve(&docs(), page_id(6), None, &snapshot(Vec::new()))
                .expect("no store failure"),
            DiscussionPageResolution::Unavailable
        );
    }

    #[test]
    fn resolution_is_keyed_per_root() {
        let page = page(extra(), page_id(7), "guide/extra.md");
        let snapshot = snapshot(vec![section(extra(), vec![page.clone()])]);
        let resolver = resolver(available(), Arc::new(MemIdMap::default()), test_policies());

        assert_eq!(
            resolver
                .resolve(&docs(), page_id(7), Some(&page.path), &snapshot)
                .expect("no store failure"),
            DiscussionPageResolution::Orphaned
        );
        assert_eq!(
            resolver
                .resolve(&extra(), page_id(7), Some(&page.path), &snapshot)
                .expect("no store failure"),
            DiscussionPageResolution::Found {
                page,
                matched: Match::ById,
            }
        );
    }

    #[test]
    fn a_non_scope_root_is_refused() {
        let archive = RootName::require("archive").expect("valid root");
        let resolver = resolver(available(), Arc::new(MemIdMap::default()), test_policies());
        let snapshot = snapshot(Vec::new());

        let failure = resolver
            .resolve(&archive, page_id(9), None, &snapshot)
            .unwrap_err();
        assert_eq!(failure.to_string(), "not a discussion root: archive");
    }

    #[test]
    fn an_unscoped_page_resolution_preserves_the_typed_scope_refusal() {
        use crate::service::DiscussionSyncStateError;

        let archive = RootName::require("archive").unwrap();
        let resolver = resolver(
            available(),
            Arc::new(MemIdMap::failing("id map must not run")),
            test_policies(),
        );
        let failure = resolver
            .resolve(&archive, page_id(9), None, &snapshot(Vec::new()))
            .unwrap_err();
        let ServiceError::Internal(cause) = failure else {
            panic!("expected an internal error");
        };
        assert_eq!(
            cause.downcast_ref::<DiscussionSyncStateError>(),
            Some(&DiscussionSyncStateError::NotADiscussionRoot(archive))
        );
    }

    #[test]
    fn an_id_map_failure_never_resolves_to_orphaned() {
        let resolver = resolver(
            available(),
            Arc::new(MemIdMap::failing("id map unavailable")),
            test_policies(),
        );

        let failure = resolver
            .resolve(&docs(), page_id(8), None, &snapshot(Vec::new()))
            .expect_err("an id map failure is not a resolution");
        assert!(matches!(failure, ServiceError::Internal(_)));
        assert_eq!(failure.to_string(), "id map unavailable");
    }

    // This covers the assertions before retirement, when the old path is still bound and the page
    // is missing from the snapshot. The testkit limbo test also checks the result after retirement.
    #[test]
    fn a_bound_page_missing_from_the_snapshot_is_unavailable_not_orphaned() {
        let id_map = Arc::new(MemIdMap::default());
        let old_path = path("guide/old.md");
        id_map
            .bind(
                &RootedPath {
                    root: docs(),
                    path: old_path.clone(),
                },
                page_id(5),
                true,
                &Supersession::none(),
            )
            .expect("the fake binds");
        let resolver = resolver(available(), id_map, test_policies());
        let empty = snapshot(Vec::new());

        assert_eq!(
            resolver
                .resolve(&docs(), page_id(5), None, &empty)
                .expect("no store failure"),
            DiscussionPageResolution::Unavailable
        );
        assert_eq!(
            resolver
                .resolve(&docs(), page_id(5), Some(&old_path), &empty)
                .expect("no store failure"),
            DiscussionPageResolution::Unavailable
        );
    }
}
