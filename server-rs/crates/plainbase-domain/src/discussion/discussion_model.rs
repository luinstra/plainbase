//! Discussion participants, statuses and page references.

use crate::content::TreePath;
use crate::page::PageId;
use crate::principal::SubjectKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthorKind {
    Human,
    Agent,
    Anonymous,
}

impl AuthorKind {
    /// Every kind, in declaration order.
    pub const ENTRIES: [AuthorKind; 3] =
        [AuthorKind::Human, AuthorKind::Agent, AuthorKind::Anonymous];

    pub fn wire(self) -> &'static str {
        match self {
            AuthorKind::Human => "human",
            AuthorKind::Agent => "agent",
            AuthorKind::Anonymous => "anonymous",
        }
    }
}

/// An identified discussion participant and the label shown to readers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Actor {
    pub subject: SubjectKey,
    pub label: String,
}

/// An actor paired with the kind of authorship they represent.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Author {
    pub actor: Actor,
    pub kind: AuthorKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiscussionStatus {
    Open,
    Resolved,
}

impl DiscussionStatus {
    /// Every status, in declaration order.
    pub const ENTRIES: [DiscussionStatus; 2] = [DiscussionStatus::Open, DiscussionStatus::Resolved];

    pub fn wire(self) -> &'static str {
        match self {
            DiscussionStatus::Open => "open",
            DiscussionStatus::Resolved => "resolved",
        }
    }
}

/// A page identity paired with its content-tree path.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PageRef {
    pub page_id: PageId,
    pub path: TreePath,
}
