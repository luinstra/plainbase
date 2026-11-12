//! Port of `server/src/main/kotlin/com/plainbase/domain/model/IdentityIssue.kt`.

use crate::content::TreePath;
use crate::page::PageId;
use crate::root::RootName;

/// A non-fatal identity-assignment anomaly recorded for the admin issues list and surfaced by `adopt` output.
/// An issue never blocks indexing: the page keeps a usable identity (its `id_map` entry or a freshly minted
/// UUIDv7), and the anomaly is recorded here instead of being silently honored.
///
/// The [`Kind`] set is append-only. One kind was added and later removed: per-root identity made it unconstructible
/// before any released build could write a row of it (ADR-0012), so no released data refers to it. The rule stands
/// unchanged for every kind that ever shipped. Each variant carries exactly the context an operator needs to act:
/// which root and paths collided, which id, and the patcher's rule-naming refusal message.
///
/// Every variant is root-qualified and a within-root fact: both paths of a two-path kind share the root. There is no
/// cross-root kind, because per-root identity (ADR-0012) makes the same id under two roots legal rather than an
/// anomaly.
///
/// Pure domain code: no framework type appears here.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IdentityIssue {
    DuplicateId(DuplicateId),
    PatchRefused(PatchRefused),
    RedirectConflict(RedirectConflict),
    PathCollision(PathCollision),
    PathSlugCollision(PathSlugCollision),
}

impl IdentityIssue {
    /// Kotlin `IdentityIssue.kind`: the variant's class.
    pub fn kind(&self) -> Kind {
        match self {
            IdentityIssue::DuplicateId(_) => Kind::DuplicateId,
            IdentityIssue::PatchRefused(_) => Kind::PatchRefused,
            IdentityIssue::RedirectConflict(_) => Kind::RedirectConflict,
            IdentityIssue::PathCollision(_) => Kind::PathCollision,
            IdentityIssue::PathSlugCollision(_) => Kind::PathSlugCollision,
        }
    }
}

/// The append-only set of identity-issue classes. The variant names are the Kotlin `Kind` constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    DuplicateId,
    PatchRefused,
    RedirectConflict,
    PathCollision,
    PathSlugCollision,
}

impl Kind {
    /// Declaration order, as Kotlin `Kind.entries`.
    pub const ENTRIES: [Kind; 5] = [
        Kind::DuplicateId,
        Kind::PatchRefused,
        Kind::RedirectConflict,
        Kind::PathCollision,
        Kind::PathSlugCollision,
    ];

    /// The Kotlin constant name. The identity-issue table stores this text, so it is a disk spelling.
    // hazard 13: Kotlin's compiler-generated enum `name` is what SqlDelightIdMapRepository.kt:212 writes and :275 reads
    // back through `Kind.valueOf`; these literals are those names, in declaration order.
    pub const fn name(self) -> &'static str {
        match self {
            Kind::DuplicateId => "DUPLICATE_ID",
            Kind::PatchRefused => "PATCH_REFUSED",
            Kind::RedirectConflict => "REDIRECT_CONFLICT",
            Kind::PathCollision => "PATH_COLLISION",
            Kind::PathSlugCollision => "PATH_SLUG_COLLISION",
        }
    }
}

/// Two paths under one `root` claim the same frontmatter `id` (a copied file). The previously bound `kept_path`
/// keeps the id; `reassigned_path` gets a fresh UUIDv7 (not materialized). "Older path keeps the id" is
/// operationalized as "previously-bound path keeps it", which is deterministic without Git or mtime.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DuplicateId {
    pub id: PageId,
    pub root: RootName,
    pub kept_path: TreePath,
    pub reassigned_path: TreePath,
}

/// The frontmatter patcher refused to materialize the id of `path` (under `root`). `message` is the patcher's
/// rule-naming refusal text, so `adopt` output tells the operator what to change. The page keeps its `id_map`
/// identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PatchRefused {
    pub root: RootName,
    pub path: TreePath,
    pub message: String,
}

/// A `redirect_from` alias conflicts with a live canonical path or another redirect within `root`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RedirectConflict {
    pub root: RootName,
    pub path: TreePath,
    pub message: String,
}

/// Two distinct on-disk names normalize to the same indexed `kept_path` (the NFC collision). `loser_raw_name` is
/// the excluded sibling's raw on-disk filename, kept verbatim: normalizing it (for example into a [`TreePath`])
/// would collapse it back into `kept_path`. The two names differ ONLY in raw bytes, and that difference is what
/// makes the issue actionable.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PathCollision {
    pub root: RootName,
    pub kept_path: TreePath,
    pub loser_raw_name: String,
}

/// Two sibling paths slugify to the same canonical URL segment. The raw-byte-order winner `kept_path` owns the URL;
/// `loser_path` is resolvable only by id (`url = null`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PathSlugCollision {
    pub root: RootName,
    pub kept_path: TreePath,
    pub loser_path: TreePath,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    fn root() -> RootName {
        RootName::require("notes").unwrap()
    }

    #[test]
    fn kind_names_are_the_kotlin_constants_in_declaration_order() {
        let names: Vec<&str> = Kind::ENTRIES.iter().map(|kind| kind.name()).collect();
        assert_eq!(
            names,
            [
                "DUPLICATE_ID",
                "PATCH_REFUSED",
                "REDIRECT_CONFLICT",
                "PATH_COLLISION",
                "PATH_SLUG_COLLISION",
            ]
        );
        assert_eq!(Kind::ENTRIES.len(), 5);
    }

    #[test]
    fn each_variant_reports_its_own_kind() {
        let collision = IdentityIssue::PathSlugCollision(PathSlugCollision {
            root: root(),
            kept_path: path("a.md"),
            loser_path: path("b.md"),
        });
        assert_eq!(collision.kind(), Kind::PathSlugCollision);
        let refused = IdentityIssue::PatchRefused(PatchRefused {
            root: root(),
            path: path("a.md"),
            message: "reason".to_owned(),
        });
        assert_eq!(refused.kind(), Kind::PatchRefused);
        assert_ne!(refused, collision);
    }

    #[test]
    fn a_path_collision_keeps_the_raw_loser_name_verbatim() {
        let raw = "re\u{0301}union.md".to_owned();
        let issue = PathCollision {
            root: root(),
            kept_path: path("r\u{00e9}union.md"),
            loser_raw_name: raw.clone(),
        };
        assert_eq!(issue.loser_raw_name, raw);
        assert_ne!(issue.loser_raw_name, issue.kept_path.value());
    }
}
