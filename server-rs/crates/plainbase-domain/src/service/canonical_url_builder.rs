//! Port of `server/src/main/kotlin/com/plainbase/domain/service/CanonicalUrlBuilder.kt`.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;

use crate::content::{ContentFolder, RawByteOrder, TreePath};
use crate::kt;
use crate::model::PathSlugCollision;
use crate::render::HeadingSlugger;
use crate::root::RootName;

/// Canonical-URL construction (frozen).
///
/// A page's canonical URL path is its ancestor directory segments (root-first, each slugified) plus the
/// page slug:
///  - **directory segment** = the `_folder.yaml` `slug:` override if present, else the directory name;
///    either way passed through PB-SLUG-1 steps 1 to 6 ([`HeadingSlugger::slugify`]), empty becomes the
///    literal `folder`;
///  - **page slug** = frontmatter `slug` if present, else the filename stem; same steps 1 to 6, empty
///    becomes the literal `page`;
///  - `index.md` is an ordinary page (no directory-URL special case).
///
/// **Same-parent slug collisions are same-role only (ADR-0002):** sibling PAGES whose slugs are equal
/// contest the segment, and sibling FOLDERS likewise; a page and a folder sharing a segment do NOT collide.
/// They occupy distinct URLs (`setup.md` is `.../setup`, `setup/intro.md` is `.../setup/intro`; the
/// folder's own URL prefix is a client-rendered landing view that a page owning the URL always shadows,
/// ADR-0003). Within a role the deterministic winner is the entry whose raw on-disk name bytes sort first
/// ([`RawByteOrder`], the same rule as the NFC path-collision tie-break). Every loser is excluded from path
/// space (a losing FOLDER takes its whole subtree with it) and recorded as a [`PathSlugCollision`]; a loser
/// page stays fully reachable via its rooted `/p/{root}/{id}` permalink.
///
/// Output paths are [`TreePath`]s of DECODED slug segments; percent-encoding happens on emit (the indexed
/// page's `url`). Same-role per-parent uniqueness still implies full page-URL uniqueness: two pages with
/// equal full URL paths either share a parent (a page-page collision) or their ancestor chains pass through
/// sibling folders with an equal segment (a folder-folder collision); a page never equals a path under its
/// same-named sibling folder, because those are strictly longer.
///
/// Pure domain code, stateless: inputs in, assignments and issues out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CanonicalUrlBuilder;

/// A page's URL inputs: content path, raw on-disk name (the tie-break key), frontmatter `slug`. Kotlin
/// `CanonicalUrlBuilder.PageInput`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PageInput {
    pub path: TreePath,
    pub raw_name: String,
    pub slug_override: Option<String>,
}

/// One page's URL assignment: its `slug` always; its `url_path` unless it lost path space. Kotlin
/// `CanonicalUrlBuilder.Assignment`, prefixed because `PageIdentityService` declares an `Assignment` in the
/// same flat module.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CanonicalUrlAssignment {
    pub slug: String,
    pub url_path: Option<TreePath>,
}

/// All page assignments (keyed by content path) plus the collision issues to persist. Kotlin
/// `CanonicalUrlBuilder.Result`, prefixed so it neither shadows `std::result::Result` here nor is
/// re-exported as `crate::service::Result`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalUrlResult {
    // hazard 3: Kotlin's `associate` builds a LinkedHashMap in page order (a repeated path keeps its first
    // position and takes the last value); an `IndexMap` built by `collect` does the same.
    pub by_page: IndexMap<TreePath, CanonicalUrlAssignment>,
    pub issues: Vec<PathSlugCollision>,
}

impl CanonicalUrlBuilder {
    pub fn build(
        root: &RootName,
        pages: &[PageInput],
        folders: &[ContentFolder],
    ) -> CanonicalUrlResult {
        // hazard 3: both maps are lookup only, never iterated. Collecting keeps Kotlin's last-wins value
        // for a repeated path, so every entry of that path reads the last input's segment.
        let folder_segments: HashMap<&TreePath, String> = folders
            .iter()
            .map(|folder| (&folder.path, folder_segment(folder)))
            .collect();
        let page_slugs: HashMap<&TreePath, String> = pages
            .iter()
            .map(|page| (&page.path, page_slug(page)))
            .collect();

        // Two independent same-role buckets (ADR-0002): pages contest slugs among sibling pages, folders
        // among sibling folders; a page-folder segment share is two distinct URLs, not a fight. Collisions
        // are per-tree by construction; `root` only stamps the recorded issues.
        let mut collisions = collisions(pages.iter().map(|page| Sibling {
            path: &page.path,
            raw_name: &page.raw_name,
            segment: &page_slugs[&page.path],
        }));
        collisions.extend(folder_collisions(folders, &folder_segments));
        let issues = collisions
            .iter()
            .map(|collision| PathSlugCollision {
                root: root.clone(),
                kept_path: collision.kept_path.clone(),
                loser_path: collision.loser_path.clone(),
            })
            .collect();
        // hazard 3: membership only.
        let losers: HashSet<&TreePath> = collisions
            .iter()
            .map(|collision| collision.loser_path)
            .collect();

        // hazard 3: returned to the caller in page order, as Kotlin's LinkedHashMap; a repeated path keeps its
        // first position and takes the last value.
        let by_page = pages
            .iter()
            .map(|page| {
                let slug = &page_slugs[&page.path];
                let assignment = CanonicalUrlAssignment {
                    slug: slug.clone(),
                    url_path: url_path(&page.path, slug, &folder_segments, &losers),
                };
                (page.path.clone(), assignment)
            })
            .collect();
        CanonicalUrlResult { by_page, issues }
    }

    /// Every folder's canonical URL path; the `/{root}` prefix its descendants' URLs extend, which the
    /// folder landing view answers at (ADR-0003). Same construction as a page's ancestor segments, ending
    /// in the folder's own segment; `None` when the folder or any ancestor lost a same-role collision (a
    /// losing folder takes its whole subtree out of path space).
    pub fn folder_url_paths(folders: &[ContentFolder]) -> IndexMap<TreePath, Option<TreePath>> {
        // hazard 3: lookup only, last-wins for a repeated path as in Kotlin's `associate`.
        let segments: HashMap<&TreePath, String> = folders
            .iter()
            .map(|folder| (&folder.path, folder_segment(folder)))
            .collect();
        // hazard 3: membership only.
        let losers: HashSet<&TreePath> = folder_collisions(folders, &segments)
            .into_iter()
            .map(|collision| collision.loser_path)
            .collect();
        // hazard 3: returned to the caller in folder order, as Kotlin's LinkedHashMap; a repeated path keeps
        // its first position and takes the last value.
        folders
            .iter()
            .map(|folder| {
                let mut chain = ancestors_of(&folder.path);
                chain.push(folder.path.clone());
                let url_path = if chain.iter().any(|it| losers.contains(it)) {
                    None
                } else {
                    let joined = chain
                        .iter()
                        .map(|it| {
                            segments.get(it).cloned().unwrap_or_else(|| {
                                HeadingSlugger::slugify(it.name(), HeadingSlugger::FOLDER_FALLBACK)
                            })
                        })
                        .collect::<Vec<_>>()
                        .join("/");
                    Some(require_slug_path(&joined))
                };
                (folder.path.clone(), url_path)
            })
            .collect()
    }

    /// Converts a `redirect_from` frontmatter value (a file-path string like `/old/deployment.md`) to its
    /// alias URL path through the same construction: strip the `.md` extension, slugify each segment
    /// (folder fallback for ancestors, page fallback for the leaf). Returns `None` when no usable segment
    /// remains.
    pub fn redirect_url_path(value: &str) -> Option<TreePath> {
        // hazard 5: Kotlin's `trim` uses the JDK whitespace set; `kt::trim` matches it.
        let trimmed = kt::trim(value);
        // Kotlin's `removePrefix` drops one leading `/`, and its `split('/')` keeps empty parts, as here.
        let parts: Vec<&str> = trimmed
            .strip_prefix('/')
            .unwrap_or(trimmed)
            .split('/')
            .filter(|it| !it.is_empty() && *it != "." && *it != "..")
            .collect();
        // hazard 1: `dropLast` and `last` index the list of parts, not a string. `removeSuffix(".md")` takes
        // an ASCII suffix, so stripping its bytes removes exactly the UTF-16 units Kotlin removes.
        let (leaf, ancestors) = parts.split_last()?;
        let segments: Vec<String> = ancestors
            .iter()
            .map(|it| HeadingSlugger::slugify(it, HeadingSlugger::FOLDER_FALLBACK))
            .chain([HeadingSlugger::slugify(
                leaf.strip_suffix(".md").unwrap_or(leaf),
                HeadingSlugger::PAGE_FALLBACK,
            )])
            .collect();
        Some(require_slug_path(&segments.join("/")))
    }
}

/// A sibling entry contesting a URL segment under its parent, within its own role's bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sibling<'a> {
    path: &'a TreePath,
    raw_name: &'a str,
    segment: &'a str,
}

/// One same-role collision, rootless: [`CanonicalUrlBuilder::build`] stamps the caller's root onto the
/// recorded issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Collision<'a> {
    kept_path: &'a TreePath,
    loser_path: &'a TreePath,
}

/// One role's collisions: within each (parent, segment) group the [`RawByteOrder`] winner keeps it, the
/// rest lose.
fn collisions<'a>(siblings: impl IntoIterator<Item = Sibling<'a>>) -> Vec<Collision<'a>> {
    // hazard 3: Kotlin's `groupBy` keeps groups in order of first appearance, and that order is the order
    // of the persisted issues, so the groups go in an `IndexMap`.
    let mut groups: IndexMap<(Option<String>, &'a str), Vec<Sibling<'a>>> = IndexMap::new();
    for sibling in siblings {
        let key = (sibling.path.parent().map(|it| it.value()), sibling.segment);
        groups.entry(key).or_default().push(sibling);
    }
    groups
        .into_values()
        .filter(|group| group.len() > 1)
        .flat_map(|mut group| {
            // hazard 2: Kotlin sorts by `RawByteOrder` (unsigned UTF-8 bytes, not UTF-16 units), and its
            // `sortedWith` is stable, as `sort_by` is: equal raw names keep their input order.
            group.sort_by(|a, b| RawByteOrder::compare(a.raw_name, b.raw_name));
            // hazard 1: `first` and `drop(1)` index the sorted list, not a string.
            let kept_path = group[0].path;
            group.into_iter().skip(1).map(move |loser| Collision {
                kept_path,
                loser_path: loser.path,
            })
        })
        .collect()
}

/// The folder role's collisions, each folder contesting its looked-up segment.
fn folder_collisions<'a>(
    folders: &'a [ContentFolder],
    segments: &'a HashMap<&TreePath, String>,
) -> Vec<Collision<'a>> {
    collisions(folders.iter().map(|folder| Sibling {
        path: &folder.path,
        raw_name: &folder.raw_name,
        segment: &segments[&folder.path],
    }))
}

/// Directory segment: the `_folder.yaml` override (itself slugified) else the slugified name.
fn folder_segment(folder: &ContentFolder) -> String {
    let source = folder
        .meta
        .as_ref()
        .and_then(|meta| meta.slug.as_deref())
        .unwrap_or_else(|| folder.path.name());
    HeadingSlugger::slugify(source, HeadingSlugger::FOLDER_FALLBACK)
}

/// Page slug: frontmatter `slug` (itself slugified) else the slugified filename stem.
fn page_slug(page: &PageInput) -> String {
    // hazard 1: `removeSuffix(".md")` takes an ASCII suffix, so byte and UTF-16 stripping agree.
    let source = page.slug_override.as_deref().unwrap_or_else(|| {
        let name = page.path.name();
        name.strip_suffix(".md").unwrap_or(name)
    });
    HeadingSlugger::slugify(source, HeadingSlugger::PAGE_FALLBACK)
}

/// The page's full URL path, or `None` when the page or any ancestor folder lost its segment.
fn url_path(
    page: &TreePath,
    slug: &str,
    folder_segments: &HashMap<&TreePath, String>,
    losers: &HashSet<&TreePath>,
) -> Option<TreePath> {
    let ancestors = ancestors_of(page);
    if losers.contains(page) || ancestors.iter().any(|it| losers.contains(it)) {
        return None;
    }
    // Every ancestor of a scanned page is itself a scanned folder; the fallback only guards a caller handing
    // in pages without their folders (unit-test convenience, never the builder).
    let joined = ancestors
        .iter()
        .map(|it| {
            folder_segments.get(it).cloned().unwrap_or_else(|| {
                HeadingSlugger::slugify(it.name(), HeadingSlugger::FOLDER_FALLBACK)
            })
        })
        .chain([slug.to_owned()])
        .collect::<Vec<_>>()
        .join("/");
    Some(require_slug_path(&joined))
}

/// The proper ancestor directories of `path`, root-first.
fn ancestors_of(path: &TreePath) -> Vec<TreePath> {
    // hazard 1: `take(it)` counts list segments, not string units.
    // hazard 11: Kotlin's `TreePath.require` cannot throw here: every prefix of a valid path's segments is
    // itself a valid path. The panic keeps Kotlin's message.
    (1..path.segments().len())
        .map(|it| {
            TreePath::require(&path.segments()[..it].join("/"))
                .unwrap_or_else(|error| panic!("{error}"))
        })
        .collect()
}

/// Kotlin's `TreePath.require` over `/`-joined slugs.
// hazard 11: Kotlin's throw is unreachable: a slug is never empty (the fallback), slugify keeps only letters,
// marks, decimal digits, `-` and `_`, and no canonical decomposition holds `.`, `/` or NUL, so its final NFC
// adds none; no segment is `.` or `..` or holds `/` or NUL. That alone justifies the panic with Kotlin's
// message: a throw from `build` (rethrown at `IndexSourceReader.kt:62`) or from `IndexBuilder.kt:711` would
// reach `RebuildScheduler.kt:84`, which logs it and keeps serving, so a reachable failure would need `Err`.
fn require_slug_path(joined: &str) -> TreePath {
    TreePath::require(joined).unwrap_or_else(|error| panic!("{error}"))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::content::{FolderMeta, PercentCoding};
    use crate::page::{Detection, FrontmatterBlock};

    // Non-ASCII literals use \u escapes so an editor cannot silently re-normalize them.

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    /// Kotlin's test helper `page`: the raw name is the text after the last `/`.
    fn page(raw: &str, slug: Option<&str>) -> PageInput {
        PageInput {
            path: path(raw),
            raw_name: raw.rsplit('/').next().unwrap().to_owned(),
            slug_override: slug.map(str::to_owned),
        }
    }

    /// Kotlin's test helper `folder`: `ContentFolder`'s default raw name, the NFC path name.
    fn folder(raw: &str, meta: Option<FolderMeta>) -> ContentFolder {
        ContentFolder {
            meta,
            ..ContentFolder::new(path(raw))
        }
    }

    fn slug_meta(slug: &str) -> Option<FolderMeta> {
        Some(FolderMeta {
            slug: Some(slug.to_owned()),
            ..FolderMeta::default()
        })
    }

    /// Kotlin's test helper `urlPathOf`: `getValue` panics on a missing page, as indexing does.
    fn url_path_of(result: &CanonicalUrlResult, raw: &str) -> Option<String> {
        result.by_page[&path(raw)]
            .url_path
            .as_ref()
            .map(TreePath::value)
    }

    fn url_of(urls: &IndexMap<TreePath, Option<TreePath>>, raw: &str) -> Option<String> {
        urls[&path(raw)].as_ref().map(TreePath::value)
    }

    fn collision(kept: &str, loser: &str) -> PathSlugCollision {
        PathSlugCollision {
            root: RootName::PRIMARY,
            kept_path: path(kept),
            loser_path: path(loser),
        }
    }

    #[test]
    fn ancestor_segments_and_the_page_slug_are_slugified_frontmatter_slug_overrides_the_stem() {
        let result = CanonicalUrlBuilder::build(
            &RootName::PRIMARY,
            &[
                page("Release Notes/release notes 2026.md", None),
                page("guides/deploy-guide.md", Some("Deploy Guide")),
                page("top.md", None),
            ],
            &[folder("Release Notes", None), folder("guides", None)],
        );
        assert_eq!(
            url_path_of(&result, "Release Notes/release notes 2026.md").as_deref(),
            Some("release-notes/release-notes-2026")
        );
        // The frontmatter slug is itself passed through steps 1-6 (URL safety by construction).
        assert_eq!(
            url_path_of(&result, "guides/deploy-guide.md").as_deref(),
            Some("guides/deploy-guide")
        );
        // A root-level page is /docs/{page-slug}.
        assert_eq!(url_path_of(&result, "top.md").as_deref(), Some("top"));
        assert!(result.issues.is_empty());
    }

    #[test]
    fn a_folder_yaml_slug_override_replaces_the_directory_segment_and_is_itself_slugified() {
        let result = CanonicalUrlBuilder::build(
            &RootName::PRIMARY,
            &[page("v2 docs/setup.md", None)],
            &[folder("v2 docs", slug_meta("Version Two"))],
        );
        assert_eq!(
            url_path_of(&result, "v2 docs/setup.md").as_deref(),
            Some("version-two/setup")
        );
    }

    #[test]
    fn empty_slugification_results_fall_back_to_the_frozen_literals_page_folder() {
        let result = CanonicalUrlBuilder::build(
            &RootName::PRIMARY,
            // '!!!' and '?' delete to empty under steps 1-6 (PB-SLUG-1 row 18's input class).
            &[page("!!!/?.md", None)],
            &[folder("!!!", None)],
        );
        assert_eq!(
            url_path_of(&result, "!!!/?.md").as_deref(),
            Some("folder/page")
        );
    }

    #[test]
    fn same_parent_page_collision_raw_unsigned_byte_order_winner_owns_the_path_loser_url_is_null_issue()
     {
        let result = CanonicalUrlBuilder::build(
            &RootName::PRIMARY,
            // Both slugify to 'a-b'. Raw bytes: 'a b.md' has 0x20 at index 1, 'a-b.md' has 0x2D -> space wins.
            &[page("notes/a-b.md", None), page("notes/a b.md", None)],
            &[folder("notes", None)],
        );
        assert_eq!(
            url_path_of(&result, "notes/a b.md").as_deref(),
            Some("notes/a-b")
        );
        assert_eq!(url_path_of(&result, "notes/a-b.md"), None);
        assert_eq!(
            result.issues,
            vec![collision("notes/a b.md", "notes/a-b.md")]
        );
    }

    #[test]
    fn the_tie_break_is_unsigned_byte_order_a_high_utf_8_byte_sorts_after_every_ascii_byte() {
        let result = CanonicalUrlBuilder::build(
            &RootName::PRIMARY,
            // Both slugify to 'café' ('~' is punctuation, deleted by step 4). First differing raw byte
            // (index 3): 'café.md' has the UTF-8 lead 0xC3 (195); 'caf~é.md' has '~' = 0x7E (126).
            // Unsigned: 0x7E < 0xC3 -> 'caf~é.md' wins. A signed comparison would flip it (0xC3 as signed
            // = -61 < 126) and crown 'café.md', the regression this test pins out.
            &[page("caf\u{00e9}.md", None), page("caf~\u{00e9}.md", None)],
            &[],
        );
        assert_eq!(
            url_path_of(&result, "caf~\u{00e9}.md").as_deref(),
            Some("caf\u{00e9}")
        );
        assert_eq!(url_path_of(&result, "caf\u{00e9}.md"), None);
        assert_eq!(
            result.issues,
            vec![collision("caf~\u{00e9}.md", "caf\u{00e9}.md")]
        );
    }

    #[test]
    fn a_page_and_a_sibling_folder_sharing_a_slug_do_not_collide_distinct_urls_no_issue_adr_0002() {
        let result = CanonicalUrlBuilder::build(
            &RootName::PRIMARY,
            // The common overview-page-next-to-detail-folder layout: setup.md beside setup/.
            &[
                page("docs/setup.md", None),
                page("docs/setup/intro.md", None),
            ],
            &[folder("docs", None), folder("docs/setup", None)],
        );
        assert_eq!(
            url_path_of(&result, "docs/setup.md").as_deref(),
            Some("docs/setup")
        );
        assert_eq!(
            url_path_of(&result, "docs/setup/intro.md").as_deref(),
            Some("docs/setup/intro")
        );
        assert!(result.issues.is_empty());
    }

    #[test]
    fn a_losing_folder_takes_its_whole_subtree_out_of_path_space() {
        let result = CanonicalUrlBuilder::build(
            &RootName::PRIMARY,
            &[page("a b/deep/page.md", None), page("a-b/other.md", None)],
            // Sibling folders 'a b' and 'a-b' both slugify to 'a-b'; 'a b' (0x20) wins.
            &[
                folder("a b", None),
                folder("a b/deep", None),
                folder("a-b", None),
            ],
        );
        assert_eq!(
            url_path_of(&result, "a b/deep/page.md").as_deref(),
            Some("a-b/deep/page")
        );
        assert_eq!(url_path_of(&result, "a-b/other.md"), None);
        assert_eq!(result.issues, vec![collision("a b", "a-b")]);
    }

    #[test]
    fn folder_url_paths_each_folders_docs_prefix_from_its_slugified_segment_chain_overrides_honored_adr_0003()
     {
        let urls = CanonicalUrlBuilder::folder_url_paths(&[
            folder("v2 docs", slug_meta("Version Two")),
            folder("v2 docs/Deep Dive", None),
        ]);
        assert_eq!(url_of(&urls, "v2 docs").as_deref(), Some("version-two"));
        assert_eq!(
            url_of(&urls, "v2 docs/Deep Dive").as_deref(),
            Some("version-two/deep-dive")
        );
    }

    #[test]
    fn folder_url_paths_a_losing_folder_and_its_whole_subtree_have_no_url_prefix() {
        let urls = CanonicalUrlBuilder::folder_url_paths(
            // Sibling folders 'a b' and 'a-b' both slugify to 'a-b'; 'a b' (0x20) wins.
            &[
                folder("a b", None),
                folder("a b/deep", None),
                folder("a-b", None),
                folder("a-b/deep", None),
            ],
        );
        assert_eq!(url_of(&urls, "a b").as_deref(), Some("a-b"));
        assert_eq!(url_of(&urls, "a b/deep").as_deref(), Some("a-b/deep"));
        assert_eq!(url_of(&urls, "a-b"), None);
        assert_eq!(url_of(&urls, "a-b/deep"), None);
    }

    #[test]
    fn redirect_from_values_convert_through_the_same_construction_strip_md_slugify_segments() {
        let redirect =
            |value: &str| CanonicalUrlBuilder::redirect_url_path(value).map(|it| it.value());
        assert_eq!(
            redirect("/old/Deployment Guide.md").as_deref(),
            Some("old/deployment-guide")
        );
        assert_eq!(
            redirect("old/deployment.md").as_deref(),
            Some("old/deployment")
        );
        assert_eq!(redirect("plain").as_deref(), Some("plain"));
        assert_eq!(redirect("/"), None);
        assert_eq!(redirect(""), None);
    }

    // ---- Rust-only tests ----
    // Expected values from the compiled Kotlin `CanonicalUrlBuilder` on JDK 25, unless a comment names the
    // Kotlin test whose expected values they repeat.

    #[test]
    fn the_winner_is_the_first_raw_name_in_byte_order_where_utf_16_order_disagrees() {
        // Both slugify to `q`. UTF-8 puts U+E000 (EE 80 80) before U+1F600 (F0 9F 98 80); UTF-16 puts
        // U+1F600 (D83D DE00) first. The loser comes first in input order, so neither input order nor UTF-16
        // order can pass this test.
        let result = CanonicalUrlBuilder::build(
            &RootName::PRIMARY,
            &[
                page("notes/q\u{1F600}.md", None),
                page("notes/q\u{E000}.md", None),
            ],
            &[folder("notes", None)],
        );
        assert_eq!(
            url_path_of(&result, "notes/q\u{E000}.md").as_deref(),
            Some("notes/q")
        );
        assert_eq!(url_path_of(&result, "notes/q\u{1F600}.md"), None);
        assert_eq!(
            result.issues,
            vec![collision("notes/q\u{E000}.md", "notes/q\u{1F600}.md")]
        );
    }

    #[test]
    fn issues_follow_group_order_then_raw_byte_order_and_equal_raw_names_keep_input_order() {
        let mut twin = page("b/X.md", None);
        twin.raw_name = "x.md".to_owned();
        let result = CanonicalUrlBuilder::build(
            &RootName::PRIMARY,
            &[
                page("b/x.md", None),
                page("a/A B.md", None),
                page("a/a-b.md", None),
                twin,
                page("a/a b.md", None),
                page("b/empty.md", Some("")),
                page("e/in.md", None),
                page("zz/Top Level/deep.md", None),
            ],
            &[
                folder("c-d", None),
                folder("a", None),
                folder("b", None),
                folder("c d", None),
                folder("e", slug_meta("")),
            ],
        );
        let assignments: Vec<(String, &str, Option<String>)> = result
            .by_page
            .iter()
            .map(|(path, it)| {
                (
                    path.value(),
                    it.slug.as_str(),
                    it.url_path.as_ref().map(TreePath::value),
                )
            })
            .collect();
        let expected: Vec<(String, &str, Option<String>)> = [
            ("b/x.md", "x", Some("b/x")),
            ("a/A B.md", "a-b", Some("a/a-b")),
            ("a/a-b.md", "a-b", None),
            ("b/X.md", "x", None),
            ("a/a b.md", "a-b", None),
            // An empty override is still an override: it slugifies to the fallback, not to the stem.
            ("b/empty.md", "page", Some("b/page")),
            ("e/in.md", "in", Some("folder/in")),
            // Ancestors missing from the folder list slugify their own names.
            ("zz/Top Level/deep.md", "deep", Some("zz/top-level/deep")),
        ]
        .into_iter()
        .map(|(path, slug, url)| (path.to_owned(), slug, url.map(str::to_owned)))
        .collect();
        assert_eq!(assignments, expected);
        assert_eq!(
            result.issues,
            vec![
                collision("b/x.md", "b/X.md"),
                collision("a/A B.md", "a/a b.md"),
                collision("a/A B.md", "a/a-b.md"),
                collision("c d", "c-d"),
            ]
        );
        let urls: Vec<(String, Option<String>)> = CanonicalUrlBuilder::folder_url_paths(&[
            folder("c-d", None),
            folder("a", None),
            folder("b", None),
            folder("c d", None),
            folder("e", slug_meta("")),
        ])
        .iter()
        .map(|(path, url)| (path.value(), url.as_ref().map(TreePath::value)))
        .collect();
        assert_eq!(
            urls,
            [
                ("c-d", None),
                ("a", Some("a")),
                ("b", Some("b")),
                ("c d", Some("c-d")),
                ("e", Some("folder")),
            ]
            .map(|(path, url)| (path.to_owned(), url.map(str::to_owned)))
        );
    }

    #[test]
    fn a_repeated_page_path_takes_the_last_slug_and_collides_with_itself() {
        let mut first = page("dup.md", None);
        first.raw_name = "dup2.md".to_owned();
        let result = CanonicalUrlBuilder::build(
            &RootName::PRIMARY,
            &[first, page("dup.md", Some("Other"))],
            &[],
        );
        assert_eq!(result.by_page.len(), 1);
        assert_eq!(
            result.by_page[&path("dup.md")],
            CanonicalUrlAssignment {
                slug: "other".to_owned(),
                url_path: None,
            }
        );
        assert_eq!(result.issues, vec![collision("dup.md", "dup.md")]);
    }

    #[test]
    fn redirect_values_trim_the_kotlin_whitespace_set_and_strip_md_from_the_leaf_once() {
        let cases: &[(&str, Option<&str>)] = &[
            // U+3000 trims, U+0085 does not (it then slugs to a hyphen); `//`, `.` and `..` parts drop out.
            (
                "\u{3000}/old//./x/../Guide.md.md\u{0085}",
                Some("old/x/guidemdmd-"),
            ),
            ("\u{001F}x.md\u{001C}", Some("x")),
            ("//a", Some("a")),
            ("/.md", Some("page")),
            ("a/", Some("a")),
            ("./..", None),
            (" /Notes/ /x.MD ", Some("notes/-/xmd")),
            ("../a/.md.md", Some("a/md")),
        ];
        for (value, expected) in cases {
            assert_eq!(
                CanonicalUrlBuilder::redirect_url_path(value)
                    .map(|it| it.value())
                    .as_deref(),
                *expected,
                "{value:?}"
            );
        }
    }

    #[test]
    fn the_rescan_collision_tree_keeps_the_loser_slug_and_only_the_winner_url() {
        // The inputs and expected values of IndexBuilderRescanTest "slug collision: raw-byte-order winner owns
        // the path; loser is id-only with a persisted issue", at the builder.
        let result = CanonicalUrlBuilder::build(
            &RootName::PRIMARY,
            &[page("a b.md", None), page("a-b.md", None)],
            &[],
        );
        assert_eq!(url_path_of(&result, "a b.md").as_deref(), Some("a-b"));
        assert_eq!(url_path_of(&result, "a-b.md"), None);
        assert_eq!(result.by_page[&path("a-b.md")].slug, "a-b");
        assert_eq!(result.issues, vec![collision("a b.md", "a-b.md")]);
    }

    #[test]
    fn the_tree_builder_collision_tree_gives_the_winner_folder_a_url_and_the_loser_subtree_none() {
        // The folders of TreeBuilderTest "folder url is percent-encoded on emit; a collision-loser folder (and
        // its subtree) carries null", at the builder, emitted as the tree does.
        let urls = CanonicalUrlBuilder::folder_url_paths(&[
            folder("caf\u{00e9} notes", None),
            folder("a b", None),
            folder("a-b", None),
            folder("a-b/deep", None),
        ]);
        let emit = |raw: &str| {
            url_of(&urls, raw).map(|url| format!("/docs/{}", PercentCoding::encode_path(&url)))
        };
        assert_eq!(
            emit("caf\u{00e9} notes").as_deref(),
            Some("/docs/caf%C3%A9-notes")
        );
        assert_eq!(emit("a b").as_deref(), Some("/docs/a-b"));
        assert_eq!(emit("a-b"), None);
        assert_eq!(emit("a-b/deep"), None);
    }

    // ---- the demo-docs fixture against golden/canonical-urls.tsv ----

    fn repo_path(relative: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join(relative)
    }

    /// Port of the Kotlin test helper `GoldenTsv.load`: skips blank and `#` lines, splits the rest on tabs
    /// and unescapes `\u{XXXX}` (1 to 6 hex digits) and then the two-character `\t` inside each field.
    fn load_golden(name: &str) -> Vec<Vec<String>> {
        let path = repo_path(&format!("server/src/test/resources/golden/{name}"));
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("golden resource not found: {}: {e}", path.display()));
        kt::lines(&text)
            .filter(|line| !(kt::is_blank(line) || line.starts_with('#')))
            .map(|line| line.split('\t').map(unescape).collect())
            .collect()
    }

    /// Kotlin `Regex("""\\u\{([0-9A-Fa-f]{1,6})}""")` replaced left to right, then `replace("\\t", "\t")`.
    fn unescape(field: &str) -> String {
        let mut out = String::with_capacity(field.len());
        let mut rest = field;
        while let Some(at) = rest.find("\\u{") {
            out.push_str(&rest[..at]);
            let tail = &rest[at + 3..];
            let digits = tail.find('}').map(|close| &tail[..close]);
            match digits
                .filter(|d| (1..=6).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                Some(digits) => {
                    // hazard 8: the pattern admits only 1 to 6 hex digits, so `from_str_radix` never meets
                    // the sign it would accept.
                    let cp = u32::from_str_radix(digits, 16).expect("validated hex digits");
                    out.push(char::from_u32(cp).expect("golden escapes name scalar values"));
                    rest = &tail[digits.len() + 1..];
                }
                None => {
                    out.push_str("\\u{");
                    rest = tail;
                }
            }
        }
        out.push_str(rest);
        out.replace("\\t", "\t")
    }

    /// The scan's view of the fixture tree: every directory is a folder (with its `_folder.yaml`), every
    /// `.md` file a page, each keeping its on-disk name as the raw name.
    fn scan_fixture(
        dir: &Path,
        parent: Option<&TreePath>,
        pages: &mut Vec<PageInput>,
        folders: &mut Vec<ContentFolder>,
    ) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let raw_name = entry.file_name().into_string().unwrap();
            let path = TreePath::child_of(parent, &raw_name).unwrap();
            if entry.file_type().unwrap().is_dir() {
                let meta = std::fs::read_to_string(entry.path().join("_folder.yaml"))
                    .ok()
                    .map(|body| FolderMeta::parse(&body, FolderMeta::DEFAULT_SOURCE));
                scan_fixture(&entry.path(), Some(&path), pages, folders);
                folders.push(ContentFolder {
                    path,
                    raw_name,
                    meta,
                });
            } else if raw_name.ends_with(".md") {
                let slug_override = frontmatter_slug(&std::fs::read(entry.path()).unwrap());
                pages.push(PageInput {
                    path,
                    raw_name,
                    slug_override,
                });
            }
        }
    }

    /// The `slug:` line of the frontmatter block. A stand-in for the frontmatter reader, which is not
    /// ported; the fixture's four `slug:` lines are plain scalars.
    fn frontmatter_slug(bytes: &[u8]) -> Option<String> {
        let Detection::Present(block) = FrontmatterBlock::detect(bytes) else {
            return None;
        };
        let inner = std::str::from_utf8(&bytes[block.inner_start..block.inner_end]).unwrap();
        kt::lines(inner)
            .find_map(|line| line.strip_prefix("slug:"))
            .map(|value| kt::trim(value).to_owned())
    }

    #[test]
    fn the_demo_docs_fixture_builds_the_golden_canonical_url_set() {
        let mut pages = Vec::new();
        let mut folders = Vec::new();
        scan_fixture(
            &repo_path("fixtures/demo-docs"),
            None,
            &mut pages,
            &mut folders,
        );
        let mut overridden: Vec<String> = pages
            .iter()
            .filter(|page| page.slug_override.is_some())
            .map(|page| page.path.value())
            .collect();
        overridden.sort();
        // The golden's header names these four frontmatter slugs; a reader that missed them would fail here.
        assert_eq!(
            overridden,
            [
                "api/overview.md",
                "guides/deploy-guide.md",
                "guides/getting-started.md",
                "index.md"
            ]
        );

        let result = CanonicalUrlBuilder::build(&RootName::PRIMARY, &pages, &folders);
        // The indexed page's `url`: `/{root}/` plus the percent-encoded URL path.
        let actual: BTreeMap<String, String> = result
            .by_page
            .iter()
            .map(|(path, it)| {
                let url = it.url_path.as_ref().map_or("<no-url>".to_owned(), |url| {
                    format!(
                        "/{}/{}",
                        RootName::PRIMARY.value(),
                        PercentCoding::encode_path(&url.value())
                    )
                });
                (path.value(), url)
            })
            .collect();
        let expected: BTreeMap<String, String> = load_golden("canonical-urls.tsv")
            .into_iter()
            .map(|row| (row[0].clone(), row[1].clone()))
            .collect();
        assert_eq!(actual, expected);
        // The named criterion rows of IndexBuilderFixtureTest, asserted explicitly.
        assert_eq!(
            actual["notes/release notes 2026.md"],
            "/docs/notes/release-notes-2026"
        );
        assert_eq!(
            actual["notes/r\u{00e9}union.md"],
            "/docs/notes/r%C3%A9union"
        );
        assert!(result.issues.is_empty());

        // TreeBuilderTest "the deeply nested page sits four folders down with its full url": the folder's own
        // landing prefix.
        let folder_urls = CanonicalUrlBuilder::folder_url_paths(&folders);
        assert_eq!(
            url_of(&folder_urls, "notes/deeply/nested/folder").as_deref(),
            Some("notes/deeply/nested/folder")
        );
        // IndexBuilderFixtureTest "redirect_from on deploy-guide": its `redirect_from: [/old/deployment.md]`.
        assert_eq!(
            CanonicalUrlBuilder::redirect_url_path("/old/deployment.md")
                .map(|it| it.value())
                .as_deref(),
            Some("old/deployment")
        );
    }
}
