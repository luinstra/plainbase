//! Port of `server/src/main/kotlin/com/plainbase/domain/root/DetachedRoots.kt`.

use indexmap::IndexSet;

use crate::root::RootName;

/// The boot-time detached-root verdict (ADR-0011 D1/D15; synthesis: the data half of the rename-trap package,
/// the required-main validation being the config half). A DETACHED root is a name holding id_map bindings but
/// absent from the configured registry: its pages are unserved and its permalinks dormant until a root with the
/// same name returns (names are permanent identifiers).
///
/// Partial detachment is a WARN; a nonempty id_map whose roots are ENTIRELY disjoint from the configuration is
/// almost certainly a wrong DATA_DIR or a wholesale-rewritten roots block, so it is a FATAL refusal (D15): fail
/// closed, with remediation text that is config-first and never delete-the-database (the app DB also holds
/// users, sessions, tokens, roles, proposals, and the audit log).
#[derive(Debug)]
pub struct DetachedRoots;

/// The verdict of [`DetachedRoots::evaluate`]. Kotlin `DetachedRoots.Verdict`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// No detached bindings (including the empty id_map).
    Clean,

    /// Some bindings are detached (`roots`); serve continues with a WARN.
    Detached { roots: IndexSet<RootName> },

    /// EVERY binding is detached (`roots` nonempty): refuse to serve (D15).
    AllDetached { roots: IndexSet<RootName> },
}

impl DetachedRoots {
    /// Kotlin `evaluate`: `bound_roots - configured` in the order `bound_roots` holds it. The verdict is
    /// `AllDetached` when that difference is the whole bound set.
    pub fn evaluate(bound_roots: &IndexSet<RootName>, configured: &IndexSet<RootName>) -> Verdict {
        // hazard 3: Kotlin `boundRoots - configured` keeps `boundRoots` order in the verdict; the IndexSet keeps it too.
        let detached: IndexSet<RootName> = bound_roots
            .iter()
            .filter(|name| !configured.contains(*name))
            .cloned()
            .collect();
        if detached.is_empty() {
            Verdict::Clean
        } else if detached == *bound_roots {
            Verdict::AllDetached { roots: detached }
        } else {
            Verdict::Detached { roots: detached }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(raw: &[&str]) -> IndexSet<RootName> {
        raw.iter()
            .map(|name| RootName::require(name).unwrap())
            .collect()
    }

    #[test]
    fn empty_id_map_is_clean_fresh_install_first_boot() {
        assert_eq!(
            DetachedRoots::evaluate(&IndexSet::new(), &names(&["docs"])),
            Verdict::Clean
        );
    }

    #[test]
    fn every_bound_root_configured_is_clean() {
        assert_eq!(
            DetachedRoots::evaluate(&names(&["docs", "extra"]), &names(&["docs", "extra"])),
            Verdict::Clean
        );
    }

    #[test]
    fn a_proper_nonempty_difference_is_detached_warn_naming_only_the_detached_roots() {
        assert_eq!(
            DetachedRoots::evaluate(&names(&["docs", "gone"]), &names(&["docs"])),
            Verdict::Detached {
                roots: names(&["gone"])
            }
        );
    }

    #[test]
    fn a_nonempty_id_map_fully_disjoint_from_the_config_is_all_detached_fatal() {
        assert_eq!(
            DetachedRoots::evaluate(&names(&["gone", "extra"]), &names(&["docs"])),
            Verdict::AllDetached {
                roots: names(&["gone", "extra"])
            }
        );
    }

    #[test]
    fn the_synthesized_config_shape_main_bound_main_configured_is_clean_every_migrated_legacy_db() {
        // The Kotlin test's `main` is `RootName.PRIMARY`, which is `docs` in both trees.
        assert_eq!(
            DetachedRoots::evaluate(&names(&["docs"]), &names(&["docs"])),
            Verdict::Clean
        );
    }
}
