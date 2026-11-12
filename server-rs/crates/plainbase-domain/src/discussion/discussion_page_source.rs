//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionPageSource.kt`.

use crate::content::ContentRead;
use crate::discussion::PageRef;
use crate::root::RootName;
use crate::service::ServiceError;

/// Reads the current page selected by its stable page ID through the index and content-read policy.
/// Implementations never resolve a page from the marker's stored `page_path`.
// hazard 11: Kotlin's one implementation (DiscussionModule.kt:94-99) throws `AbsenceUnverified` from
// `requireVerifiedAbsence` and passes on `AbsenceClassifier.read`'s failures; here they are `ServiceError`'s
// `AbsenceUnverified` and `Internal` (and `RootUnavailable` cannot arise: a downed root is `Ok(ContentRead::RootDown)`).
// DiscussionWriter.kt:161 and :326 call it outside any catch, so the failure leaves `write` for the guarded facade's
// funnel (503 `absence_unverified`, or the catch-all 500).
pub trait DiscussionPageSource: Send + Sync {
    fn read(&self, root: &RootName, page: &PageRef) -> Result<ContentRead, ServiceError>;
}

/// Kotlin declares this port a `fun interface`, so a closure can stand in for a page source.
impl<F: Fn(&RootName, &PageRef) -> Result<ContentRead, ServiceError> + Send + Sync>
    DiscussionPageSource for F
{
    fn read(&self, root: &RootName, page: &PageRef) -> Result<ContentRead, ServiceError> {
        self(root, page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::TreePath;
    use crate::page::PageId;
    use crate::service::AbsenceUnverified;

    // Not in the Kotlin suite. A closure is a page source, and its failure reaches the caller unchanged.
    #[test]
    fn a_closure_is_a_page_source_and_its_failure_reaches_the_caller() {
        let page = PageRef {
            page_id: PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap(),
            path: TreePath::require("guide.md").unwrap(),
        };
        let bytes = |_: &RootName, _: &PageRef| Ok(ContentRead::Bytes(b"# Guide\n".to_vec()));
        assert_eq!(
            bytes.read(&RootName::PRIMARY, &page).unwrap(),
            ContentRead::Bytes(b"# Guide\n".to_vec())
        );
        let unverified = |root: &RootName, page: &PageRef| -> Result<ContentRead, ServiceError> {
            Err(AbsenceUnverified {
                root: root.clone(),
                subject: page.page_id.value(),
            }
            .into())
        };
        let source: &dyn DiscussionPageSource = &unverified;
        assert!(matches!(
            source.read(&RootName::PRIMARY, &page),
            Err(ServiceError::AbsenceUnverified(absence)) if absence.root == RootName::PRIMARY
        ));
    }
}
