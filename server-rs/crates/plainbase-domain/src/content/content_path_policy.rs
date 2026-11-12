//! Port of `server/src/main/kotlin/com/plainbase/domain/content/ContentPathPolicy.kt`.

use std::fmt;
use std::sync::{Arc, LazyLock};

use indexmap::IndexMap;

use crate::content::TreePath;
use crate::root::{RootName, RootedPath};

type PathRule = Box<dyn Fn(&TreePath) -> bool + Send + Sync>;
type TraversalRule = Box<dyn Fn(Option<&TreePath>) -> bool + Send + Sync>;

/// Pure root-content eligibility decisions. The filesystem/configuration adapter compiles the configured rules;
/// consumers use this seam so a path is not independently reinterpreted by scanning, indexing, serving, or writes.
pub struct ContentPathPolicy {
    file_eligibility: PathRule,
    traversal_eligibility: TraversalRule,
    metadata_eligibility: PathRule,
}

impl ContentPathPolicy {
    /// Domain policy for roots whose backing adapter owns its own membership rules.
    // hazard 13: Kotlin `ContentPathPolicy.ALL` is one object, and LocalContentPolicyTest.kt:207 checks a built policy is
    // that instance (`shouldBeSameInstanceAs`). Every call returns a clone of one shared `Arc`, so `Arc::ptr_eq` gives the
    // same answer and the object can sit in a root map.
    pub fn all() -> Arc<ContentPathPolicy> {
        static ALL: LazyLock<Arc<ContentPathPolicy>> =
            LazyLock::new(|| Arc::new(ContentPathPolicy::create(|_| true, |_| true, |_| true)));
        Arc::clone(&ALL)
    }

    /// The compatibility policy used by directly-constructed stores and object mirrors.
    pub fn legacy() -> ContentPathPolicy {
        Self::create(
            |path| !is_hidden(path),
            |path| path.is_none_or(|path| !is_hidden(path)),
            |path| !is_hidden(path),
        )
    }

    pub fn create(
        file_eligibility: impl Fn(&TreePath) -> bool + Send + Sync + 'static,
        traversal_eligibility: impl Fn(Option<&TreePath>) -> bool + Send + Sync + 'static,
        metadata_eligibility: impl Fn(&TreePath) -> bool + Send + Sync + 'static,
    ) -> ContentPathPolicy {
        ContentPathPolicy {
            file_eligibility: Box::new(file_eligibility),
            traversal_eligibility: Box::new(traversal_eligibility),
            metadata_eligibility: Box::new(metadata_eligibility),
        }
    }

    pub fn allows_file(&self, path: &TreePath) -> bool {
        (self.file_eligibility)(path)
    }

    /// `None` asks about the root itself, which Kotlin passes as a nullable `TreePath`.
    pub fn may_traverse(&self, path: Option<&TreePath>) -> bool {
        (self.traversal_eligibility)(path)
    }

    pub fn allows_metadata(&self, folder: &TreePath) -> bool {
        (self.metadata_eligibility)(folder)
    }
}

/// The legacy rule: a `.git` segment, or any segment that starts with a dot, is hidden.
fn is_hidden(path: &TreePath) -> bool {
    path.segments()
        .iter()
        .any(|segment| segment == ".git" || segment.starts_with('.'))
}

/// Root-policy lookups fail closed when wiring omits or misnames a root.
///
/// Kotlin `Map<RootName, ContentPathPolicy>.allowsFile(path)`. The two Kotlin overloads have distinct names here.
pub fn allows_rooted_file(
    policies: &IndexMap<RootName, Arc<ContentPathPolicy>>,
    path: &RootedPath,
) -> bool {
    policies
        .get(&path.root)
        .is_some_and(|policy| policy.allows_file(&path.path))
}

/// Kotlin `Map<RootName, ContentPathPolicy>.allowsFile(root, path)`. Fails closed like [`allows_rooted_file`].
pub fn allows_root_file(
    policies: &IndexMap<RootName, Arc<ContentPathPolicy>>,
    root: &RootName,
    path: &TreePath,
) -> bool {
    policies
        .get(root)
        .is_some_and(|policy| policy.allows_file(path))
}

impl fmt::Debug for ContentPathPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContentPathPolicy").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    #[test]
    fn legacy_hides_git_and_dot_segments_from_files_traversal_and_metadata() {
        let policy = ContentPathPolicy::legacy();
        assert!(policy.allows_file(&path("docs/readme.md")));
        assert!(!policy.allows_file(&path("docs/.private/page.md")));
        assert!(!policy.allows_file(&path(".git/config")));
        assert!(!policy.allows_file(&path("a/.git")));
        assert!(policy.may_traverse(None));
        assert!(policy.may_traverse(Some(&path("docs"))));
        assert!(!policy.may_traverse(Some(&path("docs/.cache"))));
        assert!(!policy.allows_metadata(&path(".git")));
        assert!(policy.allows_metadata(&path("docs")));
    }

    #[test]
    fn all_is_one_shared_instance_that_admits_everything() {
        let all = ContentPathPolicy::all();
        assert!(Arc::ptr_eq(&all, &ContentPathPolicy::all()));
        assert!(all.allows_file(&path(".git/config")));
        assert!(all.may_traverse(None));
        assert!(all.allows_metadata(&path(".hidden")));
    }

    #[test]
    fn the_shared_all_policy_can_sit_in_a_root_map_with_its_identity() {
        let notes = RootName::require("notes").unwrap();
        let all = ContentPathPolicy::all();
        let policies = IndexMap::from([(RootName::PRIMARY, Arc::clone(&all))]);
        assert!(Arc::ptr_eq(&policies[&RootName::PRIMARY], &all));
        assert!(allows_root_file(
            &policies,
            &RootName::PRIMARY,
            &path(".git/config")
        ));
        assert!(!allows_root_file(&policies, &notes, &path("a.md")));
    }

    #[test]
    fn map_lookups_fail_closed_for_an_unregistered_root() {
        let notes = RootName::require("notes").unwrap();
        let policies = IndexMap::from([(
            RootName::PRIMARY,
            Arc::new(ContentPathPolicy::create(|_| true, |_| true, |_| true)),
        )]);
        assert!(allows_root_file(
            &policies,
            &RootName::PRIMARY,
            &path("a.md")
        ));
        assert!(!allows_root_file(&policies, &notes, &path("a.md")));
        let rooted = RootedPath {
            root: notes,
            path: path("a.md"),
        };
        assert!(!allows_rooted_file(&policies, &rooted));
    }
}
