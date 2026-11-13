//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/RootsConfig.kt`.

use std::path::Path;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::root::{HistoryMode, ReservedSegments, Root, RootBackend, RootName};

use crate::{StorageBackend, StorageConfig};

/// Where the root topology came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootsOrigin {
    Synthesized,
    Explicit,
}

/// Ordered topology and managed-file provenance. The list stays private so validation cannot be bypassed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootsConfig {
    list: Vec<Root>,
    pub origin: RootsOrigin,
    pub primary_declared: bool,
    // hazard 3: Kotlin's managed set retains insertion order.
    pub managed: IndexSet<RootName>,
}

impl RootsConfig {
    /// Owns the root list and validates construction-time invariants.
    pub fn of(
        list: Vec<Root>,
        origin: RootsOrigin,
        primary_declared: bool,
        managed: IndexSet<RootName>,
    ) -> Result<Self, RootsConfigError> {
        if !list.iter().any(|root| root.name == RootName::PRIMARY) {
            return Err(RootsConfigError::MissingPrimary);
        }
        // Report duplicate names in first-appearance order, not second-occurrence order.
        let mut counts = IndexMap::<&RootName, usize>::new();
        for root in &list {
            *counts.entry(&root.name).or_default() += 1;
        }
        let duplicates: Vec<_> = counts
            .into_iter()
            .filter(|(_, count)| *count > 1)
            .map(|(name, _)| name.value())
            .collect();
        if !duplicates.is_empty() {
            return Err(RootsConfigError::DuplicateNames {
                names: duplicates.join(", "),
            });
        }
        let reserved: Vec<_> = list
            .iter()
            .filter(|root| ReservedSegments::is_reserved(&root.name))
            .map(|root| root.name.value())
            .collect();
        if !reserved.is_empty() {
            return Err(RootsConfigError::ReservedNames {
                names: reserved.join(", "),
            });
        }
        Ok(Self {
            list,
            origin,
            primary_declared,
            managed,
        })
    }

    pub fn list(&self) -> &[Root] {
        &self.list
    }

    pub fn primary(&self) -> &Root {
        self.list
            .iter()
            .find(|root| root.name == RootName::PRIMARY)
            .expect("validated roots contain docs")
    }

    pub fn extras(&self) -> impl Iterator<Item = &Root> {
        self.list
            .iter()
            .filter(|root| root.name != RootName::PRIMARY)
    }

    /// Synthesizes the legacy primary root from normalized content/storage values.
    pub fn synthesized(content_dir: &Path, storage: &StorageConfig) -> Self {
        // hazard 10: Preserve the declared local path; domain RootBackend owns its PathBuf equality semantics.
        let backend = match storage.backend {
            StorageBackend::Local => RootBackend::Local {
                path: content_dir.to_owned(),
            },
            StorageBackend::Object => RootBackend::Object {
                bucket: storage.bucket.clone().unwrap_or_default(),
                prefix: storage.prefix.clone(),
            },
        };
        Self::of(
            vec![Root::new(
                RootName::PRIMARY,
                backend,
                true,
                HistoryMode::Auto,
            )],
            RootsOrigin::Synthesized,
            false,
            IndexSet::new(),
        )
        .expect("the synthesized docs root satisfies topology invariants")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RootsConfigError {
    #[error(
        "no 'docs' root in the roots list (parse and synthesis both guarantee one; a directly-constructed RootsConfig must include it)"
    )]
    MissingPrimary,
    #[error("duplicate root name(s): {names}")]
    DuplicateNames { names: String },
    #[error("reserved root name(s): {names}")]
    ReservedNames { names: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_input_catalog::oracle;

    fn root(name: &str) -> Root {
        Root::new(
            RootName::require(name).unwrap(),
            RootBackend::Local {
                path: Path::new("/roots").join(name),
            },
            true,
            HistoryMode::Off,
        )
    }

    #[test]
    fn of_reuses_the_owned_list_and_extras_preserve_order_around_primary() {
        let declared = vec![root("zeta"), root("docs"), root("alpha")];
        let allocation = declared.as_ptr();
        let roots =
            RootsConfig::of(declared, RootsOrigin::Explicit, true, IndexSet::new()).unwrap();
        assert_eq!(roots.list().as_ptr(), allocation);
        assert_eq!(
            roots
                .extras()
                .map(|root| root.name.value())
                .collect::<Vec<_>>(),
            ["zeta", "alpha"]
        );
    }

    #[test]
    fn of_snapshots_the_callers_list_mutating_it_afterwards_cannot_desync_list_primary_or_extras() {
        let mut declared = vec![root("zeta"), root("docs")];
        let roots = RootsConfig::of(
            declared.clone(),
            RootsOrigin::Explicit,
            true,
            IndexSet::new(),
        )
        .unwrap();
        declared.push(root("alpha"));
        declared.remove(0);
        assert_eq!(
            roots
                .list()
                .iter()
                .map(|r| r.name.value())
                .collect::<Vec<_>>(),
            ["zeta", "docs"]
        );
        assert_eq!(roots.primary().name, RootName::PRIMARY);
        assert_eq!(
            roots.extras().map(|r| r.name.value()).collect::<Vec<_>>(),
            ["zeta"]
        );
    }

    #[test]
    fn a_directly_constructed_roots_config_with_no_main_is_refused_at_construction_not_at_first_access()
     {
        let failure = RootsConfig::of(
            vec![root("zeta")],
            RootsOrigin::Explicit,
            true,
            IndexSet::new(),
        )
        .unwrap_err();
        assert!(failure.to_string().contains("no 'docs' root"));
    }

    #[test]
    fn a_directly_constructed_roots_config_with_a_reserved_name_is_refused_too_the_parser_is_not_the_only_door()
     {
        // docs is present and unique, so only the reserved-name check can refuse this fixture.
        let failure = RootsConfig::of(
            vec![root("docs"), root("assets")],
            RootsOrigin::Explicit,
            true,
            IndexSet::new(),
        )
        .unwrap_err();
        assert!(failure.to_string().contains("assets"));
        assert!(failure.to_string().contains("reserved"));
    }

    #[test]
    fn topology_refusals_and_their_precedence_match_the_jvm_dump() {
        for (names, expected) in oracle::rows("roots") {
            let names = names.unwrap();
            let roots: Vec<_> = names
                .split(',')
                .filter(|name| !name.is_empty())
                .map(root)
                .collect();
            let actual = match RootsConfig::of(roots, RootsOrigin::Explicit, true, IndexSet::new())
            {
                Ok(_) => "OK".to_owned(),
                Err(error) => error.to_string(),
            };
            assert_eq!(actual, expected, "{names}");
        }
    }

    #[test]
    fn synthesized_topologies_match_the_jvm_dump_without_normalizing_declared_paths() {
        for (label, expected) in oracle::rows("synthesis") {
            let label = label.unwrap();
            let (backend, bucket) = label.split_once(':').unwrap();
            let storage = StorageConfig {
                backend: StorageBackend::parse(Some(backend)).unwrap(),
                bucket: (bucket != "<null>").then(|| bucket.to_owned()),
                prefix: "prefix/ü/".to_owned(),
                ..StorageConfig::default()
            };
            let roots = RootsConfig::synthesized(Path::new("/content ü /../raw"), &storage);
            let primary = roots.primary();
            let location = match &primary.backend {
                RootBackend::Local { path } => format!("local:{}", path.display()),
                RootBackend::Object { bucket, prefix } => format!("object:{bucket}:{prefix}"),
            };
            assert_eq!(roots.origin, RootsOrigin::Synthesized);
            assert_eq!(roots.list().len(), 1);
            assert_eq!(primary.name, RootName::PRIMARY);
            assert_eq!(primary.display_name, None);
            assert_eq!(primary.includes, None);
            assert!(primary.excludes.is_empty() && primary.folder_labels.is_empty());
            let actual = format!(
                "SYNTHESIZED:{}:{}:{}:{}:{}:{}:{}:{}",
                roots.primary_declared,
                roots.list().len(),
                roots.extras().count(),
                roots.managed.len(),
                primary.editable,
                primary.history,
                primary.discussions_enabled,
                location
            );
            assert_eq!(actual, expected, "{label}");
        }
    }

    #[test]
    fn managed_names_preserve_insertion_order_and_membership_equality() {
        let managed = IndexSet::from([
            RootName::require("zeta").unwrap(),
            RootName::require("alpha").unwrap(),
        ]);
        let roots = RootsConfig::of(
            vec![root("docs")],
            RootsOrigin::Explicit,
            false,
            managed.clone(),
        )
        .unwrap();
        assert!(!roots.primary_declared);
        assert_eq!(
            roots
                .managed
                .iter()
                .map(RootName::value)
                .collect::<Vec<_>>(),
            ["zeta", "alpha"]
        );
        let reversed = RootsConfig::of(
            vec![root("docs")],
            RootsOrigin::Explicit,
            false,
            managed.into_iter().rev().collect(),
        )
        .unwrap();
        assert_eq!(roots, reversed);
    }
}
