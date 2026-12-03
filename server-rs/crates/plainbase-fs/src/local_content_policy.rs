//! Compiles each local root's include, exclude and ignore rules into its content path policy.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use indexmap::IndexMap;
use plainbase_domain::content::{ContentPathPolicy, Nfc, TreePath};
use plainbase_domain::discussion::is_reserved_top_segment;
use plainbase_domain::root::{Root, RootBackend, RootName, RootRegistry};

use crate::{FOLDER_META_NAME, GlobError, IgnoreGlob, IgnoreRules};

/// Configuration compilation preserves syntax and filesystem failures for the boot caller.
#[derive(Debug, thiserror::Error)]
pub enum LocalContentPolicyError {
    #[error(transparent)]
    Glob(#[from] GlobError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Compiles the boot/offline policy map, with primary first and extras in registry order.
pub fn content_policies(
    registry: &RootRegistry,
    main_content_root: &Path,
    data_dir: &Path,
    ignore_rules: &IgnoreRules,
) -> Result<IndexMap<RootName, Arc<ContentPathPolicy>>, LocalContentPolicyError> {
    let exclusions = [data_dir.to_owned()];
    let primary = registry.primary();
    let mut policies = IndexMap::new();
    policies.insert(
        primary.name.clone(),
        match &primary.backend {
            RootBackend::Local { .. } => Arc::new(local_content_path_policy(
                primary,
                main_content_root,
                ignore_rules,
                &exclusions,
            )?),
            RootBackend::Object { .. } => ContentPathPolicy::all(),
        },
    );
    for root in registry.extras() {
        policies.insert(
            root.name.clone(),
            match &root.backend {
                RootBackend::Local { path } => Arc::new(local_content_path_policy(
                    root,
                    path,
                    ignore_rules,
                    &exclusions,
                )?),
                RootBackend::Object { .. } => ContentPathPolicy::all(),
            },
        );
    }
    Ok(policies)
}

/// Compiles a root's path rules into the shared pure content-policy seam.
pub fn local_content_path_policy(
    root_config: &Root,
    root: &Path,
    ignore_rules: &IgnoreRules,
    exclusions: &[PathBuf],
) -> Result<ContentPathPolicy, LocalContentPolicyError> {
    let root_normalized = absolute_normalized(root)?;
    let rules = Arc::new(PolicyRules {
        includes: root_config
            .includes
            .as_ref()
            .map(|patterns| {
                patterns
                    .iter()
                    .map(|pattern| IgnoreGlob::new(pattern))
                    .collect()
            })
            .transpose()?,
        excludes: root_config
            .excludes
            .iter()
            .map(|pattern| IgnoreGlob::new(pattern))
            .collect::<Result<_, _>>()?,
        include_prefixes: root_config
            .includes
            .iter()
            .flatten()
            .map(|pattern| literal_prefix(pattern))
            .collect(),
        include_traversals: root_config
            .includes
            .iter()
            .flatten()
            .map(|pattern| {
                let normalized = Nfc::normalize(pattern);
                IncludeTraversal {
                    prefix: literal_prefix(&normalized),
                    maximum_path_depth: (!normalized.contains("**"))
                        .then(|| normalized.bytes().filter(|&b| b == b'/').count() + 1),
                }
            })
            .collect(),
        exclude_prefixes: root_config
            .excludes
            .iter()
            .filter_map(|pattern| terminal_literal_directory_prefix(pattern))
            .collect(),
        excluded_paths: effective_excluded_directories(root, exclusions)?
            .iter()
            .filter_map(|path| {
                let relative = path.strip_prefix(&root_normalized).ok()?;
                TreePath::of(&relative.to_str()?.replace('\\', "/"))
            })
            .collect(),
        ignore_rules: ignore_rules.clone(),
    });
    let files = Arc::clone(&rules);
    let traversal = Arc::clone(&rules);
    Ok(ContentPathPolicy::create(
        move |path| {
            files.structurally_allowed(path)
                && files
                    .includes
                    .as_ref()
                    .is_none_or(|patterns| matches_any(path, patterns))
        },
        move |path| path.is_none_or(|path| traversal.traversal_allowed(path)),
        move |folder| {
            rules.traversal_allowed(folder)
                && folder
                    .resolve_child(FOLDER_META_NAME)
                    .is_ok_and(|path| rules.structurally_allowed(&path))
        },
    ))
}

#[derive(Debug)]
struct IncludeTraversal {
    prefix: Vec<String>,
    maximum_path_depth: Option<usize>,
}

#[derive(Debug)]
struct PolicyRules {
    includes: Option<Vec<IgnoreGlob>>,
    excludes: Vec<IgnoreGlob>,
    include_prefixes: Vec<Vec<String>>,
    include_traversals: Vec<IncludeTraversal>,
    exclude_prefixes: Vec<Vec<String>>,
    excluded_paths: Vec<TreePath>,
    ignore_rules: IgnoreRules,
}

impl PolicyRules {
    #[must_use]
    fn structurally_allowed(&self, path: &TreePath) -> bool {
        let segments = path.segments();
        if self
            .excluded_paths
            .iter()
            .any(|prefix| segments.starts_with(prefix.segments()))
            || segments.iter().any(|segment| segment == ".git")
            || segments
                .first()
                .is_some_and(|segment| is_reserved_top_segment(segment))
            || !segments
                .iter()
                .enumerate()
                .filter(|(_, segment)| segment.starts_with('.'))
                .all(|(index, _)| {
                    self.include_prefixes.iter().any(|prefix| {
                        prefix.len() > index && prefix[..=index] == segments[..=index]
                    })
                })
        {
            return false;
        }
        let mut prefix = String::new();
        for segment in segments {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(segment);
            // TreePath excludes NUL, the only path error the glob adapter can produce.
            if self
                .excludes
                .iter()
                .any(|pattern| pattern.matches(&prefix).unwrap_or(false))
                || self.ignore_rules.is_glob_ignored(&prefix).unwrap_or(false)
            {
                return false;
            }
        }
        true
    }

    #[must_use]
    fn traversal_allowed(&self, path: &TreePath) -> bool {
        let segments = path.segments();
        self.structurally_allowed(path)
            && !self
                .exclude_prefixes
                .iter()
                .any(|prefix| segments.starts_with(prefix))
            && (self.includes.is_none()
                || self.include_traversals.iter().any(|include| {
                    include
                        .maximum_path_depth
                        .is_none_or(|depth| segments.len() < depth)
                        && (segments.starts_with(&include.prefix)
                            || include.prefix.starts_with(segments))
                }))
    }
}

#[must_use]
fn matches_any(path: &TreePath, patterns: &[IgnoreGlob]) -> bool {
    let value = path.value();
    // The path type rules out NUL before the whole-path glob matcher is called.
    patterns
        .iter()
        .any(|pattern| pattern.matches(&value).unwrap_or(false))
}

/// Literal segments before the first glob metacharacter, normalized individually to NFC.
pub fn literal_prefix(pattern: &str) -> Vec<String> {
    pattern
        .split('/')
        .take_while(|segment| !has_glob_meta(segment))
        .map(Nfc::normalize)
        .collect()
}

fn has_glob_meta(segment: &str) -> bool {
    segment.contains(['*', '?', '[', ']', '{', '}'])
}

#[must_use]
fn terminal_literal_directory_prefix(pattern: &str) -> Option<Vec<String>> {
    let prefix = pattern.strip_suffix("/**")?;
    prefix
        .split('/')
        .all(|segment| !has_glob_meta(segment))
        .then(|| prefix.split('/').map(Nfc::normalize).collect())
}

/// Maps strict physical descendants into the root's declared spelling, including absent tails.
pub fn effective_excluded_directories(
    root: &Path,
    exclusions: &[PathBuf],
) -> std::io::Result<Vec<PathBuf>> {
    let declared_root = absolute_normalized(root)?;
    let comparable_root = best_effort_canonical(&declared_root)?;
    let mut result = Vec::new();
    for exclusion in exclusions {
        let comparable = best_effort_canonical(exclusion)?;
        if comparable == comparable_root {
            continue;
        }
        if let Ok(relative) = comparable.strip_prefix(&comparable_root) {
            let declared = absolute_normalized(&declared_root.join(relative))?;
            if !result.contains(&declared) {
                result.push(declared);
            }
        }
    }
    Ok(result)
}

fn best_effort_canonical(path: &Path) -> std::io::Result<PathBuf> {
    let normalized = absolute_normalized(path)?;
    let mut existing = normalized.as_path();
    while !existing.exists() {
        let Some(parent) = existing.parent() else {
            break;
        };
        existing = parent;
    }
    // Resolve the deepest existing ancestor so missing descendants keep physical alias identity.
    Ok(match existing.canonicalize() {
        Ok(real) => match normalized.strip_prefix(existing) {
            Ok(tail) => real.join(tail),
            Err(_) => normalized,
        },
        Err(_) => normalized,
    })
}

/// Lexical absolute normalization; canonicalization would lose missing paths and follow links.
pub fn absolute_normalized(path: &Path) -> std::io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            component => normalized.push(component),
        }
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use plainbase_domain::root::HistoryMode;
    use std::os::unix::fs::symlink;

    #[test]
    fn broken_cwd_normalization_errors_reach_policy_and_store_callers() {
        const CHILD: &str = "PLAINBASE_NORMALIZATION_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let cwd = tempfile::tempdir().unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "local_content_policy::tests::broken_cwd_normalization_errors_reach_policy_and_store_callers", "--nocapture"])
                .env(CHILD, "1").current_dir(cwd.path()).output().unwrap();
            assert!(
                result.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            return;
        }
        std::fs::remove_dir(std::env::current_dir().unwrap()).unwrap();
        let rows: Vec<_> = include_str!("../tests/fixtures/policy/normalization.tsv")
            .lines()
            .collect();
        assert_eq!(rows.len(), 3);
        for row in rows {
            let (case, expected) = row.split_once('\t').unwrap();
            let path = Path::new(match case {
                "empty" => "",
                "relative" => "content",
                "absolute" => "/content",
                _ => panic!("unknown normalization fixture"),
            });
            let result = absolute_normalized(path);
            if expected == "ok" {
                assert_eq!(result.unwrap(), path);
                continue;
            }
            let kind = match expected {
                "InvalidInput" => std::io::ErrorKind::InvalidInput,
                "NotFound" => std::io::ErrorKind::NotFound,
                _ => panic!("unknown error fixture"),
            };
            assert_eq!(result.unwrap_err().kind(), kind);
            let config = configured(path);
            let error =
                local_content_path_policy(&config, path, &IgnoreRules::default(), &[]).unwrap_err();
            assert!(matches!(error, LocalContentPolicyError::Io(error) if error.kind() == kind));
            let error = crate::LocalContentStore::new(path.to_owned())
                .err()
                .unwrap();
            assert_eq!(error.kind(), kind);
        }
    }

    fn configured(path: &Path) -> Root {
        Root::new(
            RootName::PRIMARY,
            RootBackend::Local {
                path: path.to_owned(),
            },
            true,
            HistoryMode::Off,
        )
    }

    fn patterns(value: &str) -> Vec<String> {
        if value == "none" || value == "empty" {
            Vec::new()
        } else {
            value.split('|').map(str::to_owned).collect()
        }
    }

    fn policy(includes: &str, excludes: &str, ignores: &str) -> ContentPathPolicy {
        let root = Path::new("/content");
        let mut config = configured(root);
        config.includes = (includes != "none").then(|| patterns(includes));
        config.excludes = patterns(excludes);
        local_content_path_policy(
            &config,
            root,
            &IgnoreRules::new(patterns(ignores)).unwrap(),
            &[],
        )
        .unwrap()
    }

    fn decision(policy: &ContentPathPolicy, action: &str, raw: &str) -> bool {
        let path = TreePath::require(raw).unwrap();
        match action {
            "file" => policy.allows_file(&path),
            "traverse" => policy.may_traverse(Some(&path)),
            "metadata" => policy.allows_metadata(&path),
            _ => panic!("unknown fixture action"),
        }
    }

    fn cases(group: &str) {
        let data = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/policy/cases.tsv"
        ));
        let mut selected = 0;
        let mut total = 0;
        for line in data.lines().filter(|line| !line.starts_with('#')) {
            total += 1;
            let fields: Vec<_> = line.split('\t').collect();
            if fields[0] != group {
                continue;
            }
            selected += 1;
            assert_eq!(
                decision(
                    &policy(fields[1], fields[2], fields[3]),
                    fields[4],
                    fields[5]
                ),
                fields[6] == "true",
                "{line}"
            );
        }
        assert_eq!(total, 39);
        assert!(selected > 0);
    }

    #[test]
    fn wildcard_exclude_prefixes_do_not_prune_unrelated_traversal() {
        cases("wildcard");
    }
    #[test]
    fn file_eligibility_independently_enforces_configured_and_legacy_ancestor_exclusions() {
        cases("ancestor");
    }
    #[test]
    fn literal_subtree_optimization_prunes_traversal_without_changing_glob_file_match_semantics() {
        cases("literal");
    }
    #[test]
    fn a_non_recursive_include_prunes_child_directory_traversal_while_retaining_root_files() {
        cases("nonrecursive");
    }
    #[test]
    fn degenerate_admitted_globs_retain_their_existing_prefix_semantics() {
        cases("degenerate");
    }
    #[test]
    fn hidden_authorization_requires_the_full_literal_prefix_through_the_hidden_segment() {
        cases("hidden");
    }
    #[test]
    fn the_reserved_directory_is_never_content_even_when_an_include_names_it() {
        cases("reserved");
    }
    #[test]
    fn metadata_follows_folder_reachability_but_honors_an_explicit_sidecar_exclusion() {
        cases("metadata");
    }
    #[test]
    fn ignore_glob_semantics_are_preserved_for_immediate_and_top_level_files() {
        cases("nativeglob");
    }
    #[test]
    fn bounded_traversal_keeps_an_eligible_parent_but_prunes_beyond_the_file_boundary() {
        cases("nativebounded");
    }
    #[test]
    fn empty_includes_keep_root_traversal_and_git_is_never_authorized() {
        cases("empty");
        cases("git");
        assert!(policy("empty", "none", "none").may_traverse(None));
    }

    #[test]
    fn bounded_includes_keep_glob_file_matching_and_only_their_needed_ancestors() {
        let data = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/policy/bounded.tsv"
        ));
        let mut count = 0;
        for line in data.lines().filter(|line| !line.starts_with('#')) {
            count += 1;
            let fields: Vec<_> = line.split('\t').collect();
            assert_eq!(
                decision(&policy(fields[0], "none", "none"), fields[1], fields[2]),
                fields[3] == "true",
                "{line}"
            );
        }
        assert_eq!(count, 36);
        assert!(IgnoreGlob::new("docs/[a/b].md").is_err());
        let root = Path::new("/content");
        let mut config = configured(root);
        config.includes = Some(vec!["docs/[a/b].md".to_owned()]);
        assert!(matches!(
            local_content_path_policy(&config, root, &IgnoreRules::default(), &[]),
            Err(LocalContentPolicyError::Glob(_))
        ));
    }

    #[test]
    fn shared_policy_construction_excludes_a_data_dir_nested_under_the_local_root() {
        let content = tempfile::tempdir().unwrap();
        let data = content.path().join("state");
        let registry = RootRegistry::of(vec![configured(content.path())]).unwrap();
        let policies =
            content_policies(&registry, content.path(), &data, &IgnoreRules::default()).unwrap();
        let policy = &policies[&RootName::PRIMARY];
        assert!(!policy.may_traverse(Some(&TreePath::require("state").unwrap())));
        assert!(!policy.allows_file(&TreePath::require("state/plainbase.db").unwrap()));
        assert!(policy.allows_file(&TreePath::require("page.md").unwrap()));
    }

    #[test]
    fn shared_policy_construction_maps_an_object_primary_to_all() {
        let mut root = configured(Path::new("unused-content"));
        root.backend = RootBackend::Object {
            bucket: String::new(),
            prefix: String::new(),
        };
        let registry = RootRegistry::of(vec![root]).unwrap();
        let policies = content_policies(
            &registry,
            Path::new("unused-content"),
            Path::new("unused-data"),
            &IgnoreRules::default(),
        )
        .unwrap();
        assert!(Arc::ptr_eq(
            &policies[&RootName::PRIMARY],
            &ContentPathPolicy::all()
        ));
    }

    #[test]
    fn policy_map_keeps_primary_then_extras_and_uses_the_explicit_primary_path() {
        let base = tempfile::tempdir().unwrap();
        let main = base.path().join("main");
        let extra = base.path().join("extra");
        let data = main.join("state");
        let mut first = configured(&extra);
        first.name = RootName::require("notes").unwrap();
        let registry = RootRegistry::of(vec![first, configured(Path::new("/unused"))]).unwrap();
        let policies = content_policies(&registry, &main, &data, &IgnoreRules::default()).unwrap();
        assert_eq!(
            policies.keys().map(RootName::value).collect::<Vec<_>>(),
            vec!["docs", "notes"]
        );
        let path = TreePath::require("state/page.md").unwrap();
        assert!(!policies[&RootName::PRIMARY].allows_file(&path));
        assert!(policies[&RootName::require("notes").unwrap()].allows_file(&path));
    }

    fn named(name: &str, mut root: Root) -> Root {
        root.name = RootName::require(name).unwrap();
        root
    }

    fn object(name: &str) -> Root {
        let mut root = named(name, configured(Path::new("unused")));
        root.backend = RootBackend::Object {
            bucket: "plainbase".to_owned(),
            prefix: String::new(),
        };
        root
    }

    /// Checks every decision and object identity before the key order, so a reordered map fails only on order.
    fn check_policy_map(
        configuration: &str,
        roots: Vec<Root>,
        content_dir: &Path,
        data_dir: &Path,
        keys: &[&str],
        cases: usize,
    ) {
        let registry = RootRegistry::of(roots).unwrap();
        // Production passes the primary's local path, or the legacy content directory for an object primary.
        let main_content_root = registry.primary().local_path().unwrap_or(content_dir);
        let ignore_rules = IgnoreRules::new(vec!["archive".to_owned()]).unwrap();
        let policies =
            content_policies(&registry, main_content_root, data_dir, &ignore_rules).unwrap();
        for root in registry.roots() {
            let all = Arc::ptr_eq(&policies[&root.name], &ContentPathPolicy::all());
            assert_eq!(
                all,
                matches!(root.backend, RootBackend::Object { .. }),
                "{}",
                root.name.value()
            );
        }
        let data = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/local_content_policy/policy_map.tsv"
        ));
        let mut selected = 0;
        for line in data.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<_> = line.split('\t').collect();
            if fields[0] != configuration {
                continue;
            }
            selected += 1;
            let policy = &policies[&RootName::require(fields[1]).unwrap()];
            assert_eq!(
                decision(policy, fields[2], fields[3]),
                fields[4] == "true",
                "{line}"
            );
        }
        assert_eq!(selected, cases);
        assert_eq!(
            policies.keys().map(RootName::value).collect::<Vec<_>>(),
            keys
        );
    }

    #[test]
    fn a_local_primary_policy_map_inserts_the_primary_then_the_local_extras_in_declared_order() {
        let base = tempfile::tempdir().unwrap();
        let main = base.path().join("main");
        let mut zeta = named("zeta", configured(&base.path().join("zeta")));
        zeta.includes = Some(vec!["guides/**".to_owned()]);
        let mut docs = configured(&main);
        docs.excludes = vec!["private/**".to_owned()];
        let mut beta = named("beta", configured(&base.path().join("beta")));
        beta.excludes = vec!["drafts/**".to_owned()];
        check_policy_map(
            "local",
            vec![zeta, docs, beta],
            &base.path().join("unused-content"),
            &main.join("state"),
            &["docs", "zeta", "beta"],
            23,
        );
    }

    #[test]
    fn an_object_primary_policy_map_holds_only_the_shared_all_policy_under_the_primary_name() {
        // Object storage is the synthesized single primary: declared roots cannot be combined with it.
        let base = tempfile::tempdir().unwrap();
        let content = base.path().join("content");
        check_policy_map(
            "object",
            vec![object("docs")],
            &content,
            &content.join("state"),
            &["docs"],
            4,
        );
    }

    #[test]
    fn an_extra_root_holding_the_data_dir_excludes_it_from_that_extras_policy() {
        let base = tempfile::tempdir().unwrap();
        let beta = base.path().join("beta");
        check_policy_map(
            "extra-data-dir",
            vec![
                configured(&base.path().join("main")),
                named("beta", configured(&beta)),
            ],
            &base.path().join("unused-content"),
            &beta.join("state"),
            &["docs", "beta"],
            4,
        );
    }

    #[test]
    fn physical_alias_exclusions_keep_declared_spelling_and_missing_tails() {
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let alias = base.path().join("alias");
        symlink(&real, &alias).unwrap();
        let data = real.join("state/missing");
        let exclusions = vec![
            data.clone(),
            data.clone(),
            real.clone(),
            base.path().to_owned(),
        ];
        assert_eq!(
            effective_excluded_directories(&alias, &exclusions).unwrap(),
            vec![alias.join("state/missing")]
        );
        let policy = local_content_path_policy(
            &configured(&alias),
            &alias,
            &IgnoreRules::default(),
            &[data],
        )
        .unwrap();
        assert!(!policy.allows_file(&TreePath::require("state/missing/plainbase.db").unwrap()));
        assert!(policy.allows_file(&TreePath::require("state/other.md").unwrap()));
        assert_eq!(
            absolute_normalized(&alias.join("a/../state/./missing")).unwrap(),
            alias.join("state/missing")
        );
    }

    #[test]
    fn literal_prefix_normalizes_nfc_and_stops_at_all_glob_metacharacters() {
        let data = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/policy/prefix.tsv"
        ));
        let mut count = 0;
        for line in data.lines().filter(|line| !line.starts_with('#')) {
            count += 1;
            let (pattern, expected) = line.split_once('\t').unwrap();
            assert_eq!(literal_prefix(pattern).join("|"), expected, "{pattern}");
        }
        assert_eq!(count, 9);
    }
}
