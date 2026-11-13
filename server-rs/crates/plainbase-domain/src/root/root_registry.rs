//! Port of `server/src/main/kotlin/com/plainbase/domain/root/RootRegistry.kt`.

use indexmap::IndexMap;

use crate::root::{Root, RootName};

/// The immutable topology snapshot: every configured root, built once at boot. Runtime AVAILABILITY is
/// deliberately NOT part of it: a root going unavailable mid-run is a separate atomic status (`RootAvailability`),
/// never a registry mutation.
///
/// `roots` preserves the order [`RootRegistry::of`] was given, which config parsing produces as origin-line-with-
/// name-tiebreak order (ADR-0011 D7), the deterministic contract SOURCE precedence inherits. Since per-root
/// identity (ADR-0012) that is ALL rank decides: it never awards an id to a root. It is NOT raw declaration order
/// in the two documented edge cases (same-line declarations, per-file line numbers under includes), so never
/// label it that.
#[derive(Debug)]
pub struct RootRegistry {
    roots: Vec<Root>,
    /// Index of the reserved primary root in `roots`. A construction-time GUARANTEE, not a runtime search: `of`
    /// resolves and validates it once, over the same snapshot `roots` holds. NOT necessarily `roots[0]`: the D7
    /// order is preserved verbatim and primary sits wherever config declared it, because `rank` (source
    /// precedence across roots) reads that order.
    primary: usize,
}

impl RootRegistry {
    /// The reserved primary root.
    pub fn primary(&self) -> &Root {
        &self.roots[self.primary]
    }

    /// Every root in D7 order, primary included.
    pub fn roots(&self) -> &[Root] {
        &self.roots
    }

    /// Every root except the primary, in D7 order. A partition of `roots`, NOT a reordering: `rank` still reads
    /// `roots`, where primary sits wherever config declared it. Exists so the per-root wiring folds over EXTRAS and
    /// primary's entry is constructed explicitly, instead of a fold re-selecting primary by name (the multi-root
    /// HistoryModule bug: primary's arm short-circuited to a single that had drifted mode-blind).
    ///
    /// Partitions through [`RootRegistry::is_primary`], so this file compares primary's name in exactly ONE place.
    pub fn extras(&self) -> impl Iterator<Item = &Root> + '_ {
        self.roots.iter().filter(|root| !self.is_primary(root))
    }

    /// The root registered under `name`, if any.
    // hazard 3: Kotlin keeps a name-keyed map for lookups only and never iterates it, so a scan of `roots`
    // answers the same. Names are unique by construction (`of` rejects duplicates).
    pub fn by_name(&self, name: &RootName) -> Option<&Root> {
        self.roots.iter().find(|root| root.name == *name)
    }

    /// Whether `root` is the primary, ANSWERED BY THE MODEL. Expects a member of `roots`: the check is by NAME, so a
    /// `Root` built outside this registry and named like the primary answers true. Comparing names rather than
    /// instances is deliberate, since `Root` is a value type and identity would pin callers to the snapshot's
    /// object for no gain.
    ///
    /// Exists for the wire projection (`TreeJsonCache` emits `RootTreeDto.primary`), which must report
    /// primary-ness and cannot use the remedy that `RootWiringArchitectureTest` prescribes for primary checks:
    /// `listOf(primary) + extras` reorders the roots, and the architecture test bans that. So the projection asks
    /// the model instead.
    ///
    /// **This does NOT make the architecture test's ban self-enforcing, and an earlier draft of this KDoc claimed
    /// it did.** The ban survives because its regexes require a QUALIFIED `x.primary.name` receiver, which the
    /// unqualified comparison here (and in `extras`, which predates it) never had. What DOES constrain this method
    /// is that its call sites are ledgered by `RootWiringArchitectureTest`, because a per-root fold branching on it
    /// would re-spell the HistoryModule bug in a shape the regexes cannot see.
    pub fn is_primary(&self, root: &Root) -> bool {
        root.name == self.primary().name
    }

    /// `name`'s D7 rank in `roots`, or `None` when it is unregistered. `None` sorts before every registered root,
    /// which is the order the Kotlin `-1` sentinel gave. This is the deterministic order SOURCE precedence inherits
    /// (ADR-0012). It settles which root's copy a pass reads first, NEVER which root owns an id: the same id under two
    /// roots is two pages. ONE definition, consumed by `IndexBuilder`, `AdoptionPass` and `PageRootResolver`'s
    /// candidate order (NOT by `PageIdentityService`, which takes no rank). Two inlined copies could drift and split
    /// the ordering contract.
    pub fn rank(&self, name: &RootName) -> Option<usize> {
        self.roots.iter().position(|root| root.name == *name)
    }

    /// Builds a registry over `roots`, validated once: the primary is resolved HERE, so every accessor downstream
    /// reads one canonical snapshot. The distinct-names check is defense for programmatic construction only: HOCON
    /// merges duplicate keys field-wise at parse, so the config path can never produce duplicates.
    ///
    /// The Kotlin `of` copied its argument, so the caller's list could change afterwards without touching the
    /// registry. Taking the `Vec` by value gives the same guarantee.
    // hazard 11: Kotlin throws IllegalArgumentException (`require`, and `requireNotNull` for the primary). Every
    // Kotlin caller passes a `RootsConfig.list` (ReindexCommand.kt:176, AdoptCommand.kt:148,
    // RootBootPreparation.kt:46, AdminCommand.kt:259-260), and `RootsConfig.of` (RootsConfig.kt:36-41) already
    // requires a `docs` root and distinct names behind a private constructor and copy, so no caller reaches this
    // Err; it guards direct construction. Where it would surface: ReindexCommand.kt:109-121 and AdminCommand.kt:86-96
    // contain it in `runCatching` (logged, exit 1). RootBootPreparation.kt:46 runs under `prepareRootBootInputs`.
    // From Application.kt:235, `runOwnedServer` retains it at :527 and rethrows it at :555 after cleanup, and
    // `runServer` rethrows it at :162-163; DesktopServeCommand.kt:139 contains that as `desktop-serve: <message>`
    // with exit 1, ManagedChildCommand.kt:27 as exit 1, and `serve()` (Application.kt:137) does not catch it. From
    // Application.kt:877 (`bootGateFor`, before the try at :882), the RootCommand.kt:396-397 calls are contained by
    // `runControlled` (RootCommand.kt:88-98, logged, exit 1); InstallationRecords.kt:136 and ProvisionCandidate.kt:107
    // were not traced. AdoptCommand.kt:148 has no matching catch (:127 catches ProvisionRefusal only) and
    // Application.kt:117 calls `runAsMain` unwrapped.
    pub fn of(roots: Vec<Root>) -> Result<RootRegistry, RootRegistryError> {
        // hazard 3: Kotlin `groupBy` keeps first-appearance order for its keys, and the message lists the duplicates
        // in that order. An IndexMap keeps the same order.
        let mut counts: IndexMap<&RootName, usize> = IndexMap::new();
        for root in &roots {
            *counts.entry(&root.name).or_insert(0) += 1;
        }
        let duplicates: Vec<RootName> = counts
            .iter()
            .filter(|(_, count)| **count > 1)
            .map(|(name, _)| (*name).clone())
            .collect();
        if !duplicates.is_empty() {
            return Err(RootRegistryError::DuplicateNames(duplicates));
        }
        let primary = roots
            .iter()
            .position(|root| root.name == RootName::PRIMARY)
            .ok_or(RootRegistryError::MissingPrimary)?;
        Ok(RootRegistry { roots, primary })
    }
}

/// Why [`RootRegistry::of`] refused its roots. The messages are the Kotlin `require` and `requireNotNull` messages.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RootRegistryError {
    #[error("duplicate root name(s): {}", names_list(.0))]
    DuplicateNames(Vec<RootName>),
    #[error("a root named '{}' is required (the reserved primary)", RootName::PRIMARY.value())]
    MissingPrimary,
}

fn names_list(names: &[RootName]) -> String {
    names
        .iter()
        .map(RootName::value)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn root(name: &str) -> Root {
        Root {
            name: RootName::require(name).unwrap(),
            backend: crate::root::RootBackend::Local {
                path: PathBuf::from(format!("/roots/{name}")),
            },
            editable: false,
            history: crate::root::HistoryMode::Off,
            display_name: None,
            includes: None,
            excludes: Vec::new(),
            folder_labels: IndexMap::new(),
            discussions_enabled: true,
        }
    }

    fn names(roots: &[&Root]) -> Vec<String> {
        roots
            .iter()
            .map(|root| root.name.value().to_owned())
            .collect()
    }

    #[test]
    fn a_root_named_main_is_required() {
        let failure = RootRegistry::of(vec![root("extra")])
            .err()
            .unwrap()
            .to_string();
        assert!(failure.contains("docs"), "{failure}");
    }

    #[test]
    fn duplicate_names_are_rejected_naming_the_duplicates() {
        let error = RootRegistry::of(vec![root("docs"), root("extra"), root("extra")])
            .err()
            .unwrap();
        let message = error.to_string();
        assert!(message.contains("duplicate root name"), "{message}");
        assert!(message.contains("extra"), "{message}");
        assert_eq!(
            error,
            RootRegistryError::DuplicateNames(vec![RootName::require("extra").unwrap()])
        );
    }

    #[test]
    fn duplicate_names_are_reported_in_first_appearance_order() {
        // Kotlin `groupBy` keys are in first-appearance order: `b` appears before `a`'s second occurrence.
        let error = RootRegistry::of(vec![
            root("docs"),
            root("bee"),
            root("ace"),
            root("bee"),
            root("ace"),
        ])
        .err()
        .unwrap();
        assert_eq!(error.to_string(), "duplicate root name(s): bee, ace");
    }

    #[test]
    fn the_given_order_is_preserved_verbatim_and_primary_resolves() {
        let given = vec![root("zeta"), root("docs"), root("alpha")];
        let registry = RootRegistry::of(given.clone()).unwrap();
        assert_eq!(registry.roots(), given.as_slice());
        assert_eq!(registry.primary(), &given[1]);
    }

    #[test]
    fn a_caller_held_mutable_list_cannot_mutate_the_registry() {
        let mut given = vec![root("docs"), root("extra")];
        let registry = RootRegistry::of(given.clone()).unwrap();
        given.remove(1);
        assert_eq!(
            names(&registry.roots().iter().collect::<Vec<_>>()),
            ["docs", "extra"]
        );
    }

    #[test]
    fn by_name_resolves_a_present_root_and_misses_an_absent_one() {
        let registry = RootRegistry::of(vec![root("docs"), root("extra")]).unwrap();
        assert_eq!(
            registry
                .by_name(&RootName::require("extra").unwrap())
                .map(|root| &root.name),
            Some(&RootName::require("extra").unwrap())
        );
        assert_eq!(
            registry
                .by_name(&RootName::require("absent").unwrap())
                .map(|root| &root.name),
            None
        );
    }

    #[test]
    fn extras_is_a_partition_of_roots_in_d7_order_never_a_reordering_primary_keeps_its_declared_rank()
     {
        let registry = RootRegistry::of(vec![root("zeta"), root("docs"), root("alpha")]).unwrap();
        assert_eq!(
            names(&registry.extras().collect::<Vec<_>>()),
            ["zeta", "alpha"]
        );
        assert_eq!(
            names(&registry.roots().iter().collect::<Vec<_>>()),
            ["zeta", "docs", "alpha"]
        );
        // Not 0: the primary is a typed accessor, not a promotion.
        assert_eq!(registry.rank(&RootName::PRIMARY), Some(1));
    }

    #[test]
    fn of_snapshots_the_callers_list_mutating_it_afterwards_cannot_desync_roots_primary_extras_or_rank()
     {
        let mut declared = vec![root("zeta"), root("docs")];
        let registry = RootRegistry::of(declared.clone()).unwrap();
        declared.push(root("alpha"));
        declared.remove(0);
        assert_eq!(
            names(&registry.roots().iter().collect::<Vec<_>>()),
            ["zeta", "docs"]
        );
        assert_eq!(registry.primary().name, RootName::PRIMARY);
        assert_eq!(names(&registry.extras().collect::<Vec<_>>()), ["zeta"]);
        assert_eq!(registry.rank(&RootName::PRIMARY), Some(1));
    }

    #[test]
    fn an_unregistered_name_has_no_rank_and_sorts_before_every_registered_root() {
        let registry = RootRegistry::of(vec![root("docs"), root("extra")]).unwrap();
        let absent = RootName::require("absent").unwrap();
        assert_eq!(registry.rank(&absent), None);
        assert!(registry.rank(&absent) < registry.rank(&RootName::PRIMARY));
    }

    #[test]
    fn is_primary_compares_names_not_instances() {
        let registry = RootRegistry::of(vec![root("docs"), root("extra")]).unwrap();
        let detached_copy = root("docs");
        assert!(registry.is_primary(&detached_copy));
        assert!(!registry.is_primary(&root("extra")));
    }
}
