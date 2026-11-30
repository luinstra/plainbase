//! Port of `server/src/main/kotlin/com/plainbase/domain/service/IndexInputs.kt`.

use indexmap::{IndexMap, IndexSet};

use crate::content::{ContentFile, ContentFolder, TreePath};
use crate::history::Commit;
use crate::model::IdentityIssue;
use crate::page::{Frontmatter, PageId};
use crate::root::RootName;
use crate::service::CanonicalUrlResult;

/// One page's in-flight state, with the original bytes and parsed frontmatter for snapshot assembly.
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
    // Preserve insertion order, as in the JVM server.
    pub assets: IndexSet<TreePath>,
    pub urls: CanonicalUrlResult,
    // Git history arrives in git-log order, not page order. The snapshot assembler only looks commits up
    // by path, so it does not observe iteration order; retain the provider's `last_commits` representation.
    pub commits: IndexMap<TreePath, Commit>,
    pub issues: Vec<IdentityIssue>,
    /// Whether the backend saw the whole tree (`ScanResult.complete`).
    pub complete: bool,
    /// True only when every selected Markdown candidate yielded bytes; used for a matching-root OBJECT_LIST proof.
    pub page_reads_complete: bool,
    /// Enumerated paths with `ContentRead.AbsenceUnknown`, retained in limbo.
    /// Confirmed absences clear `page_reads_complete` but do not enter this set.
    // Preserve insertion order, as in the JVM server.
    pub unread: IndexSet<TreePath>,
}

/// The resolved identity and whether the page carried its id in materialized frontmatter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Identity {
    pub id: PageId,
    pub materialized: bool,
}
