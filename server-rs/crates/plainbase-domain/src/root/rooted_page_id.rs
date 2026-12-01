//! Port of `server/src/main/kotlin/com/plainbase/domain/root/RootedPageId.kt`.

use crate::page::PageId;
use crate::root::{RootName, ServerTopLevel};

/// A page's real identity under multi-root: the [`PageId`] qualified by the `root` that holds it (ADR-0012),
/// sibling of [`crate::root::RootedPath`] and `BindingRef` (pure domain).
///
/// Used wherever the pair travels as a VALUE (snapshot keys, retirement sets, permalink targets), so there is ONE
/// type to key on. It is deliberately NOT universal at the seams: several signatures still take `root` and `id`
/// separately, and the bare-ID read entrypoints (`ReadFacade.pageById`/`pageHtml`/`validateLinks`/`pageMetadata`,
/// whose `?root=` is optional) take a NULLABLE root this type cannot express. A page's own identity value is
/// `IndexedPage.rooted`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RootedPageId {
    pub root: RootName,
    pub id: PageId,
}

impl RootedPageId {
    /// The permanent ID permalink (the durability layer of the permalink design). One definition, owned by [`Permalink`].
    pub fn permalink(&self) -> String {
        Permalink::of(&self.root, self.id)
    }
}

/// The ONE definition of a page's permalink string. [`Permalink::of`] is the sole constructor: the indexed page,
/// the create-identity fallback, and the alias-target arm all route through it, so the format lives in a single place.
///
/// The owning root SHAPES the string (per-root identity, ADR-0012): every permalink is the rooted `/p/{root}/{id}`,
/// so two roots holding the same id emit DIFFERENT permalinks. [`RootName`] is a validated slug and [`PageId`] is
/// canonical lowercase UUID text, so neither segment needs escaping.
#[derive(Debug)]
pub struct Permalink;

impl Permalink {
    pub fn of(root: &RootName, id: PageId) -> String {
        format!(
            "/{}/{}/{}",
            ServerTopLevel::PERMALINK,
            root.value(),
            id.value()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANONICAL: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

    #[test]
    fn permalink_is_the_rooted_p_root_id_form() {
        let id = PageId::require(CANONICAL).unwrap();
        assert_eq!(
            RootedPageId {
                root: RootName::PRIMARY,
                id
            }
            .permalink(),
            format!("/p/docs/{}", id.value())
        );
        assert_eq!(
            Permalink::of(&RootName::PRIMARY, id),
            format!("/p/docs/{}", id.value())
        );
    }

    #[test]
    fn two_roots_holding_the_same_id_emit_different_permalinks() {
        let id = PageId::require(CANONICAL).unwrap();
        let notes = RootName::require("notes").unwrap();
        let notes_permalink = RootedPageId {
            root: notes.clone(),
            id,
        }
        .permalink();
        assert_eq!(notes_permalink, format!("/p/notes/{}", id.value()));
        let primary_permalink = RootedPageId {
            root: RootName::PRIMARY,
            id,
        }
        .permalink();
        assert_ne!(notes_permalink, primary_permalink);
    }
}
