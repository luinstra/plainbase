//! Port of `server/src/main/kotlin/com/plainbase/domain/service/IndexInputs.kt`.

use indexmap::{IndexMap, IndexSet};

use crate::content::{ContentFile, ContentFolder, TreePath};
use crate::history::Commit;
use crate::model::IdentityIssue;
use crate::page::{Frontmatter, PageId};
use crate::root::RootName;
use crate::service::CanonicalUrlResult;

/// One page's in-flight state: read once, frontmatter parsed once, bytes kept for the single render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub file: ContentFile,
    pub bytes: Vec<u8>,
    pub frontmatter: Frontmatter,
}

/// One source's materialized result. Scan and URL issues stay buffered until all sources return, so an abandoned scan
/// leaves no persisted issues. Incomplete results participate; `None` from `IndexSourceReader::read` means the source
/// was skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceScan {
    pub root: RootName,
    pub drafts: Vec<Draft>,
    pub folders: Vec<ContentFolder>,
    // hazard 3: insertion-ordered, as the Kotlin `toSet()` it is built from (a LinkedHashSet).
    pub assets: IndexSet<TreePath>,
    pub urls: CanonicalUrlResult,
    // hazard 3: Kotlin's git provider fills a LinkedHashMap in git-log order, not page order. Its only reader
    // (IndexSnapshotAssembler.kt:80) looks a page up by path, so no order is observed; the type follows `last_commits`.
    pub commits: IndexMap<TreePath, Commit>,
    pub issues: Vec<IdentityIssue>,
    /// Whether the backend saw the whole tree (`ScanResult.complete`).
    pub complete: bool,
    /// True only when every selected Markdown candidate yielded bytes; used for a matching-root OBJECT_LIST proof.
    pub page_reads_complete: bool,
    /// Enumerated paths with `ContentRead.AbsenceUnknown`, retained in limbo.
    /// Confirmed absences clear `page_reads_complete` but do not enter this set.
    // hazard 3: insertion-ordered, as the Kotlin `mutableSetOf()` it is filled from (a LinkedHashSet).
    pub unread: IndexSet<TreePath>,
}

/// The resolved identity and whether the page carried its id in materialized frontmatter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Identity {
    pub id: PageId,
    pub materialized: bool,
}
